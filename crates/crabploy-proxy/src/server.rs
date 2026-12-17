//! HTTP (port 80 in production) and HTTPS listeners.
//!
//! HTTPS speaks HTTP/2 and HTTP/1.1 (ALPN `h2`, `http/1.1`); plain HTTP stays HTTP/1.1 only
//! (there is no cleartext HTTP/2 from browsers). Backends are always spoken to over HTTP/1.1.
//! Connection limits and timeouts live in [`Limits`] (ADR 0012).

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{HeaderValue, LOCATION};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_rustls::TlsAcceptor;

use crate::router::{normalize_host, request_host, ConnHold, RespBody, Router};
use crate::tls::CertStore;

/// token -> key authorization, answered on `/.well-known/acme-challenge/<token>`.
pub type Challenges = Arc<RwLock<HashMap<String, String>>>;

pub struct HttpOpts {
    /// Redirect to HTTPS for hosts that already have a certificate.
    pub redirect_to_https: bool,
    /// Public HTTPS port, used to build the redirect Location.
    pub https_port: u16,
}

/// Connection-level limits. The defaults suit a small VPS; they exist so one slow or hostile
/// client cannot hold the proxy's memory or file descriptors hostage.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Connections served at once, per listener. Over this, new connections are closed at once.
    pub max_connections: usize,
    /// Time a client has to send a complete request head (also closes idle keep-alive
    /// connections after this long). Defends against slow-header attacks.
    pub header_read_timeout: Duration,
    /// Time a client has to finish the TLS handshake.
    pub tls_handshake_timeout: Duration,
    /// Largest request head accepted over HTTP/1.1 (bytes). Bigger gets an error response.
    pub max_header_bytes: usize,
    /// HTTP/2: streams a single connection may have open at once.
    pub h2_max_concurrent_streams: u32,
    /// HTTP/2: largest header list accepted (bytes).
    pub h2_max_header_list_size: u32,
    /// HTTP/2: ping interval that detects dead peers (None disables).
    pub h2_keep_alive_interval: Option<Duration>,
    /// Connections served at once from one client address, per listener. Over this, that
    /// address's new connections are closed at once; other clients are not affected.
    pub max_connections_per_ip: usize,
    /// HTTPS: a connection that has not started a request for this long is asked to close
    /// (gracefully: a request still running finishes). An idle HTTP/2 connection would
    /// otherwise stay open forever, since any client answers the keep-alive pings.
    pub idle_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 8192,
            header_read_timeout: Duration::from_secs(30),
            tls_handshake_timeout: Duration::from_secs(10),
            max_header_bytes: 64 * 1024,
            h2_max_concurrent_streams: 100,
            h2_max_header_list_size: 64 * 1024,
            h2_keep_alive_interval: Some(Duration::from_secs(30)),
            max_connections_per_ip: 256,
            idle_timeout: Duration::from_secs(300),
        }
    }
}

/// Open connections per client address, for `Limits::max_connections_per_ip`.
#[derive(Default)]
struct PerIp(Mutex<HashMap<IpAddr, usize>>);

/// One open connection's place under the limits: the listener-wide slot and the per-address
/// count, both given back when the last holder drops it (the connection, or the WebSocket
/// tunnel it became).
struct Slot {
    _permit: OwnedSemaphorePermit,
    per_ip: Arc<PerIp>,
    ip: IpAddr,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.per_ip.0.lock().expect("lock");
        if let Some(n) = m.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

/// Accept the next connection that fits under the limits. Over-limit connections are closed at
/// once instead of queued. An accept error (out of file descriptors, say) waits a moment before
/// the next try, so the loop does not spin a CPU while the error lasts.
async fn accept_within(
    listener: &TcpListener,
    slots: &Arc<Semaphore>,
    per_ip: &Arc<PerIp>,
    limits: &Limits,
) -> (TcpStream, SocketAddr, ConnHold) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            drop(stream); // at the connection limit: refuse instead of queueing
            continue;
        };
        let ip = peer.ip();
        {
            let mut m = per_ip.0.lock().expect("lock");
            let n = m.entry(ip).or_insert(0);
            if *n >= limits.max_connections_per_ip {
                drop(stream);
                continue;
            }
            *n += 1;
        }
        let slot = Slot {
            _permit: permit,
            per_ip: per_ip.clone(),
            ip,
        };
        let _ = stream.set_nodelay(true);
        return (stream, peer, ConnHold(Arc::new(slot)));
    }
}

fn text(status: StatusCode, body: String) -> Response<RespBody> {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from(body)).map_err(|n| match n {}).boxed())
        .expect("static response")
}

pub async fn serve_http(
    listener: TcpListener,
    router: Arc<Router>,
    store: Arc<CertStore>,
    challenges: Challenges,
    opts: Arc<HttpOpts>,
) {
    serve_http_with(
        listener,
        router,
        store,
        challenges,
        opts,
        Arc::new(Limits::default()),
    )
    .await
}

pub async fn serve_http_with(
    listener: TcpListener,
    router: Arc<Router>,
    store: Arc<CertStore>,
    challenges: Challenges,
    opts: Arc<HttpOpts>,
    limits: Arc<Limits>,
) {
    let slots = Arc::new(Semaphore::new(limits.max_connections));
    let per_ip = Arc::new(PerIp::default());
    loop {
        let (stream, peer, hold) = accept_within(&listener, &slots, &per_ip, &limits).await;
        let (router, store, challenges, opts, limits) = (
            router.clone(),
            store.clone(),
            challenges.clone(),
            opts.clone(),
            limits.clone(),
        );
        tokio::spawn(async move {
            let svc = service_fn(move |mut req: Request<Incoming>| {
                req.extensions_mut().insert(hold.clone());
                let (router, store, challenges, opts) = (
                    router.clone(),
                    store.clone(),
                    challenges.clone(),
                    opts.clone(),
                );
                async move { http_request(req, peer, router, store, challenges, opts).await }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(limits.header_read_timeout)
                .max_buf_size(limits.max_header_bytes.max(8192))
                .serve_connection(TokioIo::new(stream), svc)
                .with_upgrades()
                .await;
        });
    }
}

async fn http_request(
    req: Request<Incoming>,
    peer: SocketAddr,
    router: Arc<Router>,
    store: Arc<CertStore>,
    challenges: Challenges,
    opts: Arc<HttpOpts>,
) -> Result<Response<RespBody>, Infallible> {
    // ACME HTTP-01 challenge: only for hosts we actually serve. Answered before the HTTPS
    // redirect, so renewals keep working for hosts that already have a certificate.
    if let Some(token) = req
        .uri()
        .path()
        .strip_prefix("/.well-known/acme-challenge/")
    {
        let known = request_host(&req)
            .map(|h| router.is_known_host(&h))
            .unwrap_or(false);
        let answer = known
            .then(|| challenges.read().expect("lock").get(token).cloned())
            .flatten();
        return Ok(match answer {
            Some(a) => text(StatusCode::OK, a),
            None => text(StatusCode::NOT_FOUND, "no such challenge\n".into()),
        });
    }
    if opts.redirect_to_https {
        if let Some(host) = request_host(&req) {
            if store.has(&host) {
                let port = if opts.https_port == 443 {
                    String::new()
                } else {
                    format!(":{}", opts.https_port)
                };
                let pq = req
                    .uri()
                    .path_and_query()
                    .map(|p| p.as_str())
                    .unwrap_or("/");
                let loc = format!("https://{}{}{}", normalize_host(&host), port, pq);
                let mut resp = text(StatusCode::PERMANENT_REDIRECT, String::new());
                if let Ok(v) = HeaderValue::from_str(&loc) {
                    resp.headers_mut().insert(LOCATION, v);
                }
                return Ok(resp);
            }
        }
    }
    router.handle(req, "http", peer).await
}

/// The HTTP/1.1 + HTTP/2 connection builder for the TLS listener.
pub fn tls_conn_builder(limits: &Limits) -> auto::Builder<TokioExecutor> {
    let mut b = auto::Builder::new(TokioExecutor::new());
    b.http1()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.header_read_timeout)
        .max_buf_size(limits.max_header_bytes.max(8192));
    b.http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(limits.h2_max_concurrent_streams)
        .max_header_list_size(limits.h2_max_header_list_size)
        .keep_alive_interval(limits.h2_keep_alive_interval);
    b
}

pub async fn serve_https(listener: TcpListener, router: Arc<Router>, store: Arc<CertStore>) {
    serve_https_with(listener, router, store, Arc::new(Limits::default())).await
}

pub async fn serve_https_with(
    listener: TcpListener,
    router: Arc<Router>,
    store: Arc<CertStore>,
    limits: Arc<Limits>,
) {
    let acceptor = TlsAcceptor::from(store.server_config());
    let builder = tls_conn_builder(&limits);
    let slots = Arc::new(Semaphore::new(limits.max_connections));
    let per_ip = Arc::new(PerIp::default());
    loop {
        let (stream, peer, hold) = accept_within(&listener, &slots, &per_ip, &limits).await;
        let (router, acceptor, builder, limits) = (
            router.clone(),
            acceptor.clone(),
            builder.clone(),
            limits.clone(),
        );
        tokio::spawn(async move {
            let Ok(Ok(tls)) =
                tokio::time::timeout(limits.tls_handshake_timeout, acceptor.accept(stream)).await
            else {
                return;
            };
            // when this connection last started a request, for the idle timeout
            let started = tokio::time::Instant::now();
            let last_request = Arc::new(AtomicU64::new(0));
            let seen = last_request.clone();
            let svc = service_fn(move |mut req: Request<Incoming>| {
                seen.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                req.extensions_mut().insert(hold.clone());
                let router = router.clone();
                async move { router.handle(req, "https", peer).await }
            });
            let conn = builder.serve_connection_with_upgrades(TokioIo::new(tls), svc);
            tokio::pin!(conn);
            let idle = limits.idle_timeout;
            loop {
                let since_last = started
                    .elapsed()
                    .saturating_sub(Duration::from_millis(last_request.load(Ordering::Relaxed)));
                let wait = idle.saturating_sub(since_last);
                tokio::select! {
                    _ = conn.as_mut() => return,
                    _ = tokio::time::sleep(wait) => {
                        let since_last = started.elapsed().saturating_sub(Duration::from_millis(
                            last_request.load(Ordering::Relaxed),
                        ));
                        if since_last >= idle {
                            break;
                        }
                    }
                }
            }
            // idle: ask the connection to close; a response still streaming finishes first
            conn.as_mut().graceful_shutdown();
            let _ = conn.await;
        });
    }
}
