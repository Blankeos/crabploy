//! Slice 2: logins, the setup code, roles, API keys, revocation and the audit log, through the
//! real HTTP API (in process, no Docker needed).

use crate::common::*;
use crabploy_types::{
    AuditResponse, ErrorResponse, KeysResponse, LoginResponse, NewKeyResponse, Role, UsersResponse,
    WhoAmI,
};
use crabployd::auth::hash_key;
use hyper::Method;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";

async fn server() -> (
    std::net::SocketAddr,
    std::sync::Arc<crabployd::state::State>,
) {
    let mut cfg = test_config(18080);
    cfg.setup_code_hash = Some(hash_key(CODE));
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
    (addr, state)
}

fn json(v: serde_json::Value) -> String {
    v.to_string()
}

async fn login(addr: std::net::SocketAddr, user: &str, pw: &str) -> Reply {
    call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&json(serde_json::json!({"email": user, "password": pw}))),
    )
    .await
}

/// Creates the first admin with the setup code and returns its session token.
async fn first_admin(addr: std::net::SocketAddr, name: &str) -> String {
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&json(
            serde_json::json!({"code": CODE, "email": name, "password": PASSWORD}),
        )),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let l: LoginResponse = serde_json::from_str(&r.body).unwrap();
    assert!(l.first_admin && l.role == Role::Owner);
    l.token
}

async fn add_member(addr: std::net::SocketAddr, admin: &str, name: &str) {
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(admin),
        Some(&json(
            serde_json::json!({"email": name, "password": PASSWORD, "role": "member"}),
        )),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
}

fn error_code(r: &Reply) -> String {
    serde_json::from_str::<ErrorResponse>(&r.body)
        .unwrap_or_else(|e| panic!("not an error body ({e}): {}", r.body))
        .error
        .code
}

#[tokio::test]
async fn the_bootstrap_key_works_until_the_first_admin_exists_then_stops() {
    let (addr, _) = server().await;
    assert_eq!(
        call(addr, Method::GET, "/v1/whoami", Some(KEY), None)
            .await
            .status,
        200
    );
    let admin = first_admin(addr, "carlo@example.com").await;
    // the admin's session works
    let r = call(addr, Method::GET, "/v1/whoami", Some(&admin), None).await;
    let w: WhoAmI = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        (w.user.as_str(), w.role, w.kind.as_str()),
        ("carlo@example.com", Role::Owner, "session")
    );
    assert!(w.expires_at.is_some());
    // the bootstrap key no longer does, and the message says why
    let r = call(addr, Method::GET, "/v1/status", Some(KEY), None).await;
    assert_eq!(r.status, 401);
    assert!(r.body.contains("retired"), "{}", r.body);
}

#[tokio::test]
async fn the_setup_code_is_checked_validated_and_spent_once() {
    let (addr, _) = server().await;
    let attempt = |code: &str, user: &str, pw: &str| {
        let body = json(serde_json::json!({"code": code, "email": user, "password": pw}));
        async move { call(addr, Method::POST, "/v1/login", None, Some(&body)).await }
    };
    // wrong code
    let r = attempt("ZZZZZ-ZZZZZ", "carlo@example.com", PASSWORD).await;
    assert_eq!((r.status, error_code(&r).as_str()), (401, "unauthorized"));
    // right code but a weak password or a bad username: rejected, and the code is NOT spent
    assert_eq!(
        attempt(CODE, "carlo@example.com", "short").await.status,
        400
    );
    assert_eq!(attempt(CODE, "Not Valid!", PASSWORD).await.status, 400);
    // typed sloppily (lower case, no dash) it still works
    let r = attempt("abcde23456", "carlo@example.com", PASSWORD).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // a second use is refused
    let r = attempt(CODE, "mallory", PASSWORD).await;
    assert_eq!((r.status, error_code(&r).as_str()), (409, "already_exists"));
    // and the password of the new admin works for a normal login
    assert_eq!(login(addr, "carlo@example.com", PASSWORD).await.status, 200);
}

#[tokio::test]
async fn wrong_password_and_unknown_user_look_the_same_and_repeated_failures_are_rate_limited() {
    let (addr, _) = server().await;
    first_admin(addr, "carlo@example.com").await;
    let wrong = login(addr, "carlo@example.com", "not the password").await;
    let unknown = login(addr, "nobody@example.com", "not the password").await;
    assert_eq!((wrong.status, unknown.status), (401, 401));
    assert_eq!(
        wrong.body, unknown.body,
        "no hint about which accounts exist"
    );
    // 5 failures per account in a window: the 6th attempt is refused, even with the right password
    for _ in 0..4 {
        assert_eq!(
            login(addr, "carlo@example.com", "not the password")
                .await
                .status,
            401
        );
    }
    let r = login(addr, "carlo@example.com", PASSWORD).await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(error_code(&r), "rate_limited");
    // other accounts are not affected by that lockout
    assert_eq!(login(addr, "nobody@example.com", "x").await.status, 401);
}

/// guessing at the Owner's name from elsewhere does not lock the
/// Owner out; the lockout is per account and address.
#[tokio::test]
async fn failed_logins_from_one_address_do_not_lock_the_account_out_elsewhere() {
    let (addr, _) = server().await;
    first_admin(addr, "carlo@example.com").await;
    let body = |pw: &str| json(serde_json::json!({"email": "carlo@example.com", "password": pw}));
    let from = |ip: &'static str, pw: &str| {
        let b = body(pw);
        async move { call_from(addr, Some(ip), Method::POST, "/v1/login", None, Some(&b)).await }
    };
    for _ in 0..5 {
        assert_eq!(from("203.0.113.9", "wrong guess").await.status, 401);
    }
    assert_eq!(
        from("203.0.113.9", PASSWORD).await.status,
        429,
        "the guesser is stopped"
    );
    let r = from("198.51.100.7", PASSWORD).await;
    assert_eq!(
        r.status, 200,
        "the Owner, elsewhere, still signs in: {}",
        r.body
    );
}

/// Only requests the proxy marked can set the client address: a process on the server that
/// talks to the API port directly and claims an address is recorded as itself.
#[tokio::test]
async fn only_requests_marked_by_the_proxy_can_set_the_client_address() {
    let (addr, _) = server().await;
    let owner = first_admin(addr, "carlo@example.com").await;
    let b = json(serde_json::json!({"email": "carlo@example.com", "password": "wrong guess"}));
    let claim = |headers: &'static [(&'static str, &'static str)]| {
        let b = b.clone();
        async move { call_with_headers(addr, Method::POST, "/v1/login", headers, Some(&b)).await }
    };
    claim(&[("x-forwarded-for", "203.0.113.9")]).await;
    claim(&[
        ("x-forwarded-for", "198.51.100.7"),
        ("x-crabploy-proxy", "a guessed mark"),
    ])
    .await;
    call_from(
        addr,
        Some("192.0.2.44"),
        Method::POST,
        "/v1/login",
        None,
        Some(&b),
    )
    .await;

    let r = call(addr, Method::GET, "/v1/audit?limit=50", Some(&owner), None).await;
    let log: AuditResponse = serde_json::from_str(&r.body).unwrap();
    let mut ips: Vec<String> = log
        .entries
        .iter()
        .filter(|e| e.action == "login" && e.result == "failed")
        .filter_map(|e| e.ip.clone())
        .collect();
    ips.sort();
    assert_eq!(ips, ["127.0.0.1", "127.0.0.1", "192.0.2.44"], "{}", r.body);
}

/// a login name that cannot be an account is never written to the
/// audit log (it could be huge or carry terminal escapes), and refused rate-limited tries add no
/// rows, so a flood cannot push the real records out.
#[tokio::test]
async fn junk_login_names_and_refused_tries_do_not_fill_the_audit_log() {
    let (addr, _) = server().await;
    let owner = first_admin(addr, "carlo@example.com").await;
    let junk = format!(
        "x\n2026-01-01 carlo user.add eve ok\u{1b}[2J{}",
        "A".repeat(10_000)
    );
    for _ in 0..30 {
        let b = json(serde_json::json!({"email": junk, "password": "nope"}));
        call(addr, Method::POST, "/v1/login", None, Some(&b)).await;
    }
    let r = call(addr, Method::GET, "/v1/audit?limit=500", Some(&owner), None).await;
    let log: AuditResponse = serde_json::from_str(&r.body).unwrap();
    let logins: Vec<_> = log.entries.iter().filter(|e| e.action == "login").collect();
    // 5 failures for that name from this address, then refusals that are not written
    assert_eq!(logins.len(), 5, "{logins:?}");
    for e in logins {
        assert_eq!(e.target, "(not a valid email)");
    }
    assert!(!r.body.contains("user.add eve"), "{}", r.body);
}

#[tokio::test]
async fn setup_code_guessing_is_rate_limited() {
    let (addr, _) = server().await;
    for _ in 0..10 {
        let r = call(
            addr,
            Method::POST,
            "/v1/login",
            None,
            Some(&json(
                serde_json::json!({"code": "AAAAA-AAAAA", "email": "x", "password": PASSWORD}),
            )),
        )
        .await;
        assert_eq!(r.status, 401);
    }
    // now even the right code is refused for a while
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&json(
            serde_json::json!({"code": CODE, "email": "carlo@example.com", "password": PASSWORD}),
        )),
    )
    .await;
    assert_eq!(r.status, 429, "{}", r.body);
}

/// Someone guessing setup codes from one address doesn't stop the person with the real code,
/// from elsewhere, creating the first account.
#[tokio::test]
async fn setup_code_guessing_from_one_address_does_not_block_another() {
    let (addr, _) = server().await;
    let guess =
        json(serde_json::json!({"code": "AAAAA-AAAAA", "email": "x", "password": PASSWORD}));
    for _ in 0..10 {
        let r = call_from(
            addr,
            Some("203.0.113.9"),
            Method::POST,
            "/v1/login",
            None,
            Some(&guess),
        )
        .await;
        assert_eq!(r.status, 401);
    }
    let r = call_from(
        addr,
        Some("203.0.113.9"),
        Method::POST,
        "/v1/login",
        None,
        Some(&guess),
    )
    .await;
    assert_eq!(r.status, 429, "the guesser is stopped: {}", r.body);
    let real =
        json(serde_json::json!({"code": CODE, "email": "carlo@example.com", "password": PASSWORD}));
    let r = call_from(
        addr,
        Some("198.51.100.7"),
        Method::POST,
        "/v1/login",
        None,
        Some(&real),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[tokio::test]
async fn a_member_can_read_and_deploy_but_not_manage_accounts_keys_audit_or_destroy() {
    let (addr, _) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    add_member(addr, &admin, "dev@example.com").await;
    let l: LoginResponse =
        serde_json::from_str(&login(addr, "dev@example.com", PASSWORD).await.body).unwrap();
    let member = l.token;
    assert_eq!(l.role, Role::Developer);

    // allowed: read routes
    assert_eq!(
        call(addr, Method::GET, "/v1/status", Some(&member), None)
            .await
            .status,
        200
    );
    assert_eq!(
        call(addr, Method::GET, "/v1/whoami", Some(&member), None)
            .await
            .status,
        200
    );
    // forbidden: everything that manages the server
    for (m, path, body) in [
        (Method::GET, "/v1/users", None),
        (
            Method::POST,
            "/v1/users",
            Some(r#"{"email":"x","password":"a long enough password","role":"admin"}"#),
        ),
        (Method::DELETE, "/v1/users/carlo@example.com", None),
        (Method::GET, "/v1/keys", None),
        (
            Method::POST,
            "/v1/keys",
            Some(r#"{"label":"ci","role":"member"}"#),
        ),
        (Method::DELETE, "/v1/keys/t_whatever", None),
        (Method::DELETE, "/v1/apps/myapp", None),
    ] {
        let r = call(addr, m.clone(), path, Some(&member), body).await;
        assert_eq!(r.status, 403, "{m} {path}: {}", r.body);
        assert_eq!(error_code(&r), "forbidden");
    }
    // the denial is in the audit log, with who tried it
    let r = call(addr, Method::GET, "/v1/audit?limit=50", Some(&admin), None).await;
    let a: AuditResponse = serde_json::from_str(&r.body).unwrap();
    assert!(
        a.entries.iter().any(|e| e.actor == "dev@example.com"
            && e.action == "destroy"
            && e.target == "myapp"
            && e.result == "denied"),
        "{:?}",
        a.entries
    );
}

#[tokio::test]
async fn api_keys_are_created_listed_used_and_revoked_and_the_next_call_fails() {
    let (addr, _) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    let r = call(
        addr,
        Method::POST,
        "/v1/keys",
        Some(&admin),
        Some(r#"{"label":"github-ci","role":"member","expires_in_days":90}"#),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let k: NewKeyResponse = serde_json::from_str(&r.body).unwrap();
    assert!(k.key.starts_with("cbk_") && k.expires_at.is_some());

    // CI uses it as a bearer token; it has the role it was created with
    let w: WhoAmI = serde_json::from_str(
        &call(addr, Method::GET, "/v1/whoami", Some(&k.key), None)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(
        (w.kind.as_str(), w.role, w.label.as_deref()),
        ("api_key", Role::Developer, Some("github-ci"))
    );
    assert_eq!(
        call(addr, Method::GET, "/v1/keys", Some(&k.key), None)
            .await
            .status,
        403
    );

    // the list shows it, never the secret
    let r = call(addr, Method::GET, "/v1/keys", Some(&admin), None).await;
    assert!(!r.body.contains(&k.key));
    let list: KeysResponse = serde_json::from_str(&r.body).unwrap();
    assert!(list
        .keys
        .iter()
        .any(|x| x.id == k.id && x.label == "github-ci" && !x.revoked));

    // revoke: the very next call with it fails
    let r = call(
        addr,
        Method::DELETE,
        &format!("/v1/keys/{}", k.id),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = call(addr, Method::GET, "/v1/whoami", Some(&k.key), None).await;
    assert_eq!(r.status, 401);
    assert!(r.body.contains("revoked"), "{}", r.body);
    // revoking something that does not exist is a 404
    assert_eq!(
        call(addr, Method::DELETE, "/v1/keys/t_nope", Some(&admin), None)
            .await
            .status,
        404
    );
    // bad input
    for body in [
        r#"{"label":"","role":"member"}"#,
        r#"{"label":"x","role":"member","expires_in_days":0}"#,
    ] {
        assert_eq!(
            call(addr, Method::POST, "/v1/keys", Some(&admin), Some(body))
                .await
                .status,
            400
        );
    }
}

#[tokio::test]
async fn expired_tokens_fail_and_a_session_ends_at_logout() {
    let (addr, state) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    // an API key that expired a minute ago
    let key = crabployd::auth::new_api_key();
    state
        .store
        .create_token(&crabployd::store::NewToken {
            id: "t_old",
            hash: &hash_key(&key),
            kind: "api_key",
            owner: "carlo@example.com",
            label: "old",
            role: Role::Developer,
            expires_at: Some(crabployd::util::now_secs() - 60),
            ip: None,
            user_agent: None,
            rolled_from: None,
            ttl_days: None,
            now: crabployd::util::now_secs(),
        })
        .unwrap();
    let r = call(addr, Method::GET, "/v1/whoami", Some(&key), None).await;
    assert_eq!(r.status, 401);
    assert!(r.body.contains("expired"), "{}", r.body);

    // logout revokes this session only
    let other: LoginResponse =
        serde_json::from_str(&login(addr, "carlo@example.com", PASSWORD).await.body).unwrap();
    assert_eq!(
        call(addr, Method::POST, "/v1/logout", Some(&other.token), None)
            .await
            .status,
        200
    );
    assert_eq!(
        call(addr, Method::GET, "/v1/whoami", Some(&other.token), None)
            .await
            .status,
        401
    );
    assert_eq!(
        call(addr, Method::GET, "/v1/whoami", Some(&admin), None)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn passwords_users_and_the_last_admin() {
    let (addr, _) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    add_member(addr, &admin, "dev@example.com").await;
    // duplicate
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&admin),
        Some(&json(
            serde_json::json!({"email": "dev@example.com", "password": PASSWORD, "role": "member"}),
        )),
    )
    .await;
    assert_eq!((r.status, error_code(&r).as_str()), (409, "already_exists"));

    let member: LoginResponse =
        serde_json::from_str(&login(addr, "dev@example.com", PASSWORD).await.body).unwrap();
    let elsewhere: LoginResponse =
        serde_json::from_str(&login(addr, "dev@example.com", PASSWORD).await.body).unwrap();
    // a member changes their own password only with the current one, and not anyone else's
    let path = "/v1/users/dev@example.com/password";
    let wrong = call(
        addr,
        Method::PUT,
        path,
        Some(&member.token),
        Some(&json(
            serde_json::json!({"password": "another long password", "current": "wrong"}),
        )),
    )
    .await;
    assert_eq!(wrong.status, 401);
    let other = call(
        addr,
        Method::PUT,
        "/v1/users/carlo@example.com/password",
        Some(&member.token),
        Some(&json(
            serde_json::json!({"password": "another long password"}),
        )),
    )
    .await;
    assert_eq!(other.status, 403);
    let ok = call(
        addr,
        Method::PUT,
        path,
        Some(&member.token),
        Some(&json(
            serde_json::json!({"password": "another long password", "current": PASSWORD}),
        )),
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    assert!(ok.body.contains(r#""kept_session":true"#), "{}", ok.body);
    // the session that changed it stays signed in, the member's other sessions were revoked,
    // the old password no longer works, the new one does
    let whoami = |t: String| async move {
        call(addr, Method::GET, "/v1/whoami", Some(&t), None)
            .await
            .status
    };
    assert_eq!(whoami(member.token.clone()).await, 200);
    assert_eq!(whoami(elsewhere.token.clone()).await, 401);
    assert_eq!(login(addr, "dev@example.com", PASSWORD).await.status, 401);
    assert_eq!(
        login(addr, "dev@example.com", "another long password")
            .await
            .status,
        200
    );
    // an admin can set anyone's password without the current one
    let r = call(
        addr,
        Method::PUT,
        path,
        Some(&admin),
        Some(&json(
            serde_json::json!({"password": "set by the admin ok"}),
        )),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // listing
    let r = call(addr, Method::GET, "/v1/users", Some(&admin), None).await;
    let users: UsersResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(users.users.len(), 2);
    assert!(
        !r.body.contains("argon2"),
        "password hashes never leave the server"
    );

    // the last admin cannot be removed; a member can
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/carlo@example.com",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!((r.status, error_code(&r).as_str()), (409, "conflict"));
    assert_eq!(
        call(
            addr,
            Method::DELETE,
            "/v1/users/dev@example.com",
            Some(&admin),
            None
        )
        .await
        .status,
        200
    );
    assert_eq!(
        login(addr, "dev@example.com", "set by the admin ok")
            .await
            .status,
        401
    );
    assert_eq!(
        call(
            addr,
            Method::DELETE,
            "/v1/users/dev@example.com",
            Some(&admin),
            None
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn the_audit_log_records_logins_setup_and_key_changes_newest_first() {
    let (addr, _) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    let _ = login(addr, "carlo@example.com", "wrong wrong wrong").await;
    let r = call(
        addr,
        Method::POST,
        "/v1/keys",
        Some(&admin),
        Some(r#"{"label":"ci","role":"member"}"#),
    )
    .await;
    let k: NewKeyResponse = serde_json::from_str(&r.body).unwrap();
    let r = call(addr, Method::GET, "/v1/audit", Some(&admin), None).await;
    let a: AuditResponse = serde_json::from_str(&r.body).unwrap();
    let find = |action: &str, result: &str| {
        a.entries
            .iter()
            .find(|e| e.action == action && e.result == result)
    };
    assert!(find("setup", "ok").is_some(), "{:?}", a.entries);
    let failed = find("login", "failed").expect("failed login is recorded");
    assert_eq!(failed.target, "carlo@example.com");
    assert_eq!(failed.actor, "-", "an unauthenticated attempt has no actor");
    let added = find("key.add", "ok").expect("key creation is recorded");
    assert_eq!(
        (added.actor.as_str(), added.target.as_str()),
        ("carlo@example.com", k.id.as_str())
    );
    // newest first
    assert!(a.entries.windows(2).all(|w| w[0].id > w[1].id));
    // neither the key secret nor any password is ever written to it
    assert!(!r.body.contains(&k.key) && !r.body.contains(PASSWORD));
    // `since` and `limit` filter
    let r = call(
        addr,
        Method::GET,
        "/v1/audit?since=3600&limit=2",
        Some(&admin),
        None,
    )
    .await;
    let few: AuditResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(few.entries.len(), 2);
    assert_eq!(few.entries[0].id, a.entries[0].id.max(few.entries[0].id));
}

#[tokio::test]
async fn method_and_route_errors_keep_the_agreed_shape() {
    let (addr, _) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    // login needs no token but only accepts POST
    assert_eq!(
        call(addr, Method::GET, "/v1/login", Some(&admin), None)
            .await
            .status,
        405
    );
    // a bad login body is a 400 in the standard shape
    let r = call(addr, Method::POST, "/v1/login", None, Some("{nope")).await;
    assert_eq!((r.status, error_code(&r).as_str()), (400, "bad_request"));
    // no token at all
    for (m, p) in [
        (Method::GET, "/v1/whoami"),
        (Method::GET, "/v1/users"),
        (Method::GET, "/v1/audit"),
    ] {
        assert_eq!(call(addr, m, p, None, None).await.status, 401);
    }
}

#[tokio::test]
async fn a_member_may_destroy_a_preview_but_not_a_real_app() {
    let (addr, state) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    add_member(addr, &admin, "dev@example.com").await;
    let member: LoginResponse =
        serde_json::from_str(&login(addr, "dev@example.com", PASSWORD).await.body).unwrap();
    let mut real = spec("shop", "shop.example.com");
    real.protected = false;
    state.store.upsert_app(&real).unwrap();
    let mut pv = spec("shop-pr-7", "pr-7.shop.example.com");
    pv.preview = "pr-7".into();
    state.store.upsert_app(&pv).unwrap();

    let r = call(
        addr,
        Method::DELETE,
        "/v1/apps/shop",
        Some(&member.token),
        None,
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);
    // for the preview the role check passes (what happens next needs Docker, so only the 403 matters)
    let r = call(
        addr,
        Method::DELETE,
        "/v1/apps/shop-pr-7",
        Some(&member.token),
        None,
    )
    .await;
    assert_ne!(r.status, 403, "{}", r.body);
    // an admin may destroy a real app: not forbidden either
    let r = call(addr, Method::DELETE, "/v1/apps/shop", Some(&admin), None).await;
    assert_ne!(r.status, 403, "{}", r.body);
}

#[tokio::test]
async fn a_new_email_renames_the_account_and_the_session_keeps_working() {
    let (addr, _) = server().await;
    let token = first_admin(addr, "carlo@example.com").await;
    let r = call(
        addr,
        Method::PUT,
        "/v1/users/carlo@example.com/email",
        Some(&token),
        Some(r#"{"email":"Carlo.T@Example.com"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // the session keeps working, now under the new name
    let w: WhoAmI = serde_json::from_str(
        &call(addr, Method::GET, "/v1/whoami", Some(&token), None)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(w.user, "carlo.t@example.com");
    assert_eq!(
        login(addr, "carlo@example.com", PASSWORD).await.status,
        401,
        "the old email no longer signs in"
    );
    assert_eq!(
        login(addr, "CARLO.T@example.com", PASSWORD).await.status,
        200
    );

    // people are named by email, in paths too (as browsers encode them), and nothing else is one
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&token),
        Some(r#"{"email":"dev","password":"a long enough password"}"#),
    )
    .await;
    assert_eq!(
        (r.status, error_code(&r).as_str()),
        (400, "bad_request"),
        "{}",
        r.body
    );
    assert_eq!(
        login(addr, "carlo", PASSWORD).await.status,
        401,
        "no name but an email signs in"
    );
    add_member(addr, &token, "Dev@Example.com").await;
    let r = call(
        addr,
        Method::PUT,
        "/v1/users/dev%40example.com/role",
        Some(&token),
        Some(r#"{"role":"admin"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let users: UsersResponse = serde_json::from_str(
        &call(addr, Method::GET, "/v1/users", Some(&token), None)
            .await
            .body,
    )
    .unwrap();
    let names: Vec<_> = users
        .users
        .iter()
        .map(|u| (u.user.as_str(), u.role))
        .collect();
    assert_eq!(
        names,
        [
            ("carlo.t@example.com", Role::Owner),
            ("dev@example.com", Role::Admin)
        ]
    );
    let audit: AuditResponse = serde_json::from_str(
        &call(
            addr,
            Method::GET,
            "/v1/audit?actor=carlo.t%40example.com",
            Some(&token),
            None,
        )
        .await
        .body,
    )
    .unwrap();
    assert!(
        audit
            .entries
            .iter()
            .any(|e| e.action == "setup" && e.result == "ok"),
        "its earlier history moved to the new name: {:?}",
        audit.entries
    );
}

#[tokio::test]
async fn wrong_current_passwords_are_rate_limited_per_account() {
    let (addr, _) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    let path = "/v1/users/carlo@example.com/password";
    let change = |current: &'static str| {
        let admin = admin.clone();
        async move {
            call(
                addr,
                Method::PUT,
                path,
                Some(&admin),
                Some(&json(
                    serde_json::json!({"password": "another long password", "current": current}),
                )),
            )
            .await
        }
    };
    for _ in 0..5 {
        assert_eq!(change("not it").await.status, 401);
    }
    // the 6th try is refused before the password is even checked, the right one too
    let r = change(PASSWORD).await;
    assert_eq!((r.status, error_code(&r).as_str()), (429, "rate_limited"));
}

#[tokio::test]
async fn the_account_page_shows_your_own_account_and_only_to_a_person() {
    let (addr, state) = server().await;
    let admin = first_admin(addr, "carlo@example.com").await;
    let r = call(addr, Method::GET, "/v1/account", Some(&admin), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let a: crabploy_types::AccountInfo = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        (a.user.as_str(), a.role, a.password),
        ("carlo@example.com", Role::Owner, true)
    );
    // no Google or GitHub on this server: nothing to list, and nothing to turn off
    assert!(a.providers.is_empty());
    assert!(!r.body.contains("argon2"));
    // an API key is not a person: no account page, and it cannot change sign-in methods
    let k = call(
        addr,
        Method::POST,
        "/v1/keys",
        Some(&admin),
        Some(r#"{"label":"ci","role":"developer"}"#),
    )
    .await;
    let key: NewKeyResponse = serde_json::from_str(&k.body).unwrap();
    let r = call(
        addr,
        Method::DELETE,
        "/v1/account/signin/google",
        Some(&key.key),
        None,
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);
    // an unknown provider is not found
    let r = call(
        addr,
        Method::DELETE,
        "/v1/account/signin/myspace",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(r.status, 404, "{}", r.body);
    // turning a provider off is recorded in the audit log
    let r = call(
        addr,
        Method::DELETE,
        "/v1/account/signin/github",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let u = state.store.get_user("carlo@example.com").unwrap().unwrap();
    assert!(u.provider_off("github") && !u.provider_off("google"));
    let r = call(addr, Method::GET, "/v1/audit", Some(&admin), None).await;
    assert!(r.body.contains("account.signin-off"), "{}", r.body);
    let r = call(
        addr,
        Method::POST,
        "/v1/account/signin/github",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let u = state.store.get_user("carlo@example.com").unwrap().unwrap();
    assert!(!u.provider_off("github"));
}
