//! More ADR 0021 rows: health probe outcomes, streaming responses (SSE), and the rule that
//! ACME challenges are only answered for hosts we serve. Scenarios are ours; kamal-proxy and
//! Haloy test names are cited as the behaviors they inspired.

mod common;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use common::*;
use crabploy_proxy::health::probe;
use crabploy_proxy::router::Router;
use crabploy_proxy::server::{serve_http, HttpOpts};
use crabploy_proxy::tls::CertStore;
use hyper::StatusCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const T: Duration = Duration::from_millis(500);

/// A one-answer fake server: `reply` is written verbatim (after reading the request), after `delay`.
async fn fake(reply: &'static str, delay: Duration) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                // part of the scenario: a backend that takes `delay` to answer
                tokio::time::sleep(delay).await;
                let _ = s.write_all(reply.as_bytes()).await;
            });
        }
    });
    addr
}

// ---- Health checks (kamal-proxy health_check_test.go; Haloy checker_test.go) ----------------

#[tokio::test]
async fn probe_succeeds_on_2xx() {
    let ok = fake(
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nup",
        Duration::ZERO,
    )
    .await;
    assert_eq!(probe(ok, "/up", T).await, Ok(()));
    let no_content = fake(
        "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
        Duration::ZERO,
    )
    .await;
    assert_eq!(probe(no_content, "/up", T).await, Ok(()));
}

#[tokio::test]
async fn probe_reports_error_status_refused_connection_and_timeout() {
    let bad = fake(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        Duration::ZERO,
    )
    .await;
    let e = probe(bad, "/up", T).await.unwrap_err();
    assert!(e.contains("503"), "{e}");

    let refused = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    }; // nothing listens here any more
    let e = probe(refused, "/up", T).await.unwrap_err();
    assert!(e.contains("connect"), "{e}");

    let slow = fake(
        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        Duration::from_secs(3),
    )
    .await;
    let started = Instant::now();
    let e = probe(slow, "/up", Duration::from_millis(300))
        .await
        .unwrap_err();
    assert!(e.contains("timed out"), "{e}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the probe must give up at its own timeout"
    );
}

// ---- Streaming responses (kamal-proxy TestTarget_ServeSSE) ---------------------------------

#[tokio::test]
async fn server_sent_events_reach_the_client_as_they_are_produced() {
    // A backend that sends one event, waits 700 ms, then sends another.
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if req.starts_with("GET /up") {
                    let _ = s
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nup",
                        )
                        .await;
                    return;
                }
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
                    .await;
                let _ = s.write_all(b"8\r\ndata: 1\n\r\n").await;
                // part of the scenario: a stream with a 0.7 s gap between events
                tokio::time::sleep(Duration::from_millis(700)).await;
                let _ = s.write_all(b"8\r\ndata: 2\n\r\n0\r\n\r\n").await;
            });
        }
    });
    let p = proxy().await;
    p.router
        .swap(
            "sse.test",
            addr,
            &Default::default(),
            Duration::from_secs(1),
        )
        .await
        .unwrap();

    let mut c = tokio::net::TcpStream::connect(p.http).await.unwrap();
    c.write_all(b"GET /events HTTP/1.1\r\nHost: sse.test\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let started = Instant::now();
    let mut got = Vec::new();
    let mut first_at = None;
    let mut buf = [0u8; 1024];
    loop {
        let n = c.read(&mut buf).await.unwrap();
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        if first_at.is_none() && String::from_utf8_lossy(&got).contains("data: 1") {
            first_at = Some(started.elapsed());
        }
    }
    let text = String::from_utf8_lossy(&got);
    assert!(
        text.contains("data: 1") && text.contains("data: 2"),
        "{text}"
    );
    assert!(
        first_at.unwrap() < Duration::from_millis(500),
        "the first event must not wait for the stream to end (arrived after {:?})",
        first_at
    );
    assert!(started.elapsed() >= Duration::from_millis(650));
}

// ---- Let's Encrypt automation (kamal-proxy tls_on_demand_test.go) --------------------------

#[tokio::test]
async fn acme_challenges_are_answered_only_for_hosts_we_serve() {
    let router = Arc::new(Router::new());
    router.restore("served.test", "127.0.0.1:9".parse().unwrap());
    let challenges = Arc::new(RwLock::new(HashMap::new()));
    challenges
        .write()
        .unwrap()
        .insert("tok123".to_string(), "tok123.keyauth".to_string());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(serve_http(
        l,
        router,
        CertStore::new(),
        challenges,
        Arc::new(HttpOpts {
            redirect_to_https: false,
            https_port: 443,
        }),
    ));
    let c = client();
    let (status, body) = get(
        &c,
        addr,
        "served.test",
        "/.well-known/acme-challenge/tok123",
    )
    .await
    .unwrap();
    assert_eq!((status, body.as_str()), (StatusCode::OK, "tok123.keyauth"));
    let (status, _) = get(
        &c,
        addr,
        "stranger.test",
        "/.well-known/acme-challenge/tok123",
    )
    .await
    .unwrap();
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a host we do not serve gets no challenge answer"
    );
    let (status, _) = get(
        &c,
        addr,
        "served.test",
        "/.well-known/acme-challenge/unknown",
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
}
