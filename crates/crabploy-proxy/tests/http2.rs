//! Task P2: HTTP/2 on the TLS listener (ALPN `h2` and `http/1.1`).
//! Backends are always spoken to over HTTP/1.1; these tests check that an HTTP/2 client gets
//! the same routing, forwarding and zero-downtime behavior an HTTP/1.1 client gets.

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::*;
use crabploy_proxy::health::HealthOpts;
use crabploy_proxy::server::serve_https;
use crabploy_proxy::tls::CertEntry;
use http_body_util::{BodyExt, Full};
use hyper::{Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsConnector;

fn fast_health() -> HealthOpts {
    HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(50),
        ..HealthOpts::default()
    }
}

fn self_signed(name: &str) -> (CertEntry, CertificateDer<'static>) {
    let ck = rcgen::generate_simple_self_signed(vec![name.to_string()]).unwrap();
    let entry = CertEntry::from_pem(&ck.cert.pem(), &ck.signing_key.serialize_pem()).unwrap();
    (entry, ck.cert.der().clone())
}

fn connector(trusted: &[CertificateDer<'static>], alpn: &[&[u8]]) -> TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    for c in trusted {
        roots.add(c.clone()).unwrap();
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    TlsConnector::from(Arc::new(cfg))
}

/// A proxy with HTTPS on a random port, a.test routed to a fresh backend, a trusted cert.
struct H2Proxy {
    router: Arc<crabploy_proxy::router::Router>,
    addr: SocketAddr,
    trusted: Vec<CertificateDer<'static>>,
    backend: Backend,
}

async fn h2_proxy() -> H2Proxy {
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), Duration::from_secs(1))
        .await
        .unwrap();
    let (cert, der) = self_signed("a.test");
    p.store.put("a.test", cert);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(serve_https(l, p.router.clone(), p.store.clone()));
    H2Proxy {
        router: p.router.clone(),
        addr,
        trusted: vec![der],
        backend: a,
    }
}

type H2Sender = hyper::client::conn::http2::SendRequest<Full<Bytes>>;

/// Open one HTTP/2 connection (ALPN must pick h2, or the test fails).
async fn h2_connect(addr: SocketAddr, trusted: &[CertificateDer<'static>]) -> H2Sender {
    let tcp = TcpStream::connect(addr).await.unwrap();
    let tls = connector(trusted, &[b"h2"])
        .connect(ServerName::try_from("a.test").unwrap(), tcp)
        .await
        .unwrap();
    assert_eq!(
        tls.get_ref().1.alpn_protocol(),
        Some(&b"h2"[..]),
        "the proxy did not negotiate h2"
    );
    let (sender, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    sender
}

async fn h2_get(sender: &mut H2Sender, path: &str) -> Result<(StatusCode, String), String> {
    let req = Request::builder()
        .uri(format!("https://a.test{path}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = sender.send_request(req).await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

#[tokio::test]
async fn an_http2_client_is_routed_and_the_backend_sees_http1_with_forwarded_headers() {
    let p = h2_proxy().await;
    let mut s = h2_connect(p.addr, &p.trusted).await;

    let (status, body) = h2_get(&mut s, "/").await.unwrap();
    assert_eq!((status, body.as_str()), (StatusCode::OK, "A"));

    let (status, echoed) = h2_get(&mut s, "/echo").await.unwrap();
    let echoed = echoed.to_lowercase();
    assert_eq!(status, StatusCode::OK);
    assert!(echoed.contains("host: a.test"), "{echoed}");
    assert!(echoed.contains("x-forwarded-proto: https"), "{echoed}");
    assert!(echoed.contains("x-forwarded-host: a.test"), "{echoed}");
    assert!(echoed.contains("x-forwarded-for: 127.0.0.1"), "{echoed}");

    // Unknown host over h2 is the same clean 404 as over HTTP/1.1.
    let req = Request::builder()
        .uri("https://nobody.test/")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = s.send_request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_http1_client_still_works_on_the_same_listener() {
    let p = h2_proxy().await;
    let tcp = TcpStream::connect(p.addr).await.unwrap();
    let mut tls = connector(&p.trusted, &[b"http/1.1"])
        .connect(ServerName::try_from("a.test").unwrap(), tcp)
        .await
        .unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    tls.write_all(b"GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out).await;
    let out = String::from_utf8_lossy(&out);
    assert!(
        out.starts_with("HTTP/1.1 200") && out.ends_with('A'),
        "{out}"
    );
}

#[tokio::test]
async fn a_client_that_offers_no_alpn_gets_http1() {
    let p = h2_proxy().await;
    let tcp = TcpStream::connect(p.addr).await.unwrap();
    let mut tls = connector(&p.trusted, &[])
        .connect(ServerName::try_from("a.test").unwrap(), tcp)
        .await
        .unwrap();
    tls.write_all(b"GET / HTTP/1.1\r\nHost: a.test\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out).await;
    assert!(String::from_utf8_lossy(&out).starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn websockets_still_upgrade_over_tls_http1() {
    let p = h2_proxy().await;
    let tcp = TcpStream::connect(p.addr).await.unwrap();
    let mut tls = connector(&p.trusted, &[b"http/1.1"])
        .connect(ServerName::try_from("a.test").unwrap(), tcp)
        .await
        .unwrap();
    tls.write_all(
        b"GET /ws HTTP/1.1\r\nHost: a.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    )
    .await
    .unwrap();
    let mut buf = [0u8; 1024];
    let n = tls.read(&mut buf).await.unwrap();
    assert!(
        String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&buf[..n])
    );
    tls.write_all(b"hello over tls").await.unwrap();
    let n = tls.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..n], b"hello over tls");
}

#[tokio::test]
async fn a_large_body_streams_through_over_http2() {
    let p = h2_proxy().await;
    let mut s = h2_connect(p.addr, &p.trusted).await;
    let payload = vec![9u8; 6 * 1024 * 1024];
    let req = Request::builder()
        .method("POST")
        .uri("https://a.test/echo-body")
        .body(Full::new(Bytes::from(payload)))
        .unwrap();
    let resp = s.send_request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"6291456");
}

#[tokio::test]
async fn a_slow_client_stream_does_not_block_other_streams_on_the_connection() {
    let p = h2_proxy().await;
    let mut s = h2_connect(p.addr, &p.trusted).await;
    // One stream whose request body never finishes (the sender is kept open) ...
    let (tx, body) = http_body_util::channel::Channel::<Bytes>::new(1);
    let stuck = Request::builder()
        .method("POST")
        .uri("https://a.test/echo-body")
        .body(body)
        .unwrap();
    let mut slow_sender = {
        let tcp = TcpStream::connect(p.addr).await.unwrap();
        let tls = connector(&p.trusted, &[b"h2"])
            .connect(ServerName::try_from("a.test").unwrap(), tcp)
            .await
            .unwrap();
        let (sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
                .await
                .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender
    };
    let slow =
        tokio::spawn(async move { slow_sender.send_request(stuck).await.map(|r| r.status()) });
    wait_until(
        "the slow request is in flight",
        Duration::from_secs(5),
        || p.router.inflight("a.test") >= Some(1),
    )
    .await;
    // ... while the other connection keeps being answered quickly.
    for _ in 0..20 {
        let (status, body) = tokio::time::timeout(Duration::from_secs(2), h2_get(&mut s, "/"))
            .await
            .expect("a fast request waited on the slow one")
            .unwrap();
        assert_eq!((status, body.as_str()), (StatusCode::OK, "A"));
    }
    drop(tx);
    let _ = slow.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_http2_streams_survive_a_swap_with_zero_failures() {
    let p = h2_proxy().await;
    let new_backend = backend("NEW").await;
    let stop = Arc::new(AtomicBool::new(false));
    let (ok, failed, saw_new) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    // Four connections, each multiplexing four concurrent request loops; two loops are slow.
    let mut workers = Vec::new();
    for c in 0..4 {
        let sender = h2_connect(p.addr, &p.trusted).await;
        for l in 0..4 {
            let (stop, ok, failed, saw_new, mut sender) = (
                stop.clone(),
                ok.clone(),
                failed.clone(),
                saw_new.clone(),
                sender.clone(),
            );
            let path = if c == 0 && l < 2 { "/slow" } else { "/" };
            workers.push(tokio::spawn(async move {
                while !stop.load(Ordering::SeqCst) {
                    match h2_get(&mut sender, path).await {
                        Ok((StatusCode::OK, body)) => {
                            ok.fetch_add(1, Ordering::SeqCst);
                            if body == "NEW" {
                                saw_new.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        other => {
                            eprintln!("FAILED h2 request: {other:?}");
                            failed.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
            }));
        }
    }
    wait_until(
        "the load is running, slow requests included",
        Duration::from_secs(10),
        || ok.load(Ordering::SeqCst) >= 50 && p.router.inflight("a.test") >= Some(2),
    )
    .await;
    let report = p
        .router
        .swap(
            "a.test",
            new_backend.addr,
            &fast_health(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    p.backend.kill(); // like a real deploy: the old container stops right after the drain
    wait_until(
        "the new backend served a good share of the load",
        Duration::from_secs(10),
        || saw_new.load(Ordering::SeqCst) >= 100 && ok.load(Ordering::SeqCst) > 200,
    )
    .await;
    stop.store(true, Ordering::SeqCst);
    for w in workers {
        w.await.unwrap();
    }
    assert_eq!(report.abandoned, 0, "{report:?}");
    assert_eq!(
        failed.load(Ordering::SeqCst),
        0,
        "HTTP/2 requests failed during a swap"
    );
    assert!(
        ok.load(Ordering::SeqCst) > 200,
        "load too small: {}",
        ok.load(Ordering::SeqCst)
    );
    assert!(
        saw_new.load(Ordering::SeqCst) > 0,
        "traffic never reached the new backend"
    );
    eprintln!(
        "h2 swap: {} ok, 0 failed, {} served by the new backend",
        ok.load(Ordering::SeqCst),
        saw_new.load(Ordering::SeqCst)
    );
}

// Hardening: over HTTP/2 a browser sends each cookie as its own
// `cookie` field. An HTTP/1.1 backend expects one header joined with "; " (RFC 9113 8.2.3);
// several `Cookie:` lines get joined with "," by some servers, which breaks sessions.
#[tokio::test]
async fn http2_cookie_fields_reach_the_backend_as_one_cookie_header() {
    let p = h2_proxy().await;
    let mut s = h2_connect(p.addr, &p.trusted).await;
    let req = Request::builder()
        .uri("https://a.test/echo")
        .header("cookie", "a=1")
        .header("cookie", "b=2")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = s.send_request(req).await.unwrap();
    let echoed = String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes())
        .to_lowercase();
    assert!(echoed.contains("cookie: a=1; b=2\n"), "{echoed}");
    assert_eq!(echoed.matches("cookie:").count(), 1, "{echoed}");
}

// Hardening: an HTTP/2 connection that sends nothing used to stay open
// forever (any client answers the keep-alive pings), so idle connections could take every slot.
// After the idle timeout the proxy closes it.
#[tokio::test]
async fn an_idle_http2_connection_is_closed() {
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), Duration::from_secs(1))
        .await
        .unwrap();
    let (cert, der) = self_signed("a.test");
    p.store.put("a.test", cert);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let limits = crabploy_proxy::server::Limits {
        idle_timeout: Duration::from_millis(300),
        ..Default::default()
    };
    tokio::spawn(crabploy_proxy::server::serve_https_with(
        l,
        p.router.clone(),
        p.store.clone(),
        Arc::new(limits),
    ));
    let mut sender = h2_connect(addr, &[der]).await;
    let (status, _) = h2_get(&mut sender, "/").await.unwrap();
    assert_eq!(status, StatusCode::OK);
    // then nothing: the proxy closes the connection, which the client sees as closed
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !sender.is_closed() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "an idle HTTP/2 connection stayed open"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
