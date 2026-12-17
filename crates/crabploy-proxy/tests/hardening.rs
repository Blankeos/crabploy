//! Hardening of the proxy surface: slow clients, oversized heads, connection limits,
//! malformed framing, header hygiene and backend timeouts. Each test names the attack it
//! stands for; none of them needs a real network.

mod common;

use std::time::Duration;

use common::*;
use crabploy_proxy::health::HealthOpts;
use crabploy_proxy::router::RouterOpts;
use crabploy_proxy::server::{HttpOpts, Limits};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn fast_health() -> HealthOpts {
    HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(50),
        ..HealthOpts::default()
    }
}

fn plain() -> HttpOpts {
    HttpOpts {
        redirect_to_https: false,
        https_port: 443,
    }
}

async fn proxy_for_a(limits: Limits, router_opts: RouterOpts) -> (Proxy, Backend) {
    let a = backend("A").await;
    let p = proxy_full(plain(), router_opts, limits).await;
    p.router
        .swap("a.test", a.addr, &fast_health(), Duration::from_secs(1))
        .await
        .unwrap();
    (p, a)
}

/// Send raw bytes, read until the proxy closes or `wait` passes; returns what came back.
async fn raw(addr: std::net::SocketAddr, bytes: &[u8], wait: Duration) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    // The proxy may refuse and close before it has read everything (an oversized head): the
    // write then fails with a reset, which is a refusal, not a test failure. What came back, if
    // anything, is still read below.
    let _ = s.write_all(bytes).await;
    let mut out = Vec::new();
    let _ = tokio::time::timeout(wait, s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

fn status_line(resp: &str) -> &str {
    resp.lines().next().unwrap_or("")
}

// Slowloris: a client that never finishes its request head must not hold a connection forever.
#[tokio::test]
async fn a_client_that_stalls_its_request_head_is_cut_off() {
    let limits = Limits {
        header_read_timeout: Duration::from_millis(400),
        ..Limits::default()
    };
    let (p, a) = proxy_for_a(limits, RouterOpts::default()).await;
    let mut s = TcpStream::connect(p.http).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: a.test\r\nX-Slow: ")
        .await
        .unwrap(); // never completes
    let mut buf = [0u8; 256];
    let started = tokio::time::Instant::now();
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
        .await
        .expect("the proxy kept a stalled connection open")
        .unwrap_or(0);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "cut off too late: {:?}",
        started.elapsed()
    );
    // closed, or answered with a timeout status: either way not a 200 and the app saw nothing
    let said = String::from_utf8_lossy(&buf[..n]).into_owned();
    assert!(!said.contains(" 200 "), "{said}");
    assert_eq!(a.hits.load(std::sync::atomic::Ordering::SeqCst), 0);
}

// Connection exhaustion: at the cap, further connections are refused at once, and capacity
// returns when a connection closes.
#[tokio::test]
async fn connections_over_the_limit_are_refused_and_capacity_comes_back() {
    let limits = Limits {
        max_connections: 2,
        ..Limits::default()
    };
    let (p, _a) = proxy_for_a(limits, RouterOpts::default()).await;
    // Two kept-alive connections that have each been answered once: the proxy holds both slots.
    let mut idle1 = TcpStream::connect(p.http).await.unwrap();
    let mut idle2 = TcpStream::connect(p.http).await.unwrap();
    for c in [&mut idle1, &mut idle2] {
        c.write_all(b"GET / HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(2), c.read(&mut buf))
            .await
            .expect("an idle connection was answered")
            .unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).contains(" 200 "));
    }

    // The third connection is accepted by the OS but closed by the proxy straight away.
    let mut third = TcpStream::connect(p.http).await.unwrap();
    let _ = third
        .write_all(b"GET / HTTP/1.1\r\nHost: a.test\r\n\r\n")
        .await;
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), third.read(&mut buf))
        .await
        .expect("an over-limit connection was held open")
        .unwrap_or(0);
    assert_eq!(n, 0, "an over-limit connection got a response");

    drop(idle1);
    // the slot comes back once the proxy notices the close: retry until it does (bounded)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let r = loop {
        let r = raw(
            p.http,
            b"GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n",
            Duration::from_secs(2),
        )
        .await;
        if status_line(&r).contains("200") || tokio::time::Instant::now() > deadline {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(
        status_line(&r).contains("200"),
        "capacity did not come back: {r}"
    );
    drop(idle2);
}

// An absurdly large request head must be refused before it reaches the app.
#[tokio::test]
async fn an_oversized_request_head_is_rejected_and_never_reaches_the_app() {
    let (p, a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let big = "x".repeat(200 * 1024);
    let req =
        format!("GET / HTTP/1.1\r\nHost: a.test\r\nX-Big: {big}\r\nConnection: close\r\n\r\n");
    let r = raw(p.http, req.as_bytes(), Duration::from_secs(3)).await;
    assert!(
        !status_line(&r).contains("200"),
        "an oversized head was served: {}",
        status_line(&r)
    );
    assert_eq!(a.hits.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn too_many_headers_are_rejected() {
    let (p, a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let mut req = String::from("GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n");
    for i in 0..300 {
        req.push_str(&format!("X-H{i}: v\r\n"));
    }
    req.push_str("\r\n");
    let r = raw(p.http, req.as_bytes(), Duration::from_secs(3)).await;
    assert!(!status_line(&r).contains("200"), "{}", status_line(&r));
    assert_eq!(a.hits.load(std::sync::atomic::Ordering::SeqCst), 0);
}

// Request smuggling: ambiguous or malformed framing is refused instead of being interpreted
// differently by the proxy and the app. The proxy also re-frames every request itself.
#[tokio::test]
async fn ambiguous_or_malformed_framing_is_refused() {
    let (p, a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let cases: &[(&str, &[u8])] = &[
        (
            "two different Content-Length values",
            b"POST / HTTP/1.1\r\nHost: a.test\r\nContent-Length: 5\r\nContent-Length: 6\r\nConnection: close\r\n\r\n12345X",
        ),
        (
            "a bad chunk size",
            b"POST / HTTP/1.1\r\nHost: a.test\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nzz\r\nabc\r\n0\r\n\r\n",
        ),
        (
            "whitespace before the header colon",
            b"GET / HTTP/1.1\r\nHost : a.test\r\nConnection: close\r\n\r\n",
        ),
        (
            "an unknown Transfer-Encoding",
            b"POST / HTTP/1.1\r\nHost: a.test\r\nTransfer-Encoding: gzip, chunked, identity\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntest",
        ),
    ];
    for (name, bytes) in cases {
        let r = raw(p.http, bytes, Duration::from_secs(2)).await;
        assert!(
            !status_line(r.as_str()).contains(" 200"),
            "{name}: was served: {}",
            status_line(&r)
        );
    }
    assert_eq!(
        a.hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a malformed request reached the app"
    );
}

// A request with both Content-Length and Transfer-Encoding is framed by Transfer-Encoding only
// (RFC 9112), so the bytes after the final chunk are a separate request, never part of the
// first one's body. If the proxy used Content-Length instead, the app would see a 5-byte body.
#[tokio::test]
async fn content_length_with_transfer_encoding_is_framed_by_transfer_encoding_only() {
    let (p, _a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let req = "POST /echo-body HTTP/1.1\r\nHost: a.test\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\nGET /secret HTTP/1.1\r\nHost: a.test\r\n\r\n";
    let r = raw(p.http, req.as_bytes(), Duration::from_secs(2)).await;
    let first_body = r.split("\r\n\r\n").nth(1).unwrap_or("");
    if status_line(&r).contains("200") {
        assert!(
            first_body.starts_with('0') && !first_body.starts_with("05"),
            "the app saw a body taken from the wrong framing: {r:?}"
        );
    } else {
        // Refusing the ambiguous request outright is also a safe answer.
        assert!(status_line(&r).contains("400") || r.is_empty(), "{r:?}");
    }
}

// Host header hygiene: duplicates must not reach the app, and the app gets exactly one Host.
#[tokio::test]
async fn duplicate_host_headers_reach_the_app_as_one() {
    let (p, _a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let r = raw(
        p.http,
        b"GET /echo HTTP/1.1\r\nHost: a.test\r\nHost: evil.test\r\nConnection: close\r\n\r\n",
        Duration::from_secs(2),
    )
    .await
    .to_lowercase();
    if status_line(&r).contains("200") {
        assert_eq!(r.matches("\nhost:").count(), 1, "{r}");
        assert!(!r.contains("evil.test"), "{r}");
    }
}

#[tokio::test]
async fn a_request_without_a_host_is_a_clean_400() {
    let (p, a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let r = raw(
        p.http,
        b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n",
        Duration::from_secs(2),
    )
    .await;
    assert!(status_line(&r).contains("400"), "{r}");
    assert_eq!(a.hits.load(std::sync::atomic::Ordering::SeqCst), 0);
}

// Backend timeout: an app that never answers must not hold the client forever.
#[tokio::test]
async fn an_app_that_never_answers_gets_a_504() {
    let router_opts = RouterOpts {
        response_header_timeout: Duration::from_millis(300),
        ..RouterOpts::default()
    };
    let (p, _a) = proxy_for_a(Limits::default(), router_opts).await;
    let c = client();
    let started = tokio::time::Instant::now();
    let (status, _) = get(&c, p.http, "a.test", "/slow").await.unwrap(); // the app takes 1.5 s
    assert_eq!(status, hyper::StatusCode::GATEWAY_TIMEOUT);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

// A route that points nowhere is a 502, not a hang and not a panic.
#[tokio::test]
async fn a_dead_backend_is_a_502_quickly() {
    let (p, a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    a.kill();
    let dead = a.addr;
    wait_until(
        "the backend stopped listening",
        Duration::from_secs(5),
        || std::net::TcpStream::connect(dead).is_err(),
    )
    .await;
    let (status, _) = get(&client(), p.http, "a.test", "/").await.unwrap();
    assert_eq!(status, hyper::StatusCode::BAD_GATEWAY);
}
