//! Previews need a sign-in (ADR 0043), the daemon's half, in process: the stop on the dashboard
//! host (`/preview-access`), the bypass secret, and what `status` says. The proxy's half is in
//! crabploy-proxy's `gate` tests; the whole hop in a real browser is the dashboard's e2e.

use bytes::Bytes;
use crabploy_types::{preview_domain, preview_name, PreviewBypassResponse, StatusResponse};
use http_body_util::{BodyExt, Full};
use hyper::Method;
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;

use crate::common::*;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";

struct Resp {
    status: u16,
    headers: hyper::HeaderMap,
    body: String,
}

impl Resp {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

async fn send(
    addr: std::net::SocketAddr,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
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
        .request(req.body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

struct Server {
    addr: std::net::SocketAddr,
    state: std::sync::Arc<crabployd::state::State>,
    /// The Owner's session token (what the dashboard's cookie holds).
    session: String,
}

/// An API with `shop` and its preview `pr-4`, previews protected or not.
async fn server(protect: bool) -> Server {
    let mut cfg = test_config(18083);
    cfg.setup_code_hash = Some(crabployd::auth::hash_key(CODE));
    cfg.previews.protect = protect;
    let state = test_state(cfg);
    state.store.upsert_app(&spec("shop", "shop.test")).unwrap();
    let mut pv = spec(
        &preview_name("shop", "pr-4"),
        &preview_domain("shop.test", "pr-4"),
    );
    pv.preview = "pr-4".into();
    state.store.upsert_app(&pv).unwrap();
    // what the daemon does when it starts
    crabployd::preview_gate::start(&state);
    let addr = start_api(state.clone()).await;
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
    let session = serde_json::from_str::<crabploy_types::LoginResponse>(&r.body)
        .unwrap()
        .token;
    Server {
        addr,
        state,
        session,
    }
}

const TO: &str = "/preview-access?to=https%3A%2F%2Fpr-4.shop.test%2Fcart%3Fx%3D1";

#[tokio::test]
async fn a_signed_in_browser_is_sent_back_with_a_token_for_that_preview_only() {
    let s = server(true).await;
    let cookie = format!("crabploy_session={}", s.session);
    let r = send(s.addr, Method::GET, TO, &[("cookie", &cookie)]).await;
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(r.header("referrer-policy"), "no-referrer");
    let loc = r.header("location").to_owned();
    let rest = loc
        .strip_prefix("https://pr-4.shop.test/_crabploy/auth?token=")
        .unwrap_or_else(|| panic!("{loc}"));
    let (token, to) = rest.split_once("&to=").unwrap();
    assert_eq!(to, "%2Fcart%3Fx%3D1");
    let gate = s.state.router.gate().unwrap();
    let now = crabployd::util::now_secs();
    assert!(
        gate.redeem_token("shop.test", token, now).is_none(),
        "not production"
    );
    assert!(gate.redeem_token("pr-4.shop.test", token, now).is_some());
}

#[tokio::test]
async fn a_signed_out_browser_checks_once_then_signs_in_and_comes_back() {
    let s = server(true).await;
    // first: a page that loads itself again, so a Strict session cookie can come along
    let r = send(s.addr, Method::GET, TO, &[]).await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("http-equiv=\"refresh\""), "{}", r.body);
    assert!(r.body.contains(&format!("{TO}&amp;again=1")), "{}", r.body);
    assert!(r
        .header("content-security-policy")
        .contains("default-src 'none'"));
    // still signed out: the dashboard's sign-in, which comes back here
    let r = send(s.addr, Method::GET, &format!("{TO}&again=1"), &[]).await;
    assert_eq!(r.status, 303);
    assert_eq!(
        r.header("location"),
        "/?next=%2Fpreview-access%3Fto%3Dhttps%253A%252F%252Fpr-4.shop.test%252Fcart%253Fx%253D1"
    );
    // a dead session is signed out too
    let r = send(
        s.addr,
        Method::GET,
        &format!("{TO}&again=1"),
        &[("cookie", "crabploy_session=cbs_nope")],
    )
    .await;
    assert_eq!(r.status, 303);
    assert!(r.header("location").starts_with("/?next="));
}

#[tokio::test]
async fn only_previews_this_server_serves_are_ever_a_destination() {
    let s = server(true).await;
    let cookie = format!("crabploy_session={}", s.session);
    for to in [
        "https%3A%2F%2Fevil.test%2F",
        "https%3A%2F%2Fshop.test%2F",
        "%2Frelative",
        "javascript%3Aalert(1)",
        "https%3A%2F%2Fuser%40pr-4.shop.test%2F",
    ] {
        let r = send(
            s.addr,
            Method::GET,
            &format!("/preview-access?to={to}"),
            &[("cookie", &cookie)],
        )
        .await;
        assert_eq!(r.status, 404, "{to}: {}", r.header("location"));
        assert!(r.body.contains("Not a preview"), "{to}");
    }
    let r = send(
        s.addr,
        Method::GET,
        "/preview-access",
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn with_protect_off_previews_are_public_and_say_so() {
    let s = server(false).await;
    let r = send(s.addr, Method::GET, TO, &[]).await;
    assert_eq!(r.status, 303);
    assert_eq!(r.header("location"), "https://pr-4.shop.test/cart?x=1");
    let st = call(s.addr, Method::GET, "/v1/status", Some(&s.session), None).await;
    let st: StatusResponse = serde_json::from_str(&st.body).unwrap();
    let pv = st.apps.iter().find(|a| a.preview == "pr-4").unwrap();
    assert_eq!(pv.access, "public");
}

#[tokio::test]
async fn status_says_a_preview_needs_a_sign_in_and_production_says_nothing() {
    let s = server(true).await;
    let st = call(s.addr, Method::GET, "/v1/status", Some(&s.session), None).await;
    let st: StatusResponse = serde_json::from_str(&st.body).unwrap();
    let pv = st.apps.iter().find(|a| a.preview == "pr-4").unwrap();
    assert_eq!(pv.access, "sign-in");
    let prod = st.apps.iter().find(|a| a.name == "shop").unwrap();
    assert_eq!(prod.access, "");
}

#[tokio::test]
async fn the_bypass_secret_is_made_once_kept_sealed_and_rolled() {
    let s = server(true).await;
    let path = "/v1/apps/shop/preview-bypass";
    let first: PreviewBypassResponse = serde_json::from_str(
        &call(s.addr, Method::POST, path, Some(&s.session), Some("{}"))
            .await
            .body,
    )
    .unwrap();
    assert!(first.created && first.protect);
    assert_eq!(first.header, "x-crabploy-preview-bypass");
    let again: PreviewBypassResponse = serde_json::from_str(
        &call(s.addr, Method::POST, path, Some(&s.session), Some("{}"))
            .await
            .body,
    )
    .unwrap();
    assert_eq!(
        (again.secret.as_str(), again.created),
        (first.secret.as_str(), false)
    );
    // sealed in the store, never in clear
    let stored = s
        .state
        .store
        .meta_get("preview_bypass:shop")
        .unwrap()
        .unwrap();
    assert!(!stored.contains(&first.secret));

    let gate = s.state.router.gate().unwrap();
    assert!(gate.bypass_ok("shop", &first.secret));
    let rolled: PreviewBypassResponse = serde_json::from_str(
        &call(
            s.addr,
            Method::POST,
            &format!("{path}?roll=1"),
            Some(&s.session),
            Some("{}"),
        )
        .await
        .body,
    )
    .unwrap();
    assert!(rolled.created);
    assert_ne!(rolled.secret, first.secret);
    assert!(gate.bypass_ok("shop", &rolled.secret));
    assert!(
        !gate.bypass_ok("shop", &first.secret),
        "the old one stops at once"
    );

    // after a restart the gate still knows it (loaded from the store)
    crabployd::preview_gate::sync(&s.state);
    assert!(gate.bypass_ok("shop", &rolled.secret));

    // a preview's name points at its app; an unknown app is a 404
    let r = call(
        s.addr,
        Method::POST,
        "/v1/apps/shop--pr-4/preview-bypass",
        Some(&s.session),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(r.body.contains("belongs to its app, shop"), "{}", r.body);
    let r = call(
        s.addr,
        Method::POST,
        "/v1/apps/nope/preview-bypass",
        Some(&s.session),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn an_odd_preview_address_always_gets_an_answer() {
    for protect in [false, true] {
        let s = server(protect).await;
        let cookie = format!("crabploy_session={}", s.session);
        for to in [
            "https%3A%2F%2Fpr-4.shop.test%2Fa%0Ab",
            "https%3A%2F%2Fpr-4.shop.test%2Fcaf%C3%A9",
            "https%3A%2F%2Fpr-4.shop.test%0A%2F",
            "https%3A%2F%2F%C2%A0pr-4.shop.test%2F",
        ] {
            for headers in [vec![], vec![("cookie", cookie.as_str())]] {
                let r = send(
                    s.addr,
                    Method::GET,
                    &format!("/preview-access?to={to}"),
                    &headers,
                )
                .await;
                assert!(
                    matches!(r.status, 200 | 303 | 404),
                    "{protect} {to}: {}",
                    r.status
                );
            }
        }
    }
}

#[tokio::test]
async fn a_preview_that_still_serves_an_older_address_keeps_it_behind_sign_in() {
    let s = server(true).await;
    let store = &s.state.store;
    let app = preview_name("shop", "pr-4");
    let mut pv = store.get_app(&app).unwrap().unwrap().spec;
    store
        .create_deploy("d1", &pv, "x:1", &Default::default())
        .unwrap();
    store.mark_live("d1").unwrap();
    pv.domain = "pr-4.other.test".into();
    store.upsert_app(&pv).unwrap();
    crabployd::preview_gate::sync(&s.state);
    let gate = s.state.router.gate().unwrap();
    assert!(gate.is_preview_host("pr-4.other.test"));
    assert!(gate.is_preview_host("pr-4.shop.test"));
}
