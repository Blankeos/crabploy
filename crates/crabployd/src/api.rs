//! The daemon's HTTP API (spec 1.8): JSON over HTTP on a loopback port. The proxy forwards the
//! API hostname to it, so from outside it is HTTPS on the API host only.

use std::convert::Infallible;
use std::sync::Arc;

use bytes::Bytes;
use crabploy_types::{code, Action, ErrorBody, ErrorResponse, HealthResponse};
use http_body_util::{combinators::BoxBody, BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{de::DeserializeOwned, Serialize};
use tokio::net::TcpListener;

use crate::accounts::{self, PeerIp};
use crate::envs;
use crate::state::State;

pub type ApiBody = BoxBody<Bytes, Infallible>;

/// Request bodies are small JSON documents.
const MAX_BODY: usize = 1024 * 1024;

pub fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<ApiBody> {
    let body = serde_json::to_vec(value).expect("serializable response");
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body)).boxed())
        .expect("response")
}

pub fn error(status: StatusCode, err: ErrorBody) -> Response<ApiBody> {
    json(status, &ErrorResponse::new(err))
}

/// The HTTP status for an error code.
pub fn status_for(code_str: &str) -> StatusCode {
    match code_str {
        code::UNAUTHORIZED => StatusCode::UNAUTHORIZED,
        code::FORBIDDEN | code::PROTECTED => StatusCode::FORBIDDEN,
        code::NOT_FOUND | code::NO_PREVIOUS => StatusCode::NOT_FOUND,
        code::BAD_REQUEST => StatusCode::BAD_REQUEST,
        code::CONFLICT | code::ALREADY_EXISTS | code::STATE_CONFLICT => StatusCode::CONFLICT,
        code::RATE_LIMITED => StatusCode::TOO_MANY_REQUESTS,
        code::DOCKER_UNAVAILABLE | code::UPGRADING => StatusCode::SERVICE_UNAVAILABLE,
        code::UPSTREAM => StatusCode::BAD_GATEWAY,
        // A rejected deploy is not a server fault: the request was valid, the new version was bad.
        code::TOO_LARGE => StatusCode::PAYLOAD_TOO_LARGE,
        code::PULL_FAILED | code::HEALTH_CHECK_FAILED | code::START_FAILED | code::BUILD_FAILED => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub fn error_for(err: ErrorBody) -> Response<ApiBody> {
    error(status_for(&err.code), err)
}

pub async fn read_json<T: DeserializeOwned>(
    req: Request<Incoming>,
) -> Result<T, Response<ApiBody>> {
    let bytes = Limited::new(req.into_body(), MAX_BODY)
        .collect()
        .await
        .map_err(|_| {
            error_for(ErrorBody::new(
                code::BAD_REQUEST,
                "request body too large or unreadable",
            ))
        })?
        .to_bytes();
    serde_json::from_slice(&bytes).map_err(|e| {
        error_for(ErrorBody::new(
            code::BAD_REQUEST,
            format!("invalid JSON body: {e}"),
        ))
    })
}

/// Which route a request is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Health,
    Status,
    Deploys {
        app: String,
    },
    Deploy {
        app: String,
    },
    Rollback {
        app: String,
    },
    Restart {
        app: String,
    },
    Redeploy {
        app: String,
    },
    EnvList {
        app: String,
    },
    EnvChange {
        app: String,
    },
    EnvOne {
        app: String,
        key: String,
    },
    Context {
        app: String,
        id: String,
    },
    BuildPlatform,
    Logs {
        app: String,
    },
    Destroy {
        app: String,
    },
    /// Keep a preview longer.
    /// The app's preview addresses, read live from DNS (ADR 0041).
    PreviewDns {
        app: String,
    },
    Extend {
        app: String,
    },
    /// The app's preview bypass secret, for automation (ADR 0043).
    PreviewBypass {
        app: String,
    },
    Cleanup,
    Login,
    /// The dashboard's cookie login and sign-out (ADR 0035).
    SessionLogin,
    SessionLogout,
    LoginDevice,
    LoginDevicePoll,
    /// How people can sign in here (no token).
    AuthMethods,
    /// The last 24 hours of CPU and memory (ADR 0035, v3).
    Metrics,
    Logout,
    WhoAmI,
    /// Your own account page (ADR 0040).
    Account,
    /// Email (ADR 0042): send yourself a "verify your email" link, your alerts on or off, and
    /// the open pages for "forgot password", a reset or invitation link, and a verify link.
    AccountVerify,
    AccountAlerts,
    PasswordForgot,
    PasswordReset,
    EmailVerify,
    /// Turn a sign-in provider on (POST) or off (DELETE) for your own account.
    AccountSignin {
        provider: String,
    },
    Users,
    UserOne {
        name: String,
    },
    UserPassword {
        name: String,
    },
    UserRole {
        name: String,
    },
    UserEmail {
        name: String,
    },
    OwnerTransfer,
    Keys,
    KeyOne {
        id: String,
    },
    KeyRoll {
        id: String,
    },
    KeysRevoke,
    Sessions,
    SessionOne {
        id: String,
    },
    UserSessions {
        name: String,
    },
    Audit,
    BackupsList,
    BackupsConfig,
    BackupsRun,
    BackupsVerify,
    Restore,
    Job {
        id: String,
    },
    ServerVersion,
    ServerUpgrade,
    ServerUpgradeStatus,
    ServerSetup,
    /// The clean-up (ADR 0047): its state (GET), run it (POST), the daily run (PUT).
    ServerClean,
    ServerCleanPlan,
    GithubToken,
    Github,
    GithubSetup,
    GithubRepos,
    AppGit {
        app: String,
    },
    NotFound,
    MethodNotAllowed,
}

/// An account in a path (`/v1/users/ana%40example.com/role`): percent-decoded, and keyed as the
/// store keys it (ADR 0038). Something that does not decode is kept as it is: no account has it.
fn account_segment(seg: &str) -> String {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    crabploy_types::account_key(&String::from_utf8(out).unwrap_or_else(|_| seg.to_owned()))
}

pub fn route(method: &Method, path: &str) -> Route {
    let Some(rest) = path.strip_prefix("/v1/") else {
        return Route::NotFound;
    };
    let seg: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    match (seg.as_slice(), method) {
        (["health"], &Method::GET) => Route::Health,
        (["status"], &Method::GET) => Route::Status,
        (["apps", app, "deploys"], &Method::GET) => Route::Deploys {
            app: app.to_string(),
        },
        (["apps", app, "deploys"], &Method::POST) => Route::Deploy {
            app: app.to_string(),
        },
        (["apps", app, "rollback"], &Method::POST) => Route::Rollback {
            app: app.to_string(),
        },
        (["apps", app, "redeploy"], &Method::POST) => Route::Redeploy {
            app: app.to_string(),
        },
        (["apps", app, "restart"], &Method::POST) => Route::Restart {
            app: app.to_string(),
        },
        (["apps", app, "envs"], &Method::GET) => Route::EnvList {
            app: app.to_string(),
        },
        (["apps", app, "envs"], &Method::PUT) => Route::EnvChange {
            app: app.to_string(),
        },
        (["apps", app, "envs", key], &Method::GET) => Route::EnvOne {
            app: app.to_string(),
            key: key.to_string(),
        },
        (["build", "platform"], &Method::GET) => Route::BuildPlatform,
        (["apps", app, "context", id], &Method::PUT) => Route::Context {
            app: app.to_string(),
            id: id.to_string(),
        },
        (["apps", app, "logs"], &Method::GET) => Route::Logs {
            app: app.to_string(),
        },
        (["apps", app], &Method::DELETE) => Route::Destroy {
            app: app.to_string(),
        },
        (["apps", app, "preview-dns"], &Method::GET) => Route::PreviewDns {
            app: app.to_string(),
        },
        (["apps", app, "extend"], &Method::POST) => Route::Extend {
            app: app.to_string(),
        },
        (["apps", app, "preview-bypass"], &Method::POST) => Route::PreviewBypass {
            app: app.to_string(),
        },
        (["cleanup"], &Method::POST) => Route::Cleanup,
        (["login"], &Method::POST) => Route::Login,
        (["login", "device"], &Method::POST) => Route::LoginDevice,
        (["login", "device", "poll"], &Method::POST) => Route::LoginDevicePoll,
        (["auth", "methods"], &Method::GET) => Route::AuthMethods,
        (["metrics"], &Method::GET) => Route::Metrics,
        (["logout"], &Method::POST) => Route::Logout,
        (["whoami"] | ["me"], &Method::GET) => Route::WhoAmI,
        (["account"], &Method::GET) => Route::Account,
        (["account", "verify"], &Method::POST) => Route::AccountVerify,
        (["account", "alerts"], &Method::PUT) => Route::AccountAlerts,
        (["password", "forgot"], &Method::POST) => Route::PasswordForgot,
        (["password", "reset"], &Method::POST) => Route::PasswordReset,
        (["email", "verify"], &Method::POST) => Route::EmailVerify,
        (["account", "signin", p], &Method::POST | &Method::DELETE) => Route::AccountSignin {
            provider: p.to_string(),
        },
        (["session"], &Method::POST) => Route::SessionLogin,
        (["session"], &Method::DELETE) => Route::SessionLogout,
        (["users"], &Method::GET | &Method::POST) => Route::Users,
        (["users", name], &Method::DELETE) => Route::UserOne {
            name: account_segment(name),
        },
        (["users", name, "password"], &Method::PUT) => Route::UserPassword {
            name: account_segment(name),
        },
        (["users", name, "role"], &Method::PUT) => Route::UserRole {
            name: account_segment(name),
        },
        (["users", name, "email"], &Method::PUT) => Route::UserEmail {
            name: account_segment(name),
        },
        (["owner", "transfer"], &Method::POST) => Route::OwnerTransfer,
        (["keys"], &Method::GET | &Method::POST) => Route::Keys,
        (["keys", "revoke"], &Method::POST) => Route::KeysRevoke,
        (["keys", id], &Method::DELETE) => Route::KeyOne { id: id.to_string() },
        (["keys", id, "roll"], &Method::POST) => Route::KeyRoll { id: id.to_string() },
        (["sessions"], &Method::GET) => Route::Sessions,
        (["sessions", id], &Method::DELETE) => Route::SessionOne { id: id.to_string() },
        (["users", name, "sessions"], &Method::DELETE) => Route::UserSessions {
            name: account_segment(name),
        },
        (["audit"], &Method::GET) => Route::Audit,
        (["backups"], &Method::GET) => Route::BackupsList,
        (["backups", "config"], &Method::PUT) => Route::BackupsConfig,
        (["backups", "run"], &Method::POST) => Route::BackupsRun,
        (["backups", "verify"], &Method::POST) => Route::BackupsVerify,
        (["restore"], &Method::POST) => Route::Restore,
        (["jobs", id], &Method::GET) => Route::Job { id: id.to_string() },
        (["server", "version"], &Method::GET) => Route::ServerVersion,
        (["server", "upgrade"], &Method::POST) => Route::ServerUpgrade,
        (["server", "upgrade"], &Method::GET) => Route::ServerUpgradeStatus,
        (["server", "setup"], &Method::GET) => Route::ServerSetup,
        (["server", "clean"], &Method::GET | &Method::POST | &Method::PUT) => Route::ServerClean,
        (["server", "clean", "plan"], &Method::GET) => Route::ServerCleanPlan,
        (["server", "github-token"], &Method::PUT | &Method::DELETE) => Route::GithubToken,
        (["github"], &Method::GET) => Route::Github,
        (["github", "setup"], &Method::POST | &Method::DELETE) => Route::GithubSetup,
        (["github", "repos"], &Method::GET) => Route::GithubRepos,
        (["apps", app, "git"], &Method::GET | &Method::PUT | &Method::DELETE) => Route::AppGit {
            app: app.to_string(),
        },
        (
            ["health"]
            | ["status"]
            | ["cleanup"]
            | ["login"]
            | ["login", "device"]
            | ["login", "device", "poll"]
            | ["logout"]
            | ["whoami"]
            | ["users"]
            | ["keys"]
            | ["sessions"]
            | ["keys", "revoke"]
            | ["audit"]
            | ["backups"]
            | ["backups", "config" | "run" | "verify"]
            | ["owner", "transfer"]
            | ["restore"]
            | ["server", "version" | "upgrade" | "github-token" | "setup" | "clean"]
            | ["server", "clean", "plan"]
            | ["build", "platform"],
            _,
        )
        | (["jobs", _], _)
        | (["github"] | ["github", "setup" | "repos"], _)
        | (["apps", _, "git"], _)
        | (["apps", _, "deploys" | "rollback" | "logs"], _)
        | (["apps", _, "context", _], _)
        | (["apps", _, "restart" | "redeploy" | "envs" | "extend" | "preview-dns"], _)
        | (["session" | "me" | "account"], _)
        | (["account", "signin", _], _)
        | (["account", "verify" | "alerts"], _)
        | (["password", "forgot" | "reset"], _)
        | (["email", "verify"], _)
        | (["auth", "methods"], _)
        | (["metrics"], _)
        | (["apps", _, "envs", _], _)
        | (["apps", _], _)
        | (
            ["users", _]
            | ["keys", _]
            | ["sessions", _]
            | ["keys", _, "roll"]
            | ["users", _, "password" | "sessions" | "role" | "email"],
            _,
        ) => Route::MethodNotAllowed,
        _ => Route::NotFound,
    }
}

/// What a route needs, from the one permission table (`crabploy_types::Action`). `None` means
/// any signed-in account: those handlers check ownership themselves (your own sessions, your own
/// password), with the same table.
fn action_for(route: &Route) -> Option<Action> {
    match route {
        Route::Status
        | Route::Deploys { .. }
        | Route::PreviewDns { .. }
        | Route::ServerVersion
        | Route::Metrics => Some(Action::Status),
        Route::ServerUpgrade | Route::ServerUpgradeStatus | Route::GithubToken => {
            Some(Action::ServerAdmin)
        }
        Route::Deploy { .. } | Route::Context { .. } | Route::BuildPlatform => Some(Action::Deploy),
        Route::Rollback { .. } => Some(Action::Rollback),
        Route::Restart { .. } | Route::Redeploy { .. } => Some(Action::Deploy),
        // names and scope for everyone; the handler asks for more when values are requested
        Route::EnvList { .. } => Some(Action::EnvNames),
        Route::EnvChange { .. } => Some(Action::EnvEdit),
        Route::EnvOne { .. } => Some(Action::EnvRead),
        Route::Logs { .. } => Some(Action::Logs),
        Route::Cleanup | Route::Extend { .. } | Route::PreviewBypass { .. } => {
            Some(Action::Previews)
        }
        Route::Destroy { .. } => Some(Action::DestroyApp),
        Route::Users | Route::UserOne { .. } => Some(Action::ManageDevelopers),
        Route::UserRole { .. } | Route::OwnerTransfer => Some(Action::ManageAdmins),
        Route::Keys | Route::KeyOne { .. } | Route::KeyRoll { .. } | Route::KeysRevoke => {
            Some(Action::ManageKeys)
        }
        Route::Audit => Some(Action::ReadAudit),
        Route::BackupsList
        | Route::BackupsConfig
        | Route::BackupsRun
        | Route::BackupsVerify
        | Route::Restore
        | Route::Job { .. }
        | Route::GithubSetup => Some(Action::ServerAdmin),
        Route::Github => Some(Action::Status),
        Route::ServerSetup => Some(Action::ServerSetup),
        Route::ServerClean | Route::ServerCleanPlan => Some(Action::CleanServer),
        Route::GithubRepos => Some(Action::GitConnect),
        // reading the link is for everyone; the handler asks for more to change it
        Route::AppGit { .. } => Some(Action::Status),
        Route::Health
        | Route::Login
        | Route::LoginDevice
        | Route::LoginDevicePoll
        | Route::AuthMethods
        | Route::UserEmail { .. }
        | Route::Logout
        | Route::SessionLogin
        | Route::SessionLogout
        | Route::WhoAmI
        | Route::Account
        | Route::AccountSignin { .. }
        | Route::AccountVerify
        | Route::AccountAlerts
        | Route::PasswordForgot
        | Route::PasswordReset
        | Route::EmailVerify
        | Route::UserPassword { .. }
        | Route::Sessions
        | Route::SessionOne { .. }
        | Route::UserSessions { .. }
        | Route::NotFound
        | Route::MethodNotAllowed => None,
    }
}

/// The audit action and target for the routes whose handlers do not write their own record.
fn audit_action(route: &Route) -> Option<(&'static str, String)> {
    match route {
        Route::Deploy { app } => Some(("deploy", app.clone())),
        Route::Rollback { app } => Some(("rollback", app.clone())),
        Route::Restart { app } => Some(("restart", app.clone())),
        Route::Redeploy { app } => Some(("redeploy", app.clone())),
        Route::Destroy { app } => Some(("destroy", app.clone())),
        Route::BackupsRun => Some(("backup-run", String::new())),
        Route::BackupsVerify => Some(("backup-verify", String::new())),
        Route::Restore => Some(("restore", String::new())),
        Route::ServerUpgrade => Some(("upgrade-request", "server".into())),
        Route::GithubToken => Some(("github-token", "server".into())),
        _ => None,
    }
}

fn result_for(status: StatusCode) -> &'static str {
    match status.as_u16() {
        200..=299 => "ok",
        401 | 403 => "denied",
        _ => "failed",
    }
}

pub async fn handle(state: Arc<State>, mut req: Request<Incoming>) -> Response<ApiBody> {
    // the Google sign-in pages (ADR 0032): HTML for a browser, no token
    if crate::oidc::is_web_path(req.uri().path()) {
        return crate::oidc::web(state, req).await;
    }
    // GitHub's webhook and the GitHub App setup pages (ADR 0037): signed by GitHub, or a
    // browser holding a one-time link. Checked before the dashboard, which serves everything
    // else outside `/v1/`.
    if crate::github::is_public_path(req.uri().path()) {
        return crate::github::public(state, req).await;
    }
    // The stop between a preview and its sign-in (ADR 0043).
    if crate::preview_gate::is_web_path(req.uri().path()) {
        return crate::preview_gate::web(state, req).await;
    }
    // Everything outside `/v1/` on the API host is the dashboard (ADR 0035), when it is on.
    if let Some(page) = crate::ui::serve(&state, req.method(), req.uri().path(), req.headers()) {
        return page;
    }
    let route_ = route(req.method(), req.uri().path());
    match route_ {
        Route::Health => {
            return json(
                StatusCode::OK,
                &HealthResponse {
                    ok: true,
                    version: env!("CARGO_PKG_VERSION").into(),
                },
            )
        }
        Route::NotFound => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, "no such route"),
            )
        }
        // The one route that works without a token: it is how you get one.
        Route::Login => return accounts::login(state, req).await,
        Route::LoginDevice => return crate::oidc::device_start(state, req).await,
        Route::LoginDevicePoll => return crate::oidc::device_poll(state, req).await,
        Route::AuthMethods => {
            let on = crate::oidc::configured(&state);
            return json(
                StatusCode::OK,
                &crabploy_types::AuthMethods {
                    ok: true,
                    password: true,
                    google: on.contains(&crate::oidc::Kind::Google),
                    github: on.contains(&crate::oidc::Kind::Github),
                    email: crate::notify::email_on(&state),
                },
            );
        }
        // the links people get by email (ADR 0042): open, like the sign-in itself
        Route::PasswordForgot => return accounts::forgot_password(state, req).await,
        Route::PasswordReset => return accounts::reset_password(state, req).await,
        Route::EmailVerify => return accounts::verify_email(state, req).await,
        Route::SessionLogin => return crate::ui::login(state, req).await,
        _ => {}
    }
    // Everything else needs a valid token. Check it before even saying "wrong method".
    // The CLI and CI send a bearer token; the dashboard's browser sends its session cookie
    // instead (ADR 0035), and a cookie request that changes anything must come from this host's
    // own pages.
    let header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let cookie = if header.is_none() {
        crate::ui::cookie_token(req.headers())
    } else {
        None
    };
    let header = header.or_else(|| cookie.as_ref().map(|t| format!("Bearer {t}")));
    let who = match accounts::authenticate(&state, header.as_deref()) {
        Ok(w) => w,
        Err(e) => return error(StatusCode::UNAUTHORIZED, e),
    };
    if cookie.is_some() {
        if let Some(why) = crate::ui::cross_site(state.cfg.tls, req.method(), req.headers()) {
            return crate::ui::forbidden(why);
        }
    }
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    if matches!(route_, Route::MethodNotAllowed) {
        return error(
            StatusCode::METHOD_NOT_ALLOWED,
            ErrorBody::new(code::BAD_REQUEST, "method not allowed"),
        );
    }
    // Developers may destroy previews (CI closing a pull request) but never a real app (ADR 0005).
    let destroys_preview = matches!(
        &route_,
        Route::Destroy { app } if state
            .store
            .get_app(app)
            .ok()
            .flatten()
            .is_some_and(|row| !row.spec.preview.is_empty())
    );
    let needed = if destroys_preview {
        Some(Action::Previews)
    } else {
        action_for(&route_)
    };
    if let Some(action) = needed {
        if !crabploy_types::can(who.role, action) {
            let name = audit_action(&route_)
                .map(|(a, t)| (a.to_owned(), t))
                .unwrap_or_else(|| (format!("{route_:?}").to_lowercase(), String::new()));
            return refuse(&state, &who, &ip, &name.0, &name.1, action);
        }
    }
    req.extensions_mut().insert(who.clone());
    let query = req.uri().query().map(str::to_owned);
    // While the server is being upgraded, nothing new is started (ADR 0036).
    if matches!(
        route_,
        Route::Deploy { .. }
            | Route::Rollback { .. }
            | Route::Redeploy { .. }
            | Route::Restart { .. }
            | Route::Context { .. }
            | Route::Destroy { .. }
            | Route::BackupsRun
            | Route::Restore
    ) && crate::upgrade::in_progress(&state.cfg.data_dir)
    {
        return error_for(
            ErrorBody::new(code::UPGRADING, "the server is being upgraded")
                .hint("Try again in a minute: `crabploy server version` shows when it is done."),
        );
    }
    let resp = match &route_ {
        Route::Logout => accounts::logout(&state, &who),
        Route::SessionLogout => crate::ui::logout(&state, &who),
        Route::WhoAmI => accounts::whoami(&who),
        Route::Account => accounts::account(&state, &who),
        Route::AccountVerify => accounts::send_verify(&state, &who, &ip),
        Route::AccountAlerts => accounts::set_alerts(state.clone(), &who, &ip, req).await,
        Route::AccountSignin { provider } => {
            accounts::set_signin(&state, &who, &ip, provider, req.method() == Method::DELETE)
        }
        Route::Users if req.method() == Method::GET => accounts::list_users(&state),
        Route::Users => accounts::add_user(state.clone(), &who, &ip, req).await,
        Route::UserOne { name } => accounts::remove_user(&state, &who, &ip, name, query.as_deref()),
        Route::UserSessions { name } => {
            accounts::revoke_user_sessions(&state, &who, &ip, name, query.as_deref())
        }
        Route::Sessions => accounts::list_sessions(&state, &who, query.as_deref()),
        Route::SessionOne { id } => accounts::revoke_session(&state, &who, &ip, id),
        Route::KeyRoll { id } => accounts::roll_key(state.clone(), &who, &ip, id, req).await,
        Route::KeysRevoke => accounts::revoke_keys(state.clone(), &who, &ip, req).await,
        Route::UserPassword { name } => {
            accounts::set_password(state.clone(), &who, &ip, name, req).await
        }
        Route::EnvList { app } => envs::list(&state, &who, &ip, app, query.as_deref()),
        Route::EnvChange { app } => envs::change(state.clone(), &who, &ip, app, req).await,
        Route::EnvOne { app, key } => envs::get(&state, &who, &ip, app, key, query.as_deref()),
        Route::UserRole { name } => accounts::set_role(state.clone(), &who, &ip, name, req).await,
        Route::UserEmail { name } => accounts::set_email(state.clone(), &who, &ip, name, req).await,
        Route::OwnerTransfer => accounts::transfer_owner(state.clone(), &who, &ip, req).await,
        Route::Keys if req.method() == Method::GET => accounts::list_keys(&state, query.as_deref()),
        Route::Keys => accounts::add_key(state.clone(), &who, &ip, req).await,
        Route::KeyOne { id } => accounts::revoke_key(&state, &who, &ip, id),
        Route::Audit => accounts::audit(&state, &who, query.as_deref()),
        Route::BackupsList => crate::backup_routes::list(&state).await,
        Route::BackupsConfig => {
            crate::backup_routes::put_config(state.clone(), &who, &ip, req).await
        }
        Route::BackupsRun => crate::backup_routes::start_run(&state, req).await,
        Route::BackupsVerify => crate::backup_routes::start_verify(&state, req).await,
        Route::Restore => crate::backup_routes::start_restore(&state, req).await,
        Route::Job { id } => crate::backup_routes::job(&state, id),
        Route::Metrics => json(
            StatusCode::OK,
            &crate::metrics::response(
                &state.metrics,
                state.now(),
                query.as_deref(),
                crabploy_types::can(who.role, Action::CleanServer),
            ),
        ),
        Route::ServerVersion => {
            let refresh = query
                .as_deref()
                .is_some_and(|q| q.split('&').any(|p| p == "refresh=1"));
            json(
                StatusCode::OK,
                &crate::upgrade::version(&state, refresh).await,
            )
        }
        Route::ServerUpgradeStatus => json(
            StatusCode::OK,
            &crate::upgrade::read_status(&state.cfg.data_dir).unwrap_or(
                crabploy_types::UpgradeStatus {
                    state: crabploy_types::UpgradeStatus::IDLE.into(),
                    ..Default::default()
                },
            ),
        ),
        Route::ServerUpgrade => match read_json::<crabploy_types::UpgradeRequest>(req).await {
            Err(r) => r,
            Ok(body) => match crate::upgrade::request(&state, &who.username, &body).await {
                Ok(ok) => json(StatusCode::ACCEPTED, &ok),
                Err((c, m, hint)) => {
                    let mut e = ErrorBody::new(c, m);
                    if let Some(h) = hint {
                        e = e.hint(h);
                    }
                    error_for(e)
                }
            },
        },
        Route::GithubToken if req.method() == Method::DELETE => {
            match state.store.github_token_set(None) {
                Ok(()) => json(
                    StatusCode::OK,
                    &serde_json::json!({"ok": true, "github_token": false}),
                ),
                Err(e) => error_for(ErrorBody::new(code::INTERNAL, e.to_string())),
            }
        }
        Route::GithubToken => match read_json::<crabploy_types::GithubTokenRequest>(req).await {
            Err(r) => r,
            Ok(b) if b.token.trim().is_empty() => {
                error_for(ErrorBody::new(code::BAD_REQUEST, "the token is empty"))
            }
            Ok(b) => match state.store.github_token_set(Some(b.token.trim())) {
                // the next check uses it (`crabploy server version --check` asks at once)
                Ok(()) => json(
                    StatusCode::OK,
                    &serde_json::json!({"ok": true, "github_token": true}),
                ),
                Err(e) => error_for(ErrorBody::new(code::INTERNAL, e.to_string())),
            },
        },
        Route::Github => crate::github::info(&state),
        Route::ServerSetup => json(StatusCode::OK, &crate::setup::items(&state).await),
        Route::ServerCleanPlan => crate::clean::plan_response(&state).await,
        Route::ServerClean if req.method() == Method::GET => {
            json(StatusCode::OK, &crate::clean::status(&state))
        }
        Route::ServerClean if req.method() == Method::PUT => {
            crate::clean::set_auto(&state, &who, &ip, req).await
        }
        Route::ServerClean => crate::clean::start(&state, &who, &ip, req).await,
        Route::GithubSetup if req.method() == Method::DELETE => {
            crate::github::setup_remove(&state, &who, &ip)
        }
        Route::GithubSetup => crate::github::setup_start(state.clone(), &who, req).await,
        Route::GithubRepos => crate::github::repos(&state).await,
        Route::AppGit { app } if req.method() == Method::GET => crate::github::status(&state, app),
        Route::AppGit { app } => {
            if !crabploy_types::can(who.role, Action::GitConnect) {
                return refuse(&state, &who, &ip, "git-connect", app, Action::GitConnect);
            }
            if req.method() == Method::DELETE {
                crate::github::disconnect(&state, &who, &ip, app)
            } else {
                crate::github::connect(state.clone(), &who, &ip, app, req).await
            }
        }
        _ => crate::routes::dispatch(state.clone(), route_.clone(), req).await,
    };
    if let Some((action, target)) = audit_action(&route_) {
        let status = resp.status();
        let detail = if status.is_success()
            && matches!(route_, Route::Deploy { .. } | Route::Rollback { .. })
        {
            "accepted; the outcome is in the stream and in `crabploy status`"
        } else {
            ""
        };
        accounts::record(
            &state,
            Some(&who),
            &ip,
            action,
            &target,
            result_for(status),
            detail,
        );
    }
    resp
}

/// Answer a refused action: say which permission was missing and who can do it, and write it to
/// the audit log (who, what, which role was needed; nothing secret).
pub fn refuse(
    state: &State,
    who: &accounts::Identity,
    ip: &accounts::PeerIp,
    audit_name: &str,
    target: &str,
    action: Action,
) -> Response<ApiBody> {
    let owner = state.store.owner_name().ok().flatten();
    accounts::record(
        state,
        Some(who),
        ip,
        audit_name,
        target,
        "denied",
        &format!(
            "needs the {} role to {} (was {})",
            action.min_role().title(),
            action.describe(),
            who.role.as_str()
        ),
    );
    accounts::forbidden(&crabploy_types::denied_message(
        who.role,
        action,
        owner.as_deref(),
    ))
}

/// Who sent a request. The proxy forwards every outside request from loopback, sets the real
/// client in `X-Forwarded-For` (replacing whatever the client sent) and marks the request with
/// the daemon's proxy token. Only a request carrying that token is believed; anything else is
/// the address it connected from.
fn client_address(state: &State, peer: std::net::SocketAddr, headers: &hyper::HeaderMap) -> String {
    let from_proxy = peer.ip().is_loopback()
        && headers
            .get(crabploy_proxy::router::INTERNAL_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| same_secret(v, &state.proxy_token));
    if from_proxy {
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            return ip;
        }
    }
    peer.ip().to_string()
}

/// Compare two secrets without stopping at the first different byte.
fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub async fn serve(listener: TcpListener, state: Arc<State>) {
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |mut req: Request<Incoming>| {
                let state = state.clone();
                let client = client_address(&state, peer, req.headers());
                req.headers_mut()
                    .remove(crabploy_proxy::router::INTERNAL_HEADER);
                req.extensions_mut().insert(PeerIp(Some(client)));
                async move { Ok::<_, Infallible>(handle(state, req).await) }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_table() {
        use Route::*;
        assert_eq!(route(&Method::GET, "/v1/health"), Health);
        assert_eq!(route(&Method::GET, "/v1/status"), Status);
        assert_eq!(
            route(&Method::POST, "/v1/apps/myapp/deploys"),
            Deploy {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::GET, "/v1/apps/myapp/deploys"),
            Deploys {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::POST, "/v1/apps/myapp/rollback"),
            Rollback {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::GET, "/v1/apps/myapp/logs"),
            Logs {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::DELETE, "/v1/apps/myapp"),
            Destroy {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::GET, "/v1/apps/myapp/rollback"),
            MethodNotAllowed
        );
        assert_eq!(route(&Method::POST, "/v1/status"), MethodNotAllowed);
        assert_eq!(route(&Method::GET, "/v1/nope"), NotFound);
        assert_eq!(route(&Method::GET, "/health"), NotFound);
    }

    /// Every route the API answers, one sample request each, with the permission it needs
    /// (`None`: open, or any signed-in account whose handler checks ownership itself). The
    /// exhaustive `match` in `kind` stops a new route from compiling until it is listed here, and
    /// the list must then name the permission it needs: no route can skip the permission table.
    #[test]
    fn every_route_is_in_the_permission_table() {
        use Action as A;
        fn kind(r: &Route) -> usize {
            match r {
                Route::Health => 0,
                Route::Status => 1,
                Route::Deploys { .. } => 2,
                Route::Deploy { .. } => 3,
                Route::Rollback { .. } => 4,
                Route::Restart { .. } => 5,
                Route::EnvList { .. } => 6,
                Route::EnvChange { .. } => 7,
                Route::EnvOne { .. } => 8,
                Route::Context { .. } => 9,
                Route::BuildPlatform => 10,
                Route::Logs { .. } => 11,
                Route::Destroy { .. } => 12,
                Route::Cleanup => 13,
                Route::Login => 14,
                Route::LoginDevice => 15,
                Route::LoginDevicePoll => 16,
                Route::Logout => 17,
                Route::WhoAmI => 18,
                Route::Users => 19,
                Route::UserOne { .. } => 20,
                Route::UserPassword { .. } => 21,
                Route::UserRole { .. } => 22,
                Route::UserEmail { .. } => 23,
                Route::OwnerTransfer => 24,
                Route::Keys => 25,
                Route::KeyOne { .. } => 26,
                Route::KeyRoll { .. } => 27,
                Route::KeysRevoke => 28,
                Route::Sessions => 29,
                Route::SessionOne { .. } => 30,
                Route::UserSessions { .. } => 31,
                Route::Audit => 32,
                Route::BackupsList => 33,
                Route::BackupsConfig => 34,
                Route::BackupsRun => 35,
                Route::BackupsVerify => 36,
                Route::Restore => 37,
                Route::Job { .. } => 38,
                Route::Redeploy { .. } => 39,
                Route::SessionLogin => 40,
                Route::SessionLogout => 41,
                Route::ServerVersion => 42,
                Route::ServerUpgrade => 43,
                Route::ServerUpgradeStatus => 44,
                Route::GithubToken => 45,
                Route::AuthMethods => 46,
                Route::Github => 47,
                Route::GithubSetup => 48,
                Route::GithubRepos => 49,
                Route::AppGit { .. } => 50,
                Route::Metrics => 51,
                Route::Extend { .. } => 52,
                Route::Account => 53,
                Route::AccountSignin { .. } => 54,
                Route::PreviewDns { .. } => 55,
                Route::AccountVerify => 56,
                Route::AccountAlerts => 57,
                Route::PasswordForgot => 58,
                Route::PasswordReset => 59,
                Route::EmailVerify => 60,
                Route::ServerSetup => 61,
                Route::PreviewBypass { .. } => 62,
                Route::ServerClean => 63,
                Route::ServerCleanPlan => 64,
                Route::NotFound => 65,
                Route::MethodNotAllowed => 66,
            }
        }
        const ROUTES: usize = 65; // every kind but NotFound and MethodNotAllowed
        let table: &[(Method, &str, Option<Action>)] = &[
            (Method::GET, "/v1/health", None),
            (Method::GET, "/v1/status", Some(A::Status)),
            (Method::GET, "/v1/apps/a/deploys", Some(A::Status)),
            (Method::POST, "/v1/apps/a/deploys", Some(A::Deploy)),
            (Method::POST, "/v1/apps/a/rollback", Some(A::Rollback)),
            (Method::POST, "/v1/apps/a/restart", Some(A::Deploy)),
            (Method::GET, "/v1/apps/a/envs", Some(A::EnvNames)),
            (Method::PUT, "/v1/apps/a/envs", Some(A::EnvEdit)),
            (Method::GET, "/v1/apps/a/envs/K", Some(A::EnvRead)),
            (Method::PUT, "/v1/apps/a/context/c1", Some(A::Deploy)),
            (Method::GET, "/v1/build/platform", Some(A::Deploy)),
            (Method::GET, "/v1/apps/a/logs", Some(A::Logs)),
            (Method::DELETE, "/v1/apps/a", Some(A::DestroyApp)),
            (Method::POST, "/v1/cleanup", Some(A::Previews)),
            (Method::POST, "/v1/login", None),
            (Method::POST, "/v1/login/device", None),
            (Method::POST, "/v1/login/device/poll", None),
            (Method::POST, "/v1/logout", None),
            (Method::GET, "/v1/whoami", None),
            (Method::GET, "/v1/account", None),
            // email (ADR 0042): your own verify link and alerts, and the open link pages
            (Method::POST, "/v1/account/verify", None),
            (Method::PUT, "/v1/account/alerts", None),
            (Method::POST, "/v1/password/forgot", None),
            (Method::POST, "/v1/password/reset", None),
            (Method::POST, "/v1/email/verify", None),
            (Method::DELETE, "/v1/account/signin/github", None),
            (Method::GET, "/v1/users", Some(A::ManageDevelopers)),
            (Method::POST, "/v1/users", Some(A::ManageDevelopers)),
            (Method::DELETE, "/v1/users/u", Some(A::ManageDevelopers)),
            (Method::PUT, "/v1/users/u/password", None),
            (Method::PUT, "/v1/users/u/role", Some(A::ManageAdmins)),
            (Method::PUT, "/v1/users/u/email", None),
            (Method::POST, "/v1/owner/transfer", Some(A::ManageAdmins)),
            (Method::GET, "/v1/keys", Some(A::ManageKeys)),
            (Method::POST, "/v1/keys", Some(A::ManageKeys)),
            (Method::DELETE, "/v1/keys/k1", Some(A::ManageKeys)),
            (Method::POST, "/v1/keys/k1/roll", Some(A::ManageKeys)),
            (Method::POST, "/v1/keys/revoke", Some(A::ManageKeys)),
            (Method::GET, "/v1/sessions", None),
            (Method::DELETE, "/v1/sessions/s1", None),
            (Method::DELETE, "/v1/users/u/sessions", None),
            (Method::GET, "/v1/audit", Some(A::ReadAudit)),
            (Method::GET, "/v1/backups", Some(A::ServerAdmin)),
            (Method::PUT, "/v1/backups/config", Some(A::ServerAdmin)),
            (Method::POST, "/v1/backups/run", Some(A::ServerAdmin)),
            (Method::POST, "/v1/backups/verify", Some(A::ServerAdmin)),
            (Method::POST, "/v1/restore", Some(A::ServerAdmin)),
            (Method::GET, "/v1/jobs/j1", Some(A::ServerAdmin)),
            (Method::POST, "/v1/apps/a/redeploy", Some(A::Deploy)),
            // the dashboard's cookie sign-in (open, like /v1/login) and sign-out (your own)
            (Method::POST, "/v1/session", None),
            (Method::DELETE, "/v1/session", None),
            (Method::GET, "/v1/server/version", Some(A::Status)),
            (Method::GET, "/v1/server/setup", Some(A::ServerSetup)),
            (Method::GET, "/v1/server/clean", Some(A::CleanServer)),
            (Method::POST, "/v1/server/clean", Some(A::CleanServer)),
            (Method::PUT, "/v1/server/clean", Some(A::CleanServer)),
            (Method::GET, "/v1/server/clean/plan", Some(A::CleanServer)),
            (Method::POST, "/v1/server/upgrade", Some(A::ServerAdmin)),
            (Method::GET, "/v1/server/upgrade", Some(A::ServerAdmin)),
            (Method::PUT, "/v1/server/github-token", Some(A::ServerAdmin)),
            (
                Method::DELETE,
                "/v1/server/github-token",
                Some(A::ServerAdmin),
            ),
            // how people can sign in here (the dashboard's sign-in screen asks before anyone is)
            (Method::GET, "/v1/auth/methods", None),
            // push to deploy from GitHub (ADR 0037): the app's setup is the Owner's; connecting
            // a repository is GitConnect (checked in the handler for PUT and DELETE)
            (Method::GET, "/v1/github", Some(A::Status)),
            (Method::POST, "/v1/github/setup", Some(A::ServerAdmin)),
            (Method::GET, "/v1/github/repos", Some(A::GitConnect)),
            (Method::GET, "/v1/apps/a/git", Some(A::Status)),
            (Method::GET, "/v1/metrics", Some(A::Status)),
            (Method::POST, "/v1/apps/a/extend", Some(A::Previews)),
            (Method::GET, "/v1/apps/a/preview-dns", Some(A::Status)),
            (Method::POST, "/v1/apps/a/preview-bypass", Some(A::Previews)),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for (m, path, want) in table {
            let r = route(m, path);
            assert!(
                !matches!(r, Route::NotFound | Route::MethodNotAllowed),
                "{m} {path} is not a route"
            );
            assert_eq!(
                action_for(&r),
                *want,
                "{m} {path} ({r:?}) needs the wrong permission"
            );
            seen.insert(kind(&r));
        }
        assert_eq!(seen.len(), ROUTES, "a route has no row in this table");
    }

    #[test]
    fn status_mapping() {
        assert_eq!(status_for(code::UNAUTHORIZED), StatusCode::UNAUTHORIZED);
        assert_eq!(status_for(code::CONFLICT), StatusCode::CONFLICT);
        assert_eq!(
            status_for(code::HEALTH_CHECK_FAILED),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            status_for("something-new"),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
