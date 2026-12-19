//! ADR 0012 proofs 2, 3, 4 plus the slice 1 rows of ADR 0021 that fit a spike.
//! Scenarios are ours, inspired by what kamal-proxy's and Haloy's suites check
//! (named in comments); no upstream code is copied.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::common::*;
use crabploy_proxy::health::HealthOpts;
use hyper::StatusCode;

fn fast_health() -> HealthOpts {
    HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(50),
        ..HealthOpts::default()
    }
}
const DRAIN: Duration = Duration::from_secs(5);

// ---- proof 2: host routing -------------------------------------------------
// (kamal-proxy: TestRouter_RoutingMultipleHosts, ...DeployServiceUnknownHost)

#[tokio::test]
async fn two_hosts_one_port_reach_two_backends_and_unknown_host_is_a_clean_404() {
    let (a, b) = (backend("A").await, backend("B").await);
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    p.router
        .swap("b.test", b.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    let c = client();

    assert_eq!(
        get(&c, p.http, "a.test", "/").await.unwrap(),
        (StatusCode::OK, "A".into())
    );
    assert_eq!(
        get(&c, p.http, "b.test", "/").await.unwrap(),
        (StatusCode::OK, "B".into())
    );
    // Case and port in the Host header do not matter.
    assert_eq!(get(&c, p.http, "A.TEST:8080", "/").await.unwrap().1, "A");

    let (status, body) = get(&c, p.http, "nope.test", "/").await.unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no app is configured"), "{body}");
}

/// A browser asking for a host with no app gets a small page (same status); curl and health
/// checks still get the short text.
#[tokio::test]
async fn a_browser_gets_a_page_for_a_host_with_no_app_and_a_script_gets_text() {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Empty};
    let p = proxy().await;
    let c = client();
    let req = hyper::Request::builder()
        .uri(format!("http://{}/", p.http))
        .header("host", "pr-7.shop.test")
        .header("accept", "text/html,application/xhtml+xml,*/*;q=0.8")
        .body(Empty::<Bytes>::new())
        .unwrap();
    let resp = c.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let h = resp.headers().clone();
    assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
    assert!(h["content-security-policy"]
        .to_str()
        .unwrap()
        .contains("default-src 'none'"));
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8_lossy(&body);
    assert!(
        body.contains("Nothing deployed here") && body.contains("pr-7.shop.test"),
        "{body}"
    );

    let (status, body) = get(&c, p.http, "pr-7.shop.test", "/").await.unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, "no app is configured for this host\n");
}

// ---- forwarding correctness ------------------------------------------------
// (kamal-proxy: TestTarget_XForwardedHeaders*; Haloy: TestForwardHTTP_*,
//  TestProxyToBackend_DoesNotNegotiateCompression)

async fn echo_headers_with(router_opts: crabploy_proxy::router::RouterOpts) -> String {
    let a = backend("A").await;
    let p = proxy_full(
        crabploy_proxy::server::HttpOpts {
            redirect_to_https: false,
            https_port: 443,
        },
        router_opts,
        Default::default(),
    )
    .await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let req = hyper::Request::builder()
        .uri(format!("http://{}/echo", p.http))
        .header("host", "a.test")
        .header("connection", "x-secret, keep-alive")
        .header("x-secret", "must-not-arrive")
        .header("x-forwarded-for", "203.0.113.9")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-host", "evil.test")
        .header("x-real-ip", "203.0.113.9")
        .header("forwarded", "for=203.0.113.9")
        // claims about the original request that apps and frameworks believe
        .header("x-forwarded-port", "8443")
        .header("x-forwarded-ssl", "on")
        .header("x-forwarded-scheme", "https")
        .header("x-original-url", "/admin")
        .header("x-rewrite-url", "/admin")
        .header("true-client-ip", "203.0.113.9")
        .header("x-client-ip", "203.0.113.9")
        .header("cf-connecting-ip", "203.0.113.9")
        .header("x-crabploy-proxy", "forged-mark")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let resp = client().request(req).await.unwrap();
    let body = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    String::from_utf8_lossy(&body).to_lowercase()
}

#[tokio::test]
async fn forwarding_adds_x_forwarded_strips_hop_by_hop_and_adds_no_compression() {
    let echoed = echo_headers_with(Default::default()).await;

    // At the edge a client cannot forge its own address: what it sent is replaced.
    assert!(echoed.contains("x-forwarded-for: 127.0.0.1\n"), "{echoed}");
    assert!(
        !echoed.contains("203.0.113.9"),
        "forged address leaked: {echoed}"
    );
    assert!(echoed.contains("x-forwarded-proto: http\n"), "{echoed}");
    assert!(echoed.contains("x-forwarded-host: a.test\n"), "{echoed}");
    assert!(!echoed.contains("evil.test"), "{echoed}");
    // the scheme, port and URL are what the proxy saw, never what the client claimed
    assert!(echoed.contains("x-forwarded-port: 80\n"), "{echoed}");
    for forged in [
        "x-forwarded-ssl",
        "x-forwarded-scheme",
        "x-original-url",
        "x-rewrite-url",
        "true-client-ip",
        "x-client-ip",
        "cf-connecting-ip",
        "8443",
        "forged-mark",
    ] {
        assert!(
            !echoed.contains(forged),
            "{forged} reached the app: {echoed}"
        );
    }
    assert!(echoed.contains("host: a.test"), "{echoed}");
    assert!(
        !echoed.contains("x-secret"),
        "hop-by-hop header leaked: {echoed}"
    );
    assert!(
        !echoed.contains("accept-encoding"),
        "proxy must not negotiate compression: {echoed}"
    );
}

/// The daemon's API host gets the proxy's own mark (the API believes `X-Forwarded-For` only
/// with it); no other host does, and a client can never send its own.
#[tokio::test]
async fn only_the_api_host_gets_the_proxy_mark_and_a_client_cannot_forge_it() {
    let (api, app) = (backend("API").await, backend("APP").await);
    let p = proxy().await;
    p.router.set_internal("api.test", "the-real-mark");
    for (host, b) in [("api.test", &api), ("app.test", &app)] {
        p.router
            .swap(host, b.addr, &fast_health(), DRAIN)
            .await
            .unwrap();
    }
    let echo = |host: &'static str| {
        let req = hyper::Request::builder()
            .uri(format!("http://{}/echo", p.http))
            .header("host", host)
            .header("x-crabploy-proxy", "forged-mark")
            .body(http_body_util::Empty::<bytes::Bytes>::new())
            .unwrap();
        async move {
            let resp = client().request(req).await.unwrap();
            let body = http_body_util::BodyExt::collect(resp.into_body())
                .await
                .unwrap()
                .to_bytes();
            String::from_utf8_lossy(&body).to_lowercase()
        }
    };
    let to_api = echo("api.test").await;
    assert!(
        to_api.contains("x-crabploy-proxy: the-real-mark\n"),
        "{to_api}"
    );
    assert!(!to_api.contains("forged-mark"), "{to_api}");
    let to_app = echo("app.test").await;
    assert!(!to_app.contains("x-crabploy-proxy"), "{to_app}");
}

#[tokio::test]
async fn behind_a_trusted_proxy_earlier_hops_are_kept() {
    let echoed = echo_headers_with(crabploy_proxy::router::RouterOpts {
        trust_forwarded_headers: true,
        ..Default::default()
    })
    .await;
    assert!(
        echoed.contains("x-forwarded-for: 203.0.113.9, 127.0.0.1"),
        "{echoed}"
    );
    // The scheme and host are always what this proxy saw, trusted chain or not.
    assert!(echoed.contains("x-forwarded-proto: http\n"), "{echoed}");
    assert!(echoed.contains("x-forwarded-host: a.test\n"), "{echoed}");
}

#[tokio::test]
async fn large_request_body_streams_through_unchanged() {
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let payload = vec![7u8; 5 * 1024 * 1024];
    let c: hyper_util::client::legacy::Client<_, http_body_util::Full<bytes::Bytes>> =
        hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .build(hyper_util::client::legacy::connect::HttpConnector::new());
    let req = hyper::Request::builder()
        .method("POST")
        .uri(format!("http://{}/echo-body", p.http))
        .header("host", "a.test")
        .body(http_body_util::Full::new(bytes::Bytes::from(payload)))
        .unwrap();
    let resp = c.request(req).await.unwrap();
    let body = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&body[..], b"5242880");
}

#[tokio::test]
async fn connect_method_is_rejected() {
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(p.http).await.unwrap();
    s.write_all(b"CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n")
        .await
        .unwrap();
    let mut buf = vec![0u8; 512];
    let n = s.read(&mut buf).await.unwrap();
    assert!(
        String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 405"),
        "{}",
        String::from_utf8_lossy(&buf[..n])
    );
}

#[tokio::test]
async fn bad_gateway_when_the_app_dies_after_it_was_accepted() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // A fake app that answers /up exactly twice (enough to pass the health check),
    // then stops listening altogether.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..2 {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nup")
                .await;
        }
        drop(l);
    });
    let p = proxy().await;
    p.router
        .swap("a.test", addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    wait_until("the app stopped listening", Duration::from_secs(5), || {
        std::net::TcpStream::connect(addr).is_err()
    })
    .await;
    let (status, body) = get(&client(), p.http, "a.test", "/").await.unwrap();
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
}

// ---- WebSockets / upgrades -------------------------------------------------
// (kamal-proxy: TestTarget_ServeWebSocket; Haloy: websocket_test.go)

#[tokio::test]
async fn upgrade_connections_are_spliced_both_ways() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let mut s = tokio::net::TcpStream::connect(p.http).await.unwrap();
    s.write_all(
        b"GET /ws HTTP/1.1\r\nHost: a.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    )
    .await
    .unwrap();
    let mut buf = vec![0u8; 1024];
    let n = s.read(&mut buf).await.unwrap();
    assert!(
        String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&buf[..n])
    );
    s.write_all(b"hello through the proxy").await.unwrap();
    let n = s.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..n], b"hello through the proxy");
}

// ---- proof 3: zero-downtime swap -------------------------------------------
// (kamal-proxy: TestRouter_DeployService, TestTarget_DrainWhenEmpty)

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn swap_under_continuous_load_has_zero_failed_requests() {
    let (v1, v2) = (backend("v1").await, backend("v2").await);
    let p = proxy().await;
    p.router
        .swap("app.test", v1.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let (ok, failed, saw_v2) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut workers = Vec::new();
    for i in 0..16 {
        let (stop, ok, failed, saw_v2, addr) = (
            stop.clone(),
            ok.clone(),
            failed.clone(),
            saw_v2.clone(),
            p.http,
        );
        // Two workers send slow (1.5 s) requests so some are in flight when the swap happens.
        let path = if i < 2 { "/slow" } else { "/" };
        workers.push(tokio::spawn(async move {
            let c = client();
            while !stop.load(Ordering::SeqCst) {
                match get(&c, addr, "app.test", path).await {
                    Ok((StatusCode::OK, body)) => {
                        ok.fetch_add(1, Ordering::SeqCst);
                        if body == "v2" {
                            saw_v2.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    other => {
                        eprintln!("FAILED request: {other:?}");
                        failed.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }));
    }
    wait_until(
        "the load is running, slow requests included",
        Duration::from_secs(10),
        || ok.load(Ordering::SeqCst) >= 300 && p.router.inflight("app.test") >= Some(2),
    )
    .await;
    let report = p
        .router
        .swap("app.test", v2.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    v1.kill(); // the deploy engine would stop the old container now: that is only safe after the drain
    wait_until(
        "v2 served a good share of the load",
        Duration::from_secs(10),
        || saw_v2.load(Ordering::SeqCst) >= 300 && ok.load(Ordering::SeqCst) > 1000,
    )
    .await;
    stop.store(true, Ordering::SeqCst);
    for w in workers {
        w.await.unwrap();
    }

    assert_eq!(
        failed.load(Ordering::SeqCst),
        0,
        "no request may fail during a swap"
    );
    assert!(
        ok.load(Ordering::SeqCst) > 1000,
        "load too small to mean anything: {}",
        ok.load(Ordering::SeqCst)
    );
    assert!(
        saw_v2.load(Ordering::SeqCst) > 0,
        "traffic never reached v2"
    );
    assert!(report.had_previous && report.abandoned == 0, "{report:?}");
    // After the swap everything goes to v2.
    assert_eq!(
        get(&client(), p.http, "app.test", "/").await.unwrap().1,
        "v2"
    );
    assert!(v1.hits.load(Ordering::SeqCst) > 0 && v2.hits.load(Ordering::SeqCst) > 0);
    eprintln!(
        "swap test: {} ok requests, 0 failed, {} served by v2",
        ok.load(Ordering::SeqCst),
        saw_v2.load(Ordering::SeqCst)
    );
}

// ---- draining --------------------------------------------------------------
// (kamal-proxy: TestTarget_DrainWhenEmpty, ...RequestsThatCompleteWithinTimeout,
//  ...RequestsThatNeedToBeCancelled)

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drain_lets_an_inflight_request_finish_before_the_swap_returns() {
    let (v1, v2) = (backend("v1").await, backend("v2").await);
    let p = proxy().await;
    p.router
        .swap("app.test", v1.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let addr = p.http;
    let slow = tokio::spawn(async move { get(&client(), addr, "app.test", "/slow").await });
    wait_until(
        "the slow request is in flight",
        Duration::from_secs(5),
        || p.router.inflight("app.test") == Some(1),
    )
    .await;

    let t0 = Instant::now();
    let report = p
        .router
        .swap("app.test", v2.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    let took = t0.elapsed();

    v1.kill(); // stop the old container the moment swap() returns
    assert_eq!(report.abandoned, 0);
    assert!(
        took >= Duration::from_millis(1000),
        "swap returned before the slow request ended: {took:?}"
    );
    // The slow request completed on the OLD version, untouched.
    assert_eq!(slow.await.unwrap().unwrap(), (StatusCode::OK, "v1".into()));
    // New requests during/after went to v2.
    assert_eq!(
        get(&client(), p.http, "app.test", "/").await.unwrap().1,
        "v2"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drain_gives_up_after_the_timeout_and_reports_what_it_abandoned() {
    let (v1, v2) = (backend("v1").await, backend("v2").await);
    let p = proxy().await;
    p.router
        .swap("app.test", v1.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    let addr = p.http;
    let slow = tokio::spawn(async move { get(&client(), addr, "app.test", "/slow").await });
    wait_until(
        "the slow request is in flight",
        Duration::from_secs(5),
        || p.router.inflight("app.test") == Some(1),
    )
    .await;

    let t0 = Instant::now();
    let report = p
        .router
        .swap(
            "app.test",
            v2.addr,
            &fast_health(),
            Duration::from_millis(300),
        )
        .await
        .unwrap();
    assert_eq!(report.abandoned, 1);
    assert!(t0.elapsed() < Duration::from_millis(1200));
    let _ = slow.await; // spike: we report it; cancelling it is a product decision (see README)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client_cancel_releases_the_inflight_slot() {
    // (kamal-proxy: TestTarget_CancelledRequestsHaveStatus499)
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    let addr = p.http;
    let t = tokio::spawn(async move { get(&client(), addr, "a.test", "/slow").await });
    wait_until(
        "the slow request is in flight",
        Duration::from_secs(5),
        || p.router.inflight("a.test") == Some(1),
    )
    .await;
    t.abort(); // client goes away mid-request
    let _ = t.await;
    // The in-flight count must come back down (hyper drops the handler when the client leaves).
    let deadline = Instant::now() + Duration::from_secs(3);
    while p.router.inflight("a.test") != Some(0) {
        assert!(Instant::now() < deadline, "slot leaked after client cancel");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// ---- proof 4: a broken target is never swapped in ---------------------------
// (kamal-proxy: TestRouter_DeploymentsWithErrorsDoNotUpdateService,
//  TestRouter_ServiceFailingToBecomeHealthy; Haloy: checker_test AllRetriesFail)

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unhealthy_target_is_rejected_and_the_old_one_keeps_serving() {
    let (v1, bad) = (backend("v1").await, backend("bad").await);
    bad.healthy.store(false, Ordering::SeqCst); // answers /up with 503
    let p = proxy().await;
    p.router
        .swap("app.test", v1.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let (served_old, other) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let worker = {
        let (stop, so, ot, addr) = (stop.clone(), served_old.clone(), other.clone(), p.http);
        tokio::spawn(async move {
            let c = client();
            while !stop.load(Ordering::SeqCst) {
                match get(&c, addr, "app.test", "/").await {
                    Ok((StatusCode::OK, b)) if b == "v1" => so.fetch_add(1, Ordering::SeqCst),
                    _ => ot.fetch_add(1, Ordering::SeqCst),
                };
            }
        })
    };

    let err = p
        .router
        .swap("app.test", bad.addr, &fast_health(), DRAIN)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("503"), "{err}");

    // A target that is not even listening is rejected the same way.
    let dead = {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap()
    };
    assert!(p
        .router
        .swap("app.test", dead, &fast_health(), DRAIN)
        .await
        .is_err());

    stop.store(true, Ordering::SeqCst);
    worker.await.unwrap();
    assert_eq!(
        other.load(Ordering::SeqCst),
        0,
        "old version stopped serving during a failed deploy"
    );
    assert!(served_old.load(Ordering::SeqCst) > 100);
    assert_eq!(p.router.snapshot(), vec![("app.test".to_string(), v1.addr)]);
    assert_eq!(
        bad.hits.load(Ordering::SeqCst),
        0,
        "the broken target got real traffic"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn target_that_becomes_healthy_after_a_few_retries_is_swapped_in() {
    // (kamal-proxy: TestLoadBalancer_WaitUntilHealthy; Haloy: ...SuccessAfterRetries)
    let (v1, v2) = (backend("v1").await, backend("v2").await);
    v2.healthy.store(false, Ordering::SeqCst);
    let p = proxy().await;
    p.router
        .swap("app.test", v1.addr, &fast_health(), DRAIN)
        .await
        .unwrap();

    let flip = v2.healthy.clone();
    tokio::spawn(async move {
        // part of the scenario: the new version becomes healthy only after 0.6 s
        tokio::time::sleep(Duration::from_millis(600)).await;
        flip.store(true, Ordering::SeqCst);
    });
    // During the wait the old version must keep serving.
    let router = p.router.clone();
    let (addr2, health) = (v2.addr, fast_health());
    let swap = tokio::spawn(async move { router.swap("app.test", addr2, &health, DRAIN).await });
    assert_eq!(
        get(&client(), p.http, "app.test", "/").await.unwrap().1,
        "v1"
    );
    assert!(
        !swap.is_finished(),
        "the request above was answered while the swap waited"
    );
    swap.await.unwrap().unwrap();
    assert_eq!(
        get(&client(), p.http, "app.test", "/").await.unwrap().1,
        "v2"
    );
}

// While an app's container is down, Docker may give its address to another container. The proxy
// must answer "restarting" and never forward there, until the daemon confirms the app is back.
#[tokio::test]
async fn a_backend_marked_down_is_never_forwarded_to_even_when_its_address_answers() {
    let a = backend("A").await;
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), DRAIN)
        .await
        .unwrap();
    let c = client();
    assert_eq!(get(&c, p.http, "a.test", "/").await.unwrap().1, "A");

    // A's container stops: the daemon marks it down ...
    assert_eq!(p.router.set_down("a.test", a.addr.ip(), true), 1);
    assert!(p.router.is_down("a.test", a.addr.ip()));
    let old = a.addr;
    a.kill();
    // ... and another app's container takes over the very same address
    let mut freed = None;
    wait_until("A's old address to be free", Duration::from_secs(5), || {
        freed = std::net::TcpListener::bind(old).ok();
        freed.is_some()
    })
    .await;
    let l = freed.unwrap();
    l.set_nonblocking(true).unwrap();
    let b = backend_on("B", tokio::net::TcpListener::from_std(l).unwrap()).await;
    let req = hyper::Request::builder()
        .uri(format!("http://{}/", p.http))
        .header("host", "a.test")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let resp = c.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp.headers()["retry-after"], "5");
    for _ in 0..20 {
        let (status, body) = get(&c, p.http, "a.test", "/").await.unwrap();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("restarting"), "{body}");
    }
    assert_eq!(
        b.hits.load(Ordering::SeqCst),
        0,
        "B's app never saw A's visitors"
    );

    // A is back (on a new address, as Docker may do): the daemon points the route there, up
    let a2 = backend("A2").await;
    p.router
        .restore_route(
            "a.test",
            &crabploy_proxy::router::RouteSpec {
                prefix: "/".into(),
                strip_prefix: false,
                addr: a2.addr,
            },
        )
        .unwrap();
    assert_eq!(get(&c, p.http, "a.test", "/").await.unwrap().1, "A2");
    assert_eq!(b.hits.load(Ordering::SeqCst), 0);
}
