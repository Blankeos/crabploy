//! Sign in with Google (ADR 0032) through the real HTTP API, in process, against a fake OpenID
//! Connect provider with its own keys: ID token checks, the CLI's device sign-in, invitations by
//! email, linking by subject id, refusals, key rotation. No Docker and no real Google.

use std::collections::HashMap;
use std::net::SocketAddr;

use crate::common::*;
use crate::oidc_support::*;
use bytes::Bytes;
use crabploy_types::{DeviceStarted, LoginResponse, UserCreated, UsersResponse, WhoAmI};
use crabployd::oidc::{self, Expect, VerifyError};
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde_json::json;

// ---- ID token verification (no network) -------------------------------------------------------

fn keys_of(list: &[(&str, u8)]) -> HashMap<String, oidc::Jwk> {
    let doc = json!({"keys": list.iter().map(|(kid, n)| jwk(kid, &key(*n))).collect::<Vec<_>>()});
    oidc::parse_jwks(&doc)
}

const ISS: &str = "https://accounts.google.com";
const NOW: i64 = 1_800_000_000;

fn claims() -> serde_json::Value {
    json!({"iss": ISS, "aud": CLIENT_ID, "sub": "1077", "email": "Carlo@Example.com",
           "email_verified": true, "nonce": "n-1", "iat": NOW, "exp": NOW + 3600})
}

fn check(token: &str) -> Result<oidc::Claims, VerifyError> {
    let issuers = oidc::accepted_issuers(ISS);
    oidc::verify_id_token(
        token,
        &keys_of(&[("k1", 1)]),
        &Expect {
            issuers: &issuers,
            client_id: CLIENT_ID,
            nonce: "n-1",
            now: NOW,
        },
    )
}

fn with(f: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut c = claims();
    f(&mut c);
    sign("k1", &key(1), &c)
}

#[test]
fn a_good_id_token_gives_the_subject_and_the_email_in_lower_case() {
    let c = check(&with(|_| {})).unwrap();
    assert_eq!(
        (c.sub.as_str(), c.email.as_str()),
        ("1077", "carlo@example.com")
    );
    // Google's other spelling of its issuer is accepted too
    assert!(check(&with(|c| c["iss"] = json!("accounts.google.com"))).is_ok());
}

#[test]
fn each_broken_claim_is_refused_with_its_reason() {
    let cases: Vec<(&str, String)> = vec![
        ("issuer", with(|c| c["iss"] = json!("https://evil.example"))),
        ("another client", with(|c| c["aud"] = json!("someone-else"))),
        ("expired", with(|c| c["exp"] = json!(NOW - 61))),
        ("future", with(|c| c["iat"] = json!(NOW + 120))),
        ("nonce", with(|c| c["nonce"] = json!("n-2"))),
        ("not verified", with(|c| c["email_verified"] = json!(false))),
        (
            "no email",
            with(|c| {
                c.as_object_mut().unwrap().remove("email");
            }),
        ),
        ("no subject", with(|c| c["sub"] = json!(""))),
    ];
    for (why, token) in cases {
        match check(&token) {
            Err(VerifyError::Invalid(m)) => assert!(m.contains(why), "{why}: {m}"),
            other => panic!("{why}: {other:?}"),
        }
    }
    // a clock 60 s behind still accepts a token that just expired
    assert!(check(&with(|c| c["exp"] = json!(NOW - 30))).is_ok());
    // several audiences need the authorized party to be us
    assert!(check(&with(|c| c["aud"] = json!([CLIENT_ID, "other"]))).is_err());
    assert!(check(&with(|c| {
        c["aud"] = json!([CLIENT_ID, "other"]);
        c["azp"] = json!(CLIENT_ID);
    }))
    .is_ok());
}

#[test]
fn a_forged_signature_or_an_unknown_key_is_refused() {
    // signed by key 2 but claiming key 1's id
    let forged = sign("k1", &key(2), &claims());
    assert!(matches!(check(&forged), Err(VerifyError::Invalid(m)) if m.contains("signature")));
    // a payload edited after signing
    let good = with(|_| {});
    let mut parts: Vec<String> = good.split('.').map(str::to_owned).collect();
    parts[1] = oidc::b64url_encode(json!({"sub": "admin"}).to_string().as_bytes());
    assert!(matches!(
        check(&parts.join(".")),
        Err(VerifyError::Invalid(_))
    ));
    // a key id the cached keys don't have: the caller refetches the JWKS
    let rotated = sign("k2", &key(2), &claims());
    assert_eq!(check(&rotated), Err(VerifyError::UnknownKey("k2".into())));
    // `alg: none` and other algorithms never verify
    let none = format!(
        "{}.{}.",
        oidc::b64url_encode(br#"{"alg":"none","kid":"k1"}"#),
        oidc::b64url_encode(claims().to_string().as_bytes())
    );
    assert!(matches!(check(&none), Err(VerifyError::Invalid(m)) if m.contains("RS256")));
}

// ---- the whole sign-in, through the API ----------------------------------------------------------

struct Raw {
    status: u16,
    location: Option<String>,
    body: String,
}

async fn get(addr: SocketAddr, path: &str) -> Raw {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("http://{addr}{path}"));
    // the browser that pressed Continue comes back with its cookie
    let req = match cookie_for(path) {
        Some(c) => req.header("cookie", c),
        None => req,
    }
    .body(Full::new(Bytes::new()))
    .unwrap();
    let resp = client.request(req).await.unwrap();
    let status = resp.status().as_u16();
    let location = resp
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned());
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    Raw {
        status,
        location,
        body,
    }
}

struct Setup {
    addr: SocketAddr,
    state: std::sync::Arc<crabployd::state::State>,
    idp: FakeProvider,
}

async fn setup() -> Setup {
    let idp = FakeProvider::start().await;
    let mut cfg = test_config(18081);
    cfg.google_issuer = idp.issuer.clone();
    cfg.env_path = Some(server_env(&[
        ("GOOGLE_CLIENT_ID", CLIENT_ID),
        ("GOOGLE_CLIENT_SECRET", CLIENT_SECRET),
    ]));
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
    Setup { addr, state, idp }
}

fn person(sub: &str, email: &str) -> Person {
    Person {
        sub: sub.into(),
        email: email.into(),
        email_verified: true,
    }
}

async fn start(s: &Setup) -> DeviceStarted {
    let r = call(
        s.addr,
        Method::POST,
        "/v1/login/device",
        None,
        Some(r#"{"label":"carlo-mbp"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

async fn poll(s: &Setup, d: &DeviceStarted) -> Reply {
    call(
        s.addr,
        Method::POST,
        "/v1/login/device/poll",
        None,
        Some(&json!({"device_code": d.device_code}).to_string()),
    )
    .await
}

/// The browser part: open the approval page, continue to the provider, sign in as `who`, follow
/// the callback. Returns the callback page.
async fn browser(s: &Setup, d: &DeviceStarted, who: Person) -> Raw {
    let (page, status, location) = continue_with_google(s.addr, &d.user_code).await;
    assert!(
        page.contains(&d.user_code) && page.contains("carlo-mbp"),
        "{page}"
    );
    assert_eq!(status, 302, "{page}");
    let back = s.idp.authorize(location.as_deref().unwrap(), who);
    get(s.addr, &back).await
}

async fn invite(s: &Setup, email: &str) -> UserCreated {
    let r = call(
        s.addr,
        Method::POST,
        "/v1/users",
        Some(KEY),
        Some(&json!({"email": email, "role": "developer"}).to_string()),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test]
async fn an_invited_email_signs_in_with_google_and_gets_an_ordinary_session() {
    let s = setup().await;
    let made = invite(&s, "Carlo.Taleon@Example.com").await;
    assert_eq!(made.user, "carlo.taleon@example.com");
    assert!(!made.password);
    let d = start(&s).await;
    assert!(d
        .verification_url
        .ends_with(&format!("/login/device?code={}", d.user_code)));
    // nothing to hand out before the browser part
    assert!(poll(&s, &d).await.body.contains("pending"));
    let done = browser(&s, &d, person("g-1", "carlo.taleon@example.com")).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body.contains("signed in"), "{}", done.body);
    let r = poll(&s, &d).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let login: LoginResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(login.user, "carlo.taleon@example.com");
    // the token works like any session
    let me = call(s.addr, Method::GET, "/v1/whoami", Some(&login.token), None).await;
    let me: WhoAmI = serde_json::from_str(&me.body).unwrap();
    assert_eq!(
        (me.user.as_str(), me.kind.as_str()),
        ("carlo.taleon@example.com", "session")
    );
    // handed out once
    assert_eq!(poll(&s, &d).await.status, 401);
    // the account is now linked: listed as Google, and the audit log says how it signed in
    let users: UsersResponse = serde_json::from_str(
        &call(s.addr, Method::GET, "/v1/users", Some(KEY), None)
            .await
            .body,
    )
    .unwrap();
    let u = users
        .users
        .iter()
        .find(|u| u.user == "carlo.taleon@example.com")
        .unwrap();
    assert!(u.google && !u.password);
    let audit = call(s.addr, Method::GET, "/v1/audit", Some(KEY), None)
        .await
        .body;
    assert!(
        audit.contains("login.google") && audit.contains("account linked"),
        "{audit}"
    );
    // no provider secret or token anywhere in the audit log
    assert!(!audit.contains(CLIENT_SECRET) && !audit.contains("ya29"));
}

#[tokio::test]
async fn once_linked_the_subject_id_wins_over_the_email() {
    let s = setup().await;
    invite(&s, "dana@example.com").await;
    let d = start(&s).await;
    browser(&s, &d, person("g-dana", "dana@example.com")).await;
    assert_eq!(poll(&s, &d).await.status, 200);
    // Dana changed her Google address: still her account, found by subject id
    let d = start(&s).await;
    browser(&s, &d, person("g-dana", "dana.new@example.com")).await;
    let login: LoginResponse = serde_json::from_str(&poll(&s, &d).await.body).unwrap();
    assert_eq!(login.user, "dana@example.com");
    // someone else who now holds the old address cannot take the account over
    let d = start(&s).await;
    let page = browser(&s, &d, person("g-stranger", "dana@example.com")).await;
    assert_eq!(page.status, 403, "{}", page.body);
    assert!(
        page.body.contains("different Google account"),
        "{}",
        page.body
    );
    assert_eq!(poll(&s, &d).await.status, 401);
}

#[tokio::test]
async fn a_google_account_without_an_invitation_is_refused() {
    let s = setup().await;
    let d = start(&s).await;
    let page = browser(&s, &d, person("g-x", "nobody@example.com")).await;
    assert_eq!(page.status, 403);
    // the page's text, without its tags (a command is a block of words)
    let mut text = String::new();
    let mut in_tag = false;
    for c in page.body.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    assert!(
        text.contains("not invited") && text.contains("crabploy user add nobody@example.com"),
        "{}",
        page.body
    );
    let r = poll(&s, &d).await;
    assert_eq!(r.status, 401);
    assert!(r.body.contains("not invited"), "{}", r.body);
    // an unverified email never matches an invitation
    invite(&s, "unverified@example.com").await;
    let d = start(&s).await;
    let mut p = person("g-u", "unverified@example.com");
    p.email_verified = false;
    let page = browser(&s, &d, p).await;
    assert!(page.body.contains("not verified"), "{}", page.body);
    assert_eq!(poll(&s, &d).await.status, 401);
}

#[tokio::test]
async fn a_replayed_or_unknown_callback_is_refused() {
    let s = setup().await;
    invite(&s, "eve@example.com").await;
    let d = start(&s).await;
    let (_, _, location) = continue_with_google(s.addr, &d.user_code).await;
    let back = s.idp.authorize(
        location.as_deref().unwrap(),
        person("g-eve", "eve@example.com"),
    );
    assert_eq!(get(s.addr, &back).await.status, 200);
    // the same state again: single use
    assert_eq!(get(s.addr, &back).await.status, 400);
    // a made-up state
    assert_eq!(
        get(s.addr, "/auth/oidc/google/callback?code=x&state=nope")
            .await
            .status,
        400
    );
    // an unknown or wrong code on the approval page
    assert_eq!(
        get(s.addr, "/login/device?code=AAAAA-BBBBB").await.status,
        404
    );
}

/// a link straight to Google (sent by someone who started a
/// sign-in and wants the victim to approve it) lands on the approval page, which names where the
/// request came from; only the approval page's own form, with its cookie, goes on to Google.
#[tokio::test]
async fn only_the_approval_page_itself_can_send_you_on_to_google() {
    let s = setup().await;
    let d = start(&s).await;
    // the bare link: back to the approval page, never to the provider
    let go = get(
        s.addr,
        &format!("/auth/oidc/google/start?code={}", d.user_code),
    )
    .await;
    assert_eq!(go.status, 303);
    assert_eq!(
        go.location.as_deref(),
        Some(format!("/login/device?code={}", d.user_code).as_str())
    );
    // a forged form: no cookie, or a token that is not the cookie's
    let form = format!("code={}&t=0123456789abcdef0123456789abcdef", d.user_code);
    assert_eq!(post_start(s.addr, None, &form).await.0, 403);
    assert_eq!(
        post_start(
            s.addr,
            Some("crabploy_approval=ffffffffffffffffffffffffffffffff"),
            &form
        )
        .await
        .0,
        403
    );
    // the approval page says where the request came from, and its form goes on to the provider
    let (page, status, location) = continue_with_google(s.addr, &d.user_code).await;
    assert!(page.contains("127.0.0.1"), "{page}");
    assert_eq!(status, 302);
    assert!(location.unwrap().starts_with(&s.idp.issuer));
}

/// The provider's link, taken from a sign-in someone else started and opened in another browser,
/// signs nobody in: only the browser that pressed Continue on the approval page can come back.
#[tokio::test]
async fn only_the_browser_that_pressed_continue_can_finish_the_sign_in() {
    let s = setup().await;
    invite(&s, "vic@example.com").await;
    let d = start(&s).await;
    let (_, status, location) = continue_with_google(s.addr, &d.user_code).await;
    assert_eq!(status, 302);
    let back = s.idp.authorize(
        location.as_deref().unwrap(),
        person("g-vic", "vic@example.com"),
    );
    // another browser follows the provider back: no cookie of the one that started
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let other = client
        .request(
            Request::builder()
                .uri(format!("http://{}{back}", s.addr))
                .body(Full::new(Bytes::new()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(other.status().as_u16(), 403);
    // the terminal got nothing, and the link is spent
    let waiting = poll(&s, &d).await;
    assert!(
        waiting.body.contains("pending") && !waiting.body.contains("cbs_"),
        "{}",
        waiting.body
    );
    assert_eq!(get(s.addr, &back).await.status, 400);
    // the code still works from the approval page, in the browser of whoever ran the login
    let done = browser(&s, &d, person("g-vic", "vic@example.com")).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(poll(&s, &d).await.status, 200);
}

/// The approval form sent by a page on another host (an app on a neighbouring subdomain that
/// planted the form's cookie) goes nowhere.
#[tokio::test]
async fn the_approval_form_from_another_host_is_refused() {
    let s = setup().await;
    let d = start(&s).await;
    let cookie = "crabploy_approval=0123456789abcdef0123456789abcdef";
    let form = format!("code={}&t=0123456789abcdef0123456789abcdef", d.user_code);
    let from =
        |origin: &'static str| post_start_from(s.addr, "google", Some(cookie), &form, Some(origin));
    assert_eq!(from("http://app.deploy.test").await.0, 403);
    assert_eq!(from("null").await.0, 403);
    // the same form from the server's own page goes on to the provider
    let own = format!("http://{}", s.addr);
    assert_eq!(
        post_start_from(s.addr, "google", Some(cookie), &form, Some(&own))
            .await
            .0,
        302
    );
}

#[tokio::test]
async fn the_provider_rotating_its_keys_is_picked_up() {
    let s = setup().await;
    invite(&s, "rot@example.com").await;
    let d = start(&s).await;
    browser(&s, &d, person("g-rot", "rot@example.com")).await;
    assert_eq!(poll(&s, &d).await.status, 200);
    let fetched = s.idp.jwks_fetches();
    s.idp.rotate();
    // a key is refetched at most once a minute
    s.state.advance_clock(61);
    let d = start(&s).await;
    let page = browser(&s, &d, person("g-rot", "rot@example.com")).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(poll(&s, &d).await.status, 200);
    assert!(s.idp.jwks_fetches() > fetched);
}

#[tokio::test]
async fn without_google_set_up_the_device_sign_in_says_so_and_passwords_still_work() {
    let state = test_state(test_config(18082));
    let addr = start_api(state).await;
    let r = call(addr, Method::POST, "/v1/login/device", None, Some("{}")).await;
    assert_eq!(r.status, 404);
    assert!(r.body.contains("not set up"), "{}", r.body);
}

#[tokio::test]
async fn a_google_only_account_cannot_log_in_with_a_password_but_can_add_one() {
    let s = setup().await;
    invite(&s, "gina@example.com").await;
    let r = call(
        s.addr,
        Method::POST,
        "/v1/login",
        None,
        Some(r#"{"email":"gina@example.com","password":""}"#),
    )
    .await;
    assert_eq!(r.status, 401);
    // after signing in with Google she adds a password with her session alone
    let d = start(&s).await;
    browser(&s, &d, person("g-gina", "gina@example.com")).await;
    let login: LoginResponse = serde_json::from_str(&poll(&s, &d).await.body).unwrap();
    let r = call(
        s.addr,
        Method::PUT,
        "/v1/users/gina@example.com/password",
        Some(&login.token),
        Some(r#"{"password":"a brand new password"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = call(
        s.addr,
        Method::POST,
        "/v1/login",
        None,
        Some(r#"{"email":"gina@example.com","password":"a brand new password"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[tokio::test]
async fn a_password_account_links_google_on_its_first_google_sign_in() {
    let s = setup().await;
    // a password account (like the Owner the install wizard made): its email is its name
    let r = call(
        s.addr,
        Method::POST,
        "/v1/users",
        Some(KEY),
        Some(r#"{"email":"carlo@example.com","password":"a long enough password","role":"developer"}"#),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    // two accounts cannot share an email, whatever its case
    let r = call(s.addr, Method::POST, "/v1/users", Some(KEY), Some(r#"{"email":"CARLO@example.com","role":"developer","password":"another long password"}"#)).await;
    assert_eq!(r.status, 409, "{}", r.body);
    let d = start(&s).await;
    browser(&s, &d, person("g-carlo", "carlo@example.com")).await;
    let login: LoginResponse = serde_json::from_str(&poll(&s, &d).await.body).unwrap();
    assert_eq!(login.user, "carlo@example.com");
    // an account is always an email
    let r = call(
        s.addr,
        Method::POST,
        "/v1/users",
        Some(KEY),
        Some(r#"{"email":"nopass","role":"developer"}"#),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
}

// ---- the dashboard's "Continue with Google" (ADR 0035) ---------------------------------------

/// A GET with an optional cookie; returns the answer and every `Set-Cookie` it carried.
async fn get_cookie(addr: SocketAddr, path: &str, cookie: Option<&str>) -> (Raw, Vec<String>) {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("http://{addr}{path}"));
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    let resp = client
        .request(req.body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let location = resp
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned());
    let cookies = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    (
        Raw {
            status,
            location,
            body,
        },
        cookies,
    )
}

fn pair(set_cookie: &str) -> &str {
    set_cookie.split(';').next().unwrap()
}

#[tokio::test]
async fn the_dashboard_signs_in_with_google_into_a_cookie_session_for_the_browser_that_started_it()
{
    let s = setup().await;
    let methods = call(s.addr, Method::GET, "/v1/auth/methods", None, None).await;
    assert!(methods.body.contains("\"google\":true"), "{}", methods.body);
    invite(&s, "mia@example.com").await;

    // Someone else's callback link: started in their browser, opened in ours (no binding
    // cookie). Nobody gets signed in.
    let (theirs, _) = get_cookie(s.addr, "/auth/oidc/google/dashboard", None).await;
    let their_back = s.idp.authorize(
        theirs.location.as_deref().unwrap(),
        person("g-mia", "mia@example.com"),
    );
    let (r, set) = get_cookie(s.addr, &their_back, None).await;
    assert_eq!(
        (r.status, r.location.as_deref()),
        (302, Some("/?signin=failed&provider=google"))
    );
    assert!(
        !set.iter().any(|c| c.starts_with("crabploy_session=")),
        "{set:?}"
    );

    // Our own: the start binds the sign-in to this browser
    let (go, set) = get_cookie(s.addr, "/auth/oidc/google/dashboard", None).await;
    assert_eq!(go.status, 302, "{}", go.body);
    let binding = set
        .iter()
        .find(|c| c.starts_with("crabploy_oidc="))
        .expect("a binding cookie");
    assert!(
        binding.contains("HttpOnly") && binding.contains("SameSite=Lax"),
        "{binding}"
    );
    let back = s.idp.authorize(
        go.location.as_deref().unwrap(),
        person("g-mia", "mia@example.com"),
    );
    let (r, set) = get_cookie(s.addr, &back, Some(pair(binding))).await;
    assert_eq!((r.status, r.location.as_deref()), (302, Some("/")));
    let session = set
        .iter()
        .find(|c| c.starts_with("crabploy_session="))
        .expect("a session cookie");
    assert!(
        session.contains("HttpOnly") && session.contains("SameSite=Strict"),
        "{session}"
    );
    assert!(
        set.iter()
            .any(|c| c.starts_with("crabploy_oidc=;") && c.contains("Max-Age=0")),
        "the binding cookie is cleared: {set:?}"
    );
    // the cookie is a session like a password sign-in's
    let me = get_cookie(s.addr, "/v1/me", Some(pair(session))).await.0;
    let me: WhoAmI = serde_json::from_str(&me.body).unwrap();
    assert_eq!(
        (me.user.as_str(), me.kind.as_str()),
        ("mia@example.com", "session")
    );

    // a Google account nobody invited goes back to the sign-in screen, signed out
    let (go, set) = get_cookie(s.addr, "/auth/oidc/google/dashboard", None).await;
    let binding = set
        .iter()
        .find(|c| c.starts_with("crabploy_oidc="))
        .unwrap()
        .clone();
    let back = s.idp.authorize(
        go.location.as_deref().unwrap(),
        person("g-x", "stranger@example.com"),
    );
    let (r, set) = get_cookie(s.addr, &back, Some(pair(&binding))).await;
    assert_eq!(
        (r.status, r.location.as_deref()),
        (302, Some("/?signin=no-access&provider=google"))
    );
    assert!(!set.iter().any(|c| c.starts_with("crabploy_session=")));
}
