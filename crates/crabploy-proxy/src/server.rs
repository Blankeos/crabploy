//! HTTP (port 80 in production) and HTTPS listeners.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{HeaderValue, LOCATION};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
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
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let (router, store, challenges, opts) = (
            router.clone(),
            store.clone(),
            challenges.clone(),
            opts.clone(),
        );
        tokio::spawn(async move {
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
    // ACME HTTP-01 challenge: only for hosts we actually serve.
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

pub async fn serve_https(listener: TcpListener, router: Arc<Router>, store: Arc<CertStore>) {
    let acceptor = TlsAcceptor::from(store.server_config());
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let (router, acceptor) = (router.clone(), acceptor.clone());
        tokio::spawn(async move {
            let Ok(tls) = acceptor.accept(stream).await else {
                return;
            };
            let svc = service_fn(move |req: Request<Incoming>| {
                let router = router.clone();
                async move { router.handle(req, "https", peer).await }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(tls), svc)
                .with_upgrades()
                .await;
        });
    }
}
