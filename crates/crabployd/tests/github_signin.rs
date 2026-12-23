//! Sign in with GitHub (ADR 0039) through the real HTTP API, against a stand-in GitHub (its
//! OAuth token endpoint with PKCE, `/user` and `/user/emails`). In process, no Docker, no real
//! GitHub.

use crate::common::*;
use crate::oidc_support::*;
use bytes::Bytes;
use crabploy_types::{AuditResponse, DeviceStarted, LoginResponse, UsersResponse, WhoAmI};
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde_json::json;
use std::net::SocketAddr;

struct Setup {
    addr: SocketAddr,
    gh: FakeGithubOauth,
    env: std::path::PathBuf,
}

async fn setup(extra: &[(&str, &str)]) -> Setup {
    let gh = FakeGithubOauth::start().await;
    let mut cfg = test_config(18082);
    cfg.github_url = gh.url.clone();
    cfg.github_api_url = gh.url.clone();
    let mut values = vec![
        ("GITHUB_CLIENT_ID", GH_CLIENT_ID),
        ("GITHUB_CLIENT_SECRET", GH_CLIENT_SECRET),
    ];
    values.extend_from_slice(extra);
    let env = server_env(&values);
    cfg.env_path = Some(env.clone());
    let addr = start_api(test_state(cfg)).await;
    Setup { addr, gh, env }
}

/// An invitation (no password): they sign in with GitHub.
async fn invite(s: &Setup, email: &str) {
    let r = call(
        s.addr,
        Method::POST,
        "/v1/users",
        Some(KEY),
        Some(&json!({"email": email, "role": "developer"}).to_string()),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
}

struct Raw {
    status: u16,
    location: Option<String>,
    cookies: Vec<String>,
    body: String,
}

/// A browser GET, with a cookie header.
async fn get(addr: SocketAddr, path: &str, cookie: Option<&str>) -> Raw {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("http://{addr}{path}"));
    if let Some(c) = cookie.map(str::to_owned).or_else(|| cookie_for(path)) {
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
    Raw {
        status,
        location,
        cookies,
        body,
    }
}

fn pair(set_cookie: &str) -> &str {
    set_cookie.split(';').next().unwrap()
}

/// "Continue with GitHub" in the dashboard, signing in at the stand-in as `person`. Returns where
/// the dashboard sends the browser, and the session cookie when there is one.
async fn dashboard_sign_in(s: &Setup, person: GhPerson) -> (String, Option<String>) {
    let go = get(s.addr, "/auth/oidc/github/dashboard", None).await;
    assert_eq!(go.status, 302, "{}", go.body);
    let binding = go
        .cookies
        .iter()
        .find(|c| c.starts_with("crabploy_oidc="))
        .expect("the binding cookie")
        .clone();
    let back = s.gh.authorize(go.location.as_deref().unwrap(), person);
    let done = get(s.addr, &back, Some(pair(&binding))).await;
    assert_eq!(done.status, 302, "{}", done.body);
    let session = done
        .cookies
        .iter()
        .find(|c| c.starts_with("crabploy_session=") && !c.starts_with("crabploy_session=;"))
        .map(|c| pair(c).to_owned());
    (done.location.unwrap(), session)
}

async fn users(s: &Setup) -> UsersResponse {
    serde_json::from_str(
        &call(s.addr, Method::GET, "/v1/users", Some(KEY), None)
            .await
            .body,
    )
    .unwrap()
}

#[tokio::test]
async fn the_dashboard_signs_an_invited_email_in_with_github_and_links_the_account() {
    let s = setup(&[]).await;
    invite(&s, "ana@example.com").await;
    // GitHub's primary address, in any case, matches the invitation
    let (to, session) = dashboard_sign_in(&s, GhPerson::verified(42, "Ana@Example.com")).await;
    assert_eq!(to, "/");
    let session = session.expect("a session cookie");
    let me = get(s.addr, "/v1/me", Some(&session)).await;
    let me: WhoAmI = serde_json::from_str(&me.body).unwrap();
    assert_eq!(
        (me.user.as_str(), me.kind.as_str()),
        ("ana@example.com", "session")
    );
    let ana = users(&s)
        .await
        .users
        .into_iter()
        .find(|u| u.user == "ana@example.com")
        .unwrap();
    assert!(ana.github && !ana.google && !ana.password);

    // linked by GitHub's id: a new primary address at GitHub is still Ana
    let (to, session) = dashboard_sign_in(&s, GhPerson::verified(42, "ana.new@example.com")).await;
    assert_eq!((to.as_str(), session.is_some()), ("/", true));
    // someone else at GitHub who now holds Ana's old address cannot take the account over
    let (to, session) = dashboard_sign_in(&s, GhPerson::verified(77, "ana@example.com")).await;
    assert_eq!(
        (to.as_str(), session),
        ("/?signin=no-access&provider=github", None)
    );

    // the user token went to GitHub's API only: never in the activity log
    let audit = call(s.addr, Method::GET, "/v1/audit", Some(KEY), None)
        .await
        .body;
    let a: AuditResponse = serde_json::from_str(&audit).unwrap();
    assert!(a.entries.iter().any(|e| e.action == "login.github"
        && e.actor == "ana@example.com"
        && e.detail.contains("linked")));
    assert!(
        !audit.contains("gho_") && !audit.contains(GH_CLIENT_SECRET),
        "{audit}"
    );
    // the code went back with its PKCE verifier
    assert!(s.gh.seen().iter().any(|(m, p, b)| m == "POST"
        && p == "/login/oauth/access_token"
        && b.contains("code_verifier=")));
}

/// `crabploy login` asking the server for a sign-in code (`--github` names the provider).
async fn start(s: &Setup, provider: Option<&str>) -> DeviceStarted {
    let body = match provider {
        Some(p) => json!({"label": "dev-laptop", "provider": p}),
        None => json!({"label": "dev-laptop"}),
    };
    let r = call(
        s.addr,
        Method::POST,
        "/v1/login/device",
        None,
        Some(&body.to_string()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test]
async fn the_terminal_signs_in_with_github_through_the_approval_page() {
    // Google is on too: without a choice the page offers both, `--github` offers only GitHub
    let s = setup(&[
        ("GOOGLE_CLIENT_ID", CLIENT_ID),
        ("GOOGLE_CLIENT_SECRET", CLIENT_SECRET),
    ])
    .await;
    invite(&s, "dev@example.com").await;
    let both: DeviceStarted = start(&s, None).await;
    assert_eq!(both.provider, "google,github");
    let page = get(
        s.addr,
        &format!("/login/device?code={}", both.user_code),
        None,
    )
    .await;
    assert!(
        page.body.contains("Continue with Google") && page.body.contains("Continue with GitHub"),
        "{}",
        page.body
    );

    let d = start(&s, Some("github")).await;
    assert_eq!(d.provider, "github");
    let (page, status, location) = continue_with(s.addr, &d.user_code, "github").await;
    assert!(
        page.contains("Continue with GitHub") && !page.contains("Continue with Google"),
        "{page}"
    );
    assert_eq!(status, 302, "{page}");
    let back =
        s.gh.authorize(&location.unwrap(), GhPerson::verified(7, "dev@example.com"));
    let done = get(s.addr, &back, None).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body.contains("dev@example.com"), "{}", done.body);
    let r = call(
        s.addr,
        Method::POST,
        "/v1/login/device/poll",
        None,
        Some(&json!({"device_code": d.device_code}).to_string()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let login: LoginResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(login.user, "dev@example.com");
    let me: WhoAmI = serde_json::from_str(
        &call(s.addr, Method::GET, "/v1/whoami", Some(&login.token), None)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(me.user, "dev@example.com");
}

#[tokio::test]
async fn only_a_verified_primary_email_of_an_invited_account_signs_in() {
    let s = setup(&[]).await;
    invite(&s, "bob@example.com").await;
    // GitHub has not verified the address
    let (to, session) = dashboard_sign_in(
        &s,
        GhPerson {
            id: 1,
            emails: vec![("bob@example.com".into(), true, false)],
        },
    )
    .await;
    assert_eq!(
        (to.as_str(), session),
        ("/?signin=failed&provider=github", None)
    );
    // verified, but not the primary one
    let (to, session) = dashboard_sign_in(
        &s,
        GhPerson {
            id: 2,
            emails: vec![
                ("someone@example.org".into(), true, false),
                ("bob@example.com".into(), false, true),
            ],
        },
    )
    .await;
    assert_eq!(
        (to.as_str(), session),
        ("/?signin=failed&provider=github", None)
    );
    // verified and primary, but nobody invited it: no account is ever made
    let (to, session) = dashboard_sign_in(&s, GhPerson::verified(3, "carol@example.com")).await;
    assert_eq!(
        (to.as_str(), session),
        ("/?signin=no-access&provider=github", None)
    );
    let names: Vec<String> = users(&s).await.users.into_iter().map(|u| u.user).collect();
    assert_eq!(names, ["bob@example.com"]);
}

#[tokio::test]
async fn a_callback_this_server_did_not_start_for_github_is_refused() {
    let s = setup(&[]).await;
    invite(&s, "ana@example.com").await;
    // a made-up state
    let r = get(
        s.addr,
        "/auth/oidc/github/callback?code=x&state=nonsense",
        None,
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    // a real GitHub sign-in's state, sent to Google's callback: refused, and spent
    let go = get(s.addr, "/auth/oidc/github/dashboard", None).await;
    let binding = pair(
        go.cookies
            .iter()
            .find(|c| c.starts_with("crabploy_oidc="))
            .unwrap(),
    )
    .to_owned();
    let back = s.gh.authorize(
        go.location.as_deref().unwrap(),
        GhPerson::verified(42, "ana@example.com"),
    );
    let wrong = back.replace("/auth/oidc/github/callback", "/auth/oidc/google/callback");
    let r = get(s.addr, &wrong, Some(&binding)).await;
    assert_eq!(
        r.location.as_deref(),
        Some("/?signin=expired&provider=google")
    );
    let r = get(s.addr, &back, Some(&binding)).await;
    assert_eq!(
        r.location.as_deref(),
        Some("/?signin=expired&provider=github"),
        "a state is used once"
    );
}

#[tokio::test]
async fn server_env_is_read_again_when_it_changes() {
    let s = setup(&[]).await;
    let methods = || async {
        serde_json::from_str::<crabploy_types::AuthMethods>(
            &call(s.addr, Method::GET, "/v1/auth/methods", None, None)
                .await
                .body,
        )
        .unwrap()
    };
    let m = methods().await;
    assert_eq!((m.google, m.github), (false, true));
    crabployd::server_env::write(
        &s.env,
        &format!("GOOGLE_CLIENT_ID={CLIENT_ID}\nGOOGLE_CLIENT_SECRET={CLIENT_SECRET}\n"),
        None,
    )
    .unwrap();
    let m = methods().await;
    assert_eq!((m.google, m.github), (true, false), "no restart needed");
}

/// The session token inside a `crabploy_session=...` cookie pair.
fn token_of(cookie: &str) -> String {
    cookie.trim_start_matches("crabploy_session=").to_owned()
}

#[tokio::test]
async fn your_account_turns_github_off_and_on_but_never_your_last_way_in() {
    let s = setup(&[]).await;
    invite(&s, "ana@example.com").await;
    let (_, session) = dashboard_sign_in(&s, GhPerson::verified(42, "ana@example.com")).await;
    let ana = token_of(&session.unwrap());
    let account = |t: String| async move {
        let r = call(s.addr, Method::GET, "/v1/account", Some(&t), None).await;
        assert_eq!(r.status, 200, "{}", r.body);
        serde_json::from_str::<crabploy_types::AccountInfo>(&r.body).unwrap()
    };
    let a = account(ana.clone()).await;
    assert!(!a.password);
    assert_eq!(a.providers.len(), 1);
    assert!(a.providers[0].linked && !a.providers[0].off && a.providers[0].label == "GitHub");

    // GitHub is Ana's only way in: it stays on
    let off = || {
        call(
            s.addr,
            Method::DELETE,
            "/v1/account/signin/github",
            Some(&ana),
            None,
        )
    };
    let r = off().await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("Set a password first"), "{}", r.body);

    // she sets her first password with her session alone, and stays signed in
    let r = call(
        s.addr,
        Method::PUT,
        "/v1/users/ana@example.com/password",
        Some(&ana),
        Some(&json!({"password": "ana's long password"}).to_string()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(account(ana.clone()).await.password);

    // now GitHub can go: unlinked, and it no longer signs her in, not even by email
    assert_eq!(off().await.status, 200);
    let a = account(ana.clone()).await;
    assert!(!a.providers[0].linked && a.providers[0].off);
    let (to, session) = dashboard_sign_in(&s, GhPerson::verified(42, "ana@example.com")).await;
    assert_eq!(
        (to.as_str(), session),
        ("/?signin=turned-off&provider=github", None)
    );

    // turned on again, her next GitHub sign-in links it once more
    let r = call(
        s.addr,
        Method::POST,
        "/v1/account/signin/github",
        Some(&ana),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (to, session) = dashboard_sign_in(&s, GhPerson::verified(42, "ana@example.com")).await;
    assert_eq!((to.as_str(), session.is_some()), ("/", true));
    assert!(account(ana).await.providers[0].linked);
}
