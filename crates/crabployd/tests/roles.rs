//! Roles (ADR 0030) through the real HTTP API, in process (no Docker needed): the Owner made by
//! the setup code, inviting an Admin and a Developer, what each can and cannot do on every route,
//! the protection of the Owner, the hand-over, API key limits, demotion that applies at once, and
//! the audit trail.

use crate::common::*;
use crabploy_types::{
    AuditResponse, ErrorResponse, KeysResponse, LoginResponse, NewKeyResponse, Role, UsersResponse,
    WhoAmI,
};
use crabployd::auth::hash_key;
use hyper::Method;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";

struct Rig {
    addr: std::net::SocketAddr,
    state: std::sync::Arc<crabployd::state::State>,
    owner: String,
    admin: String,
    dev: String,
}

fn json(v: serde_json::Value) -> String {
    v.to_string()
}

async fn call_as(
    addr: std::net::SocketAddr,
    m: Method,
    path: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> Reply {
    let text = body.map(json);
    call(addr, m, path, Some(token), text.as_deref()).await
}

async fn login_as(addr: std::net::SocketAddr, user: &str, pw: &str) -> String {
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&json(serde_json::json!({"email": user, "password": pw}))),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token
}

fn code_of(r: &Reply) -> String {
    serde_json::from_str::<ErrorResponse>(&r.body)
        .unwrap_or_else(|e| panic!("not an error body ({e}): {}", r.body))
        .error
        .code
}

fn message_of(r: &Reply) -> String {
    serde_json::from_str::<ErrorResponse>(&r.body)
        .unwrap()
        .error
        .message
}

/// A server where the Owner (`carlo`) was made with the setup code and invited an Admin (`ada`)
/// and a Developer (`dev`).
async fn rig() -> Rig {
    let mut cfg = test_config(18080);
    cfg.setup_code_hash = Some(hash_key(CODE));
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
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
    assert_eq!(r.status, 200, "{}", r.body);
    let l: LoginResponse = serde_json::from_str(&r.body).unwrap();
    assert!(
        l.first_admin && l.role == Role::Owner,
        "the setup code makes the Owner"
    );
    let owner = l.token;
    for (name, role) in [
        ("ada@example.com", "admin"),
        ("dev@example.com", "developer"),
    ] {
        let r = call_as(
            addr,
            Method::POST,
            "/v1/users",
            &owner,
            Some(serde_json::json!({"email": name, "password": PASSWORD, "role": role})),
        )
        .await;
        assert_eq!(r.status, 201, "{name}: {}", r.body);
    }
    let admin = login_as(addr, "ada@example.com", PASSWORD).await;
    let dev = login_as(addr, "dev@example.com", PASSWORD).await;
    Rig {
        addr,
        state,
        owner,
        admin,
        dev,
    }
}

async fn whoami(addr: std::net::SocketAddr, token: &str) -> WhoAmI {
    let r = call(addr, Method::GET, "/v1/whoami", Some(token), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

async fn audit(rig: &Rig) -> AuditResponse {
    let r = call(
        rig.addr,
        Method::GET,
        "/v1/audit?limit=500",
        Some(&rig.owner),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test]
async fn every_route_gives_each_role_exactly_what_the_matrix_says() {
    let r = rig().await;
    // (what it is, method, path, body, owner may, admin may, developer may). "may" means the
    // answer is not a 403: a route that is allowed can still answer 400 or 404 for these dummy
    // requests, which is fine, it only has to get past the permission check.
    type Row = (
        &'static str,
        Method,
        &'static str,
        Option<serde_json::Value>,
        bool,
        bool,
        bool,
    );
    let rows: Vec<Row> = vec![
        ("status", Method::GET, "/v1/status", None, true, true, true),
        (
            "deploys list",
            Method::GET,
            "/v1/apps/nope/deploys",
            None,
            true,
            true,
            true,
        ),
        (
            "deploy",
            Method::POST,
            "/v1/apps/nope/deploys",
            Some(serde_json::json!({})),
            true,
            true,
            true,
        ),
        (
            "rollback",
            Method::POST,
            "/v1/apps/nope/rollback",
            Some(serde_json::json!({})),
            true,
            true,
            true,
        ),
        (
            "logs",
            Method::GET,
            "/v1/apps/nope/logs",
            None,
            true,
            true,
            true,
        ),
        (
            "cleanup previews",
            Method::POST,
            "/v1/cleanup",
            Some(serde_json::json!({})),
            true,
            true,
            true,
        ),
        (
            "keep a preview longer",
            Method::POST,
            "/v1/apps/nope--pr-1/extend",
            Some(serde_json::json!({"secs": 86400})),
            true,
            true,
            true,
        ),
        (
            "destroy a real app",
            Method::DELETE,
            "/v1/apps/nope",
            None,
            true,
            true,
            false,
        ),
        (
            "list accounts",
            Method::GET,
            "/v1/users",
            None,
            true,
            true,
            false,
        ),
        (
            "invite a developer",
            Method::POST,
            "/v1/users",
            Some(
                serde_json::json!({"email": "newdev@example.com", "password": PASSWORD, "role": "developer"}),
            ),
            true,
            true,
            false,
        ),
        (
            "list keys",
            Method::GET,
            "/v1/keys",
            None,
            true,
            true,
            false,
        ),
        (
            "create a key",
            Method::POST,
            "/v1/keys",
            Some(serde_json::json!({"label": "ci", "role": "developer"})),
            true,
            true,
            false,
        ),
        (
            // everyone reads the activity feed (ADR 0035); Developers without IP addresses
            "read the audit log",
            Method::GET,
            "/v1/audit",
            None,
            true,
            true,
            true,
        ),
        (
            "change a role",
            Method::PUT,
            "/v1/users/dev@example.com/role",
            Some(serde_json::json!({"role": "developer"})),
            true,
            false,
            false,
        ),
        (
            "hand over the server",
            Method::POST,
            "/v1/owner/transfer",
            Some(serde_json::json!({"to": "nobody@example.com", "password": "x"})),
            true,
            false,
            false,
        ),
        (
            "list backups",
            Method::GET,
            "/v1/backups",
            None,
            true,
            false,
            false,
        ),
        (
            "run a backup",
            Method::POST,
            "/v1/backups/run",
            Some(serde_json::json!({})),
            true,
            false,
            false,
        ),
        (
            "restore",
            Method::POST,
            "/v1/restore",
            Some(serde_json::json!({})),
            true,
            false,
            false,
        ),
        (
            "a backup job",
            Method::GET,
            "/v1/jobs/j1",
            None,
            true,
            false,
            false,
        ),
        (
            "restart",
            Method::POST,
            "/v1/apps/nope/restart",
            None,
            true,
            true,
            true,
        ),
        (
            "env names",
            Method::GET,
            "/v1/apps/nope/envs",
            None,
            true,
            true,
            true,
        ),
        (
            "edit envs",
            Method::PUT,
            "/v1/apps/nope/envs",
            Some(serde_json::json!({"set": {}, "unset": []})),
            true,
            true,
            false,
        ),
        (
            "read an env value",
            Method::GET,
            "/v1/apps/nope/envs/K",
            None,
            true,
            true,
            false,
        ),
        (
            "upload a build context",
            Method::PUT,
            "/v1/apps/nope/context/c1",
            None,
            true,
            true,
            true,
        ),
        (
            "the build platform",
            Method::GET,
            "/v1/build/platform",
            None,
            true,
            true,
            true,
        ),
        (
            "remove an account",
            Method::DELETE,
            "/v1/users/nobody@example.com",
            None,
            true,
            true,
            false,
        ),
        (
            "revoke a key",
            Method::DELETE,
            "/v1/keys/nokey",
            None,
            true,
            true,
            false,
        ),
        (
            "roll a key",
            Method::POST,
            "/v1/keys/nokey/roll",
            Some(serde_json::json!({})),
            true,
            true,
            false,
        ),
        (
            "revoke keys",
            Method::POST,
            "/v1/keys/revoke",
            Some(serde_json::json!({"ids": []})),
            true,
            true,
            false,
        ),
        (
            "backup settings",
            Method::PUT,
            "/v1/backups/config",
            Some(serde_json::json!({})),
            true,
            false,
            false,
        ),
        (
            "verify backups",
            Method::POST,
            "/v1/backups/verify",
            Some(serde_json::json!({})),
            true,
            false,
            false,
        ),
        // things every signed-in account may do
        ("whoami", Method::GET, "/v1/whoami", None, true, true, true),
        (
            "own sessions",
            Method::GET,
            "/v1/sessions",
            None,
            true,
            true,
            true,
        ),
    ];
    for (what, method, path, body, owner, admin, dev) in rows {
        for (who, token, may) in [
            ("owner", &r.owner, owner),
            ("admin", &r.admin, admin),
            ("developer", &r.dev, dev),
        ] {
            let reply = call_as(r.addr, method.clone(), path, token, body.clone()).await;
            if may {
                assert_ne!(
                    reply.status, 403,
                    "{who} should be allowed to {what}: {}",
                    reply.body
                );
            } else {
                assert_eq!(reply.status, 403, "{who} must not {what}: {}", reply.body);
                assert_eq!(code_of(&reply), "forbidden");
            }
        }
    }
}

#[tokio::test]
async fn a_refusal_names_the_permission_the_role_needed_and_the_owner_to_ask() {
    let r = rig().await;
    let reply = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.dev,
        Some(serde_json::json!({"label": "ci", "role": "developer"})),
    )
    .await;
    assert_eq!(reply.status, 403);
    let m = message_of(&reply);
    assert!(
        m.contains("Admin role") && m.contains("manage API keys"),
        "{m}"
    );
    assert!(
        m.contains("you are a Developer") && m.contains("carlo@example.com"),
        "{m}"
    );
    let reply = call_as(r.addr, Method::GET, "/v1/backups", &r.admin, None).await;
    let m = message_of(&reply);
    assert!(
        m.contains("Owner role") && m.contains("Ask the Owner, carlo"),
        "{m}"
    );
}

#[tokio::test]
async fn a_developer_ships_code_and_sees_status_but_manages_nothing() {
    let r = rig().await;
    // deploy gets past the permission check (it fails on the empty body, not with a 403)
    let deploy = call_as(
        r.addr,
        Method::POST,
        "/v1/apps/x/deploys",
        &r.dev,
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(deploy.status, 400, "{}", deploy.body);
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/status", &r.dev, None)
            .await
            .status,
        200
    );
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/apps/nope/logs", &r.dev, None)
            .await
            .status,
        404,
        "logs: past the permission check, then no such app"
    );
    // not accounts, keys, roles, backups (the activity feed they read, without IP addresses)
    for (m, p) in [
        (Method::GET, "/v1/users"),
        (Method::GET, "/v1/keys"),
        (Method::GET, "/v1/backups"),
    ] {
        assert_eq!(call_as(r.addr, m, p, &r.dev, None).await.status, 403, "{p}");
    }
    // the developer's own password and sessions are theirs to manage
    let own = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/dev@example.com/password",
        &r.dev,
        Some(serde_json::json!({"password": "another long password", "current": PASSWORD})),
    )
    .await;
    assert_eq!(own.status, 200, "{}", own.body);
}

#[tokio::test]
async fn an_admin_runs_projects_and_developers_but_cannot_touch_admins_or_the_owner() {
    let r = rig().await;
    // invites and removes Developers, resets their passwords
    let add = call_as(
        r.addr,
        Method::POST,
        "/v1/users",
        &r.admin,
        Some(serde_json::json!({"email": "newdev@example.com", "password": PASSWORD, "role": "developer"})),
    )
    .await;
    assert_eq!(add.status, 201, "{}", add.body);
    let reset = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/newdev@example.com/password",
        &r.admin,
        Some(serde_json::json!({"password": "a brand new password"})),
    )
    .await;
    assert_eq!(reset.status, 200, "{}", reset.body);
    let rm = call_as(
        r.addr,
        Method::DELETE,
        "/v1/users/newdev@example.com",
        &r.admin,
        None,
    )
    .await;
    assert_eq!(rm.status, 200, "{}", rm.body);
    // cannot invite an Admin or an Owner
    for role in ["admin", "owner"] {
        let reply = call_as(
            r.addr,
            Method::POST,
            "/v1/users",
            &r.admin,
            Some(serde_json::json!({"email": "x", "password": PASSWORD, "role": role})),
        )
        .await;
        assert!(
            reply.status == 403 || reply.status == 400,
            "{role}: {}",
            reply.body
        );
    }
    // cannot remove or demote the Owner, reset the Owner's password, or end the Owner's sessions
    let attempts = [
        (Method::DELETE, "/v1/users/carlo@example.com", None),
        (
            Method::PUT,
            "/v1/users/carlo@example.com/role",
            Some(serde_json::json!({"role": "developer"})),
        ),
        (
            Method::PUT,
            "/v1/users/carlo@example.com/password",
            Some(serde_json::json!({"password": "a hijacked password"})),
        ),
        (Method::DELETE, "/v1/users/carlo@example.com/sessions", None),
    ];
    for (m, p, b) in attempts {
        let reply = call_as(r.addr, m, p, &r.admin, b).await;
        assert_eq!(reply.status, 403, "{p}: {}", reply.body);
    }
    // the Owner still has their account, role and a working session
    assert_eq!(whoami(r.addr, &r.owner).await.role, Role::Owner);
    // the Owner's session list cannot be used to end the Owner's sessions either
    let sessions = call_as(
        r.addr,
        Method::GET,
        "/v1/sessions?user=carlo@example.com",
        &r.admin,
        None,
    )
    .await;
    let list: serde_json::Value = serde_json::from_str(&sessions.body).unwrap();
    let id = list["sessions"][0]["id"].as_str().unwrap().to_owned();
    let end = call_as(
        r.addr,
        Method::DELETE,
        &format!("/v1/sessions/{id}"),
        &r.admin,
        None,
    )
    .await;
    assert_eq!(end.status, 403, "{}", end.body);
    // an Admin cannot manage another Admin either: the Owner makes a second one
    let second = call_as(
        r.addr,
        Method::POST,
        "/v1/users",
        &r.owner,
        Some(
            serde_json::json!({"email": "bea@example.com", "password": PASSWORD, "role": "admin"}),
        ),
    )
    .await;
    assert_eq!(second.status, 201);
    for (m, p) in [
        (Method::DELETE, "/v1/users/bea@example.com"),
        (Method::PUT, "/v1/users/bea@example.com/password"),
    ] {
        let b = (m == Method::PUT).then(|| serde_json::json!({"password": "a hijacked password"}));
        assert_eq!(call_as(r.addr, m, p, &r.admin, b).await.status, 403, "{p}");
    }
    // but reads keys, the audit log and destroys apps
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/keys", &r.admin, None)
            .await
            .status,
        200
    );
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/audit", &r.admin, None)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn the_owner_cannot_be_removed_or_demoted_and_there_is_always_one() {
    let r = rig().await;
    // the Owner cannot delete themself, demote themself, or give away the role with set-role
    let rm = call_as(
        r.addr,
        Method::DELETE,
        "/v1/users/carlo@example.com",
        &r.owner,
        None,
    )
    .await;
    assert_eq!(rm.status, 409, "{}", rm.body);
    assert!(
        message_of(&rm).contains("transfer-owner"),
        "{}",
        message_of(&rm)
    );
    let demote = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/carlo@example.com/role",
        &r.owner,
        Some(serde_json::json!({"role": "admin"})),
    )
    .await;
    assert_eq!(demote.status, 409, "{}", demote.body);
    let to_owner = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/ada@example.com/role",
        &r.owner,
        Some(serde_json::json!({"role": "owner"})),
    )
    .await;
    assert_eq!(
        to_owner.status, 400,
        "the Owner role only moves by transfer: {}",
        to_owner.body
    );
    // nobody can be created as an Owner
    let made = call_as(
        r.addr,
        Method::POST,
        "/v1/users",
        &r.owner,
        Some(serde_json::json!({"email": "x", "password": PASSWORD, "role": "owner"})),
    )
    .await;
    assert_eq!(made.status, 400, "{}", made.body);
    assert_eq!(r.state.store.count_owners().unwrap(), 1);
}

#[tokio::test]
async fn handing_over_the_server_needs_the_owners_password_and_swaps_the_roles_at_once() {
    let r = rig().await;
    let transfer = |token: String, to: &'static str, pw: &'static str| {
        let addr = r.addr;
        async move {
            call_as(
                addr,
                Method::POST,
                "/v1/owner/transfer",
                &token,
                Some(serde_json::json!({"to": to, "password": pw})),
            )
            .await
        }
    };
    // a wrong password is refused and changes nothing
    let bad = transfer(r.owner.clone(), "ada@example.com", "not my password").await;
    assert_eq!(bad.status, 401, "{}", bad.body);
    assert_eq!(whoami(r.addr, &r.owner).await.role, Role::Owner);
    // to someone who does not exist, or to yourself
    assert_eq!(
        transfer(r.owner.clone(), "ghost", PASSWORD).await.status,
        404
    );
    assert_eq!(
        transfer(r.owner.clone(), "carlo@example.com", PASSWORD)
            .await
            .status,
        400
    );
    // an API key of the Owner's account is not enough, even with the right password
    let key = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.owner,
        Some(serde_json::json!({"label": "ci", "role": "admin"})),
    )
    .await;
    let key: NewKeyResponse = serde_json::from_str(&key.body).unwrap();
    assert_eq!(
        transfer(key.key.clone(), "ada@example.com", PASSWORD)
            .await
            .status,
        403
    );
    // an Admin cannot hand over what they do not have
    assert_eq!(
        transfer(r.admin.clone(), "ada@example.com", PASSWORD)
            .await
            .status,
        403
    );
    // the real hand-over
    let ok = transfer(r.owner.clone(), "ada@example.com", PASSWORD).await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    // both sessions see their new role on the very next request
    assert_eq!(whoami(r.addr, &r.admin).await.role, Role::Owner);
    assert_eq!(whoami(r.addr, &r.owner).await.role, Role::Admin);
    assert_eq!(
        r.state.store.count_owners().unwrap(),
        1,
        "there is always exactly one"
    );
    assert_eq!(
        r.state.store.owner_name().unwrap().as_deref(),
        Some("ada@example.com")
    );
    // the new Owner can do Owner things; the old one cannot any more
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/backups", &r.admin, None)
            .await
            .status,
        200
    );
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/backups", &r.owner, None)
            .await
            .status,
        403
    );
    // and the old Owner is now an ordinary Admin: the new Owner can manage them
    let rm = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/carlo@example.com/role",
        &r.admin,
        Some(serde_json::json!({"role": "developer"})),
    )
    .await;
    assert_eq!(rm.status, 200, "{}", rm.body);
    // the audit log says who handed what to whom, without the password
    let log = call_as(r.addr, Method::GET, "/v1/audit?limit=500", &r.admin, None).await;
    assert!(log.body.contains("owner.transfer"), "{}", log.body);
    assert!(
        log.body
            .contains("carlo@example.com is now an Admin, ada@example.com the Owner"),
        "{}",
        log.body
    );
    assert!(!log.body.contains(PASSWORD) && !log.body.contains("not my password"));
}

#[tokio::test]
async fn an_api_key_never_has_more_power_than_the_account_that_made_it() {
    let r = rig().await;
    let make = |token: String, role: &'static str| {
        let addr = r.addr;
        async move {
            call_as(
                addr,
                Method::POST,
                "/v1/keys",
                &token,
                Some(serde_json::json!({"label": "ci", "role": role})),
            )
            .await
        }
    };
    // nobody makes an Owner key, the Owner included
    let k = make(r.owner.clone(), "owner").await;
    assert_eq!(k.status, 403, "{}", k.body);
    assert!(
        message_of(&k).contains("never an Owner"),
        "{}",
        message_of(&k)
    );
    // the Owner and an Admin make Admin and Developer keys
    for token in [&r.owner, &r.admin] {
        for role in ["admin", "developer"] {
            let k = make(token.clone(), role).await;
            assert_eq!(k.status, 201, "{role}: {}", k.body);
            assert_eq!(
                serde_json::from_str::<NewKeyResponse>(&k.body)
                    .unwrap()
                    .role
                    .as_str(),
                role
            );
        }
    }
    // a key made with no role is a Developer key
    let k = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.admin,
        Some(serde_json::json!({"label": "plain"})),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<NewKeyResponse>(&k.body)
            .unwrap()
            .role,
        Role::Developer
    );
    // a Developer makes none at all
    assert_eq!(make(r.dev.clone(), "developer").await.status, 403);
    // and a Developer KEY cannot make keys either
    let dev_key =
        serde_json::from_str::<NewKeyResponse>(&make(r.admin.clone(), "developer").await.body)
            .unwrap();
    assert_eq!(make(dev_key.key.clone(), "developer").await.status, 403);
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/status", &dev_key.key, None)
            .await
            .status,
        200
    );
    let admin_key =
        serde_json::from_str::<NewKeyResponse>(&make(r.admin.clone(), "admin").await.body).unwrap();
    // no key makes keys, whatever its role: a new key needs a signed-in session
    assert_eq!(make(admin_key.key.clone(), "developer").await.status, 403);
    assert_eq!(make(admin_key.key.clone(), "owner").await.status, 403);
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/backups", &admin_key.key, None)
            .await
            .status,
        403
    );
    assert_eq!(whoami(r.addr, &admin_key.key).await.role, Role::Admin);
}

/// A key carries the name of the account that made it but is not that account: a Developer CI
/// key the Owner made must not change the Owner's email (then sign in with Google as the Owner),
/// password or sessions.
#[tokio::test]
async fn a_key_made_by_the_owner_cannot_act_on_the_owners_own_account() {
    let r = rig().await;
    let k = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.owner,
        Some(serde_json::json!({"label": "ci", "role": "developer"})),
    )
    .await;
    assert_eq!(k.status, 201, "{}", k.body);
    let ci = serde_json::from_str::<NewKeyResponse>(&k.body).unwrap().key;
    let owner_session = whoami(r.addr, &r.owner).await;
    let attempts = [
        (
            "set the Owner's email",
            Method::PUT,
            "/v1/users/carlo@example.com/email".to_string(),
            Some(serde_json::json!({"email": "attacker@example.com"})),
        ),
        (
            "set the Owner's password",
            Method::PUT,
            "/v1/users/carlo@example.com/password".to_string(),
            Some(serde_json::json!({"password": "attacker's new password"})),
        ),
        (
            "sign the Owner out everywhere",
            Method::DELETE,
            "/v1/users/carlo@example.com/sessions".to_string(),
            None,
        ),
        (
            "end the Owner's session",
            Method::DELETE,
            format!("/v1/sessions/{}", owner_session.token_id),
            None,
        ),
        (
            "list the Owner's sessions",
            Method::GET,
            "/v1/sessions".to_string(),
            None,
        ),
    ];
    for (what, m, path, body) in attempts {
        let reply = call_as(r.addr, m, &path, &ci, body).await;
        assert_eq!(
            reply.status, 403,
            "a Developer key must not {what}: {}",
            reply.body
        );
    }
    // nothing changed: the Owner is still signed in, under the same email and password
    let me = whoami(r.addr, &r.owner).await;
    assert_eq!(me.user, "carlo@example.com");
    let users: UsersResponse = serde_json::from_str(
        &call_as(r.addr, Method::GET, "/v1/users", &r.owner, None)
            .await
            .body,
    )
    .unwrap();
    assert!(
        users.users.iter().any(|u| u.user == "carlo@example.com"),
        "the Owner's email is unchanged: {users:?}"
    );
    login_as(r.addr, "carlo@example.com", PASSWORD).await;
}

/// An Admin manages keys, but not the Owner's: it cannot revoke or roll them (rolling would hand
/// it a secret that acts for the Owner), cannot end the Owner's session through the keys route,
/// and revoking by label leaves the Owner's keys alone.
#[tokio::test]
async fn an_admin_cannot_revoke_or_roll_the_owners_keys_or_end_its_session() {
    let r = rig().await;
    let make = |token: String, label: &'static str| {
        let addr = r.addr;
        async move {
            let k = call_as(
                addr,
                Method::POST,
                "/v1/keys",
                &token,
                Some(serde_json::json!({"label": label, "role": "admin"})),
            )
            .await;
            assert_eq!(k.status, 201, "{}", k.body);
            serde_json::from_str::<NewKeyResponse>(&k.body).unwrap()
        }
    };
    let owners = make(r.owner.clone(), "ci").await;
    let admins = make(r.admin.clone(), "ci").await;
    let owner_session = whoami(r.addr, &r.owner).await.token_id;
    let tries = [
        (
            "revoke the Owner's key",
            Method::DELETE,
            format!("/v1/keys/{}", owners.id),
            None,
        ),
        (
            "roll the Owner's key",
            Method::POST,
            format!("/v1/keys/{}/roll", owners.id),
            Some(serde_json::json!({"grace_secs": 2_592_000})),
        ),
        (
            "end the Owner's session as if it were a key",
            Method::DELETE,
            format!("/v1/keys/{owner_session}"),
            None,
        ),
        (
            "revoke every key of the Owner",
            Method::POST,
            "/v1/keys/revoke".to_string(),
            Some(serde_json::json!({"user": "carlo@example.com"})),
        ),
    ];
    for (what, m, path, body) in tries {
        let reply = call_as(r.addr, m, &path, &r.admin, body).await;
        assert!(
            reply.status == 403 || reply.status == 404,
            "an Admin must not {what}: {} {}",
            reply.status,
            reply.body
        );
    }
    // by label: only the keys it may manage go
    let reply = call_as(
        r.addr,
        Method::POST,
        "/v1/keys/revoke",
        &r.admin,
        Some(serde_json::json!({"label": "ci"})),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(
        reply.body.contains(&admins.id) && !reply.body.contains(&owners.id),
        "{}",
        reply.body
    );
    assert_eq!(
        whoami(r.addr, &owners.key).await.user,
        "carlo@example.com",
        "the Owner's key works"
    );
    assert_eq!(
        whoami(r.addr, &r.owner).await.user,
        "carlo@example.com",
        "and its session"
    );
    // an expired key cannot be brought back by rolling it
    let short = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.owner,
        Some(serde_json::json!({"label": "short", "expires_in_days": 1})),
    )
    .await;
    let short: NewKeyResponse = serde_json::from_str(&short.body).unwrap();
    r.state.advance_clock(2 * 86_400);
    let reply = call_as(
        r.addr,
        Method::POST,
        &format!("/v1/keys/{}/roll", short.id),
        &r.owner,
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
}

#[tokio::test]
async fn a_demotion_applies_to_the_next_request_and_lowers_the_accounts_keys() {
    let r = rig().await;
    // ada makes an Admin key, and her session lists the accounts (an Admin action)
    let k = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.admin,
        Some(serde_json::json!({"label": "ada-ci", "role": "admin"})),
    )
    .await;
    let key: NewKeyResponse = serde_json::from_str(&k.body).unwrap();
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/users", &r.admin, None)
            .await
            .status,
        200
    );
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/users", &key.key, None)
            .await
            .status,
        200
    );
    // the Owner demotes her
    let d = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/ada@example.com/role",
        &r.owner,
        Some(serde_json::json!({"role": "developer"})),
    )
    .await;
    assert_eq!(d.status, 200, "{}", d.body);
    // the same session token, no new login: now a Developer
    assert_eq!(whoami(r.addr, &r.admin).await.role, Role::Developer);
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/users", &r.admin, None)
            .await
            .status,
        403
    );
    // her key was lowered with her: it no longer outranks its maker
    assert_eq!(
        call_as(r.addr, Method::GET, "/v1/users", &key.key, None)
            .await
            .status,
        403
    );
    assert_eq!(whoami(r.addr, &key.key).await.role, Role::Developer);
    let keys: KeysResponse = serde_json::from_str(
        &call_as(r.addr, Method::GET, "/v1/keys", &r.owner, None)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(
        keys.keys.iter().find(|k| k.label == "ada-ci").unwrap().role,
        Role::Developer
    );
    // promoting works the same way, at once
    let u = call_as(
        r.addr,
        Method::PUT,
        "/v1/users/ada@example.com/role",
        &r.owner,
        Some(serde_json::json!({"role": "admin"})),
    )
    .await;
    assert_eq!(u.status, 200);
    assert_eq!(whoami(r.addr, &r.admin).await.role, Role::Admin);
    // the audit log records both changes: who, what, from and to
    let a = audit(&r).await;
    let changes: Vec<_> = a
        .entries
        .iter()
        .filter(|e| e.action == "user.set-role")
        .map(|e| {
            (
                e.actor.as_str(),
                e.target.as_str(),
                e.result.as_str(),
                e.detail.clone(),
            )
        })
        .collect();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(changes.iter().any(|c| c.0 == "carlo@example.com"
        && c.1 == "ada@example.com"
        && c.3.starts_with("admin -> developer")));
    assert!(changes.iter().any(|c| c.3 == "developer -> admin"));
}

#[tokio::test]
async fn refused_attempts_are_in_the_audit_log_with_the_missing_role_and_no_secrets() {
    let r = rig().await;
    let _ = call_as(
        r.addr,
        Method::POST,
        "/v1/keys",
        &r.dev,
        Some(serde_json::json!({"label": "sneaky", "role": "admin"})),
    )
    .await;
    let _ = call_as(r.addr, Method::GET, "/v1/backups", &r.admin, None).await;
    let _ = call_as(
        r.addr,
        Method::POST,
        "/v1/users",
        &r.admin,
        Some(serde_json::json!({"email": "boss2@example.com", "password": "super secret value 1", "role": "admin"})),
    )
    .await;
    let a = audit(&r).await;
    let denied: Vec<_> = a.entries.iter().filter(|e| e.result == "denied").collect();
    assert!(
        denied.iter().any(|e| e.actor == "dev@example.com"
            && e.detail.contains("Admin role")
            && e.detail.contains("was developer")),
        "{denied:?}"
    );
    assert!(
        denied
            .iter()
            .any(|e| e.actor == "ada@example.com" && e.detail.contains("Owner role")),
        "{denied:?}"
    );
    assert!(
        denied.iter().any(|e| e.actor == "ada@example.com"
            && e.action == "user.add"
            && e.target == "boss2@example.com"),
        "{denied:?}"
    );
    let raw = serde_json::to_string(&a).unwrap();
    assert!(
        !raw.contains("super secret value 1") && !raw.contains(PASSWORD),
        "no secret in the audit log"
    );
}

#[tokio::test]
async fn the_old_role_name_member_still_works_and_means_developer() {
    let r = rig().await;
    let add = call_as(
        r.addr,
        Method::POST,
        "/v1/users",
        &r.owner,
        Some(
            serde_json::json!({"email": "old@example.com", "password": PASSWORD, "role": "member"}),
        ),
    )
    .await;
    assert_eq!(add.status, 201, "{}", add.body);
    // no role at all is a Developer
    let add = call_as(
        r.addr,
        Method::POST,
        "/v1/users",
        &r.owner,
        Some(serde_json::json!({"email": "plain@example.com", "password": PASSWORD})),
    )
    .await;
    assert_eq!(add.status, 201, "{}", add.body);
    let users: UsersResponse = serde_json::from_str(
        &call_as(r.addr, Method::GET, "/v1/users", &r.owner, None)
            .await
            .body,
    )
    .unwrap();
    let role_of = |n: &str| users.users.iter().find(|u| u.user == n).unwrap().role;
    assert_eq!(role_of("old@example.com"), Role::Developer);
    assert_eq!(role_of("plain@example.com"), Role::Developer);
    assert_eq!(role_of("carlo@example.com"), Role::Owner);
    assert_eq!(role_of("ada@example.com"), Role::Admin);
    // the JSON the server sends says developer, never member
    let raw = call_as(r.addr, Method::GET, "/v1/users", &r.owner, None)
        .await
        .body;
    assert!(
        raw.contains("\"developer\"") && !raw.contains("\"member\""),
        "{raw}"
    );
}

#[tokio::test]
async fn recovering_on_the_server_makes_one_account_the_only_owner() {
    let r = rig().await;
    // what `crabployd reset-admin --email ada` does to the roles
    assert!(r.state.store.make_owner("ada@example.com").unwrap());
    assert_eq!(r.state.store.count_owners().unwrap(), 1);
    assert_eq!(whoami(r.addr, &r.admin).await.role, Role::Owner);
    assert_eq!(
        whoami(r.addr, &r.owner).await.role,
        Role::Admin,
        "the former Owner is an Admin"
    );
    assert!(!r.state.store.make_owner("ghost").unwrap());
    assert_eq!(r.state.store.count_owners().unwrap(), 1);
}

#[tokio::test]
async fn developers_read_the_activity_feed_without_where_people_signed_in_from() {
    let r = rig().await;
    let as_dev = call_as(r.addr, Method::GET, "/v1/audit?limit=500", &r.dev, None).await;
    assert_eq!(as_dev.status, 200, "{}", as_dev.body);
    let dev_view: AuditResponse = serde_json::from_str(&as_dev.body).unwrap();
    assert!(
        dev_view.entries.iter().any(|e| e.action == "login"),
        "the logins of the rig are in the feed"
    );
    assert!(
        dev_view
            .entries
            .iter()
            .all(|e| e.ip.is_none() && e.token_id.is_none()),
        "a Developer sees no IP addresses or token ids"
    );
    let owner_view = audit(&r).await;
    assert!(
        owner_view.entries.iter().any(|e| e.ip.is_some()),
        "an Owner still sees where each sign-in came from"
    );
}

#[tokio::test]
async fn only_an_admin_puts_an_app_on_the_servers_network() {
    let r = rig().await;
    let mut host = spec("relay", "");
    host.network = Some(crabploy_types::Network::Host);
    host.strategy = crabploy_types::Strategy::Recreate;
    let deploy = |token: String, s: crabploy_types::AppSpec| async move {
        let body = serde_json::json!({ "app": s, "env": {} });
        let path = format!("/v1/apps/{}/deploys", s.name);
        call_as(r.addr, Method::POST, &path, &token, Some(body)).await
    };
    let refused = deploy(r.dev.clone(), host.clone()).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(message_of(&refused).contains("server's network"));
    // an Admin's attempt gets past the check (there is no Docker here, so it fails later)
    assert_eq!(deploy(r.admin.clone(), host.clone()).await.status, 200);
    // that attempt never went live, so it granted nothing
    assert_eq!(deploy(r.dev.clone(), host.clone()).await.status, 403);
    // once such a version is live, a Developer deploys the next one
    let store = &r.state.store;
    store.upsert_app(&host).unwrap();
    store
        .create_deploy("d_live", &host, &host.image, &Default::default())
        .unwrap();
    store.mark_live("d_live").unwrap();
    assert_eq!(deploy(r.dev.clone(), host).await.status, 200);
}
