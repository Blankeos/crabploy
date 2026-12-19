//! Previews need a sign-in (ADR 0043): the proxy's half, end to end over HTTP. The dashboard's
//! half (`/preview-access`) is in the daemon's tests; here the token it would send is minted
//! with the same gate.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use crabploy_proxy::gate::{Gate, BYPASS_HEADER, COOKIE};
use crabploy_proxy::health::HealthOpts;
use http_body_util::{BodyExt, Empty};
use hyper::{Request, StatusCode};

use crate::common::*;

const PREVIEW: &str = "pr-3.shop.test";
const PROD: &str = "shop.test";

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

struct Setup {
    p: Proxy,
    gate: Arc<Gate>,
}

async fn setup(protect: bool) -> Setup {
    let (prev, prod) = (backend("PREVIEW").await, backend("PROD").await);
    let p = proxy().await;
    let health = HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(50),
        ..HealthOpts::default()
    };
    p.router
        .swap(PREVIEW, prev.addr, &health, Duration::from_secs(1))
        .await
        .unwrap();
    p.router
        .swap(PROD, prod.addr, &health, Duration::from_secs(1))
        .await
        .unwrap();
    let gate = Arc::new(Gate::new(b"k", "https://deploy.test", protect));
    gate.set_hosts(HashMap::from([(PREVIEW.to_owned(), "shop".to_owned())]));
    gate.set_bypass("shop", Some("s3cret"));
    p.router.set_gate(gate.clone());
    // the backends stay up for the test's life
    std::mem::forget((prev, prod));
    Setup { p, gate }
}

/// One request: (status, headers, body).
async fn send(
    p: &Proxy,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, hyper::HeaderMap, String) {
    let mut b = Request::builder()
        .uri(format!("http://{}{path}", p.http))
        .header("host", host);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let resp = client()
        .request(b.body(Empty::<Bytes>::new()).unwrap())
        .await
        .unwrap();
    let (status, h) = (resp.status(), resp.headers().clone());
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, h, String::from_utf8_lossy(&body).into_owned())
}

const PAGE: (&str, &str) = ("accept", "text/html,application/xhtml+xml,*/*;q=0.8");

#[tokio::test]
async fn a_browser_is_sent_to_sign_in_and_comes_back_with_its_own_cookie() {
    let s = setup(true).await;
    // a page load without access goes to the dashboard, with the address it asked for
    let (st, h, _) = send(&s.p, PREVIEW, "/cart?x=1", &[PAGE]).await;
    assert_eq!(st, StatusCode::SEE_OTHER);
    assert_eq!(
        h["location"],
        "https://deploy.test/preview-access?to=http%3A%2F%2Fpr-3.shop.test%2Fcart%3Fx%3D1"
    );
    assert_eq!(h["cache-control"], "no-store");

    // the hop back: the token becomes this host's cookie, then the browser goes where it asked
    let token = s.gate.mint_token(PREVIEW, now());
    let path = format!("/_crabploy/auth?token={token}&to=%2Fcart%3Fx%3D1");
    let (st, h, _) = send(&s.p, PREVIEW, &path, &[PAGE]).await;
    assert_eq!(st, StatusCode::SEE_OTHER);
    assert_eq!(h["location"], "/cart?x=1");
    let set = h["set-cookie"].to_str().unwrap().to_owned();
    assert!(set.starts_with(&format!("{COOKIE}=")), "{set}");
    for part in ["Path=/", "HttpOnly", "SameSite=Lax", "Max-Age=43200"] {
        assert!(set.contains(part), "{part} in {set}");
    }
    assert!(!set.contains("Domain="), "host-only: {set}");
    let cookie = set.split(';').next().unwrap().to_owned();

    // the same token never works twice
    let (st, _, body) = send(&s.p, PREVIEW, &path, &[]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body, "this sign-in link has expired\n");

    // with the cookie the app answers, and never sees the proxy's cookie
    let both = format!("theme=dark; {cookie}; cart=7");
    let (st, _, body) = send(&s.p, PREVIEW, "/echo", &[("cookie", &both)]).await;
    assert_eq!(st, StatusCode::OK);
    let body = body.to_lowercase();
    assert!(body.contains("theme=dark; cart=7"), "{body}");
    assert!(!body.contains(COOKIE), "{body}");
}

#[tokio::test]
async fn scripts_get_401_and_the_bypass_header_opens_it() {
    let s = setup(true).await;
    // no redirect for something that is not a page load
    let (st, h, body) = send(&s.p, PREVIEW, "/api", &[]).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert!(h.get("location").is_none());
    assert!(body.contains("needs a sign-in"), "{body}");

    // a wrong secret is a 401 too, even from a browser: never a loop
    let (st, _, _) = send(&s.p, PREVIEW, "/", &[(BYPASS_HEADER, "nope"), PAGE]).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // the right one goes through, and the app never sees it
    let (st, _, body) = send(&s.p, PREVIEW, "/echo", &[(BYPASS_HEADER, "s3cret")]).await;
    assert_eq!(st, StatusCode::OK);
    assert!(!body.to_lowercase().contains(BYPASS_HEADER), "{body}");
    assert!(!body.contains("s3cret"), "{body}");
}

#[tokio::test]
async fn a_token_or_cookie_for_another_preview_does_not_open_this_one() {
    let s = setup(true).await;
    s.gate.add_hosts("shop", &["pr-4.shop.test".to_owned()]);
    let token = s.gate.mint_token("pr-4.shop.test", now());
    let (st, _, _) = send(
        &s.p,
        PREVIEW,
        &format!("/_crabploy/auth?token={token}&to=%2F"),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let cookie = s
        .gate
        .redeem_token(
            "pr-4.shop.test",
            &s.gate.mint_token("pr-4.shop.test", now()),
            now(),
        )
        .unwrap();
    let (st, _, _) = send(
        &s.p,
        PREVIEW,
        "/",
        &[("cookie", &format!("{COOKIE}={cookie}"))],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // a `to` that names another site goes to this host's root instead
    let token = s.gate.mint_token(PREVIEW, now());
    let (_, h, _) = send(
        &s.p,
        PREVIEW,
        &format!("/_crabploy/auth?token={token}&to=%2F%2Fevil.test%2Fx"),
        &[],
    )
    .await;
    assert_eq!(h["location"], "/");
}

#[tokio::test]
async fn production_is_never_checked_and_protect_off_makes_previews_public() {
    let s = setup(true).await;
    let (st, _, body) = send(&s.p, PROD, "/", &[PAGE]).await;
    assert_eq!((st, body.as_str()), (StatusCode::OK, "PROD"));
    // /_crabploy/ is the app's own path on a production host
    let (st, _, _) = send(&s.p, PROD, "/_crabploy/auth?token=x", &[]).await;
    assert_eq!(st, StatusCode::OK);

    let open = setup(false).await;
    let (st, _, body) = send(&open.p, PREVIEW, "/", &[PAGE]).await;
    assert_eq!((st, body.as_str()), (StatusCode::OK, "PREVIEW"));
}
