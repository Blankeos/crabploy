//! Proxy hardening behaviour: slow clients, oversized heads, connection limits,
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

// ---- more hardening behaviour ----------------------------------------------------------------

// Proxy #1: a request target near the URI length limit used to panic while building the
// backend URI, and the daemon builds with panic = "abort": one request stopped every app. A long
// target is a clean 414, never reaches the app, and the proxy keeps serving.
#[tokio::test]
async fn an_overlong_request_target_is_a_414_and_the_proxy_keeps_serving() {
    use std::sync::atomic::Ordering;
    let (p, a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    // 65 520 bytes: with the backend address in front the URI went over http's 65 534-byte cap
    for len in [65_520, 9 * 1024] {
        let req = format!(
            "GET /{} HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n",
            "a".repeat(len)
        );
        let r = raw(p.http, req.as_bytes(), Duration::from_secs(5)).await;
        let line = status_line(&r);
        // 431 is hyper refusing a head over the 64 KiB limit before the router sees it
        assert!(
            line.contains(" 414 ") || line.contains(" 431 "),
            "a {len}-byte target got: {line:?}"
        );
    }
    assert_eq!(
        a.hits.load(Ordering::SeqCst),
        0,
        "a long target reached the app"
    );
    let (status, _) = get(&client(), p.http, "a.test", "/").await.unwrap();
    assert_eq!(status, hyper::StatusCode::OK);
}

// Proxy #6: `OPTIONS *` (or any target that is not `/path`) used to be sent to the backend's IP
// with no usable port, so the request went to port 80 of the app's container instead.
#[tokio::test]
async fn a_request_target_that_is_not_a_path_is_a_400() {
    let (p, _a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let r = raw(
        p.http,
        b"OPTIONS * HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n",
        Duration::from_secs(5),
    )
    .await;
    assert!(status_line(&r).contains(" 400 "), "{r}");
}

// Proxy #5: only WebSocket is tunnelled. `Upgrade: h2c` would let a client talk HTTP/2 straight
// to an app that supports it, past every header the proxy sets.
#[tokio::test]
async fn an_upgrade_to_anything_but_websocket_is_not_passed_on() {
    let (p, _a) = proxy_for_a(Limits::default(), RouterOpts::default()).await;
    let r = raw(
        p.http,
        b"GET /echo HTTP/1.1\r\nHost: a.test\r\nConnection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: AAMAAABkAAQAoAAAAAIAAAAA\r\n\r\n",
        Duration::from_secs(2),
    )
    .await
    .to_lowercase();
    assert!(status_line(&r).contains(" 200 "), "{r}");
    assert!(
        !r.contains("upgrade: h2c"),
        "the upgrade reached the app: {r}"
    );
    assert!(!r.contains("http2-settings"), "{r}");
}

/// Open a WebSocket-style tunnel through the proxy to the echo backend and prove it carries bytes.
async fn open_tunnel(proxy: std::net::SocketAddr) -> TcpStream {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(
        b"GET /ws HTTP/1.1\r\nHost: a.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    )
    .await
    .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut byte))
            .await
            .expect("upgrade answer")
            .unwrap();
        assert_eq!(n, 1, "closed before the upgrade answer");
        head.push(byte[0]);
    }
    assert!(
        head.starts_with(b"HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&head)
    );
    s.write_all(b"ping").await.unwrap();
    let mut buf = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut buf))
        .await
        .expect("echo through the tunnel")
        .unwrap();
    assert_eq!(&buf, b"ping");
    s
}

// Proxy #2: an upgraded connection used to give its slot back the moment it was upgraded, so
// idle WebSockets escaped the connection limit (and ran the process out of file descriptors).
#[tokio::test]
async fn a_websocket_keeps_its_connection_slot_until_it_closes() {
    let limits = Limits {
        max_connections: 1,
        ..Limits::default()
    };
    let (p, _a) = proxy_for_a(limits, RouterOpts::default()).await;
    let ws = open_tunnel(p.http).await;
    // the only slot is the tunnel's: a new connection is closed without an answer
    let r = raw(
        p.http,
        b"GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n",
        Duration::from_secs(2),
    )
    .await;
    assert_eq!(
        r, "",
        "a connection over the limit was served while the tunnel was open"
    );
    drop(ws);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let r = raw(
            p.http,
            b"GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n",
            Duration::from_secs(2),
        )
        .await;
        if status_line(&r).contains(" 200 ") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the slot did not come back after the tunnel closed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// Proxy #2: a tunnel where nothing moves either way is closed after the idle timeout.
#[tokio::test]
async fn an_idle_websocket_is_closed() {
    let router_opts = RouterOpts {
        upgrade_idle_timeout: Duration::from_millis(300),
        ..RouterOpts::default()
    };
    let (p, _a) = proxy_for_a(Limits::default(), router_opts).await;
    let mut ws = open_tunnel(p.http).await;
    let mut buf = [0u8; 16];
    let n = tokio::time::timeout(Duration::from_secs(5), ws.read(&mut buf))
        .await
        .expect("an idle tunnel stayed open")
        .unwrap_or(0);
    assert_eq!(n, 0, "the proxy sent data instead of closing");
}

// Proxy #4: one address cannot take every connection slot; it is limited on its own.
#[tokio::test]
async fn one_client_address_cannot_hold_more_than_its_share_of_connections() {
    let limits = Limits {
        max_connections_per_ip: 2,
        ..Limits::default()
    };
    let (p, _a) = proxy_for_a(limits, RouterOpts::default()).await;
    let mut held = Vec::new();
    for _ in 0..2 {
        let mut c = TcpStream::connect(p.http).await.unwrap();
        c.write_all(b"GET / HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(2), c.read(&mut buf))
            .await
            .expect("answered")
            .unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).contains(" 200 "));
        held.push(c);
    }
    let r = raw(
        p.http,
        b"GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n",
        Duration::from_secs(2),
    )
    .await;
    assert_eq!(r, "", "a third connection from the same address was served");
}

fn paced(window: Duration, min_bytes: u64) -> RouterOpts {
    RouterOpts {
        body_window: window,
        body_min_bytes: min_bytes,
        ..Default::default()
    }
}

/// Read one HTTP/1.1 response head from a raw connection and return its status line.
async fn read_status_line(s: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n") {
        if s.read(&mut byte).await.unwrap() == 0 {
            break;
        }
        buf.push(byte[0]);
    }
    String::from_utf8_lossy(&buf).trim().to_owned()
}

/// A client that starts a request body and then stops sending can't hold the connection and
/// the app's slot: once a window passes without enough bytes it gets a 408, and the proxy keeps
/// serving everyone else.
#[tokio::test]
async fn a_request_body_that_stalls_is_cut_off_with_a_408() {
    let (p, _a) = proxy_for_a(Limits::default(), paced(Duration::from_millis(300), 100)).await;
    let mut s = TcpStream::connect(p.http).await.unwrap();
    s.write_all(
        b"POST /echo-body HTTP/1.1\r\nHost: a.test\r\nContent-Length: 1000\r\n\r\n0123456789",
    )
    .await
    .unwrap();
    // nothing more is sent; the answer must come from the proxy, well before a test timeout
    let line = tokio::time::timeout(Duration::from_secs(5), read_status_line(&mut s))
        .await
        .expect("the proxy answered the stalled request");
    assert!(line.contains(" 408 "), "{line}");

    let (status, _) = get(&client(), p.http, "a.test", "/echo").await.unwrap();
    assert_eq!(status, hyper::StatusCode::OK);
}

/// A slow but steady upload is not mistaken for a stalled one. (The pauses stand for a slow
/// network: they are the behaviour under test, not a wait for something to happen.)
#[tokio::test]
async fn a_slow_but_steady_request_body_gets_through() {
    let (p, _a) = proxy_for_a(Limits::default(), paced(Duration::from_millis(300), 100)).await;
    let mut s = TcpStream::connect(p.http).await.unwrap();
    s.write_all(b"POST /echo-body HTTP/1.1\r\nHost: a.test\r\nContent-Length: 600\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    for _ in 0..12 {
        // 50 bytes every 100 ms: 150 per 300 ms window, above the 100 asked for
        s.write_all(&[b'x'; 50]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_string(&mut out))
        .await
        .expect("the upload finished")
        .unwrap();
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    assert!(out.ends_with("600"), "the app got every byte: {out}");
}
