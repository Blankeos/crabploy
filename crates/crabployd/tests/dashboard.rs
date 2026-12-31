//! The web dashboard's server side (ADR 0035), through the real HTTP API: the embedded files and
//! their security headers, the browser's cookie session and its cross-site checks, and (with
//! real Docker) the log stream, Redeploy and the deploy history the dashboard reads.

use crate::common::*;
use bytes::Bytes;
use crabploy_types::{DeploysResponse, LoginResponse, Role};
use crabployd::auth::hash_key;
use http_body_util::{BodyExt, Full};
use hyper::Method;
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";

struct Resp {
    status: u16,
    headers: hyper::HeaderMap,
    body: Vec<u8>,
}

impl Resp {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

/// A request with any headers, as a browser would send it.
async fn send(
    addr: std::net::SocketAddr,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Resp {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = hyper::Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = client
        .request(
            req.body(Full::new(Bytes::from(body.unwrap_or("").to_owned())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Resp {
        status,
        headers,
        body,
    }
}

async fn server(
    ui: bool,
) -> (
    std::net::SocketAddr,
    std::sync::Arc<crabployd::state::State>,
) {
    let mut cfg = test_config(18080);
    cfg.setup_code_hash = Some(hash_key(CODE));
    cfg.ui = ui;
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
    (addr, state)
}

/// Make the Owner with the setup code (the CLI's way) and return its bearer token.
async fn owner(addr: std::net::SocketAddr) -> String {
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(
            &serde_json::json!({"code": CODE, "email": "carlo@example.com", "password": PASSWORD})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token
}

fn origin(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

/// Sign in the way the dashboard does and return the cookie pair (`crabploy_session=...`).
async fn browser_login(addr: std::net::SocketAddr, user: &str) -> (Resp, String) {
    let o = origin(addr);
    let r = send(
        addr,
        Method::POST,
        "/v1/session",
        &[("origin", o.as_str()), ("content-type", "application/json")],
        Some(&serde_json::json!({"email": user, "password": PASSWORD}).to_string()),
    )
    .await;
    let cookie = r
        .header("set-cookie")
        .split(';')
        .next()
        .unwrap_or("")
        .to_owned();
    (r, cookie)
}

#[tokio::test]
async fn the_dashboard_is_served_on_the_api_host_with_its_security_headers() {
    let (addr, _) = server(true).await;
    let index = send(addr, Method::GET, "/", &[], None).await;
    assert_eq!(index.status, 200);
    assert!(index.header("content-type").starts_with("text/html"));
    assert!(index.text().contains("<div id=\"root\">"));
    let csp = index.header("content-security-policy");
    assert!(
        csp.contains("script-src 'self'") && csp.contains("frame-ancestors 'none'"),
        "{csp}"
    );
    assert!(
        csp.contains("'sha256-"),
        "the sheet's one inline stylesheet is allowed by hash: {csp}"
    );
    assert!(
        !csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"),
        "{csp}"
    );
    assert_eq!(index.header("x-frame-options"), "DENY");
    assert_eq!(index.header("cache-control"), "no-cache");

    // the computed styles the page inserts (the sheet's scroll lock, the tab animation) are
    // allowed by a nonce that the page is given and that is new on every load
    let nonce_of = |r: &Resp| {
        let page = r.text();
        let meta = page
            .split("name=\"csp-nonce\" content=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .map(str::to_owned)
            .expect("the page carries its nonce");
        assert!(
            r.header("content-security-policy")
                .contains(&format!("'nonce-{meta}'")),
            "the page's nonce is the policy's"
        );
        meta
    };
    let first = nonce_of(&index);
    assert!(first.len() >= 32, "{first}");

    // an app route reloads into the same shell, with a nonce of its own
    let deep = send(
        addr,
        Method::GET,
        "/apps/shop/logs",
        &[("accept-encoding", "gzip")],
        None,
    )
    .await;
    assert_eq!(deep.status, 200);
    assert_eq!(deep.header("content-encoding"), "");
    assert!(deep.text().contains("<div id=\"root\">"));
    assert_ne!(nonce_of(&deep), first);

    // hashed assets are cached for good, and sent gzipped to a browser that takes gzip
    let script = index
        .text()
        .split("src=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .map(str::to_owned)
        .expect("index.html loads a script");
    assert!(script.starts_with("/assets/"), "{script}");
    let js = send(
        addr,
        Method::GET,
        &script,
        &[("accept-encoding", "gzip, br")],
        None,
    )
    .await;
    assert_eq!(js.status, 200);
    assert_eq!(js.header("content-encoding"), "gzip");
    assert!(js.header("cache-control").contains("immutable"));
    assert!(js.header("content-type").starts_with("text/javascript"));
    let plain = send(addr, Method::GET, &script, &[], None).await;
    assert_eq!(plain.header("content-encoding"), "");
    assert!(plain.body.len() > js.body.len());

    // a file that does not exist is a 404, not the app shell; the API keeps its own 404
    assert_eq!(
        send(addr, Method::GET, "/assets/nope.js", &[], None)
            .await
            .status,
        404
    );
    let api404 = send(addr, Method::GET, "/v1/nope", &[], None).await;
    assert_eq!(api404.status, 404);
    assert!(api404.text().contains("\"error\""));
}

#[tokio::test]
async fn old_dashboard_links_land_on_the_dashboard_at_the_root() {
    let (addr, _) = server(true).await;
    for (from, to) in [
        ("/dashboard", "/"),
        ("/dashboard/", "/"),
        ("/dashboard/people", "/people"),
        ("/dashboard/apps/shop/logs/", "/apps/shop/logs"),
    ] {
        let r = send(addr, Method::GET, from, &[], None).await;
        assert_eq!((r.status, r.header("location")), (301, to), "{from}");
    }
    // a name that only starts with it is an app route like any other
    assert_eq!(
        send(addr, Method::GET, "/dashboards", &[], None)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn with_the_dashboard_off_the_host_answers_only_the_api() {
    let (addr, _) = server(false).await;
    assert_eq!(send(addr, Method::GET, "/", &[], None).await.status, 404);
    assert_eq!(
        send(addr, Method::GET, "/apps/shop", &[], None)
            .await
            .status,
        404
    );
    assert_eq!(
        send(addr, Method::GET, "/v1/health", &[], None)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn a_browser_session_lives_in_an_httponly_cookie_never_in_the_page() {
    let (addr, _) = server(true).await;
    owner(addr).await;
    let (r, cookie) = browser_login(addr, "carlo@example.com").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let set = r.header("set-cookie");
    assert!(set.starts_with("crabploy_session=cbs_"), "{set}");
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict") && set.contains("Path=/"));
    assert!(
        !set.contains("Secure"),
        "plain http in this test: no Secure flag"
    );
    assert!(
        !r.text().contains("cbs_"),
        "the token is never in the body: {}",
        r.text()
    );
    let me: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(me["user"], "carlo@example.com");
    assert_eq!(me["role"], "owner");

    let who = send(
        addr,
        Method::GET,
        "/v1/me",
        &[("cookie", cookie.as_str())],
        None,
    )
    .await;
    assert_eq!(who.status, 200, "{}", who.text());
    assert!(who.text().contains("\"user\":\"carlo@example.com\""));

    // a wrong password is refused like `crabploy login` refuses it
    let o = origin(addr);
    let bad = send(
        addr,
        Method::POST,
        "/v1/session",
        &[("origin", o.as_str())],
        Some(r#"{"email":"carlo@example.com","password":"not the password"}"#),
    )
    .await;
    assert_eq!(bad.status, 401);
    assert_eq!(bad.header("set-cookie"), "");
}

#[tokio::test]
async fn a_cookie_request_that_changes_anything_must_come_from_this_hosts_own_pages() {
    let (addr, _) = server(true).await;
    let bearer = owner(addr).await;
    let (_, cookie) = browser_login(addr, "carlo@example.com").await;
    let o = origin(addr);
    let add = |name: &str| {
        serde_json::json!({"email": name, "password": PASSWORD, "role": "developer"}).to_string()
    };

    let evil = send(
        addr,
        Method::POST,
        "/v1/users",
        &[
            ("cookie", cookie.as_str()),
            ("origin", "https://evil.example"),
        ],
        Some(&add("dev1@example.com")),
    )
    .await;
    assert_eq!(evil.status, 403, "{}", evil.text());
    let no_origin = send(
        addr,
        Method::POST,
        "/v1/users",
        &[("cookie", cookie.as_str())],
        Some(&add("dev1@example.com")),
    )
    .await;
    assert_eq!(no_origin.status, 403, "{}", no_origin.text());
    let other_site = send(
        addr,
        Method::POST,
        "/v1/users",
        &[
            ("cookie", cookie.as_str()),
            ("origin", o.as_str()),
            ("sec-fetch-site", "cross-site"),
        ],
        Some(&add("dev1@example.com")),
    )
    .await;
    assert_eq!(other_site.status, 403);
    // the account page's changes too: another site cannot change your password or sign-in
    for (method, path, body) in [
        (
            Method::PUT,
            "/v1/users/carlo@example.com/password",
            Some(
                serde_json::json!({"password": "a takeover password", "current": PASSWORD})
                    .to_string(),
            ),
        ),
        (Method::DELETE, "/v1/account/signin/google", None),
    ] {
        let r = send(
            addr,
            method,
            path,
            &[
                ("cookie", cookie.as_str()),
                ("origin", "https://evil.example"),
            ],
            body.as_deref(),
        )
        .await;
        assert_eq!(r.status, 403, "{path}: {}", r.text());
    }
    // a cross-site login cannot plant a session either
    let planted = send(
        addr,
        Method::POST,
        "/v1/session",
        &[("origin", "https://evil.example")],
        Some(&serde_json::json!({"email": "carlo@example.com", "password": PASSWORD}).to_string()),
    )
    .await;
    assert_eq!((planted.status, planted.header("set-cookie")), (403, ""));

    // from the dashboard itself it goes through
    let same = send(
        addr,
        Method::POST,
        "/v1/users",
        &[
            ("cookie", cookie.as_str()),
            ("origin", o.as_str()),
            ("sec-fetch-site", "same-origin"),
        ],
        Some(&add("dev1@example.com")),
    )
    .await;
    assert_eq!(same.status, 201, "{}", same.text());
    // reads need no Origin, and the CLI's bearer token needs none either
    assert_eq!(
        send(
            addr,
            Method::GET,
            "/v1/users",
            &[("cookie", cookie.as_str())],
            None
        )
        .await
        .status,
        200
    );
    let cli = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&bearer),
        Some(&add("dev2@example.com")),
    )
    .await;
    assert_eq!(cli.status, 201, "{}", cli.body);
}

#[tokio::test]
async fn signing_out_ends_the_session_and_clears_the_cookie() {
    let (addr, _) = server(true).await;
    owner(addr).await;
    let (_, cookie) = browser_login(addr, "carlo@example.com").await;
    let o = origin(addr);
    let out = send(
        addr,
        Method::DELETE,
        "/v1/session",
        &[("cookie", cookie.as_str()), ("origin", o.as_str())],
        None,
    )
    .await;
    assert_eq!(out.status, 200, "{}", out.text());
    assert!(out.header("set-cookie").contains("Max-Age=0"));
    let after = send(
        addr,
        Method::GET,
        "/v1/me",
        &[("cookie", cookie.as_str())],
        None,
    )
    .await;
    assert_eq!(after.status, 401, "the old cookie no longer works");
}

#[tokio::test]
async fn a_developer_signed_in_to_the_dashboard_cannot_destroy_a_real_app() {
    let (addr, state) = server(true).await;
    let bearer = owner(addr).await;
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&bearer),
        Some(
            &serde_json::json!({"email": "dev@example.com", "password": PASSWORD, "role": "developer"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    state
        .store
        .upsert_app(&spec("shop", "shop.example.com"))
        .unwrap();
    let (login, cookie) = browser_login(addr, "dev@example.com").await;
    let me: serde_json::Value = serde_json::from_slice(&login.body).unwrap();
    assert_eq!(me["role"], serde_json::to_value(Role::Developer).unwrap());
    let o = origin(addr);
    let r = send(
        addr,
        Method::DELETE,
        "/v1/apps/shop",
        &[("cookie", cookie.as_str()), ("origin", o.as_str())],
        None,
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(
        r.text().contains("Admin"),
        "says which role it needs: {}",
        r.text()
    );
    assert!(state.store.get_app("shop").unwrap().is_some());
}

// ---- with real Docker ----------------------------------------------------------------------

#[tokio::test]
async fn logs_stream_as_ndjson_redeploy_runs_and_a_failed_deploy_keeps_the_apps_own_words() {
    if let Some(why) = skip_reason() {
        eprintln!("skipped: {why}");
        return;
    }
    ensure_test_images();
    let d = start_daemon().await;
    let app = unique("dash");
    let _guard = Leftovers(app.clone());
    let mut sp = spec(&app, &format!("{app}.test"));
    // the app says one line when it starts, then serves quietly
    sp.command = Some(vec![
        "sh".into(),
        "-c".into(),
        "echo dash-started; exec httpd -f -p 3000 -h /www".into(),
    ]);
    let lines = deploy(&d, &sp, "v1", &[]).await;
    assert!(
        matches!(result_of(&lines), crabploy_types::StreamLine::Ok(_)),
        "{lines:?}"
    );

    // the log view's form: one JSON object per line, Docker's timestamp split off
    let deadline = Deadline::new(
        "the app's start-up line in the logs",
        std::time::Duration::from_secs(20),
    );
    let first = loop {
        let r = call(
            d.api,
            Method::GET,
            &format!("/v1/apps/{app}/logs?format=ndjson&lines=50"),
            Some(KEY),
            None,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let parsed: Vec<serde_json::Value> = r
            .body
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).expect(l))
            .collect();
        if let Some(l) = parsed.into_iter().next() {
            break l;
        }
        deadline.tick().await;
    };
    assert!(first["ts"].as_str().unwrap().ends_with('Z'), "{first}");
    assert!(
        ["stdout", "stderr"].contains(&first["stream"].as_str().unwrap()),
        "{first}"
    );
    assert_eq!(first["line"], "dash-started", "{first}");

    // Redeploy runs the same definition again and goes live
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/redeploy"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let stream = parse_stream(&r.body);
    assert!(
        matches!(result_of(&stream), crabploy_types::StreamLine::Ok(_)),
        "{stream:?}"
    );

    // a version that crashes never goes live; its own last words are kept with Crabploy's reason
    // (the crash image's own command, not the start-up line above)
    let mut crashing = sp.clone();
    crashing.command = None;
    let crash = deploy(&d, &crashing, "crash", &[]).await;
    assert!(
        matches!(result_of(&crash), crabploy_types::StreamLine::Err(_)),
        "{crash:?}"
    );
    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        None,
    )
    .await;
    let history: DeploysResponse = serde_json::from_str(&r.body).unwrap();
    let failed = &history.deploys[0];
    assert_eq!(failed.status, "failed", "{history:?}");
    assert!(!failed.error.is_empty(), "Crabploy's reason: {failed:?}");
    assert!(
        failed.last_logs.iter().any(|l| l.contains("boom-from-app")),
        "the app's own last output, verbatim: {failed:?}"
    );
    let live = history
        .deploys
        .iter()
        .find(|x| x.status == "live")
        .expect("one is live");
    assert!(!live.live_since.is_empty(), "{live:?}");
    assert!(history
        .deploys
        .iter()
        .all(|x| x.status != "live" || x.last_logs.is_empty()));
    cleanup(&d, &app).await;
}

/// The Activity screen's filters: one app (and its previews, never an app whose name merely
/// starts the same or matches a LIKE wildcard), one person, deploys or access, and pages by id
/// that neither repeat nor skip an entry.
#[tokio::test]
async fn the_activity_feed_filters_by_app_person_and_kind_and_pages_without_gaps() {
    let (addr, _) = server(true).await;
    let bearer = owner(addr).await;
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&bearer),
        Some(
            &serde_json::json!({"email": "dev@example.com", "password": PASSWORD, "role": "developer"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let dev = serde_json::from_str::<LoginResponse>(
        &call(
            addr,
            Method::POST,
            "/v1/login",
            None,
            Some(
                &serde_json::json!({"email": "dev@example.com", "password": PASSWORD}).to_string(),
            ),
        )
        .await
        .body,
    )
    .unwrap()
    .token;
    // things that happen to apps (none exist, so they fail, and are still recorded)
    for (token, method, path) in [
        (&bearer, Method::DELETE, "/v1/apps/shop"),
        (&bearer, Method::POST, "/v1/apps/shop--pr-1/rollback"),
        (&bearer, Method::DELETE, "/v1/apps/shopfront"),
        (&bearer, Method::DELETE, "/v1/apps/sho_"),
        (&dev, Method::POST, "/v1/apps/shop/restart"),
    ] {
        call(addr, method, path, Some(token), Some("{}")).await;
    }
    let dev_ = &dev;
    let feed = |q: &'static str| async move {
        let r = call(
            addr,
            Method::GET,
            &format!("/v1/audit?{q}"),
            Some(dev_),
            None,
        )
        .await;
        assert_eq!(r.status, 200, "{q}: {}", r.body);
        serde_json::from_str::<crabploy_types::AuditResponse>(&r.body)
            .unwrap()
            .entries
    };
    let pairs = |es: &[crabploy_types::AuditEntry]| -> Vec<(String, String, String)> {
        es.iter()
            .map(|e| (e.actor.clone(), e.action.clone(), e.target.clone()))
            .collect()
    };

    assert_eq!(
        pairs(&feed("app=shop").await),
        vec![
            ("dev@example.com".into(), "restart".into(), "shop".into()),
            (
                "carlo@example.com".into(),
                "rollback".into(),
                "shop--pr-1".into()
            ),
            ("carlo@example.com".into(), "destroy".into(), "shop".into()),
        ]
    );
    // `_` is a literal character, not "any one character"
    assert_eq!(
        pairs(&feed("app=sho_").await),
        vec![("carlo@example.com".into(), "destroy".into(), "sho_".into())]
    );
    let by_dev = feed("actor=dev%40example.com").await;
    assert!(
        by_dev.iter().all(|e| e.actor == "dev@example.com"),
        "{by_dev:?}"
    );
    assert!(by_dev.iter().any(|e| e.action == "login"), "{by_dev:?}");
    let apps = feed("kind=apps").await;
    assert_eq!(apps.len(), 5, "{apps:?}");
    let access = feed("kind=access").await;
    assert!(
        access.iter().any(|e| e.action == "user.add")
            && access.iter().all(|e| {
                e.action.starts_with("login")
                    || ["user.", "key.", "session.", "owner."]
                        .iter()
                        .any(|p| e.action.starts_with(p))
            }),
        "{access:?}"
    );
    assert_eq!(
        call(
            addr,
            Method::GET,
            "/v1/audit?kind=secrets",
            Some(&dev),
            None
        )
        .await
        .status,
        400
    );

    // two at a time, each page starting below the last id seen, ends with everything once
    let everything = feed("limit=1000").await;
    let mut paged = Vec::new();
    let mut before: Option<i64> = None;
    loop {
        let q = match before {
            Some(id) => format!("/v1/audit?limit=2&before={id}"),
            None => "/v1/audit?limit=2".into(),
        };
        let r = call(addr, Method::GET, &q, Some(&dev), None).await;
        let page = serde_json::from_str::<crabploy_types::AuditResponse>(&r.body)
            .unwrap()
            .entries;
        if page.is_empty() {
            break;
        }
        before = page.last().map(|e| e.id);
        paged.extend(page);
    }
    assert_eq!(paged, everything);
}

/// The sign-in screen offers Google only when the server has it set up.
#[tokio::test]
async fn the_sign_in_methods_say_whether_google_is_set_up() {
    let (addr, _) = server(true).await;
    let r = call(addr, Method::GET, "/v1/auth/methods", None, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let m: crabploy_types::AuthMethods = serde_json::from_str(&r.body).unwrap();
    assert!(m.password && !m.google, "{m:?}");
}

/// The Server screen and the sparklines read the sampler's last 24 hours through the API: every
/// role may, the arrays have one point per `step` minutes, and `apps=0` leaves the apps out.
#[tokio::test]
async fn every_role_reads_the_last_day_of_cpu_and_memory_in_compact_arrays() {
    let (addr, state) = server(true).await;
    let bearer = owner(addr).await;
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&bearer),
        Some(
            &serde_json::json!({"email": "dev@example.com", "password": PASSWORD, "role": "developer"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let (_, cookie) = browser_login(addr, "dev@example.com").await;
    // two minutes of what the sampler would have seen
    let now = state.now();
    for (ago, cpu) in [(60, 120u16), (0, 340)] {
        let mut s = crabployd::metrics::Sample {
            at: now - ago,
            cpu_tenths: Some(cpu),
            mem_used: Some(512 << 20),
            mem_total: Some(2048 << 20),
            disk: Some((10 << 30, 40 << 30)),
            daemon_rss: Some(3 << 20),
            cpus: Some(2),
            ..Default::default()
        };
        s.apps.insert("shop".into(), (Some(25), Some(96 << 20)));
        s.docker.others.push(crabployd::metrics::OtherContainer {
            name: "old-wiki".into(),
            mem: 7,
        });
        state.metrics.record(&s);
    }
    let r = send(
        addr,
        Method::GET,
        "/v1/metrics",
        &[("cookie", cookie.as_str())],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    // the newest point is this minute, or the one before if a minute turned meanwhile
    let newest = |a: &serde_json::Value| -> usize {
        a.as_array()
            .unwrap()
            .iter()
            .rposition(|x| !x.is_null())
            .unwrap()
    };
    let cpu = v["host"]["cpu"].as_array().unwrap();
    assert_eq!(cpu.len(), 1440);
    let i = newest(&v["host"]["cpu"]);
    assert!(i >= 1438, "{i}");
    assert_eq!(
        (cpu[i - 1].clone(), cpu[i].clone()),
        (120.into(), 340.into())
    );
    assert!(
        cpu[0].is_null(),
        "before the daemon started there is nothing"
    );
    assert_eq!(v["host"]["mem"][i], 250, "512 MB of 2 GB is 25.0%");
    assert_eq!(
        v["host"]["docker"]["others"],
        serde_json::json!([{"mem": 7}]),
        "a Developer sees that another container is there, not its name"
    );
    assert_eq!(v["host"]["disk_total"], serde_json::json!(40u64 << 30));
    assert_eq!(v["apps"]["shop"]["mem"][i], 96, "MiB");
    assert_eq!(v["apps"]["shop"]["mem_now"], serde_json::json!(96u64 << 20));

    // a phone's Apps list asks for one point per 30 minutes, without the host's arrays changing shape
    let r = send(
        addr,
        Method::GET,
        "/v1/metrics?step=30",
        &[("cookie", cookie.as_str())],
        None,
    )
    .await;
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(v["step_secs"], 1800);
    assert_eq!(v["host"]["cpu"].as_array().unwrap().len(), 48);
    let j = newest(&v["host"]["cpu"]);
    assert_eq!(v["host"]["cpu"][j], 230, "the average of the two minutes");
    let r = send(
        addr,
        Method::GET,
        "/v1/metrics?apps=0",
        &[("cookie", cookie.as_str())],
        None,
    )
    .await;
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert!(v["apps"].as_object().unwrap().is_empty());
    // the Server screen's memory by app needs only the current values
    let r = send(
        addr,
        Method::GET,
        "/v1/metrics?apps=now",
        &[("cookie", cookie.as_str())],
        None,
    )
    .await;
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(v["apps"]["shop"]["mem_now"], serde_json::json!(96u64 << 20));
    assert!(v["apps"]["shop"]["cpu"].as_array().unwrap().is_empty());
}

/// The sampler against a real machine and a real container: the host's CPU, memory and disk,
/// the daemon's own memory, and the app's CPU and memory, read from cgroup files (or Docker's
/// stats where those are not readable).
#[tokio::test]
async fn the_sampler_sees_the_machine_and_each_apps_cpu_and_memory() {
    if let Some(why) = skip_reason() {
        eprintln!("skipped: {why}");
        return;
    }
    ensure_test_images();
    let d = start_daemon().await;
    let app = unique("metrics");
    let _guard = Leftovers(app.clone());
    let lines = deploy(&d, &spec(&app, &format!("{app}.test")), "v1", &[]).await;
    assert!(
        matches!(result_of(&lines), crabploy_types::StreamLine::Ok(_)),
        "{lines:?}"
    );
    tokio::spawn(crabployd::metrics::sampler(
        d.state.clone(),
        std::time::Duration::from_millis(300),
    ));
    let deadline = Deadline::new(
        "the app's CPU and memory in the samples",
        std::time::Duration::from_secs(20),
    );
    let v = loop {
        let r = call(d.api, Method::GET, "/v1/metrics", Some(KEY), None).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        if v["apps"][&app]["cpu_now"].is_u64() && v["host"]["cpu_now"].is_u64() {
            break v;
        }
        deadline.tick().await;
    };
    let h = &v["host"];
    let (used, total) = (
        h["mem_used"].as_u64().unwrap(),
        h["mem_total"].as_u64().unwrap(),
    );
    assert!(used > 0 && used < total, "{h}");
    let (dused, dtotal) = (
        h["disk_used"].as_u64().unwrap(),
        h["disk_total"].as_u64().unwrap(),
    );
    assert!(dused > 0 && dused < dtotal, "{h}");
    assert!(h["daemon_rss"].as_u64().unwrap() > 1 << 20, "{h}");
    assert!(h["cpus"].as_u64().unwrap() >= 1, "{h}");
    assert!(h["cpu_now"].as_u64().unwrap() <= 1000, "{h}");
    let a = &v["apps"][&app];
    // a busybox web server: some memory, well under the machine's
    let mem = a["mem_now"].as_u64().unwrap();
    assert!(mem > 0 && mem < total, "{a}");
    assert!(a["cpu_now"].as_u64().unwrap() <= 1000, "{a}");
}

/// The first line of the answer to a raw request, or "" when the connection just closed.
async fn raw_status(addr: std::net::SocketAddr, target: &[u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut req = b"GET ".to_vec();
    req.extend_from_slice(target);
    req.extend_from_slice(b" HTTP/1.1\r\nhost: deploy.test\r\nconnection: close\r\n\r\n");
    s.write_all(&req).await.unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn old_dashboard_links_stay_on_this_host_and_always_get_an_answer() {
    let (addr, _) = server(true).await;
    for target in [
        "/dashboard//other.example",
        "/dashboard///other.example/x",
        "/dashboard/dashboard//other.example",
        "/dashboard/\\other.example",
        "/dashboard/caf\u{e9}",
    ] {
        let answer = raw_status(addr, target.as_bytes()).await;
        assert!(answer.starts_with("HTTP/1.1 "), "{target}: {answer:?}");
        let to = answer
            .lines()
            .find_map(|l| l.strip_prefix("location: "))
            .unwrap_or("/");
        assert!(
            to.starts_with('/') && !to.starts_with("//") && !to.starts_with("/\\"),
            "{target}: {to}"
        );
    }
}
