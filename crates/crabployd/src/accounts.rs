//! Accounts, sessions, API keys and the audit log (slice 2, ADR 0010).
//!
//! Every way of logging in mints the same kind of token (`tokens` table, only its SHA-256 hash is
//! stored). The API middleware only ever sees a token, never how it was obtained.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crabploy_types::{
    code, valid_password, valid_username, AuditEntry, AuditResponse, Done, ErrorBody, KeyInfo,
    KeysResponse, LoginRequest, LoginResponse, NewKey, NewKeyResponse, NewUser, Role, SetPassword,
    UserInfo, UsersResponse, WhoAmI,
};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};

use crate::api::{error, error_for, json, read_json, ApiBody};
use crate::auth;
use crate::state::State;
use crate::util::{now_secs, rfc3339};

/// A session lasts this long after its last use.
pub const SESSION_SECS: i64 = 30 * 24 * 3600;
/// Failed logins allowed per account, and per client address, in one window.
const MAX_FAILS_ACCOUNT: u32 = 5;
const MAX_FAILS_IP: u32 = 20;
const FAIL_WINDOW_SECS: i64 = 15 * 60;
/// Wrong setup codes allowed per hour, from anywhere.
const MAX_CODE_FAILS: u32 = 10;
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
    let now = now_secs();
    let store_err = |e: crate::store::StoreError| ErrorBody::new(code::INTERNAL, e.to_string());
    // The slice 1 bootstrap key works only until the first admin exists.
    if auth::verify(&state.cfg.bootstrap_key_hash, token) {
        if state.store.count_admins().map_err(store_err)? == 0 {
            return Ok(Identity {
                username: "bootstrap".into(),
                role: Role::Admin,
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
        let _ = state.store.touch_token(&row.id, new_expiry);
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
    if let Err(e) = state.store.add_audit(
        actor,
        who.map(|w| w.token_id.as_str()),
        action,
        target,
        result,
        detail,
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

fn session_for(
    state: &State,
    username: &str,
    label: Option<&str>,
) -> Result<(String, i64), ErrorBody> {
    let token = auth::new_session_token();
    let expires = now_secs() + SESSION_SECS;
    state
        .store
        .create_token(
            &auth::new_token_id(),
            &auth::hash_key(&token),
            "session",
            username,
            label.unwrap_or(""),
            Role::Member, // unused for sessions: the account's current role applies
            Some(expires),
        )
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?;
    Ok((token, expires))
}

fn login_ok(
    state: &State,
    username: &str,
    role: Role,
    label: Option<&str>,
    first_admin: bool,
) -> Response<ApiBody> {
    match session_for(state, username, label) {
        Ok((token, expires)) => json(
            StatusCode::OK,
            &LoginResponse {
                ok: true,
                token,
                username: username.to_owned(),
                role,
                expires_at: rfc3339(expires),
                first_admin,
            },
        ),
        Err(e) => error_for(e),
    }
}

fn rate_limited(what: &str) -> Response<ApiBody> {
    error(
        StatusCode::TOO_MANY_REQUESTS,
        ErrorBody::new(code::RATE_LIMITED, format!("too many failed {what}"))
            .hint("Wait 15 minutes and try again. An admin can reset a password on the server with `crabployd reset-admin`."),
    )
}

/// `POST /v1/login`: password login, or first-admin creation with the setup code.
pub async fn login(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: LoginRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = now_secs();
    if body.code.is_some() {
        return first_admin(state, body, ip, now).await;
    }
    let ip_key = format!("ip:{}", ip.0.as_deref().unwrap_or("?"));
    let user_key = format!("u:{}", body.username);
    if state
        .accounts
        .blocked(&user_key, MAX_FAILS_ACCOUNT, FAIL_WINDOW_SECS, now)
        || state
            .accounts
            .blocked(&ip_key, MAX_FAILS_IP, FAIL_WINDOW_SECS, now)
    {
        record(
            &state,
            None,
            &ip,
            "login",
            &body.username,
            "denied",
            "rate limited",
        );
        return rate_limited("logins");
    }
    let user = if valid_username(&body.username).is_ok() && body.password.len() <= 1024 {
        match state.store.get_user(&body.username) {
            Ok(u) => u,
            Err(e) => return internal(e),
        }
    } else {
        None
    };
    let stored = user
        .as_ref()
        .map(|u| u.password_hash.clone())
        .unwrap_or_else(|| dummy_hash().to_owned());
    let matched = verify_blocking(&state, stored, body.password.clone()).await;
    match (user, matched) {
        (Some(u), true) => {
            state.accounts.clear(&user_key);
            let _ = state.store.touch_login(&u.username);
            let r = login_ok(&state, &u.username, u.role, body.label.as_deref(), false);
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
            state.accounts.fail(&ip_key, FAIL_WINDOW_SECS, now);
            record(
                &state,
                None,
                &ip,
                "login",
                &body.username,
                "failed",
                "wrong username or password",
            );
            // the same answer for a wrong password and a missing account
            error(
                StatusCode::UNAUTHORIZED,
                ErrorBody::new(code::UNAUTHORIZED, "wrong username or password"),
            )
        }
    }
}

async fn first_admin(
    state: Arc<State>,
    body: LoginRequest,
    ip: PeerIp,
    now: i64,
) -> Response<ApiBody> {
    let code_in = auth::normalize_setup_code(body.code.as_deref().unwrap_or(""));
    if state
        .accounts
        .blocked("setup-code", MAX_CODE_FAILS, CODE_WINDOW_SECS, now)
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
            .hint("On the server run `crabployd reset-admin --username <name>` to create or recover an admin."),
        );
    };
    if !auth::verify(expected, &code_in) {
        state.accounts.fail("setup-code", CODE_WINDOW_SECS, now);
        record(&state, None, &ip, "setup", "", "failed", "wrong setup code");
        return error(
            StatusCode::UNAUTHORIZED,
            ErrorBody::new(code::UNAUTHORIZED, "wrong setup code"),
        );
    }
    if let Err(m) = valid_username(&body.username).and_then(|_| valid_password(&body.password)) {
        return bad(m);
    }
    let hash = match hash_blocking(&state, body.password.clone()).await {
        Ok(h) => h,
        Err(e) => return error_for(e),
    };
    match state.store.create_user(&body.username, Role::Admin, &hash) {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            return error(
                StatusCode::CONFLICT,
                ErrorBody::new(code::ALREADY_EXISTS, "that username is taken"),
            )
        }
        Err(e) => return internal(e),
    }
    let _ = state.store.meta_set("setup_code_spent", &rfc3339(now));
    let _ = state.store.touch_login(&body.username);
    let r = login_ok(
        &state,
        &body.username,
        Role::Admin,
        body.label.as_deref(),
        true,
    );
    let who = Identity {
        username: body.username.clone(),
        role: Role::Admin,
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
        &body.username,
        "ok",
        "first admin created with the setup code",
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
            username: who.username.clone(),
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
                        username: u.username,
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
    if let Err(m) = valid_username(&body.username).and_then(|_| valid_password(&body.password)) {
        return bad(m);
    }
    let hash = match hash_blocking(&state, body.password).await {
        Ok(h) => h,
        Err(e) => return error_for(e),
    };
    match state.store.create_user(&body.username, body.role, &hash) {
        Ok(Ok(())) => {
            record(
                &state,
                Some(who),
                ip,
                "user.add",
                &body.username,
                "ok",
                body.role.as_str(),
            );
            json(StatusCode::CREATED, &Done { ok: true })
        }
        Ok(Err(_)) => error(
            StatusCode::CONFLICT,
            ErrorBody::new(code::ALREADY_EXISTS, "that username is taken"),
        ),
        Err(e) => internal(e),
    }
}

pub fn remove_user(state: &State, who: &Identity, ip: &PeerIp, name: &str) -> Response<ApiBody> {
    let user = match state.store.get_user(name) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no user named {name}")),
            )
        }
        Err(e) => return internal(e),
    };
    if user.role == Role::Admin && state.store.count_admins().unwrap_or(0) <= 1 {
        return error(
            StatusCode::CONFLICT,
            ErrorBody::new(
                code::STATE_CONFLICT,
                "that is the last admin; add another admin first",
            ),
        );
    }
    match state.store.delete_user(name) {
        Ok(_) => {
            record(state, Some(who), ip, "user.rm", name, "ok", "");
            json(StatusCode::OK, &Done { ok: true })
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
    let own = who.kind == "session" && who.username == name;
    if who.role != Role::Admin && !own {
        record(
            &state,
            Some(who),
            ip,
            "user.passwd",
            name,
            "denied",
            "not your account",
        );
        return forbidden("members can change only their own password");
    }
    if let Err(m) = valid_password(&body.password) {
        return bad(m);
    }
    let user = match state.store.get_user(name) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, format!("no user named {name}")),
            )
        }
        Err(e) => return internal(e),
    };
    // changing your own password needs the current one, even for an admin
    if own {
        let current = body.current.clone().unwrap_or_default();
        if !verify_blocking(&state, user.password_hash.clone(), current).await {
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
    match state.store.set_password(name, &hash) {
        Ok(_) => {
            record(
                &state,
                Some(who),
                ip,
                "user.passwd",
                name,
                "ok",
                "sessions revoked",
            );
            json(StatusCode::OK, &Done { ok: true })
        }
        Err(e) => internal(e),
    }
}

pub fn forbidden(msg: &str) -> Response<ApiBody> {
    error(StatusCode::FORBIDDEN, ErrorBody::new(code::FORBIDDEN, msg))
}

// ---- API keys -------------------------------------------------------------------------------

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

pub async fn add_key(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body: NewKey = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let label = body.label.trim();
    if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
        return bad("a key label has 1 to 64 characters, with no control characters");
    }
    if body.expires_in_days.is_some_and(|d| d == 0 || d > 3650) {
        return bad("expires_in_days is between 1 and 3650");
    }
    let key = auth::new_api_key();
    let id = auth::new_token_id();
    let expires = body
        .expires_in_days
        .map(|d| now_secs() + i64::from(d) * 86_400);
    if let Err(e) = state.store.create_token(
        &id,
        &auth::hash_key(&key),
        "api_key",
        &who.username,
        label,
        body.role,
        expires,
    ) {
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

// ---- audit ----------------------------------------------------------------------------------

/// `GET /v1/audit?since=<seconds ago>&limit=<n>`.
pub fn audit(state: &State, query: Option<&str>) -> Response<ApiBody> {
    let num = |name: &str| -> Option<i64> {
        query?
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{name}="))?.parse().ok())
    };
    let since = num("since").map(|ago| now_secs() - ago.max(0));
    let limit = num("limit").unwrap_or(100).clamp(1, 1000) as usize;
    match state.store.list_audit(since, limit) {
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
                        token_id: r.token_id,
                        action: r.action,
                        target: r.target,
                        result: r.result,
                        detail: r.detail,
                        ip: r.ip,
                    })
                    .collect(),
            },
        ),
        Err(e) => internal(e),
    }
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
