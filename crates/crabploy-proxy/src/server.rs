//! HTTP (port 80 in production) and HTTPS listeners.
//!
//! HTTPS speaks HTTP/2 and HTTP/1.1 (ALPN `h2`, `http/1.1`); plain HTTP stays HTTP/1.1 only
//! (there is no cleartext HTTP/2 from browsers). Backends are always spoken to over HTTP/1.1.
//! Connection limits and timeouts live in [`Limits`] (ADR 0012).

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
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
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;

use crate::router::{normalize_host, request_host, RespBody, Router};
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
        }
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
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            drop(stream); // at the connection limit: refuse instead of queueing
            continue;
        };
        let _ = stream.set_nodelay(true);
        let (router, store, challenges, opts, limits) = (
            router.clone(),
            store.clone(),
            challenges.clone(),
            opts.clone(),
            limits.clone(),
        );
        tokio::spawn(async move {
            let _permit = permit;
            let svc = service_fn(move |req: Request<Incoming>| {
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
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let _ = stream.set_nodelay(true);
        let (router, acceptor, builder, limits) = (
            router.clone(),
            acceptor.clone(),
            builder.clone(),
            limits.clone(),
        );
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(tls)) =
                tokio::time::timeout(limits.tls_handshake_timeout, acceptor.accept(stream)).await
            else {
                return;
            };
            let svc = service_fn(move |req: Request<Incoming>| {
                let router = router.clone();
                async move { router.handle(req, "https", peer).await }
            });
            let _ = builder
                .serve_connection_with_upgrades(TokioIo::new(tls), svc)
                .await;
        });
    }
}
