//! Accounts, sessions, API keys and the audit log (slice 2, ADR 0010).
//!
//! Every way of logging in mints the same kind of token (`tokens` table, only its SHA-256 hash is
//! stored). The API middleware only ever sees a token, never how it was obtained.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crabploy_types::{
    can, can_assign, can_manage_account, code, key_role_allowed, valid_password, AccountInfo,
    AccountProvider, Action, AuditEntry, AuditResponse, Done, EmailSet, ErrorBody, KeyInfo,
    KeysResponse, LoginRequest, LoginResponse, NewKey, NewKeyResponse, NewUser, PasswordChanged,
    RevokeKeys, RevokedResponse, Role, RollKey, RollKeyResponse, SessionInfo, SessionsResponse,
    SetEmail, SetPassword, SetRole, TransferOwner, UserCreated, UserInfo, UserRemoved,
    UsersResponse, WhoAmI, MAX_ROLL_GRACE_SECS,
};
use crabploy_types::{ForgotPassword, LinkUsed, ResetPassword, SetAlerts, VerifyEmail};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};

use crate::api::{error, error_for, json, read_json, refuse, ApiBody};
use crate::auth;
use crate::state::State;
use crate::store::NewToken;
use crate::util::rfc3339;

/// A session lasts this long after its last use.
pub const SESSION_SECS: i64 = 30 * 24 * 3600;
/// Failed logins allowed per account, and per client address, in one window.
/// Wrong passwords for one account from one address, per window.
const MAX_FAILS_ACCOUNT: u32 = 5;
/// Wrong passwords for one account from all addresses together, per window: high enough that a
/// stranger cannot lock the Owner out from a handful of addresses, low enough to stop a botnet
/// from guessing for long.
const MAX_FAILS_ACCOUNT_ALL: u32 = 100;
const MAX_FAILS_IP: u32 = 20;
const FAIL_WINDOW_SECS: i64 = 15 * 60;
/// Wrong setup codes allowed per hour, from anywhere.
/// Wrong setup codes per client address in a window.
const MAX_CODE_FAILS: u32 = 10;
/// Wrong setup codes from all addresses together in a window: high enough that one guesser
/// can't use it up for everyone, low enough that guessing a 49-bit code stays hopeless.
const MAX_CODE_FAILS_ALL: u32 = 200;
const CODE_WINDOW_SECS: i64 = 3600;
/// How many passwords are hashed or checked at once (each uses about 19 MiB while it runs).
const HASH_PARALLELISM: usize = 2;

/// Who is calling, as resolved from the bearer token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub username: String,
    pub role: Role,
    pub token_id: String,
    /// `session`, `api_key` or `bootstrap`.
    pub kind: String,
    pub label: Option<String>,
    pub expires_at: Option<i64>,
}

/// The client's address as seen by the API (set by the server loop; behind the proxy it comes
/// from the `X-Forwarded-For` header the proxy sets).
#[derive(Debug, Clone, Default)]
pub struct PeerIp(pub Option<String>);

/// Per-daemon account state: the failed-login counters and the limit on parallel hashing.
pub struct Accounts {
    fails: Mutex<HashMap<String, (u32, i64)>>,
    gate: tokio::sync::Semaphore,
    /// Serialises "spend the setup code and create the first admin".
    setup: tokio::sync::Mutex<()>,
}

impl Default for Accounts {
    fn default() -> Self {
        Self::new()
    }
}

impl Accounts {
    pub fn new() -> Self {
        Self {
            fails: Mutex::new(HashMap::new()),
            gate: tokio::sync::Semaphore::new(HASH_PARALLELISM),
            setup: tokio::sync::Mutex::new(()),
        }
    }

    /// Has `key` reached `max` failures inside its window?
    pub fn blocked(&self, key: &str, max: u32, window: i64, now: i64) -> bool {
        let mut m = self.fails.lock().expect("lock");
        match m.get(key) {
            Some((n, start)) if now - *start < window => *n >= max,
            Some(_) => {
                m.remove(key);
                false
            }
            None => false,
        }
    }

    /// Count one failure for `key`; the window starts at the first one.
    pub fn fail(&self, key: &str, window: i64, now: i64) {
        let mut m = self.fails.lock().expect("lock");
        let e = m.entry(key.to_owned()).or_insert((0, now));
        if now - e.1 >= window {
            *e = (0, now);
        }
        e.0 += 1;
        // keep the map from growing without bound under a scan
        if m.len() > 10_000 {
            m.retain(|_, (_, start)| now - *start < window);
        }
    }

    pub fn clear(&self, key: &str) {
        self.fails.lock().expect("lock").remove(key);
    }
}

/// Hash a password off the async threads, at most `HASH_PARALLELISM` at a time.
async fn hash_blocking(state: &Arc<State>, password: String) -> Result<String, ErrorBody> {
    let _permit = state.accounts.gate.acquire().await.expect("semaphore open");
    tokio::task::spawn_blocking(move || auth::hash_password(&password))
        .await
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?
        .map_err(|e| ErrorBody::new(code::INTERNAL, e))
}

async fn verify_blocking(state: &Arc<State>, stored: String, password: String) -> bool {
    let _permit = state.accounts.gate.acquire().await.expect("semaphore open");
    tokio::task::spawn_blocking(move || auth::verify_password(&stored, &password))
        .await
        .unwrap_or(false)
}

/// A hash to check against when the account does not exist, so a missing account and a wrong
/// password take the same time.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| auth::hash_password("this is not a real password").expect("hash"))
}

fn unauthorized(msg: &str) -> ErrorBody {
    ErrorBody::new(code::UNAUTHORIZED, msg).hint("Run `crabploy login`.")
}

/// Resolve the bearer token to an identity, or say why not.
pub fn authenticate(state: &State, header: Option<&str>) -> Result<Identity, ErrorBody> {
    let token = auth::bearer(header).ok_or_else(|| unauthorized("missing or invalid token"))?;
    let now = state.now();
    let store_err = |e: crate::store::StoreError| ErrorBody::new(code::INTERNAL, e.to_string());
    // The slice 1 bootstrap key works only until the first admin exists.
    if auth::verify(&state.cfg.bootstrap_key_hash, token) {
        if state.store.count_admins().map_err(store_err)? == 0 {
            return Ok(Identity {
                username: "bootstrap".into(),
                role: Role::Owner,
                token_id: "bootstrap".into(),
                kind: "bootstrap".into(),
                label: None,
                expires_at: None,
            });
        }
        return Err(unauthorized(
            "the bootstrap key is retired because an admin account exists; log in with your account",
        ));
    }
    let row = state
        .store
        .token_by_hash(&auth::hash_key(token))
        .map_err(store_err)?
        .ok_or_else(|| unauthorized("missing or invalid token"))?;
    if row.revoked {
        return Err(unauthorized("this token was revoked"));
    }
    if row.expires_at.is_some_and(|e| e <= now) {
        return Err(unauthorized("this token expired"));
    }
    let (role, new_expiry) = if row.kind == "session" {
        let user = state
            .store
            .get_user(&row.owner)
            .map_err(store_err)?
            .ok_or_else(|| unauthorized("this account no longer exists"))?;
        (user.role, Some(now + SESSION_SECS))
    } else {
        (row.role, None)
    };
    // Sliding expiry and "last used" are written at most once a minute, not on every call.
    if row.last_used.is_none_or(|t| now - t >= 60) {
        let _ = state.store.touch_token(&row.id, new_expiry, now);
    }
    Ok(Identity {
        username: row.owner.clone(),
        role,
        token_id: row.id.clone(),
        kind: row.kind.clone(),
        label: (!row.label.is_empty()).then(|| row.label.clone()),
        expires_at: new_expiry.or(row.expires_at),
    })
}

/// Write one audit record. Failing to write one never fails the request.
pub fn record(
    state: &State,
    who: Option<&Identity>,
    ip: &PeerIp,
    action: &str,
    target: &str,
    result: &str,
    detail: &str,
) {
    let actor = who.map(|w| w.username.as_str()).unwrap_or("-");
    // one line per record, whatever a client put in a name or label: no newlines or terminal
    // escapes reach whoever reads `crabploy audit`, and no field grows without bound
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_control() { '?' } else { c })
            .take(500)
            .collect()
    };
    if let Err(e) = state.store.add_audit(
        actor,
        who.map(|w| w.token_id.as_str()),
        action,
        &clean(target),
        result,
        &clean(detail),
        ip.0.as_deref(),
    ) {
        eprintln!("crabployd: cannot write the audit log: {e}");
    }
}

fn internal(e: impl std::fmt::Display) -> Response<ApiBody> {
    error_for(ErrorBody::new(code::INTERNAL, e.to_string()))
}

fn bad(msg: impl Into<String>) -> Response<ApiBody> {
    error_for(ErrorBody::new(code::BAD_REQUEST, msg))
}

/// Where a login came from, for `session ls`. Neither is a secret.
struct Origin<'a> {
    ip: &'a PeerIp,
    user_agent: Option<&'a str>,
}

pub fn user_agent_of<T>(req: &Request<T>) -> Option<String> {
    req.headers()
        .get(hyper::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.chars().filter(|c| !c.is_control()).take(200).collect())
        .filter(|v: &String| !v.is_empty())
}

/// Make a session: a new secret is generated here, returned once, and only its hash is stored.
fn session_for(
    state: &State,
    username: &str,
    label: Option<&str>,
    origin: &Origin<'_>,
) -> Result<(String, i64), ErrorBody> {
    let token = auth::new_session_token();
    let now = state.now();
    let expires = now + SESSION_SECS;
    state
        .store
        .create_token(&NewToken {
            id: &auth::new_token_id(),
            hash: &auth::hash_key(&token),
            kind: "session",
            owner: username,
            label: label.unwrap_or(""),
            role: Role::Developer, // unused for sessions: the account's current role applies
            expires_at: Some(expires),
            ip: origin.ip.0.as_deref(),
            user_agent: origin.user_agent,
            rolled_from: None,
            ttl_days: None,
            now,
        })
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?;
    Ok((token, expires))
}

fn login_ok(
    state: &State,
    username: &str,
    role: Role,
    label: Option<&str>,
    first_admin: bool,
    origin: &Origin<'_>,
) -> Response<ApiBody> {
    match session_for(state, username, label, origin) {
        Ok((token, expires)) => json(
            StatusCode::OK,
            &LoginResponse {
                ok: true,
                token,
                user: username.to_owned(),
                role,
                expires_at: rfc3339(expires),
                first_admin,
            },
        ),
        Err(e) => error_for(e),
    }
}

/// The account a sign-in names, by its email.
fn sign_in_account(
    state: &State,
    email: &str,
) -> Result<Option<crate::store::UserRow>, crate::store::StoreError> {
    state.store.get_user(&crabploy_types::account_key(email))
}

fn rate_limited(what: &str) -> Response<ApiBody> {
    error(
        StatusCode::TOO_MANY_REQUESTS,
        ErrorBody::new(code::RATE_LIMITED, format!("too many failed {what}"))
            .hint("Wait 15 minutes and try again. An admin can reset a password on the server with `crabployd reset-admin`."),
    )
}

/// With `verified_emails_only` on, an account must prove its email before it signs in with a
/// password (ADR 0042). Owners never wait for it: the server must always have someone who can
/// sign in and fix it.
pub fn must_verify(state: &State, u: &crate::store::UserRow) -> bool {
    crate::notify::verified_only(state) && !u.email_verified && u.role != Role::Owner
}

/// The answer for a right password on an account whose email is not verified yet.
fn unverified(email: &str, sent: crate::notify::Sent, state: &State) -> Response<ApiBody> {
    use crate::notify::Sent;
    let providers: Vec<&str> = crate::oidc::configured(state)
        .iter()
        .map(|k| k.label())
        .collect();
    let other = if providers.is_empty() {
        String::new()
    } else {
        format!(
            " Or sign in with {} using {email}, which verifies it too.",
            providers.join(" or ")
        )
    };
    let hint = match sent {
        Sent::Sent => format!("We emailed a link to {email}. Open it, then sign in again.{other}"),
        Sent::TooMany => format!(
            "We already emailed a link to {email}: look for it (and in spam). Wait a few minutes to ask for another.{other}"
        ),
        Sent::Off => format!("Sign in with {} using {email} once to verify it.", providers.join(" or ")),
    };
    error(
        StatusCode::FORBIDDEN,
        ErrorBody::new(
            code::EMAIL_UNVERIFIED,
            "this server only lets verified emails sign in, and yours is not verified yet",
        )
        .hint(hint),
    )
}

/// `POST /v1/login`: password login, or first-admin creation with the setup code.
pub async fn login(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let ua = user_agent_of(&req);
    let body: LoginRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    login_with(state, body, ip, ua).await
}

/// The login itself, for a request already read: the CLI's `POST /v1/login` and the dashboard's
/// cookie login `POST /v1/session` (ADR 0035) share it, so both get the same checks, rate limits
/// and audit records.
pub async fn login_with(
    state: Arc<State>,
    body: LoginRequest,
    ip: PeerIp,
    ua: Option<String>,
) -> Response<ApiBody> {
    let now = state.now();
    if body.code.is_some() {
        return first_admin(state, body, ip, ua, now).await;
    }
    // A name that cannot be an account is never stored anywhere (counters, audit log): it could
    // be a megabyte long or hold terminal escapes meant for whoever reads `crabploy audit`.
    let name_key = crabploy_types::account_key(&body.email);
    let name_ok = crabploy_types::valid_email(&name_key).is_ok();
    let shown = if name_ok {
        name_key.as_str()
    } else {
        "(not a valid email)"
    };
    let ip_s = ip.0.as_deref().unwrap_or("?");
    let ip_key = format!("ip:{ip_s}");
    // per account AND address, so a stranger guessing at the Owner's name from elsewhere does not
    // lock the Owner out; plus a much higher limit per account for guesses from many addresses
    let user_key = format!("u:{shown}@{ip_s}");
    let account_key = format!("ua:{shown}");
    if state
        .accounts
        .blocked(&user_key, MAX_FAILS_ACCOUNT, FAIL_WINDOW_SECS, now)
        || state
            .accounts
            .blocked(&account_key, MAX_FAILS_ACCOUNT_ALL, FAIL_WINDOW_SECS, now)
        || state
            .accounts
            .blocked(&ip_key, MAX_FAILS_IP, FAIL_WINDOW_SECS, now)
    {
        // not written to the audit log: a refused try costs nothing, so a flood of them would
        // push the real records out (the failures that led here are in it)
        return rate_limited("logins");
    }
    let user = if name_ok && body.password.len() <= 1024 {
        match sign_in_account(&state, &name_key) {
            Ok(u) => u,
            Err(e) => return internal(e),
        }
    } else {
        None
    };
    // a missing account and a Google-only one (no password) take as long as a wrong password
    let stored = user
        .as_ref()
        .filter(|u| u.has_password())
        .map(|u| u.password_hash.clone())
        .unwrap_or_else(|| dummy_hash().to_owned());
    let matched = verify_blocking(&state, stored, body.password.clone()).await;
    match (user, matched) {
        (Some(u), true) if u.has_password() && must_verify(&state, &u) => {
            // the password was right: no failure counted, but no session until the email is
            // proven (ADR 0042). A link goes out when email is set up.
            state.accounts.clear(&user_key);
            let sent = crate::notify::verify(&state, &u);
            record(
                &state,
                None,
                &ip,
                "login",
                &u.username,
                "denied",
                "email not verified",
            );
            unverified(&u.username, sent, &state)
        }
        (Some(u), true) if u.has_password() => {
            state.accounts.clear(&user_key);
            let _ = state.store.touch_login(&u.username);
            let r = login_ok(
                &state,
                &u.username,
                u.role,
                body.label.as_deref(),
                false,
                &Origin {
                    ip: &ip,
                    user_agent: ua.as_deref(),
                },
            );
            let who = Identity {
                username: u.username.clone(),
                role: u.role,
                token_id: "-".into(),
                kind: "session".into(),
                label: None,
                expires_at: None,
            };
            record(&state, Some(&who), &ip, "login", &u.username, "ok", "");
            r
        }
        _ => {
            state.accounts.fail(&user_key, FAIL_WINDOW_SECS, now);
            state.accounts.fail(&account_key, FAIL_WINDOW_SECS, now);
            state.accounts.fail(&ip_key, FAIL_WINDOW_SECS, now);
            record(
                &state,
                None,
                &ip,
                "login",
                shown,
                "failed",
                "wrong email or password",
            );
            // the same answer for a wrong password and a missing account
            error(
                StatusCode::UNAUTHORIZED,
                ErrorBody::new(code::UNAUTHORIZED, "wrong email or password"),
            )
        }
    }
}

async fn first_admin(
    state: Arc<State>,
    body: LoginRequest,
    ip: PeerIp,
    ua: Option<String>,
    now: i64,
) -> Response<ApiBody> {
    let code_in = auth::normalize_setup_code(body.code.as_deref().unwrap_or(""));
    let code_key = format!("setup-code@{}", ip.0.as_deref().unwrap_or("?"));
    if state
        .accounts
        .blocked(&code_key, MAX_CODE_FAILS, CODE_WINDOW_SECS, now)
        || state
            .accounts
            .blocked("setup-code", MAX_CODE_FAILS_ALL, CODE_WINDOW_SECS, now)
    {
        record(&state, None, &ip, "setup", "", "denied", "rate limited");
        return rate_limited("setup code attempts");
    }
    // one first admin at a time, so two clients cannot both spend the same code
    let _one_at_a_time = state.accounts.setup.lock().await;
    let spent = match (
        state.store.meta_get("setup_code_spent"),
        state.store.count_admins(),
    ) {
        (Ok(m), Ok(n)) => m.is_some() || n > 0,
        (Err(e), _) | (_, Err(e)) => return internal(e),
    };
    if spent {
        return error(
            StatusCode::CONFLICT,
            ErrorBody::new(code::ALREADY_EXISTS, "the setup code was already used").hint(
                "Log in with your account, or ask an admin to add you with `crabploy user add`.",
            ),
        );
    }
    let Some(expected) = state.cfg.setup_code_hash.as_deref() else {
        return error(
            StatusCode::UNAUTHORIZED,
            ErrorBody::new(
                code::UNAUTHORIZED,
                "this server has no setup code, so no first admin can be created this way",
            )
            .hint("On the server run `crabployd reset-admin --email <your email>` to create or recover the Owner."),
        );
    };
    if !auth::verify(expected, &code_in) {
        state.accounts.fail(&code_key, CODE_WINDOW_SECS, now);
        state.accounts.fail("setup-code", CODE_WINDOW_SECS, now);
        record(&state, None, &ip, "setup", "", "failed", "wrong setup code");
        return error(
            StatusCode::UNAUTHORIZED,
            ErrorBody::new(code::UNAUTHORIZED, "wrong setup code"),
        );
    }
    let email = body.email.trim().to_lowercase();
    if let Err(m) = crabploy_types::valid_email(&email).and_then(|_| valid_password(&body.password))
    {
        return bad(m);
    }
    let hash = match hash_blocking(&state, body.password.clone()).await {
        Ok(h) => h,
        Err(e) => return error_for(e),
    };
    match state.store.create_user(&email, Role::Owner, &hash) {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            return error(
                StatusCode::CONFLICT,
                ErrorBody::new(code::ALREADY_EXISTS, "an account already has that email"),
            )
        }
        Err(e) => return internal(e),
    }
    let _ = state.store.meta_set("setup_code_spent", &rfc3339(now));
    let _ = state.store.touch_login(&email);
    let r = login_ok(
        &state,
        &email,
        Role::Owner,
        body.label.as_deref(),
        true,
        &Origin {
            ip: &ip,
            user_agent: ua.as_deref(),
        },
    );
    let who = Identity {
        username: email.clone(),
        role: Role::Owner,
        token_id: "-".into(),
        kind: "session".into(),
        label: None,
        expires_at: None,
    };
    record(
        &state,
        Some(&who),
        &ip,
        "setup",
        &email,
        "ok",
        "the Owner was created with the setup code",
    );
    r
}

/// `POST /v1/logout`: revoke the session token that made the call.
pub fn logout(state: &State, who: &Identity) -> Response<ApiBody> {
    if who.kind == "session" {
        if let Err(e) = state.store.revoke_token(&who.token_id) {
            return internal(e);
        }
    }
    json(StatusCode::OK, &Done { ok: true })
}

/// `GET /v1/whoami`.
pub fn whoami(who: &Identity) -> Response<ApiBody> {
    json(
        StatusCode::OK,
        &WhoAmI {
            ok: true,
            user: who.username.clone(),
            role: who.role,
            kind: who.kind.clone(),
            token_id: who.token_id.clone(),
            label: who.label.clone(),
            expires_at: who.expires_at.map(rfc3339),
        },
    )
}

// ---- users ----------------------------------------------------------------------------------

pub fn list_users(state: &State) -> Response<ApiBody> {
    match state.store.list_users() {
        Ok(rows) => json(
            StatusCode::OK,
            &UsersResponse {
                ok: true,
                users: rows
                    .into_iter()
                    .map(|u| UserInfo {
                        password: u.has_password(),
                        google: u.oidc_sub.is_some(),
                        github: u.github_id.is_some(),
                        user: u.username,
                        role: u.role,
                        created_at: rfc3339(u.created_at),
                        last_login: u.last_login.map(rfc3339),
                    })
                    .collect(),
            },
        ),
        Err(e) => internal(e),
    }
}

pub async fn add_user(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: NewUser = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    // `crabploy user add ana@example.com`: the email is the account (ADR 0038)
    let email = body.email.trim().to_lowercase();
    let passwordless = body.password.is_empty();
    if let Err(m) = crabploy_types::valid_email(&email).and_then(|_| {
        if passwordless {
            Ok(())
        } else {
            valid_password(&body.password)
        }
    }) {
        return bad(m);
    }
    if body.role == Role::Owner {
        return bad("the Owner role is not given to a new account: make the account, then `crabploy user transfer-owner <email>`");
    }
    if !can_assign(who.role, body.role) {
        return refuse(&state, who, ip, "user.add", &email, Action::ManageAdmins);
    }
    let hash = if passwordless {
        String::new()
    } else {
        match hash_blocking(&state, body.password).await {
            Ok(h) => h,
            Err(e) => return error_for(e),
        }
    };
    match state.store.create_user(&email, body.role, &hash) {
        Ok(Ok(())) => {
            // with email set up, the invitation goes out by itself (ADR 0042)
            let emailed = match state.store.get_user(&email) {
                Ok(Some(u)) => {
                    crate::notify::invite(&state, &u, &who.username, body.role)
                        == crate::notify::Sent::Sent
                }
                _ => false,
            };
            record(
                &state,
                Some(who),
                ip,
                "user.add",
                &email,
                "ok",
                &format!(
                    "{}{}",
                    body.role.as_str(),
                    if passwordless {
                        ", Google sign-in only"
                    } else {
                        ""
                    }
                ),
            );
            json(
                StatusCode::CREATED,
                &UserCreated {
                    ok: true,
                    user: email.clone(),
                    password: !passwordless,
                    emailed,
                },
            )
        }
        Ok(Err(_)) => error(
            StatusCode::CONFLICT,
            ErrorBody::new(
                code::ALREADY_EXISTS,
                format!("an account already has the email {email}"),
            ),
        ),
        Err(e) => internal(e),
    }
}

pub fn remove_user(
    state: &State,
    who: &Identity,
    ip: &PeerIp,
    name: &str,
    query: Option<&str>,
) -> Response<ApiBody> {
    let user = match state.store.get_user(name) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no account {name}")),
            )
        }
        Err(e) => return internal(e),
    };
    if user.role == Role::Owner && who.username == name {
        return error(
            StatusCode::CONFLICT,
            ErrorBody::new(
                code::STATE_CONFLICT,
                "that is the Owner, and there is always an Owner: hand the server over first with `crabploy user transfer-owner <email>`",
            ),
        );
    }
    if !can_manage_account(who.role, user.role) {
        return refuse(state, who, ip, "user.rm", name, Action::ManageAdmins);
    }
    let revoke_keys = query.is_some_and(|q| {
        q.split('&')
            .any(|kv| kv == "revoke_keys" || kv == "revoke_keys=1")
    });
    // how many sessions end with the account, for the answer and the audit log
    let sessions = state
        .store
        .list_sessions(Some(name), false, state.now())
        .map(|v| v.len())
        .unwrap_or(0);
    // API keys the user created keep working unless asked; say how many there are
    let keys_left = state
        .store
        .list_tokens(false)
        .map(|v| v.iter().filter(|t| t.owner == name && !t.revoked).count())
        .unwrap_or(0);
    let keys_revoked = if revoke_keys {
        state.store.revoke_keys_of(name).unwrap_or(0)
    } else {
        0
    };
    match state.store.delete_user(name) {
        Ok(_) => {
            record(
                state,
                Some(who),
                ip,
                "user.rm",
                name,
                "ok",
                &format!(
                    "{sessions} sessions ended, {keys_revoked} keys revoked, {} keys left",
                    keys_left.saturating_sub(keys_revoked)
                ),
            );
            json(
                StatusCode::OK,
                &UserRemoved {
                    ok: true,
                    sessions_ended: sessions,
                    keys_revoked,
                    keys_left: keys_left.saturating_sub(keys_revoked),
                },
            )
        }
        Err(e) => internal(e),
    }
}

pub async fn set_password(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    name: &str,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: SetPassword = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let own = is_self(who, name);
    // someone else's password: only a role that manages that account's role may reset it
    if !own && !may_manage(&state, who, name) {
        return refuse(
            &state,
            who,
            ip,
            "user.passwd",
            name,
            manage_action(&state, name),
        );
    }
    if let Err(m) = valid_password(&body.password) {
        return bad(m);
    }
    let user = match state.store.get_user(name) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no account {name}")),
            )
        }
        Err(e) => return internal(e),
    };
    // changing your own password needs the current one, even for an admin (a Google-only
    // account has none: it adds its first password with its session alone)
    if own && user.has_password() {
        // a stolen session must not be able to guess the password at leisure
        let now = state.now();
        let check_key = format!("pw:{name}");
        if state
            .accounts
            .blocked(&check_key, MAX_FAILS_ACCOUNT, FAIL_WINDOW_SECS, now)
        {
            return rate_limited("password checks");
        }
        let current = body.current.clone().unwrap_or_default();
        if current.len() > 1024
            || !verify_blocking(&state, user.password_hash.clone(), current).await
        {
            state.accounts.fail(&check_key, FAIL_WINDOW_SECS, now);
            record(
                &state,
                Some(who),
                ip,
                "user.passwd",
                name,
                "failed",
                "wrong current password",
            );
            return error(
                StatusCode::UNAUTHORIZED,
                ErrorBody::new(code::UNAUTHORIZED, "the current password is wrong"),
            );
        }
    }
    let hash = match hash_blocking(&state, body.password).await {
        Ok(h) => h,
        Err(e) => return error_for(e),
    };
    // your own change from a signed-in session keeps that session; everything else signs out
    let keep = own && who.kind == "session";
    let saved = if keep {
        state.store.set_password_keeping(name, &hash, &who.token_id)
    } else {
        state.store.set_password(name, &hash)
    };
    match saved {
        Ok(_) => {
            if own {
                state.accounts.clear(&format!("pw:{name}"));
            }
            crate::notify::notice(
                &state,
                name,
                crate::notify::Notice::PasswordChanged {
                    by: Some(who.username.clone()),
                },
            );
            record(
                &state,
                Some(who),
                ip,
                "user.passwd",
                name,
                "ok",
                if keep {
                    "other sessions revoked"
                } else {
                    "sessions revoked"
                },
            );
            json(
                StatusCode::OK,
                &PasswordChanged {
                    ok: true,
                    kept_session: keep,
                },
            )
        }
        Err(e) => internal(e),
    }
}

// ---- your account (ADR 0040) ------------------------------------------------------------------

/// `GET /v1/account`: your own account and its sign-in methods, for the account page.
pub fn account(state: &State, who: &Identity) -> Response<ApiBody> {
    let user = match state.store.get_user(&who.username) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return forbidden("this is not a person's account (an API key or the bootstrap key)")
        }
        Err(e) => return internal(e),
    };
    let providers = crate::oidc::configured(state)
        .into_iter()
        .map(|k| AccountProvider {
            provider: k.name().into(),
            label: k.label().into(),
            linked: user.provider_id(k.name()).is_some(),
            off: user.provider_off(k.name()),
        })
        .collect();
    let admin = matches!(user.role, Role::Owner | Role::Admin);
    json(
        StatusCode::OK,
        &AccountInfo {
            ok: true,
            password: user.has_password(),
            email_verified: user.email_verified,
            email: crate::notify::email_on(state),
            alerts: admin.then_some(!user.alerts_off),
            user: user.username,
            role: user.role,
            providers,
        },
    )
}

/// `POST /v1/account/signin/{provider}` turns a provider on for your own account again;
/// `DELETE` turns it off (and unlinks it). Only from a signed-in session, never with an API key,
/// and never your last way in.
pub fn set_signin(
    state: &Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    provider: &str,
    off: bool,
) -> Response<ApiBody> {
    let Some(kind) = crate::oidc::Kind::from_name(provider) else {
        return error(
            StatusCode::NOT_FOUND,
            ErrorBody::new(code::NOT_FOUND, "no such sign-in provider"),
        );
    };
    let action = if off {
        "account.signin-off"
    } else {
        "account.signin-on"
    };
    if who.kind != "session" {
        return forbidden(
            "sign-in methods change only from a signed-in session, not with an API key",
        );
    }
    let user = match state.store.get_user(&who.username) {
        Ok(Some(u)) => u,
        Ok(None) => return forbidden("this is not a person's account"),
        Err(e) => return internal(e),
    };
    if off {
        let on = crate::oidc::configured(state);
        let other_way = user.has_password()
            || on.iter().any(|k| {
                *k != kind && user.provider_id(k.name()).is_some() && !user.provider_off(k.name())
            });
        if !other_way {
            record(
                state,
                Some(who),
                ip,
                action,
                kind.name(),
                "failed",
                "last way to sign in",
            );
            return error(
                StatusCode::CONFLICT,
                ErrorBody::new(
                    code::STATE_CONFLICT,
                    format!("{} is your only way to sign in", kind.label()),
                )
                .hint("Set a password first, then turn it off."),
            );
        }
    }
    match state
        .store
        .set_provider_off(kind.name(), &who.username, off)
    {
        Ok(true) => {
            record(state, Some(who), ip, action, kind.name(), "ok", "");
            if off {
                crate::notify::notice(
                    state,
                    &who.username,
                    crate::notify::Notice::SignInRemoved {
                        provider: kind.label().to_owned(),
                    },
                );
            }
            json(StatusCode::OK, &Done { ok: true })
        }
        Ok(false) => forbidden("this is not a person's account"),
        Err(e) => internal(e),
    }
}

/// `PUT /v1/users/{name}/role` (Owner only, checked by the route): change an account's role.
/// The Owner role itself moves only with [`transfer_owner`].
pub async fn set_role(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    name: &str,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: SetRole = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body.role == Role::Owner {
        return bad(
            "the Owner role moves with `crabploy user transfer-owner <email>`, not with set-role",
        );
    }
    let user = match state.store.get_user(name) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no account {name}")),
            )
        }
        Err(e) => return internal(e),
    };
    if user.role == Role::Owner {
        return error(
            StatusCode::CONFLICT,
            ErrorBody::new(
                code::STATE_CONFLICT,
                "that is the Owner, and there is always an Owner: hand the server over first with `crabploy user transfer-owner <email>`",
            ),
        );
    }
    if user.role == body.role {
        return json(StatusCode::OK, &Done { ok: true });
    }
    if let Err(e) = state.store.set_role(name, body.role) {
        return internal(e);
    }
    // a key never outranks the account that made it: a demotion lowers that account's keys too
    let lowered = state.store.cap_keys_of(name, body.role).unwrap_or(0);
    record(
        &state,
        Some(who),
        ip,
        "user.set-role",
        name,
        "ok",
        &format!(
            "{} -> {}{}",
            user.role.as_str(),
            body.role.as_str(),
            if lowered > 0 {
                format!("; {lowered} API keys lowered to developer")
            } else {
                String::new()
            }
        ),
    );
    json(StatusCode::OK, &Done { ok: true })
}

/// `POST /v1/owner/transfer`: the Owner hands the server to another account and becomes an
/// Admin. Needs a login session (not an API key) and the Owner's password again.
pub async fn transfer_owner(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let mut body: TransferOwner = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    body.to = crabploy_types::account_key(&body.to);
    if who.role != Role::Owner || who.kind != "session" {
        record(
            &state,
            Some(who),
            ip,
            "owner.transfer",
            &body.to,
            "denied",
            "needs the Owner's own login session",
        );
        return forbidden(
            "ownership is handed over by the Owner, logged in with their password (not with an API key)",
        );
    }
    let now = state.now();
    let key = format!("u:{}", who.username);
    if state
        .accounts
        .blocked(&key, MAX_FAILS_ACCOUNT, FAIL_WINDOW_SECS, now)
    {
        return rate_limited("password attempts");
    }
    let me = match state.store.get_user(&who.username) {
        Ok(Some(u)) => u,
        _ => return forbidden("this account no longer exists"),
    };
    if !verify_blocking(&state, me.password_hash, body.password).await {
        state.accounts.fail(&key, FAIL_WINDOW_SECS, now);
        record(
            &state,
            Some(who),
            ip,
            "owner.transfer",
            &body.to,
            "failed",
            "wrong password",
        );
        return error(
            StatusCode::UNAUTHORIZED,
            ErrorBody::new(code::UNAUTHORIZED, "the password is wrong"),
        );
    }
    state.accounts.clear(&key);
    if body.to == who.username {
        return bad("you already are the Owner");
    }
    match state.store.get_user(&body.to) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no account {}", body.to)),
            )
        }
        Err(e) => return internal(e),
    }
    match state.store.transfer_owner(&who.username, &body.to) {
        Ok(true) => {
            record(
                &state,
                Some(who),
                ip,
                "owner.transfer",
                &body.to,
                "ok",
                &format!("{} is now an Admin, {} the Owner", who.username, body.to),
            );
            json(StatusCode::OK, &Done { ok: true })
        }
        Ok(false) => error(
            StatusCode::CONFLICT,
            ErrorBody::new(
                code::STATE_CONFLICT,
                "the hand-over did not apply: try again",
            ),
        ),
        Err(e) => internal(e),
    }
}

/// The permission that managing the account `name` needs: managing Developers, or (for an Admin
/// or the Owner) managing Admins. Used to word the refusal.
fn manage_action(state: &State, name: &str) -> Action {
    match state.store.get_user(name) {
        Ok(Some(u)) if u.role != Role::Developer => Action::ManageAdmins,
        _ => Action::ManageDevelopers,
    }
}

/// Is `who` the account `name` itself, signed in? An API key is not: it carries the name of the
/// account that made it but acts only with its own role, so a Developer CI key made by the Owner
/// must not change the Owner's email, password or sessions.
fn is_self(who: &Identity, name: &str) -> bool {
    who.kind == "session" && who.username == name
}

/// May `who` act on the account `name`: their own (signed in), or one whose role they may manage?
fn may_manage(state: &State, who: &Identity, name: &str) -> bool {
    if is_self(who, name) {
        return true;
    }
    match state.store.get_user(name) {
        Ok(Some(u)) => can_manage_account(who.role, u.role),
        // no such account: an Admin gets the "no such user" answer, anyone else a refusal
        _ => can(who.role, Action::ManageDevelopers),
    }
}

/// May `who` revoke or roll a key that belongs to the account `owner`? Its own keys, or keys of
/// an account whose role it may manage (an Admin never touches the Owner's or another Admin's
/// keys). Keys of a removed account are anyone's with the ManageKeys permission.
fn may_handle_keys_of(state: &State, who: &Identity, owner: &str) -> bool {
    if who.username == owner {
        return true;
    }
    match state.store.get_user(owner) {
        Ok(Some(u)) => can_manage_account(who.role, u.role),
        Ok(None) => true,
        Err(_) => false,
    }
}

pub fn forbidden(msg: &str) -> Response<ApiBody> {
    error(StatusCode::FORBIDDEN, ErrorBody::new(code::FORBIDDEN, msg))
}

// ---- API keys -------------------------------------------------------------------------------
//
// The invariant (ADR 0010): the server never holds a usable secret. A new secret is generated
// here, returned once in the response to the request that made it, and only its SHA-256 hash is
// stored. Lists, the audit log and error messages carry ids and labels, never a secret.

fn key_info(t: crate::store::TokenRow) -> KeyInfo {
    KeyInfo {
        id: t.id,
        label: t.label,
        role: t.role,
        kind: t.kind,
        owner: t.owner,
        created_at: rfc3339(t.created_at),
        last_used: t.last_used.map(rfc3339),
        expires_at: t.expires_at.map(rfc3339),
        revoked: t.revoked,
        rolled_from: t.rolled_from,
    }
}

pub fn list_keys(state: &State, query: Option<&str>) -> Response<ApiBody> {
    let all = query.is_some_and(|q| q.split('&').any(|kv| kv == "all" || kv == "all=1"));
    match state.store.list_tokens(all) {
        Ok(rows) => json(
            StatusCode::OK,
            &KeysResponse {
                ok: true,
                keys: rows.into_iter().map(key_info).collect(),
            },
        ),
        Err(e) => internal(e),
    }
}

fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.chars().count() <= 64 && !label.chars().any(char::is_control)
}

pub async fn add_key(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let ua = user_agent_of(&req);
    let body: NewKey = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    // Keys are made by people: a key that could make keys would let whoever holds it keep
    // access after it is revoked.
    if who.kind == "api_key" {
        record(
            &state,
            Some(who),
            ip,
            "key.add",
            "",
            "denied",
            "an API key cannot make API keys",
        );
        return forbidden(
            "an API key cannot make API keys: sign in with `crabploy login` and run `crabploy key add`",
        );
    }
    let label = body.label.trim();
    if !valid_label(label) {
        return bad("a key label has 1 to 64 characters, with no control characters");
    }
    if body.expires_in_days.is_some_and(|d| d == 0 || d > 3650) {
        return bad("expires_in_days is between 1 and 3650");
    }
    if !key_role_allowed(who.role, body.role) {
        record(
            &state,
            Some(who),
            ip,
            "key.add",
            label,
            "denied",
            &format!(
                "a {} key was asked for by a {}",
                body.role.as_str(),
                who.role.as_str()
            ),
        );
        return forbidden(&if body.role == Role::Owner {
            "an API key is never an Owner: use `--role admin` or `--role developer`".to_owned()
        } else {
            format!(
                "a key cannot have more power than the account that makes it: you are a {}, so use `--role {}` or lower",
                who.role.title(),
                who.role.as_str()
            )
        });
    }
    let key = auth::new_api_key();
    let id = auth::new_token_id();
    let now = state.now();
    let expires = body.expires_in_days.map(|d| now + i64::from(d) * 86_400);
    if let Err(e) = state.store.create_token(&NewToken {
        id: &id,
        hash: &auth::hash_key(&key),
        kind: "api_key",
        owner: &who.username,
        label,
        role: body.role,
        expires_at: expires,
        ip: ip.0.as_deref(),
        user_agent: ua.as_deref(),
        rolled_from: None,
        ttl_days: body.expires_in_days.map(i64::from),
        now,
    }) {
        return internal(e);
    }
    record(
        state.as_ref(),
        Some(who),
        ip,
        "key.add",
        &id,
        "ok",
        &format!("{} ({})", label, body.role.as_str()),
    );
    if who.kind == "session" {
        crate::notify::notice(
            &state,
            &who.username,
            crate::notify::Notice::ApiKeyCreated {
                label: label.to_owned(),
                role: body.role.as_str().to_owned(),
            },
        );
    }
    json(
        StatusCode::CREATED,
        &NewKeyResponse {
            ok: true,
            id,
            key,
            label: label.to_owned(),
            role: body.role,
            expires_at: expires.map(rfc3339),
        },
    )
}

pub fn revoke_key(state: &State, who: &Identity, ip: &PeerIp, id: &str) -> Response<ApiBody> {
    // only API keys: a session is ended with `DELETE /v1/sessions/{id}`, which checks its owner
    let row = match state.store.get_token(id) {
        Ok(Some(t)) if t.kind == "api_key" => t,
        Ok(_) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no key with id {id}")),
            )
        }
        Err(e) => return internal(e),
    };
    if !may_handle_keys_of(state, who, &row.owner) {
        return refuse(
            state,
            who,
            ip,
            "key.revoke",
            id,
            manage_action(state, &row.owner),
        );
    }
    match state.store.revoke_token(id) {
        Ok(true) => {
            record(state, Some(who), ip, "key.revoke", id, "ok", "");
            json(StatusCode::OK, &Done { ok: true })
        }
        Ok(false) => error(
            StatusCode::NOT_FOUND,
            ErrorBody::new(code::NOT_FOUND, format!("no key with id {id}")),
        ),
        Err(e) => internal(e),
    }
}

/// `POST /v1/keys/revoke`: every live API key of a user and/or with a label.
pub async fn revoke_keys(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: RevokeKeys = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body.user.is_none() && body.label.is_none() {
        return bad("name a user, a label, or both: revoking every key at once is not offered");
    }
    if let Some(u) = body.user.as_deref() {
        if !may_handle_keys_of(&state, who, u) {
            return refuse(
                &state,
                who,
                ip,
                "key.revoke-many",
                u,
                manage_action(&state, u),
            );
        }
    }
    // by label alone: only the keys whose owner this account may manage (worked out before the
    // store is locked for the revocation)
    let untouchable: Vec<String> = match state.store.list_users() {
        Ok(users) => users
            .into_iter()
            .filter(|u| u.username != who.username && !can_manage_account(who.role, u.role))
            .map(|u| u.username)
            .collect(),
        Err(e) => return internal(e),
    };
    let allowed = |owner: &str| !untouchable.iter().any(|u| u == owner);
    match state
        .store
        .revoke_keys_where(body.user.as_deref(), body.label.as_deref(), &allowed)
    {
        Ok(ids) => {
            record(
                &state,
                Some(who),
                ip,
                "key.revoke-many",
                &format!(
                    "user={} label={}",
                    body.user.as_deref().unwrap_or("*"),
                    body.label.as_deref().unwrap_or("*")
                ),
                "ok",
                &format!("{} keys: {}", ids.len(), ids.join(", ")),
            );
            json(
                StatusCode::OK,
                &RevokedResponse {
                    ok: true,
                    revoked: ids.len(),
                    ids,
                },
            )
        }
        Err(e) => internal(e),
    }
}

/// `POST /v1/keys/{id}/roll`: a new secret for the same key (same label, role and owner, and the
/// same expiry policy unless a new one is asked for). The old secret is revoked at once, or ends
/// after the grace period so CI can be updated without a gap. The new key has its own id and
/// remembers which key it replaced (`rolled_from`); the audit log records both.
pub async fn roll_key(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    id: &str,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let ua = user_agent_of(&req);
    let body: RollKey = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let grace = body.grace_secs.unwrap_or(0);
    if grace > MAX_ROLL_GRACE_SECS {
        return bad("the grace period is at most 30 days");
    }
    if body.expires_in_days.is_some_and(|d| d == 0 || d > 3650) {
        return bad("expires_in_days is between 1 and 3650");
    }
    let old = match state.store.get_token(id) {
        Ok(Some(t)) if t.kind == "api_key" => t,
        Ok(_) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no API key with id {id}")),
            )
        }
        Err(e) => return internal(e),
    };
    if !may_handle_keys_of(&state, who, &old.owner) {
        return refuse(
            &state,
            who,
            ip,
            "key.roll",
            id,
            manage_action(&state, &old.owner),
        );
    }
    let now = state.now();
    if old.revoked || old.expires_at.is_some_and(|e| e <= now) {
        let what = if old.revoked { "revoked" } else { "expired" };
        return error(
            StatusCode::CONFLICT,
            ErrorBody::new(code::STATE_CONFLICT, format!("key {id} is {what}"))
                .hint("Only a live key can be rolled. Create a new one with `crabploy key add`."),
        );
    }
    // the same lifetime policy: the days it was made with, else what its expiry implies
    let ttl_days = body
        .expires_in_days
        .map(i64::from)
        .or(old.ttl_days)
        .or_else(|| {
            old.expires_at
                .map(|e| ((e - old.created_at).max(86_400) + 86_399) / 86_400)
        });
    let expires = ttl_days.map(|d| now + d * 86_400);
    let key = auth::new_api_key();
    let new_id = auth::new_token_id();
    if let Err(e) = state.store.create_token(&NewToken {
        id: &new_id,
        hash: &auth::hash_key(&key),
        kind: "api_key",
        owner: &old.owner,
        label: &old.label,
        role: old.role,
        expires_at: expires,
        ip: ip.0.as_deref(),
        user_agent: ua.as_deref(),
        rolled_from: Some(&old.id),
        ttl_days,
        now,
    }) {
        return internal(e);
    }
    // end the old secret: now, or when the grace period is over (never later than it already was)
    let (old_revoked, valid_until) = if grace == 0 {
        match state.store.revoke_token(&old.id) {
            Ok(_) => (true, None),
            Err(e) => return internal(e),
        }
    } else {
        let until = now + grace as i64;
        let until = old.expires_at.map_or(until, |e| e.min(until));
        match state.store.set_token_expiry(&old.id, until) {
            Ok(_) => (false, Some(until)),
            Err(e) => return internal(e),
        }
    };
    record(
        &state,
        Some(who),
        ip,
        "key.roll",
        &new_id,
        "ok",
        &match valid_until {
            None => format!("replaces {}; the old secret was revoked", old.id),
            Some(u) => format!(
                "replaces {}; the old secret works until {}",
                old.id,
                rfc3339(u)
            ),
        },
    );
    json(
        StatusCode::CREATED,
        &RollKeyResponse {
            ok: true,
            id: new_id,
            key,
            label: old.label,
            role: old.role,
            expires_at: expires.map(rfc3339),
            rolled_from: old.id,
            old_revoked,
            old_valid_until: valid_until.map(rfc3339),
        },
    )
}

// ---- sessions -------------------------------------------------------------------------------

fn session_info(t: crate::store::TokenRow, current_id: &str, now: i64) -> SessionInfo {
    let revoked = t.revoked || t.expires_at.is_some_and(|e| e <= now);
    SessionInfo {
        current: t.id == current_id,
        id: t.id,
        user: t.owner,
        created_at: rfc3339(t.created_at),
        last_used: t.last_used.map(rfc3339),
        expires_at: t.expires_at.map(rfc3339),
        label: Some(t.label).filter(|l| !l.is_empty()),
        user_agent: t.user_agent,
        ip: t.ip,
        revoked,
    }
}

/// `GET /v1/sessions[?user=NAME][&all=1]`. An admin sees any user's sessions (every user's when
/// none is named); a member sees only their own. Revoked and expired ones are left out unless
/// `all=1`.
pub fn list_sessions(state: &State, who: &Identity, query: Option<&str>) -> Response<ApiBody> {
    let param = |name: &str| -> Option<String> {
        query?
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let all = query.is_some_and(|q| q.split('&').any(|kv| kv == "all" || kv == "all=1"));
    let wanted = param("user");
    let owner = if can(who.role, Action::ManageDevelopers) {
        wanted
    } else if who.kind != "session" {
        return forbidden("an API key has no sessions of its own: sign in to see yours");
    } else {
        match wanted {
            Some(u) if u != who.username => {
                return forbidden("a Developer can list only their own sessions")
            }
            _ => Some(who.username.clone()),
        }
    };
    let now = state.now();
    match state.store.list_sessions(owner.as_deref(), all, now) {
        Ok(rows) => json(
            StatusCode::OK,
            &SessionsResponse {
                ok: true,
                sessions: rows
                    .into_iter()
                    .map(|t| session_info(t, &who.token_id, now))
                    .collect(),
            },
        ),
        Err(e) => internal(e),
    }
}

/// `DELETE /v1/sessions/{id}`: sign one session out. An admin may end anyone's; a member only
/// their own. The session's next request fails.
pub fn revoke_session(state: &State, who: &Identity, ip: &PeerIp, id: &str) -> Response<ApiBody> {
    let row = match state.store.get_token(id) {
        Ok(Some(t)) if t.kind == "session" => t,
        Ok(_) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no session with id {id}")),
            )
        }
        Err(e) => return internal(e),
    };
    if !may_manage(state, who, &row.owner) {
        return refuse(
            state,
            who,
            ip,
            "session.revoke",
            id,
            manage_action(state, &row.owner),
        );
    }
    match state.store.revoke_token(id) {
        Ok(_) => {
            record(
                state,
                Some(who),
                ip,
                "session.revoke",
                id,
                "ok",
                &format!("session of {}", row.owner),
            );
            json(StatusCode::OK, &Done { ok: true })
        }
        Err(e) => internal(e),
    }
}

/// `DELETE /v1/users/{name}/sessions[?keep_current=1]`: sign a user out everywhere.
pub fn revoke_user_sessions(
    state: &State,
    who: &Identity,
    ip: &PeerIp,
    name: &str,
    query: Option<&str>,
) -> Response<ApiBody> {
    if !may_manage(state, who, name) {
        return refuse(
            state,
            who,
            ip,
            "session.revoke-all",
            name,
            manage_action(state, name),
        );
    }
    let keep = query.is_some_and(|q| {
        q.split('&')
            .any(|kv| kv == "keep_current" || kv == "keep_current=1")
    });
    let keep_id = (keep && who.username == name && who.kind == "session").then_some(&*who.token_id);
    match state.store.revoke_sessions_of(name, keep_id) {
        Ok(n) => {
            record(
                state,
                Some(who),
                ip,
                "session.revoke-all",
                name,
                "ok",
                &format!("{n} sessions"),
            );
            json(
                StatusCode::OK,
                &RevokedResponse {
                    ok: true,
                    revoked: n,
                    ids: vec![],
                },
            )
        }
        Err(e) => internal(e),
    }
}

// ---- audit ----------------------------------------------------------------------------------

/// `GET /v1/audit?since=<seconds ago>&limit=<n>`.
pub fn audit(state: &State, who: &Identity, query: Option<&str>) -> Response<ApiBody> {
    // Developers read the activity feed too (ADR 0035), without where people signed in from.
    let full = who.role >= Role::Admin;
    // `?since=<secs ago>&limit=&before=<id>&actor=<user>&app=<app>&kind=apps|access`
    let params: Vec<(String, String)> = url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .into_owned()
        .collect();
    let text = |name: &str| -> Option<String> {
        params
            .iter()
            .find(|(k, v)| k == name && !v.is_empty())
            .map(|(_, v)| v.clone())
    };
    let num = |name: &str| -> Option<i64> { text(name)?.parse().ok() };
    let kind = match text("kind").as_deref() {
        None | Some("all") => crate::store::AuditKind::All,
        Some("apps") => crate::store::AuditKind::Apps,
        Some("access") => crate::store::AuditKind::Access,
        Some(other) => return bad(format!("unknown kind {other:?}: use all, apps or access")),
    };
    let filter = crate::store::AuditFilter {
        since: num("since").map(|ago| state.now() - ago.max(0)),
        before: num("before"),
        actor: text("actor"),
        app: text("app"),
        kind,
        limit: num("limit").unwrap_or(100).clamp(1, 1000) as usize,
    };
    match state.store.list_audit(&filter) {
        Ok(rows) => json(
            StatusCode::OK,
            &AuditResponse {
                ok: true,
                entries: rows
                    .into_iter()
                    .map(|r| AuditEntry {
                        id: r.id,
                        at: rfc3339(r.at),
                        actor: r.actor,
                        token_id: if full { r.token_id } else { None },
                        action: r.action,
                        target: r.target,
                        result: r.result,
                        detail: r.detail,
                        ip: if full { r.ip } else { None },
                    })
                    .collect(),
            },
        ),
        Err(e) => internal(e),
    }
}

/// `PUT /v1/users/{account}/email`: give an account a new email (ADR 0038). Your own account, or
/// one your role manages. The account is renamed, and signs in with the new email.
pub async fn set_email(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    name: &str,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: SetEmail = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !may_manage(&state, who, name) {
        return refuse(
            &state,
            who,
            ip,
            "user.email",
            name,
            manage_action(&state, name),
        );
    }
    let email = body.email.trim().to_lowercase();
    if let Err(m) = crabploy_types::valid_email(&email) {
        return bad(m);
    }
    match state.store.set_email(name, &email) {
        Ok(Ok(Some(user))) => {
            // recorded under the new name, so the account's history reads as one person
            let me = Identity {
                username: if who.username == name {
                    user.clone()
                } else {
                    who.username.clone()
                },
                ..who.clone()
            };
            record(
                &state,
                Some(&me),
                ip,
                "user.email",
                &user,
                "ok",
                &format!("was {name}"),
            );
            if user != name {
                // the old address hears about it; the new one is asked to prove it is theirs
                crate::notify::notice(
                    &state,
                    name,
                    crate::notify::Notice::EmailChanged {
                        to: user.clone(),
                        by: Some(who.username.clone()),
                    },
                );
                if let Ok(Some(u)) = state.store.get_user(&user) {
                    crate::notify::verify(&state, &u);
                }
            }
            json(StatusCode::OK, &EmailSet { ok: true, user })
        }
        Ok(Ok(None)) => error(
            StatusCode::NOT_FOUND,
            ErrorBody::new(code::NOT_FOUND, format!("no account {name}")),
        ),
        Ok(Err(_)) => error(
            StatusCode::CONFLICT,
            ErrorBody::new(
                code::ALREADY_EXISTS,
                "another account already has that email",
            ),
        ),
        Err(e) => internal(e),
    }
}

// ---- email links (ADR 0042) -------------------------------------------------------------------

/// Forgot-password requests per client address in a window (a reset link costs an email).
const MAX_FORGOT_IP: u32 = 10;

/// `POST /v1/password/forgot`: email a reset link. The same answer whether or not an account
/// has that email, so nobody learns who has an account here.
pub async fn forgot_password(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: ForgotPassword = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !crate::notify::email_on(&state) {
        return error(
            StatusCode::CONFLICT,
            ErrorBody::new(code::STATE_CONFLICT, "this server does not send email")
                .hint("An admin can set a new password with `crabploy user passwd <email>`, or on the server with `crabployd reset-admin`."),
        );
    }
    let now = state.now();
    let ip_key = format!("forgot:{}", ip.0.as_deref().unwrap_or("?"));
    if state
        .accounts
        .blocked(&ip_key, MAX_FORGOT_IP, FAIL_WINDOW_SECS, now)
    {
        return rate_limited("password reset requests");
    }
    state.accounts.fail(&ip_key, FAIL_WINDOW_SECS, now);
    let key = crabploy_types::account_key(&body.email);
    if crabploy_types::valid_email(&key).is_ok() && body.email.len() <= 320 {
        if let Ok(Some(u)) = state.store.get_user(&key) {
            if crate::notify::reset(&state, &u) == crate::notify::Sent::Sent {
                record(
                    &state,
                    None,
                    &ip,
                    "password.forgot",
                    &u.username,
                    "ok",
                    "reset link emailed",
                );
            }
        }
    }
    json(StatusCode::OK, &Done { ok: true })
}

fn link_refused() -> Response<ApiBody> {
    error(
        StatusCode::GONE,
        ErrorBody::new(
            code::NOT_FOUND,
            "this link does not work any more: it was used, it expired, or a newer one was sent",
        )
        .hint("Ask for a new one."),
    )
}

/// `POST /v1/password/reset`: a new password with a reset or invitation link. Every session of
/// the account ends; the email counts as verified (the link reached it).
pub async fn reset_password(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: ResetPassword = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(m) = valid_password(&body.password) {
        return bad(m);
    }
    if body.token.len() > 128 {
        return link_refused();
    }
    let hash = auth::hash_key(body.token.trim());
    let taken = match state
        .store
        .mail_token_take(&hash, &["reset", "invite"], state.now())
    {
        Ok(t) => t,
        Err(e) => return internal(e),
    };
    let Some((kind, username, _)) = taken else {
        return link_refused();
    };
    let new_hash = match hash_blocking(&state, body.password).await {
        Ok(h) => h,
        Err(e) => return error_for(e),
    };
    match state.store.set_password(&username, &new_hash) {
        Ok(true) => {}
        Ok(false) => return link_refused(),
        Err(e) => return internal(e),
    }
    let _ = state.store.set_email_verified(&username);
    let what = if kind == "invite" {
        "invitation"
    } else {
        "reset link"
    };
    record(
        &state,
        None,
        &ip,
        "user.passwd",
        &username,
        "ok",
        &format!("by {what}; sessions revoked"),
    );
    if kind == "reset" {
        crate::notify::notice(
            &state,
            &username,
            crate::notify::Notice::PasswordChanged { by: None },
        );
    }
    json(
        StatusCode::OK,
        &LinkUsed {
            ok: true,
            user: username,
        },
    )
}

/// `POST /v1/email/verify`: the link from a "verify your email" message.
pub async fn verify_email(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: VerifyEmail = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body.token.len() > 128 {
        return link_refused();
    }
    let hash = auth::hash_key(body.token.trim());
    let taken = match state.store.mail_token_take(&hash, &["verify"], state.now()) {
        Ok(t) => t,
        Err(e) => return internal(e),
    };
    let Some((_, username, _)) = taken else {
        return link_refused();
    };
    let _ = state.store.set_email_verified(&username);
    record(&state, None, &ip, "email.verify", &username, "ok", "");
    json(
        StatusCode::OK,
        &LinkUsed {
            ok: true,
            user: username,
        },
    )
}

/// `POST /v1/account/verify`: send yourself a "verify your email" link.
pub fn send_verify(state: &Arc<State>, who: &Identity, ip: &PeerIp) -> Response<ApiBody> {
    let user = match state.store.get_user(&who.username) {
        Ok(Some(u)) => u,
        Ok(None) => return forbidden("this is not a person's account"),
        Err(e) => return internal(e),
    };
    if user.email_verified {
        return json(StatusCode::OK, &Done { ok: true });
    }
    match crate::notify::verify(state, &user) {
        crate::notify::Sent::Sent => {
            record(
                state,
                Some(who),
                ip,
                "email.verify-sent",
                &who.username,
                "ok",
                "",
            );
            json(StatusCode::OK, &Done { ok: true })
        }
        crate::notify::Sent::TooMany => rate_limited("verification emails"),
        crate::notify::Sent::Off => error(
            StatusCode::CONFLICT,
            ErrorBody::new(code::STATE_CONFLICT, "this server does not send email"),
        ),
    }
}

/// `PUT /v1/account/alerts`: turn your own failure alerts on or off.
pub async fn set_alerts(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: SetAlerts = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if who.kind != "session" {
        return forbidden(
            "alerts are changed from your own signed-in session, not with an API key",
        );
    }
    match state.store.set_alerts_off(&who.username, !body.on) {
        Ok(true) => {
            record(
                &state,
                Some(who),
                ip,
                if body.on {
                    "account.alerts-on"
                } else {
                    "account.alerts-off"
                },
                &who.username,
                "ok",
                "",
            );
            json(StatusCode::OK, &Done { ok: true })
        }
        Ok(false) => forbidden("this is not a person's account"),
        Err(e) => internal(e),
    }
}

/// A session for an account that just signed in with Google or GitHub (ADR 0032, 0039): the
/// same session token a password login gets, recorded with the method.
pub(crate) fn provider_session(
    state: &State,
    kind: crate::oidc::Kind,
    user: &crate::store::UserRow,
    label: Option<&str>,
    ip: &PeerIp,
    user_agent: Option<&str>,
    linked: bool,
) -> Result<LoginResponse, ErrorBody> {
    let (token, expires) = session_for(state, &user.username, label, &Origin { ip, user_agent })?;
    let _ = state.store.touch_login(&user.username);
    let who = Identity {
        username: user.username.clone(),
        role: user.role,
        token_id: "-".into(),
        kind: "session".into(),
        label: None,
        expires_at: None,
    };
    record(
        state,
        Some(&who),
        ip,
        &format!("login.{}", kind.name()),
        &user.username,
        "ok",
        &if linked {
            format!("first {} sign-in: account linked", kind.label())
        } else {
            String::new()
        },
    );
    Ok(LoginResponse {
        ok: true,
        token,
        user: user.username.clone(),
        role: user.role,
        expires_at: rfc3339(expires),
        first_admin: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_block_after_the_limit_and_clear_after_the_window() {
        let a = Accounts::new();
        for _ in 0..4 {
            a.fail("u:x", 900, 1000);
        }
        assert!(!a.blocked("u:x", 5, 900, 1000));
        a.fail("u:x", 900, 1001);
        assert!(a.blocked("u:x", 5, 900, 1002));
        assert!(!a.blocked("u:other", 5, 900, 1002));
        // the window ends 900 s after the first failure
        assert!(a.blocked("u:x", 5, 900, 1899));
        assert!(!a.blocked("u:x", 5, 900, 1900));
        // a success clears the counter
        for _ in 0..5 {
            a.fail("u:y", 900, 2000);
        }
        a.clear("u:y");
        assert!(!a.blocked("u:y", 5, 900, 2001));
    }
}
