//! Several routes per host (task T5): longest prefix wins, optional prefix stripping, dot
//! segments cannot jump between routes, and the whole table swaps atomically.

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::{backend, client, get, proxy, wait_until};
use crabploy_proxy::health::HealthOpts;
use crabploy_proxy::router::{normalize_path, RouteSpec, SwapError};
use hyper::StatusCode;

fn fast_health() -> HealthOpts {
    HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(50),
        ..HealthOpts::default()
    }
}

fn spec(prefix: &str, strip: bool, addr: SocketAddr) -> RouteSpec {
    RouteSpec {
        prefix: prefix.into(),
        strip_prefix: strip,
        addr,
    }
}

#[tokio::test]
async fn the_longest_matching_prefix_wins_and_matching_is_on_segment_boundaries() {
    let (root, api, v2) = (
        backend("root").await,
        backend("api").await,
        backend("v2").await,
    );
    let p = proxy().await;
    p.router
        .restore_routes(
            "app.test",
            &[
                spec("/", false, root.addr),
                spec("/api", false, api.addr),
                spec("/api/v2", false, v2.addr),
            ],
        )
        .unwrap();
    let c = client();
    for (path, want) in [
        ("/", "root"),
        ("/index.html", "root"),
        ("/api", "api"),
        ("/api/", "api"),
        ("/api/users", "api"),
        ("/apiary", "root"), // not a segment boundary
        ("/api2/x", "root"),
        ("/api/v2", "v2"),
        ("/api/v2/items?x=1", "v2"),
        ("/api/v20", "api"),
    ] {
        let (status, body) = get(&c, p.http, "app.test", path).await.unwrap();
        assert_eq!((status, body.as_str()), (StatusCode::OK, want), "{path}");
    }
}

#[tokio::test]
async fn a_stripped_prefix_is_removed_from_the_forwarded_path_and_reported_to_the_app() {
    let (root, api) = (backend("root").await, backend("path-api").await);
    let p = proxy().await;
    p.router
        .restore_routes(
            "app.test",
            &[spec("/", false, root.addr), spec("/api", true, api.addr)],
        )
        .unwrap();
    let c = client();
    let cases = [
        ("/api/users?id=7&x=%2F", "/users?id=7&x=%2F prefix=/api"),
        ("/api", "/ prefix=/api"),
        ("/api/", "/ prefix=/api"),
        ("/api/a%20b", "/a%20b prefix=/api"),
        ("/api?x=1", "/?x=1 prefix=/api"),
    ];
    for (path, want) in cases {
        let (status, body) = get(&c, p.http, "app.test", path).await.unwrap();
        assert_eq!((status, body.as_str()), (StatusCode::OK, want), "{path}");
    }
}

#[tokio::test]
async fn a_route_without_stripping_keeps_the_path_untouched_and_a_client_cannot_forge_the_prefix_header(
) {
    let api = backend("path-api").await;
    let p = proxy().await;
    p.router
        .restore_routes("app.test", &[spec("/", false, api.addr)])
        .unwrap();
    let req = hyper::Request::builder()
        .uri(format!("http://{}/a%2Fb?q=1", p.http))
        .header("host", "app.test")
        .header("x-forwarded-prefix", "/evil")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    use http_body_util::BodyExt;
    let resp = client().request(req).await.unwrap();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"/a%2Fb?q=1 prefix=-");
}

#[tokio::test]
async fn dot_segments_cannot_jump_to_another_route() {
    let (root, admin) = (backend("path-root").await, backend("admin").await);
    let p = proxy().await;
    p.router
        .restore_routes(
            "app.test",
            &[
                spec("/", false, root.addr),
                spec("/admin", false, admin.addr),
            ],
        )
        .unwrap();
    let c = client();
    // `/public/../admin` is `/admin`: routed to the admin backend, not smuggled to root.
    for path in [
        "/public/../admin",
        "/public/%2e%2e/admin",
        "/./admin",
        "/admin/./",
    ] {
        let (_, body) = get(&c, p.http, "app.test", path).await.unwrap();
        assert_eq!(body, "admin", "{path}");
    }
    // And the root app sees the normalized path.
    let (_, body) = get(&c, p.http, "app.test", "/a/b/../c").await.unwrap();
    assert_eq!(body, "/a/c prefix=-");
}

#[test]
fn normalize_path_resolves_dot_segments_and_leaves_everything_else_alone() {
    for (input, want) in [
        ("/", "/"),
        ("/a/b", "/a/b"),
        ("/a//b", "/a//b"),
        ("/.hidden", "/.hidden"),
        ("/a/../b", "/b"),
        ("/a/./b", "/a/b"),
        ("/a/b/..", "/a/"),
        ("/../../a", "/a"),
        ("/a/%2E%2e/b", "/b"),
        ("/a%2fb", "/a%2fb"),
    ] {
        assert_eq!(normalize_path(input), want, "{input}");
    }
}

#[tokio::test]
async fn no_matching_route_is_a_clean_404_and_unknown_hosts_stay_404() {
    let api = backend("api").await;
    let p = proxy().await;
    p.router
        .restore_routes("app.test", &[spec("/api", false, api.addr)])
        .unwrap();
    let c = client();
    let (status, body) = get(&c, p.http, "app.test", "/other").await.unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no route"), "{body}");
    let (status, body) = get(&c, p.http, "unknown.test", "/api").await.unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no app"), "{body}");
}

#[tokio::test]
async fn bad_route_tables_are_refused_and_leave_the_old_table_alone() {
    let a = backend("a").await;
    let p = proxy().await;
    p.router
        .restore_routes("app.test", &[spec("/", false, a.addr)])
        .unwrap();
    for bad in [
        vec![],
        vec![spec("api", false, a.addr)],
        vec![spec("/", false, a.addr), spec("/", true, a.addr)],
        vec![spec("/api", false, a.addr), spec("/api/", false, a.addr)],
        vec![spec("/a/../b", false, a.addr)],
        vec![spec("/a?x", false, a.addr)],
    ] {
        assert!(
            p.router.restore_routes("app.test", &bad).is_err(),
            "{bad:?}"
        );
        assert!(matches!(
            p.router
                .swap_routes("app.test", &bad, &fast_health(), Duration::from_secs(1))
                .await,
            Err(SwapError::BadRoutes(_))
        ));
    }
    let (_, body) = get(&client(), p.http, "app.test", "/").await.unwrap();
    assert_eq!(body, "a");
}

#[tokio::test]
async fn one_unhealthy_backend_keeps_the_old_routes_serving() {
    let (old_root, old_api) = (backend("old-root").await, backend("old-api").await);
    let (new_root, new_api) = (backend("new-root").await, backend("new-api").await);
    new_api.healthy.store(false, Ordering::SeqCst);
    let p = proxy().await;
    p.router
        .restore_routes(
            "app.test",
            &[
                spec("/", false, old_root.addr),
                spec("/api", false, old_api.addr),
            ],
        )
        .unwrap();
    let r = p
        .router
        .swap_routes(
            "app.test",
            &[
                spec("/", false, new_root.addr),
                spec("/api", false, new_api.addr),
            ],
            &HealthOpts {
                deadline: Duration::from_millis(400),
                interval: Duration::from_millis(50),
                ..HealthOpts::default()
            },
            Duration::from_secs(1),
        )
        .await;
    assert!(matches!(r, Err(SwapError::Unhealthy(_))), "{r:?}");
    let c = client();
    assert_eq!(
        get(&c, p.http, "app.test", "/").await.unwrap().1,
        "old-root"
    );
    assert_eq!(
        get(&c, p.http, "app.test", "/api").await.unwrap().1,
        "old-api"
    );
}

/// Hammer both routes while the whole table is swapped (and the old backends are killed the
/// moment each swap returns). Every request must succeed, and each response must come from a
/// consistent table: root and api of the same generation.
#[tokio::test(flavor = "multi_thread")]
async fn swapping_a_whole_route_table_under_load_has_zero_failures() {
    let p = proxy().await;
    let mut gen = vec![];
    for g in 0..4 {
        let root: &'static str = Box::leak(format!("g{g}-root").into_boxed_str());
        let api: &'static str = Box::leak(format!("g{g}-api").into_boxed_str());
        gen.push((backend(root).await, backend(api).await));
    }
    p.router
        .restore_routes(
            "app.test",
            &[
                spec("/", false, gen[0].0.addr),
                spec("/api", false, gen[0].1.addr),
            ],
        )
        .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let (ok, failed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut workers = vec![];
    for w in 0..12 {
        let (stop, ok, failed, http) = (stop.clone(), ok.clone(), failed.clone(), p.http);
        workers.push(tokio::spawn(async move {
            let c = client();
            let path = if w % 2 == 0 { "/" } else { "/api" };
            while !stop.load(Ordering::SeqCst) {
                match get(&c, http, "app.test", path).await {
                    Ok((StatusCode::OK, body)) if body.starts_with('g') => {
                        ok.fetch_add(1, Ordering::SeqCst);
                    }
                    other => {
                        eprintln!("failed: {other:?}");
                        failed.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }));
    }
    wait_until("the load is running", Duration::from_secs(10), || {
        ok.load(Ordering::SeqCst) >= 50
    })
    .await;
    for g in 1..4 {
        let report = p
            .router
            .swap_routes(
                "app.test",
                &[
                    spec("/", false, gen[g].0.addr),
                    spec("/api", false, gen[g].1.addr),
                ],
                &fast_health(),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(report.abandoned, 0);
        gen[g - 1].0.kill();
        gen[g - 1].1.kill();
        wait_until(
            "both routes of the new generation served traffic",
            Duration::from_secs(10),
            || {
                gen[g].0.hits.load(Ordering::SeqCst) >= 10
                    && gen[g].1.hits.load(Ordering::SeqCst) >= 10
            },
        )
        .await;
    }
    stop.store(true, Ordering::SeqCst);
    for w in workers {
        w.await.unwrap();
    }
    assert_eq!(
        failed.load(Ordering::SeqCst),
        0,
        "no request may fail during swaps"
    );
    assert!(ok.load(Ordering::SeqCst) > 200, "the load actually ran");
}

#[tokio::test]
async fn single_routes_can_be_set_and_unset_without_disturbing_the_rest_of_the_host() {
    let (web, api, api2) = (
        backend("web").await,
        backend("api").await,
        backend("api2").await,
    );
    let p = proxy().await;
    let c = client();
    assert!(p
        .router
        .set_route("app.test", &spec("/", false, web.addr))
        .unwrap()
        .is_none());
    assert!(p
        .router
        .set_route("app.test", &spec("/api", false, api.addr))
        .unwrap()
        .is_none());
    assert_eq!(
        get(&c, p.http, "app.test", "/api/x").await.unwrap().1,
        "api"
    );
    assert_eq!(get(&c, p.http, "app.test", "/").await.unwrap().1, "web");

    // Replacing /api returns the old target and leaves / alone.
    let old = p
        .router
        .set_route("app.test", &spec("/api/", false, api2.addr))
        .unwrap()
        .expect("the old /api target");
    assert_eq!(old.addr, api.addr);
    assert_eq!(
        get(&c, p.http, "app.test", "/api/x").await.unwrap().1,
        "api2"
    );
    assert_eq!(get(&c, p.http, "app.test", "/").await.unwrap().1, "web");
    assert_eq!(p.router.routes_snapshot()[0].1.len(), 2);

    // Removing /api: requests fall back to /; removing the last route removes the host.
    assert!(!p.router.unset_route("app.test", "/api"));
    assert_eq!(
        get(&c, p.http, "app.test", "/api/x").await.unwrap().1,
        "web"
    );
    assert!(p.router.unset_route("app.test", "/"));
    assert!(!p.router.is_known_host("app.test"));
    assert_eq!(
        get(&c, p.http, "app.test", "/").await.unwrap().0,
        StatusCode::NOT_FOUND
    );
}
