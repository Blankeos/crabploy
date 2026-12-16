//! Tiny control API for the demo binary (127.0.0.1 only). Not the product's API.
//!   GET  /routes                      -> [{"host","target"}]
//!   PUT  /routes/<host>  {"target":"127.0.0.1:9001"}  -> health-checked swap
//!   DELETE /routes/<host>

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::net::TcpListener;

use crabploy_proxy::health::HealthOpts;
use crabploy_proxy::router::Router;

#[derive(Deserialize)]
struct PutRoute {
    target: SocketAddr,
    health_deadline_secs: Option<u64>,
    drain_secs: Option<u64>,
}

fn json(status: StatusCode, v: serde_json::Value) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(v.to_string())))
        .expect("response")
}

pub async fn serve_admin(listener: TcpListener, router: Arc<Router>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let router = router.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| {
                let router = router.clone();
                async move { admin_request(req, router).await }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        });
    }
}

async fn admin_request(
    req: Request<Incoming>,
    router: Arc<Router>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_owned();
    let method = req.method().clone();
    Ok(match (method, path.strip_prefix("/routes/")) {
        (Method::GET, _) if path == "/routes" => json(
            StatusCode::OK,
            serde_json::json!(router
                .snapshot()
                .into_iter()
                .map(|(h, t)| serde_json::json!({"host": h, "target": t.to_string()}))
                .collect::<Vec<_>>()),
        ),
        (Method::PUT, Some(host)) => {
            let body = req
                .into_body()
                .collect()
                .await
                .map(|b| b.to_bytes())
                .unwrap_or_default();
            match serde_json::from_slice::<PutRoute>(&body) {
                Err(e) => json(
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({"error": e.to_string()}),
                ),
                Ok(p) => {
                    let health = HealthOpts {
                        deadline: Duration::from_secs(p.health_deadline_secs.unwrap_or(60)),
                        ..HealthOpts::default()
                    };
                    let drain = Duration::from_secs(p.drain_secs.unwrap_or(30));
                    match router.swap(host, p.target, &health, drain).await {
                        Ok(r) => json(
                            StatusCode::OK,
                            serde_json::json!({"swapped": true, "had_previous": r.had_previous, "abandoned_requests": r.abandoned}),
                        ),
                        // Broken target: the old one keeps serving.
                        Err(e) => json(
                            StatusCode::CONFLICT,
                            serde_json::json!({"swapped": false, "error": e.to_string()}),
                        ),
                    }
                }
            }
        }
        (Method::DELETE, Some(host)) => {
            router.remove(host);
            json(StatusCode::OK, serde_json::json!({"removed": host}))
        }
        _ => json(
            StatusCode::NOT_FOUND,
            serde_json::json!({"error": "no such endpoint"}),
        ),
    })
}
