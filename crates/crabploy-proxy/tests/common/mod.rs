#![allow(dead_code)]
//! Test helpers: tiny backends and a way to talk to the proxy.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use bytes::Bytes;
use crabploy_proxy::router::{Router, RouterOpts};
use crabploy_proxy::server::{serve_http_with, HttpOpts, Limits};
use crabploy_proxy::tls::CertStore;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::net::TcpListener;

/// Wait until `cond` holds, checking every 10 ms. Fails after `timeout`, naming what it waited
/// for. Tests wait on a condition like this instead of sleeping for a guessed time.
pub async fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    while !cond() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out after {timeout:?} waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A backend app. `/up` follows `healthy`; `/slow` takes 1.5 s; `/echo` returns the
/// request headers; `/echo-body` returns the number of body bytes received.
pub struct Backend {
    pub addr: SocketAddr,
    pub healthy: Arc<AtomicBool>,
    pub hits: Arc<AtomicUsize>,
    killed: tokio::sync::watch::Sender<bool>,
}

impl Backend {
    /// Simulate stopping the old container: stop listening and cut every open connection.
    pub fn kill(&self) {
        let _ = self.killed.send(true);
    }
}

pub async fn backend(name: &'static str) -> Backend {
    backend_on(name, TcpListener::bind("127.0.0.1:0").await.unwrap()).await
}

pub async fn backend_on(name: &'static str, listener: TcpListener) -> Backend {
    let addr = listener.local_addr().unwrap();
    let healthy = Arc::new(AtomicBool::new(true));
    let hits = Arc::new(AtomicUsize::new(0));
    let (h, n) = (healthy.clone(), hits.clone());
    let (killed, mut kill_rx) = tokio::sync::watch::channel(false);
    let kill_tx_for_tasks = killed.clone();
    tokio::spawn(async move {
        loop {
            let stream = tokio::select! {
                r = listener.accept() => match r { Ok((s, _)) => s, Err(_) => continue },
                _ = kill_rx.wait_for(|k| *k) => break, // listener dropped: connection refused
            };
            let (h, n) = (h.clone(), n.clone());
            let mut conn_kill = kill_tx_for_tasks.subscribe();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let (h, n) = (h.clone(), n.clone());
                    async move { Ok::<_, Infallible>(app(name, req, h, n).await) }
                });
                let conn = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .with_upgrades();
                tokio::select! {
                    _ = conn => {}
                    _ = conn_kill.wait_for(|k| *k) => {} // connection dropped mid-request
                }
            });
        }
    });
    Backend {
        addr,
        healthy,
        hits,
        killed,
    }
}

async fn app(
    name: &'static str,
    req: Request<Incoming>,
    healthy: Arc<AtomicBool>,
    hits: Arc<AtomicUsize>,
) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_owned();
    if path == "/up" {
        let code = if healthy.load(Ordering::SeqCst) {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        return Response::builder()
            .status(code)
            .body(Full::new(Bytes::from_static(b"up")))
            .unwrap();
    }
    hits.fetch_add(1, Ordering::SeqCst);
    // A backend named "path..." answers with the path and query it received.
    if name.starts_with("path") {
        let pq = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_default();
        let prefix = req
            .headers()
            .get("x-forwarded-prefix")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-")
            .to_owned();
        return Response::new(Full::new(Bytes::from(format!("{pq} prefix={prefix}"))));
    }
    match path.as_str() {
        "/slow" => {
            // part of the scenario, not a wait: an app that takes SLOW to answer
            tokio::time::sleep(SLOW).await;
            Response::new(Full::new(Bytes::from(name)))
        }
        "/echo" => {
            let mut s = String::new();
            for (k, v) in req.headers() {
                s.push_str(&format!("{}: {}\n", k, v.to_str().unwrap_or("?")));
            }
            Response::new(Full::new(Bytes::from(s)))
        }
        "/echo-body" => {
            let n = req
                .into_body()
                .collect()
                .await
                .map(|b| b.to_bytes().len())
                .unwrap_or(0);
            Response::new(Full::new(Bytes::from(n.to_string())))
        }
        "/ws" => {
            // Raw upgrade: reply 101, then echo bytes.
            tokio::spawn(async move {
                if let Ok(up) = hyper::upgrade::on(req).await {
                    let mut io = TokioIo::new(up);
                    let mut buf = [0u8; 1024];
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    while let Ok(n) = io.read(&mut buf).await {
                        if n == 0 || io.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                }
            });
            Response::builder()
                .status(StatusCode::SWITCHING_PROTOCOLS)
                .header("connection", "upgrade")
                .header("upgrade", "echo")
                .body(Full::new(Bytes::new()))
                .unwrap()
        }
        _ => Response::new(Full::new(Bytes::from(name))),
    }
}

pub struct Proxy {
    pub router: Arc<Router>,
    pub store: Arc<CertStore>,
    pub http: SocketAddr,
}

pub async fn proxy() -> Proxy {
    proxy_with(HttpOpts {
        redirect_to_https: false,
        https_port: 443,
    })
    .await
}

pub async fn proxy_with(opts: HttpOpts) -> Proxy {
    proxy_full(opts, RouterOpts::default(), Limits::default()).await
}

pub async fn proxy_full(opts: HttpOpts, router_opts: RouterOpts, limits: Limits) -> Proxy {
    let router = Arc::new(Router::with_opts(router_opts));
    let store = CertStore::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = listener.local_addr().unwrap();
    tokio::spawn(serve_http_with(
        listener,
        router.clone(),
        store.clone(),
        Arc::new(RwLock::new(Default::default())),
        Arc::new(opts),
        Arc::new(limits),
    ));
    Proxy {
        router,
        store,
        http,
    }
}

pub type TestClient = Client<HttpConnector, Empty<Bytes>>;

pub fn client() -> TestClient {
    Client::builder(TokioExecutor::new()).build(HttpConnector::new())
}

/// GET `path` on the proxy as `host`. Returns (status, body).
pub async fn get(
    c: &TestClient,
    proxy: SocketAddr,
    host: &str,
    path: &str,
) -> Result<(StatusCode, String), String> {
    let req = Request::builder()
        .uri(format!("http://{proxy}{path}"))
        .header("host", host)
        .body(Empty::<Bytes>::new())
        .unwrap();
    let resp = c.request(req).await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// How long the stand-in app's `/slow` takes to answer: long enough to be in flight across a
/// swap or a drain, short enough not to slow the suite down.
pub const SLOW: Duration = Duration::from_millis(600);

/// Health checks for a test swap: probes every 10 ms (two good ones in a row make a version
/// healthy), so a swap to a healthy app takes a few ms instead of the production interval.
pub fn fast_health() -> crabploy_proxy::health::HealthOpts {
    crabploy_proxy::health::HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(10),
        ..crabploy_proxy::health::HealthOpts::default()
    }
}

/// For a swap that must fail its health check: give up after 200 ms, not the usual seconds.
pub fn failing_health() -> crabploy_proxy::health::HealthOpts {
    crabploy_proxy::health::HealthOpts {
        deadline: Duration::from_millis(200),
        ..fast_health()
    }
}
