//! Health check for a candidate target (ADR 0012 proof 3 and 4).
//! Same idea as kamal-proxy's `GET /up` and Haloy's checker: a target must answer
//! 2xx several times in a row before traffic moves to it.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;

#[derive(Clone, Debug)]
pub struct HealthOpts {
    pub path: String,
    /// Consecutive 2xx answers required.
    pub consecutive_ok: u32,
    /// Give up after this long overall.
    pub deadline: Duration,
    /// Per-request timeout.
    pub request_timeout: Duration,
    pub interval: Duration,
}

impl Default for HealthOpts {
    fn default() -> Self {
        Self {
            path: "/up".into(),
            consecutive_ok: 2,
            deadline: Duration::from_secs(60),
            request_timeout: Duration::from_secs(5),
            interval: Duration::from_millis(500),
        }
    }
}

#[derive(Debug)]
pub struct HealthError(pub String);

impl std::fmt::Display for HealthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "target never became healthy: {}", self.0)
    }
}
impl std::error::Error for HealthError {}

pub async fn wait_until_healthy(addr: SocketAddr, opts: &HealthOpts) -> Result<(), HealthError> {
    let client: Client<HttpConnector, Empty<Bytes>> =
        Client::builder(TokioExecutor::new()).build(HttpConnector::new());
    let start = Instant::now();
    let mut ok_in_a_row = 0;
    let mut last = String::from("no attempt made");
    while start.elapsed() < opts.deadline {
        let req = Request::builder()
            .method(Method::GET)
            .uri(format!("http://{addr}{}", opts.path))
            .body(Empty::<Bytes>::new())
            .expect("valid request");
        match tokio::time::timeout(opts.request_timeout, client.request(req)).await {
            Ok(Ok(resp)) if resp.status().is_success() => {
                // Drain so the connection can be reused.
                let _ = resp.into_body().collect().await;
                ok_in_a_row += 1;
                if ok_in_a_row >= opts.consecutive_ok {
                    return Ok(());
                }
            }
            Ok(Ok(resp)) => {
                ok_in_a_row = 0;
                last = format!("status {}", resp.status());
            }
            Ok(Err(e)) => {
                ok_in_a_row = 0;
                last = format!("connect/request error: {e}");
            }
            Err(_) => {
                ok_in_a_row = 0;
                last = "request timed out".into();
            }
        }
        tokio::time::sleep(opts.interval).await;
    }
    Err(HealthError(last))
}
