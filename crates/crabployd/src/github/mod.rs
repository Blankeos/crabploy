//! Push to deploy from GitHub, through the server's own GitHub App (ADR 0037).
//!
//! - `crabploy git setup` registers a private GitHub App from a manifest: the server sends the
//!   person to GitHub with a pre-filled form, GitHub sends them back with a one-hour code, and
//!   the server exchanges it for the app's id, private key and webhook secret (sealed with the
//!   master key), then sends the person to install the app on their repositories.
//! - `crabploy git connect <app> --repo owner/name` links an app to a repository and branch.
//! - GitHub delivers `push` and `pull_request` events to `/hooks/github`. Each delivery is
//!   checked (HMAC-SHA256 with the webhook secret, compared in constant time; a delivery id is
//!   accepted once), answered with 202 at once, and the deploy runs in the background: the
//!   server fetches the exact commit with a short-lived installation token, plans it from the
//!   repository's own crabploy.toml, builds it with the usual build path and swaps it in.
//! - It reports back on GitHub: a commit status (pending, success, failure) and, for a pull
//!   request, one comment with the preview's address.

pub mod client;
mod deploy;
pub mod events;
pub mod queue;
pub mod sign;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use crabploy_types::{
    code, ErrorBody, GitConnectRequest, GitConnection, GitStatusResponse, GithubDelivery,
    GithubInfo, GithubRepo, GithubReposResponse, GithubSetupRequest, GithubSetupResponse,
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::LOCATION;
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::accounts::{Identity, PeerIp};
use crate::api::{error_for, json, read_json, ApiBody};
use crate::oidc::html_escape;
use crate::state::State;
use crate::store::{GitConnectionRow, GithubAppRow};
use crate::util::{random_hex, rfc3339};

/// Where GitHub delivers webhooks.
pub const HOOK_PATH: &str = "/hooks/github";
/// The page that sends the manifest to GitHub (`?t=<one-time token>`).
pub const SETUP_PATH: &str = "/github/setup";
/// Where GitHub sends the person back with the code (`redirect_url`).
pub const CALLBACK_PATH: &str = "/github/setup/callback";
/// Where GitHub sends the person after installing the app (`setup_url`).
pub const INSTALLED_PATH: &str = "/github/installed";

/// How long the setup link and its manifest round trip may take (GitHub allows an hour).
const SETUP_SECS: i64 = 30 * 60;
/// Largest delivery accepted. GitHub caps payloads at 25 MB; a push of a huge history is
/// refused rather than read into memory.
const MAX_DELIVERY: usize = 5 * 1024 * 1024;
/// Deliveries with a wrong or missing signature taken from one address in a window.
const MAX_UNSIGNED: u32 = 20;
const UNSIGNED_WINDOW: i64 = 15 * 60;
/// Signed deliveries accepted per minute.
const MAX_DELIVERIES_PER_MIN: u32 = 120;

struct PendingSetup {
    /// The `state` sent to GitHub and expected back with the code.
    state: String,
    org: Option<String>,
    by: String,
    expires_at: i64,
}

/// The GitHub part of the daemon's state.
pub struct Github {
    pub gh: client::Gh,
    /// One-time setup tokens (`?t=`), each with its `state`.
    setups: Mutex<HashMap<String, PendingSetup>>,
    queue: Mutex<queue::Queue<events::Work>>,
    /// (minute, deliveries in it)
    rate: Mutex<(i64, u32)>,
    /// One fetch or checkout at a time per app folder.
    checkouts: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Github {
    pub fn new(api_url: &str) -> Self {
        Self {
            gh: client::Gh::new(api_url),
            setups: Mutex::new(HashMap::new()),
            queue: Mutex::new(queue::Queue::default()),
            rate: Mutex::new((0, 0)),
            checkouts: Mutex::new(HashMap::new()),
        }
    }

    fn checkout_lock(&self, app: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.checkouts
            .lock()
            .expect("lock")
            .entry(app.to_owned())
            .or_default()
            .clone()
    }
}

// ---------------------------------------------------------------------------------------------
// Settings and helpers
// ---------------------------------------------------------------------------------------------

/// The server's public base URL (`https://deploy.example.com`).
pub fn public_base(state: &State) -> String {
    crate::oidc::public_base(state)
}

/// Why GitHub could not deliver to this server or would refuse it, if so: webhooks need an
/// address GitHub can reach, and the app's redirect a real HTTPS domain.
pub fn address_problem(cfg: &crate::config::Config) -> Option<String> {
    let host = cfg.host.trim_end_matches('.');
    if host.parse::<std::net::IpAddr>().is_ok() || host == "localhost" {
        return Some(format!(
            "{host} is an IP address or localhost; a GitHub App needs the server's own domain"
        ));
    }
    if host.ends_with(&format!(".{}", crate::wildcard_dns::PROVIDER)) {
        return Some(format!(
            "{host} is a generated address under {}; a GitHub App needs the server's own domain",
            crate::wildcard_dns::PROVIDER
        ));
    }
    if !cfg.tls {
        return Some(
            "this server runs without HTTPS; GitHub sends webhooks and people back over https"
                .into(),
        );
    }
    None
}

/// The app's name on GitHub: `Crabploy <host>`, at most 34 characters (GitHub's limit). A long
/// host is cut and given a short random suffix so two servers do not collide. GitHub's form
/// lets the person change it if it is taken.
pub fn app_name(host: &str, suffix: &str) -> String {
    let full = format!("Crabploy {host}");
    if full.chars().count() <= 34 {
        return full;
    }
    let keep = 34 - "Crabploy ".len() - 1 - suffix.len();
    let cut: String = host.chars().take(keep).collect();
    format!("Crabploy {}-{suffix}", cut.trim_end_matches(['.', '-']))
}

/// The manifest GitHub registers the app from.
pub fn manifest(base: &str, host: &str, suffix: &str) -> Value {
    json!({
        "name": app_name(host, suffix),
        "url": base,
        "description": format!("Deploys pushes and pull requests with the Crabploy server at {host}."),
        "hook_attributes": { "url": format!("{base}{HOOK_PATH}"), "active": true },
        "redirect_url": format!("{base}{CALLBACK_PATH}"),
        "setup_url": format!("{base}{INSTALLED_PATH}"),
        "setup_on_update": true,
        "public": false,
        "default_permissions": {
            "contents": "read",
            "metadata": "read",
            "pull_requests": "write",
            "statuses": "write"
        },
        "default_events": ["push", "pull_request"]
    })
}

fn info_of(state: &State, a: &GithubAppRow) -> GithubInfo {
    GithubInfo {
        configured: true,
        app_name: a.name.clone(),
        slug: a.slug.clone(),
        owner: a.owner.clone(),
        html_url: a.html_url.clone(),
        install_url: install_url(a),
        webhook_url: format!("{}{HOOK_PATH}", public_base(state)),
    }
}

fn install_url(a: &GithubAppRow) -> String {
    format!("{}/installations/new", a.html_url.trim_end_matches('/'))
}

fn connection_of(c: &GitConnectionRow) -> GitConnection {
    GitConnection {
        app: c.app.clone(),
        repo: c.repo.clone(),
        branch: c.branch.clone(),
        path: c.path.clone(),
        allow_forks: c.allow_forks,
        installation_id: c.installation_id,
        created_by: c.created_by.clone(),
        created_at: rfc3339(c.created_at),
    }
}

fn not_set_up() -> ErrorBody {
    ErrorBody::new(code::NOT_FOUND, "GitHub is not set up on this server")
        .hint("The Owner runs `crabploy git setup` once.")
}

fn internal(e: impl std::fmt::Display) -> Response<ApiBody> {
    error_for(ErrorBody::new(code::INTERNAL, e.to_string()))
}

fn bad(msg: impl Into<String>) -> Response<ApiBody> {
    error_for(ErrorBody::new(code::BAD_REQUEST, msg))
}

fn app_and_jwt(state: &State) -> Result<(GithubAppRow, String), ErrorBody> {
    let a = state
        .store
        .github_app_get()
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?
        .ok_or_else(not_set_up)?;
    let key = sign::AppKey::from_pem(&a.pem).map_err(|m| ErrorBody::new(code::INTERNAL, m))?;
    let jwt = key
        .jwt(&a.client_id, state.now())
        .map_err(|m| ErrorBody::new(code::INTERNAL, m))?;
    Ok((a, jwt))
}

/// The registered app, the accounts it is installed on (asked live from GitHub) and its
/// installation page, for the setup checklist (ADR 0042). `None`: no app registered.
pub async fn installed_on(state: &State) -> Option<(String, Result<Vec<String>, String>, String)> {
    let a = state.store.github_app_get().ok().flatten()?;
    let accounts = match app_and_jwt(state) {
        Ok((_, jwt)) => state
            .github
            .gh
            .installations(&jwt)
            .await
            .map(|i| i.into_iter().map(|(_, login)| login).collect()),
        Err(e) => Err(e.message),
    };
    Some((a.slug.clone(), accounts, install_url(&a)))
}

/// `owner/name`, GitHub's characters only.
pub fn valid_repo(repo: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!(repo.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

/// A folder inside the repository: relative, no `..`, no leading `/`. `.` is the root.
pub fn clean_path(p: &str) -> Result<String, String> {
    let p = p.trim().trim_matches('/');
    if p.is_empty() || p == "." {
        return Ok(".".into());
    }
    if p.split('/')
        .any(|seg| seg.is_empty() || seg == ".." || seg == ".")
        || p.contains('\\')
        || p.len() > 200
    {
        return Err(format!(
            "--path {p:?} must be a folder inside the repository, like apps/web"
        ));
    }
    Ok(p.to_owned())
}

/// A branch name git would accept, kept to what is safe on a command line.
pub fn valid_branch(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 200
        && !b.starts_with(['-', '/', '.'])
        && !b.ends_with(['/', '.'])
        && !b.contains("..")
        && !b.contains("@{")
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'/'))
}

// ---------------------------------------------------------------------------------------------
// The browser pages and the webhook (no token: they are reached by GitHub and by a browser)
// ---------------------------------------------------------------------------------------------

pub fn is_public_path(path: &str) -> bool {
    matches!(
        path,
        HOOK_PATH | SETUP_PATH | CALLBACK_PATH | INSTALLED_PATH
    )
}

pub async fn public(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    match (req.method(), path.as_str()) {
        (&Method::POST, HOOK_PATH) => webhook(state, req).await,
        (&Method::GET, SETUP_PATH) => setup_page(&state, query.as_deref()),
        (&Method::GET, CALLBACK_PATH) => setup_callback(&state, query.as_deref()).await,
        (&Method::GET, INSTALLED_PATH) => installed_page(&state, query.as_deref()),
        _ => error_for(ErrorBody::new(code::BAD_REQUEST, "method not allowed")),
    }
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

fn page(status: StatusCode, title: &str, body: &str) -> Response<ApiBody> {
    crate::oidc::page_for(status, title, body, None)
}

/// `GET /github/setup?t=...`: a button that posts the manifest to GitHub.
fn setup_page(state: &State, query: Option<&str>) -> Response<ApiBody> {
    let t = query_param(query, "t").unwrap_or_default();
    let now = state.now();
    let found = {
        let mut s = state.github.setups.lock().expect("lock");
        s.retain(|_, p| p.expires_at > now);
        s.get(&t).map(|p| (p.state.clone(), p.org.clone()))
    };
    let Some((st, org)) = found else {
        return page(
            StatusCode::NOT_FOUND,
            "Link expired",
            &format!(
                "<h1>This link has expired</h1><p>Run this again for a new one:</p>{}",
                crate::pages::command("crabploy git setup")
            ),
        );
    };
    let web = state.cfg.github_url.trim_end_matches('/');
    let action = match &org {
        Some(o) => format!("{web}/organizations/{o}/settings/apps/new?state={st}"),
        None => format!("{web}/settings/apps/new?state={st}"),
    };
    let m = manifest(&public_base(state), &state.cfg.host, &random_hex(2));
    let owner = match &org {
        Some(o) => format!("the organization <b>{}</b>", html_escape(o)),
        None => "your GitHub account".to_owned(),
    };
    let body = format!(
        "<h1>Connect GitHub</h1>\
<p>This registers a private GitHub App for this server under {owner}. It can read the code of the repositories you pick, and post a status and a comment on commits and pull requests.</p>\
<p class=\"muted\">On GitHub, press <b>Create GitHub App</b>. You come back here, then pick the repositories.</p>\
<form class=\"actions\" method=\"post\" action=\"{}\"><input type=\"hidden\" name=\"manifest\" value=\"{}\">\
<button type=\"submit\">Continue to GitHub</button></form>",
        html_escape(&action),
        html_escape(&m.to_string())
    );
    let origin = url::Url::parse(web)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_else(|_| "'none'".into());
    crate::oidc::page_for(StatusCode::OK, "Connect GitHub", &body, Some(&origin))
}

/// `GET /github/setup/callback?code=...&state=...`: GitHub's way back. Exchange the code,
/// keep the app, send the person to install it.
async fn setup_callback(state: &Arc<State>, query: Option<&str>) -> Response<ApiBody> {
    let code = query_param(query, "code").unwrap_or_default();
    let st = query_param(query, "state").unwrap_or_default();
    let now = state.now();
    let pending = {
        let mut s = state.github.setups.lock().expect("lock");
        s.retain(|_, p| p.expires_at > now);
        let key = s
            .iter()
            .find(|(_, p)| {
                !st.is_empty() && crate::oidc::constant_eq(p.state.as_bytes(), st.as_bytes())
            })
            .map(|(k, _)| k.clone());
        key.and_then(|k| s.remove(&k))
    };
    let Some(p) = pending else {
        return page(
            StatusCode::BAD_REQUEST,
            "Link expired",
            &format!(
                "<h1>This setup has expired or was already used</h1><p>Start again:</p>{}",
                crate::pages::command("crabploy git setup")
            ),
        );
    };
    let ip = PeerIp(None);
    let new = match state.github.gh.convert_manifest(&code).await {
        Ok(a) => a,
        Err(m) => {
            crate::accounts::record(state, None, &ip, "github-setup", "", "failed", &m);
            return page(
                StatusCode::BAD_GATEWAY,
                "GitHub setup failed",
                &format!(
                    "<h1>GitHub setup failed</h1>{}<p class=\"muted\">Start again:</p>{}",
                    crate::pages::message(&m),
                    crate::pages::command("crabploy git setup")
                ),
            );
        }
    };
    if let Err(m) = sign::AppKey::from_pem(&new.pem) {
        return page(
            StatusCode::BAD_GATEWAY,
            "GitHub setup failed",
            &format!("<h1>GitHub setup failed</h1><p>{}</p>", html_escape(&m)),
        );
    }
    let row = GithubAppRow {
        app_id: new.id,
        org: p.org.clone().unwrap_or_default(),
        slug: new.slug,
        name: new.name,
        owner: new.owner,
        html_url: new.html_url,
        client_id: new.client_id,
        client_secret: new.client_secret,
        webhook_secret: new.webhook_secret,
        pem: new.pem,
        created_at: now,
    };
    if let Err(e) = state.store.github_app_set(&row) {
        return internal(e);
    }
    let detail = format!(
        "GitHub App {} ({}) registered under {}{}",
        row.slug,
        row.app_id,
        row.owner,
        p.org
            .map(|o| format!(", organization {o}"))
            .unwrap_or_default()
    );
    state
        .store
        .add_audit(&p.by, None, "github-setup", &row.slug, "ok", &detail, None)
        .ok();
    Response::builder()
        .status(StatusCode::FOUND)
        .header(LOCATION, install_url(&row))
        .header("cache-control", "no-store")
        .body(Full::new(Bytes::new()).boxed())
        .expect("response")
}

/// `GET /github/installed`: GitHub's `setup_url`, after the app was installed or changed.
fn installed_page(state: &State, _query: Option<&str>) -> Response<ApiBody> {
    let host = html_escape(&state.cfg.host);
    page(
        StatusCode::OK,
        "GitHub connected",
        &format!(
            "<h1>GitHub is connected</h1>\
<p>The app can now reach the repositories you picked. Link an app to one of them:</p>\
{}\
<p class=\"muted\">Then every push to its branch deploys to {host}, and every pull request gets a preview. <code>crabploy git repos</code> lists what the app can reach.</p>",
            crate::pages::command("crabploy git connect myapp --repo owner/name")
        ),
    )
}

/// `POST /hooks/github`: one delivery from GitHub.
async fn webhook(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let reply = |status: StatusCode, v: Value| json(status, &v);
    let Some(app) = state.store.github_app_get().ok().flatten() else {
        return reply(
            StatusCode::NOT_FOUND,
            json!({"ok": false, "error": "GitHub is not set up on this server"}),
        );
    };
    let too_many = || {
        reply(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"ok": false, "error": "too many deliveries"}),
        )
    };
    // an address that keeps sending deliveries GitHub did not sign is not read any more; the
    // budget below is for real deliveries only
    let peer = req.extensions().get::<PeerIp>().and_then(|p| p.0.clone());
    let bad_key = format!("hook:{}", peer.as_deref().unwrap_or("?"));
    if state
        .accounts
        .blocked(&bad_key, MAX_UNSIGNED, UNSIGNED_WINDOW, state.now())
    {
        return too_many();
    }
    let header = |n: &str| {
        req.headers()
            .get(n)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let signature = header("x-hub-signature-256");
    let event = header("x-github-event").unwrap_or_default();
    let delivery = header("x-github-delivery").unwrap_or_default();
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body = match Limited::new(req.into_body(), MAX_DELIVERY).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => {
            return reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"ok": false, "error": "delivery too large"}),
            )
        }
    };
    if !sign::webhook_signature_ok(&app.webhook_secret, &body, signature.as_deref()) {
        state.accounts.fail(&bad_key, UNSIGNED_WINDOW, state.now());
        crate::accounts::record(
            &state,
            None,
            &ip,
            "github-webhook",
            &event,
            "denied",
            if signature.is_none() {
                "no signature"
            } else {
                "wrong signature"
            },
        );
        return reply(
            StatusCode::UNAUTHORIZED,
            json!({"ok": false, "error": "the signature does not match"}),
        );
    }
    {
        let minute = state.now() / 60;
        let mut r = state.github.rate.lock().expect("lock");
        if r.0 != minute {
            *r = (minute, 0);
        }
        r.1 += 1;
        if r.1 > MAX_DELIVERIES_PER_MIN {
            return too_many();
        }
    }
    if delivery.is_empty()
        || delivery.len() > 100
        || !delivery
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || event.is_empty()
        || event.len() > 50
    {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": "missing X-GitHub-Event or X-GitHub-Delivery"}),
        );
    }
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return reply(
                StatusCode::BAD_REQUEST,
                json!({"ok": false, "error": "the payload is not JSON"}),
            )
        }
    };
    let repo = payload["repository"]["full_name"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    match state.store.github_delivery_new(&delivery, &event, &repo) {
        Ok(true) => {}
        Ok(false) => {
            return reply(
                StatusCode::CONFLICT,
                json!({"ok": false, "error": "this delivery was already received"}),
            )
        }
        Err(e) => return internal(e),
    }
    let conns: Vec<events::Conn> = state
        .store
        .git_connections_for(&repo)
        .unwrap_or_default()
        .into_iter()
        .map(|c| events::Conn {
            app: c.app,
            repo: c.repo,
            branch: c.branch,
            path: c.path,
            allow_forks: c.allow_forks,
            installation_id: c.installation_id,
        })
        .collect();
    let decision = events::decide(&event, &payload, &conns);
    let (status, outcome, v) = match decision {
        events::Decision::Pong => (
            StatusCode::OK,
            "pong".to_owned(),
            json!({"ok": true, "pong": true}),
        ),
        events::Decision::Ignore(why) => (
            StatusCode::ACCEPTED,
            format!("ignored: {why}"),
            json!({"ok": true, "ignored": why}),
        ),
        events::Decision::Work(work) => {
            let lines: Vec<String> = work.iter().map(|w| w.describe()).collect();
            for w in work {
                let (action, detail) = match &w {
                    events::Work::Deploy { commit, target, .. } => (
                        "deploy",
                        format!(
                            "triggered by GitHub {} {} by {}{}",
                            if commit.trigger == "push" {
                                "push"
                            } else {
                                "pull request"
                            },
                            commit.short_sha(),
                            commit.author,
                            target
                                .label()
                                .map(|l| format!(" (preview {l})"))
                                .unwrap_or_default()
                        ),
                    ),
                    events::Work::RemovePreview { pr, sender, .. } => (
                        "destroy",
                        format!("pull request #{pr} closed on GitHub by {sender}"),
                    ),
                };
                crate::accounts::record(&state, None, &ip, action, &w.conn().app, "ok", &detail);
                enqueue(&state, w);
            }
            (
                StatusCode::ACCEPTED,
                lines.join("; "),
                json!({"ok": true, "accepted": lines}),
            )
        }
    };
    let _ = state.store.github_delivery_outcome(&delivery, &outcome);
    reply(status, v)
}

/// Queue work for its app and environment; start a worker when none runs.
fn enqueue(state: &Arc<State>, work: events::Work) {
    let key = work.key();
    let first = {
        let mut q = state.github.queue.lock().expect("lock");
        match q.offer(&key, work) {
            queue::Offered::Start(w) => Some(w),
            queue::Offered::Queued { replaced } => {
                if let Some(old) = replaced {
                    let detail = match &old {
                        events::Work::Deploy { commit, .. } => format!(
                            "{} skipped: a newer one arrived before it started",
                            commit.short_sha()
                        ),
                        events::Work::RemovePreview { .. } => "superseded".into(),
                    };
                    crate::accounts::record(
                        state,
                        None,
                        &PeerIp(None),
                        "deploy",
                        &old.conn().app,
                        "superseded",
                        &detail,
                    );
                }
                None
            }
        }
    };
    if let Some(first) = first {
        let state = state.clone();
        tokio::spawn(async move {
            deploy::run(&state, first).await;
            loop {
                let next = state.github.queue.lock().expect("lock").next(&key);
                match next {
                    Some(w) => deploy::run(&state, w).await,
                    None => break,
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------------------------
// The API (`crabploy git ...`, the dashboard)
// ---------------------------------------------------------------------------------------------

/// `GET /v1/github`
pub fn info(state: &State) -> Response<ApiBody> {
    match state.store.github_app_get() {
        Ok(Some(a)) => json(StatusCode::OK, &info_of(state, &a)),
        Ok(None) => json(StatusCode::OK, &GithubInfo::default()),
        Err(e) => internal(e),
    }
}

/// `POST /v1/github/setup`: a one-time link that registers the app.
pub async fn setup_start(
    state: Arc<State>,
    who: &Identity,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: GithubSetupRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Ok(Some(a)) = state.store.github_app_get() {
        return error_for(
            ErrorBody::new(
                code::CONFLICT,
                format!(
                    "GitHub is already set up: the app {} under {}",
                    a.slug, a.owner
                ),
            )
            .hint("To start over: `crabploy git setup --remove`, then delete the app on GitHub."),
        );
    }
    if let Some(m) = address_problem(&state.cfg) {
        if !body.force {
            return error_for(ErrorBody::new(code::BAD_REQUEST, m).hint(
                "Give the server its own domain with HTTPS (see the docs on domains), or pass --force if GitHub can reach it anyway.",
            ));
        }
    }
    if let Some(o) = &body.org {
        if !valid_repo(&format!("{o}/x")) {
            return bad(format!("{o:?} is not a GitHub organization name"));
        }
    }
    let t = random_hex(16);
    let st = random_hex(16);
    state.github.setups.lock().expect("lock").insert(
        t.clone(),
        PendingSetup {
            state: st,
            org: body.org,
            by: who.username.clone(),
            expires_at: state.now() + SETUP_SECS,
        },
    );
    json(
        StatusCode::OK,
        &GithubSetupResponse {
            url: format!("{}{SETUP_PATH}?t={t}", public_base(&state)),
            expires_in: SETUP_SECS as u64,
        },
    )
}

/// `DELETE /v1/github/setup`: forget the app and its secrets.
pub fn setup_remove(state: &State, who: &Identity, ip: &PeerIp) -> Response<ApiBody> {
    let a = match state.store.github_app_get() {
        Ok(Some(a)) => a,
        Ok(None) => return error_for(not_set_up()),
        Err(e) => return internal(e),
    };
    if let Err(e) = state.store.github_app_remove() {
        return internal(e);
    }
    crate::accounts::record(
        state,
        Some(who),
        ip,
        "github-remove",
        &a.slug,
        "ok",
        "the GitHub App's credentials were deleted from the server",
    );
    // the app's own settings page on GitHub, where it is deleted
    let web = state.cfg.github_url.trim_end_matches('/');
    let settings = if a.org.is_empty() {
        format!("{web}/settings/apps/{}/advanced", a.slug)
    } else {
        format!(
            "{web}/organizations/{}/settings/apps/{}/advanced",
            a.org, a.slug
        )
    };
    json(
        StatusCode::OK,
        &json!({"ok": true, "app": a.slug, "owner": a.owner, "delete_on_github": settings}),
    )
}

/// `GET /v1/github/repos`: what the app can reach, asked live from GitHub.
pub async fn repos(state: &State) -> Response<ApiBody> {
    let (a, jwt) = match app_and_jwt(state) {
        Ok(x) => x,
        Err(e) => return error_for(e),
    };
    let gh = &state.github.gh;
    let installs = match gh.installations(&jwt).await {
        Ok(i) => i,
        Err(m) => return error_for(ErrorBody::new(code::UPSTREAM, m)),
    };
    let conns = state.store.git_connections().unwrap_or_default();
    let mut repos = Vec::new();
    for (id, _) in installs {
        let token = match gh.installation_token(&jwt, id).await {
            Ok(t) => t,
            Err(m) => return error_for(ErrorBody::new(code::UPSTREAM, m)),
        };
        match gh.installation_repos(&token).await {
            Ok(list) => {
                for (full_name, private, default_branch) in list {
                    let connected_apps = conns
                        .iter()
                        .filter(|c| c.repo.eq_ignore_ascii_case(&full_name))
                        .map(|c| c.app.clone())
                        .collect();
                    repos.push(GithubRepo {
                        full_name,
                        private,
                        default_branch,
                        installation_id: id,
                        connected_apps,
                    });
                }
            }
            Err(m) => return error_for(ErrorBody::new(code::UPSTREAM, m)),
        }
    }
    repos.sort_by_key(|x| x.full_name.to_lowercase());
    json(
        StatusCode::OK,
        &GithubReposResponse {
            repos,
            install_url: install_url(&a),
        },
    )
}

/// `PUT /v1/apps/{app}/git`: link an app to a repository, after checking that the app can
/// reach it, that the branch exists, and that the crabploy.toml at its head names this app and
/// has something to build.
pub async fn connect(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    app: &str,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: GitConnectRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(m) = crabploy_types::validate_app_name(app) {
        return bad(m);
    }
    let repo = body.repo.trim().trim_end_matches(".git").to_owned();
    if !valid_repo(&repo) {
        return bad(format!("--repo {repo:?} must be owner/name"));
    }
    let path = match clean_path(body.path.as_deref().unwrap_or(".")) {
        Ok(p) => p,
        Err(m) => return bad(m),
    };
    let (a, jwt) = match app_and_jwt(&state) {
        Ok(x) => x,
        Err(e) => return error_for(e),
    };
    let gh = &state.github.gh;
    let installation = match gh.repo_installation(&jwt, &repo).await {
        Ok(Some(i)) => i,
        Ok(None) => {
            return error_for(
                ErrorBody::new(
                    code::NOT_FOUND,
                    format!("the GitHub App {} cannot reach {repo}", a.slug),
                )
                .hint(format!(
                "Install it on that repository: {} (choose the repository), then run this again.",
                install_url(&a)
            )),
            )
        }
        Err(m) => return error_for(ErrorBody::new(code::UPSTREAM, m)),
    };
    let token = match gh.installation_token(&jwt, installation).await {
        Ok(t) => t,
        Err(m) => return error_for(ErrorBody::new(code::UPSTREAM, m)),
    };
    let branch = match body.branch.filter(|b| !b.trim().is_empty()) {
        Some(b) => b.trim().to_owned(),
        None => match gh.default_branch(&token, &repo).await {
            Ok(b) => b,
            Err(m) => return error_for(ErrorBody::new(code::UPSTREAM, m)),
        },
    };
    if !valid_branch(&branch) {
        return bad(format!("--branch {branch:?} is not a branch name"));
    }
    let head = match gh.branch_head(&token, &repo, &branch).await {
        Ok(h) => h,
        Err(m) => return bad(m),
    };
    let row = GitConnectionRow {
        app: app.to_owned(),
        repo: repo.clone(),
        branch,
        path,
        allow_forks: body.allow_forks,
        installation_id: installation,
        created_by: who.username.clone(),
        created_at: state.now(),
    };
    // read the file at the branch head, the way a push would
    let (services, dns_hint) = match deploy::check(&state, &row, &token, &head).await {
        Ok(s) => s,
        Err(m) => return bad(m),
    };
    if let Err(e) = state.store.git_connect(&row) {
        return internal(e);
    }
    crate::accounts::record(
        &state,
        Some(who),
        ip,
        "git-connect",
        app,
        "ok",
        &format!(
            "{repo} @ {}{}{}",
            row.branch,
            if row.path == "." {
                String::new()
            } else {
                format!(", path {}", row.path)
            },
            if row.allow_forks {
                ", previews of forks allowed"
            } else {
                ""
            }
        ),
    );
    json(
        StatusCode::OK,
        &crabploy_types::GitConnectResponse {
            connection: connection_of(&row),
            head,
            services,
            dns_hint,
        },
    )
}

/// `GET /v1/apps/{app}/git`: the link and the last deliveries for its repository (read-only,
/// for `crabploy git status` and the dashboard).
pub fn status(state: &State, app: &str) -> Response<ApiBody> {
    let conn = match state.store.git_connection(app) {
        Ok(c) => c,
        Err(e) => return internal(e),
    };
    let deliveries = match &conn {
        Some(c) => state
            .store
            .github_deliveries(&c.repo, 20)
            .unwrap_or_default()
            .into_iter()
            .map(|d| GithubDelivery {
                id: d.id,
                event: d.event,
                received_at: rfc3339(d.received_at),
                repo: d.repo,
                outcome: d.outcome,
            })
            .collect(),
        None => Vec::new(),
    };
    json(
        StatusCode::OK,
        &GitStatusResponse {
            connection: conn.as_ref().map(connection_of),
            deliveries,
        },
    )
}

/// `DELETE /v1/apps/{app}/git`
pub fn disconnect(state: &State, who: &Identity, ip: &PeerIp, app: &str) -> Response<ApiBody> {
    match state.store.git_disconnect(app) {
        Ok(true) => {
            crate::accounts::record(state, Some(who), ip, "git-disconnect", app, "ok", "");
            json(StatusCode::OK, &json!({"ok": true, "app": app}))
        }
        Ok(false) => error_for(ErrorBody::new(
            code::NOT_FOUND,
            format!("{app} is not connected to GitHub"),
        )),
        Err(e) => internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_asks_for_little_and_points_back_at_this_server() {
        let m = manifest("https://deploy.example.com", "deploy.example.com", "ab12");
        assert_eq!(m["name"], "Crabploy deploy.example.com");
        assert_eq!(m["public"], false);
        assert_eq!(
            m["hook_attributes"]["url"],
            "https://deploy.example.com/hooks/github"
        );
        assert_eq!(
            m["redirect_url"],
            "https://deploy.example.com/github/setup/callback"
        );
        assert_eq!(
            m["setup_url"],
            "https://deploy.example.com/github/installed"
        );
        assert_eq!(
            m["default_permissions"],
            json!({"contents": "read", "metadata": "read", "pull_requests": "write", "statuses": "write"}),
            "read the code; write only statuses and the pull request comment"
        );
        assert_eq!(m["default_events"], json!(["push", "pull_request"]));
    }

    #[test]
    fn a_long_host_still_gives_a_name_github_accepts() {
        let n = app_name("deploy.a-really-long-company-name.example.com", "ab12");
        assert!(n.chars().count() <= 34, "{n}");
        assert!(
            n.starts_with("Crabploy deploy.") && n.ends_with("-ab12"),
            "{n}"
        );
    }

    #[test]
    fn repos_paths_and_branches_are_checked_before_they_reach_git() {
        assert!(valid_repo("acme/shop") && valid_repo("a-b/c_d.e"));
        for bad in [
            "acme",
            "acme/",
            "/shop",
            "a/b/c",
            "acme/sh op",
            "acme/.git",
            "-x/y;rm",
        ] {
            assert!(!valid_repo(bad), "{bad}");
        }
        assert_eq!(clean_path("").unwrap(), ".");
        assert_eq!(clean_path("/apps/web/").unwrap(), "apps/web");
        for bad in ["../x", "apps/../..", "a//b", "a\\b"] {
            assert!(clean_path(bad).is_err(), "{bad}");
        }
        assert!(valid_branch("main") && valid_branch("feature/new-cart") && valid_branch("v1.2"));
        for bad in ["-x", "--upload-pack=sh", "a..b", "a b", "@{1}", "x/", ".x"] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn only_a_real_https_domain_can_take_a_github_app_without_force() {
        let cfg = |host: &str, tls: bool| -> crate::config::Config {
            toml::from_str(&format!(
                "host = \"{host}\"\ntls = {tls}\nbootstrap_key_hash = \"x\"\n"
            ))
            .unwrap()
        };
        assert!(address_problem(&cfg("deploy.example.com", true)).is_none());
        assert!(address_problem(&cfg("203.0.113.7", true)).is_some());
        assert!(address_problem(&cfg(
            &format!("1-2-3-4.{}", crate::wildcard_dns::PROVIDER),
            true
        ))
        .is_some());
        assert!(address_problem(&cfg("deploy.example.com", false)).is_some());
    }
}
