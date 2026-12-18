//! Sessions and API keys through the real HTTP API (in process, no Docker): listing and ending
//! sessions, who may do it, what ends a session, rolling a key with and without a grace period,
//! bulk revoke, and the audit trail. Time is moved with the daemon's own clock, so nothing sleeps.


use bytes::Bytes;
use crate::common::*;
use crabploy_types::{
    KeysResponse, LoginResponse, NewKeyResponse, RevokedResponse, RollKeyResponse,
    SessionsResponse, UserRemoved,
};
use crabployd::accounts::SESSION_SECS;
use crabployd::auth::hash_key;
use crabployd::state::State;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use std::net::SocketAddr;
use std::sync::Arc;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";

async fn server() -> (SocketAddr, Arc<State>) {
    let mut cfg = test_config(18082);
    cfg.setup_code_hash = Some(hash_key(CODE));
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
    (addr, state)
}

fn j(v: serde_json::Value) -> String {
    v.to_string()
}

/// Like `crate::common::call`, with a user agent.
async fn call_ua(
    addr: SocketAddr,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
    ua: &str,
) -> Reply {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"))
        .header("user-agent", ua);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let req = req
        .body(Full::new(Bytes::from(body.unwrap_or("").to_owned())))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    let status = resp.status().as_u16();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    Reply { status, body }
}

async fn login_as(addr: SocketAddr, user: &str, ua: &str, label: &str) -> LoginResponse {
    let r = call_ua(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&j(
            serde_json::json!({"email": user, "password": PASSWORD, "label": label}),
        )),
        ua,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

async fn first_admin(addr: SocketAddr, name: &str) -> LoginResponse {
    let r = call_ua(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&j(
            serde_json::json!({"code": CODE, "email": name, "password": PASSWORD}),
        )),
        "crabploy/test",
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

async fn add_user(addr: SocketAddr, admin: &str, name: &str, role: &str) {
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(admin),
        Some(&j(
            serde_json::json!({"email": name, "password": PASSWORD, "role": role}),
        )),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
}

async fn whoami(addr: SocketAddr, token: &str) -> u16 {
    call(addr, Method::GET, "/v1/whoami", Some(token), None)
        .await
        .status
}

async fn sessions(addr: SocketAddr, token: &str, query: &str) -> Vec<crabploy_types::SessionInfo> {
    let r = call(
        addr,
        Method::GET,
        &format!("/v1/sessions{query}"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str::<SessionsResponse>(&r.body)
        .unwrap()
        .sessions
}

async fn new_key(addr: SocketAddr, admin: &str, label: &str, days: Option<u32>) -> NewKeyResponse {
    let mut b = serde_json::json!({"label": label, "role": "member"});
    if let Some(d) = days {
        b["expires_in_days"] = d.into();
    }
    let r = call(
        addr,
        Method::POST,
        "/v1/keys",
        Some(admin),
        Some(&b.to_string()),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_show_where_they_came_from_and_who_may_see_and_end_them() {
    let (addr, _) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    add_user(addr, &boss.token, "dev@example.com", "member").await;
    add_user(addr, &boss.token, "ops@example.com", "member").await;
    let laptop = login_as(
        addr,
        "dev@example.com",
        "crabploy/0.0.1 (laptop)",
        "dev-laptop",
    )
    .await;
    let phone = login_as(
        addr,
        "dev@example.com",
        "crabploy/0.0.1 (phone)",
        "dev-phone",
    )
    .await;
    let ops = login_as(addr, "ops@example.com", "crabploy/0.0.1", "ops-box").await;

    // an admin sees everyone's; the one used for the request is marked current
    let all = sessions(addr, &boss.token, "").await;
    assert_eq!(all.len(), 4, "{all:?}");
    assert_eq!(all.iter().filter(|s| s.current).count(), 1);
    assert!(all.iter().find(|s| s.current).unwrap().user == "boss@example.com");
    let dev_only = sessions(addr, &boss.token, "?user=dev@example.com").await;
    assert_eq!(dev_only.len(), 2);
    // what is shown about a session: client label, user agent, source address, times
    let s = dev_only
        .iter()
        .find(|s| s.label.as_deref() == Some("dev-phone"))
        .unwrap();
    assert_eq!(s.user_agent.as_deref(), Some("crabploy/0.0.1 (phone)"));
    assert_eq!(s.ip.as_deref(), Some("127.0.0.1"));
    assert!(s.expires_at.is_some() && !s.revoked);
    // never a secret
    let raw = call(addr, Method::GET, "/v1/sessions", Some(&boss.token), None)
        .await
        .body;
    for t in [&boss.token, &laptop.token, &phone.token, &ops.token] {
        assert!(!raw.contains(t.as_str()), "a session secret was listed");
    }

    // a member sees only their own, whatever they ask for
    let mine = sessions(addr, &laptop.token, "").await;
    assert_eq!(mine.len(), 2);
    assert!(mine.iter().all(|s| s.user == "dev@example.com"));
    assert_eq!(
        call(
            addr,
            Method::GET,
            "/v1/sessions?user=ops@example.com",
            Some(&laptop.token),
            None
        )
        .await
        .status,
        403
    );
    assert_eq!(
        sessions(addr, &laptop.token, "?user=dev@example.com")
            .await
            .len(),
        2
    );

    // a member cannot end someone else's session, an admin can; the next request fails
    let ops_id = all
        .iter()
        .find(|s| s.user == "ops@example.com")
        .unwrap()
        .id
        .clone();
    let r = call(
        addr,
        Method::DELETE,
        &format!("/v1/sessions/{ops_id}"),
        Some(&laptop.token),
        None,
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(
        whoami(addr, &ops.token).await,
        200,
        "a refused revoke changes nothing"
    );
    let r = call(
        addr,
        Method::DELETE,
        &format!("/v1/sessions/{ops_id}"),
        Some(&boss.token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        whoami(addr, &ops.token).await,
        401,
        "the very next request fails"
    );
    assert_eq!(
        whoami(addr, &laptop.token).await,
        200,
        "other sessions are untouched"
    );

    // a member ends their own other session
    let phone_id = dev_only
        .iter()
        .find(|s| s.label.as_deref() == Some("dev-phone"))
        .unwrap()
        .id
        .clone();
    let r = call(
        addr,
        Method::DELETE,
        &format!("/v1/sessions/{phone_id}"),
        Some(&laptop.token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(whoami(addr, &phone.token).await, 401);
    assert_eq!(whoami(addr, &laptop.token).await, 200);
    // ended sessions are hidden unless asked for, and marked when shown
    assert_eq!(sessions(addr, &laptop.token, "").await.len(), 1);
    let with_ended = sessions(addr, &laptop.token, "?all=1").await;
    assert_eq!(with_ended.len(), 2);
    assert!(with_ended.iter().any(|s| s.revoked));

    // unknown ids and API keys are not sessions
    let r = call(
        addr,
        Method::DELETE,
        "/v1/sessions/t_nothing",
        Some(&boss.token),
        None,
    )
    .await;
    assert_eq!(r.status, 404);
    let key = new_key(addr, &boss.token, "ci", None).await;
    let r = call(
        addr,
        Method::DELETE,
        &format!("/v1/sessions/{}", key.id),
        Some(&boss.token),
        None,
    )
    .await;
    assert_eq!(r.status, 404, "an API key id is not a session id");
    assert_eq!(whoami(addr, &key.key).await, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_a_user_out_everywhere_and_what_else_ends_sessions() {
    let (addr, _) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    add_user(addr, &boss.token, "dev@example.com", "member").await;
    add_user(addr, &boss.token, "other@example.com", "member").await;
    let (a, b, c) = (
        login_as(addr, "dev@example.com", "ua", "a").await,
        login_as(addr, "dev@example.com", "ua", "b").await,
        login_as(addr, "dev@example.com", "ua", "c").await,
    );
    let other = login_as(addr, "other@example.com", "ua", "o").await;

    // a member may sign themselves out everywhere, keeping the session they use
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/dev@example.com/sessions?keep_current=1",
        Some(&a.token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        serde_json::from_str::<RevokedResponse>(&r.body)
            .unwrap()
            .revoked,
        2
    );
    assert_eq!(
        (
            whoami(addr, &a.token).await,
            whoami(addr, &b.token).await,
            whoami(addr, &c.token).await
        ),
        (200, 401, 401)
    );
    // but not someone else
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/other@example.com/sessions",
        Some(&a.token),
        None,
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(whoami(addr, &other.token).await, 200);
    // an admin signs anyone out, everything included
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/dev@example.com/sessions",
        Some(&boss.token),
        None,
    )
    .await;
    assert_eq!(
        serde_json::from_str::<RevokedResponse>(&r.body)
            .unwrap()
            .revoked,
        1
    );
    assert_eq!(whoami(addr, &a.token).await, 401);
    assert_eq!(whoami(addr, &boss.token).await, 200);

    // a password reset ends the account's sessions, and the next request fails
    let (d, e) = (
        login_as(addr, "dev@example.com", "ua", "d").await,
        login_as(addr, "dev@example.com", "ua", "e").await,
    );
    let r = call(
        addr,
        Method::PUT,
        "/v1/users/dev@example.com/password",
        Some(&boss.token),
        Some(&j(
            serde_json::json!({"password": "a different long password"}),
        )),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (whoami(addr, &d.token).await, whoami(addr, &e.token).await),
        (401, 401)
    );

    // removing an account ends its sessions, reports how many, and leaves its API keys unless asked
    let f = {
        let r = call(
            addr,
            Method::POST,
            "/v1/login",
            None,
            Some(&j(
                serde_json::json!({"email": "dev@example.com", "password": "a different long password"}),
            )),
        )
        .await;
        serde_json::from_str::<LoginResponse>(&r.body).unwrap()
    };
    assert_eq!(whoami(addr, &f.token).await, 200);
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/dev@example.com",
        Some(&boss.token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let gone: UserRemoved = serde_json::from_str(&r.body).unwrap();
    assert_eq!((gone.sessions_ended, gone.keys_revoked), (1, 0));
    assert_eq!(
        whoami(addr, &f.token).await,
        401,
        "the removed user's session fails at once"
    );

    // keys the user made: kept by default, revoked with revoke_keys
    add_user(addr, &boss.token, "temp@example.com", "admin").await;
    let temp = login_as(addr, "temp@example.com", "ua", "t").await;
    let k = new_key(addr, &temp.token, "temps-ci", None).await;
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/temp@example.com",
        Some(&boss.token),
        None,
    )
    .await;
    let gone: UserRemoved = serde_json::from_str(&r.body).unwrap();
    assert_eq!((gone.keys_revoked, gone.keys_left), (0, 1));
    assert_eq!(
        whoami(addr, &k.key).await,
        200,
        "the key belongs to CI and keeps working"
    );
    add_user(addr, &boss.token, "temp2@example.com", "admin").await;
    let temp2 = login_as(addr, "temp2@example.com", "ua", "t2").await;
    let k2 = new_key(addr, &temp2.token, "temp2-ci", None).await;
    let r = call(
        addr,
        Method::DELETE,
        "/v1/users/temp2@example.com?revoke_keys=1",
        Some(&boss.token),
        None,
    )
    .await;
    let gone: UserRemoved = serde_json::from_str(&r.body).unwrap();
    assert_eq!((gone.keys_revoked, gone.keys_left), (1, 0));
    assert_eq!(whoami(addr, &k2.key).await, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_expires_after_its_idle_time_and_sliding_use_keeps_it_alive() {
    let (addr, state) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    // used every 20 days, it is still good after 60
    for _ in 0..3 {
        state.advance_clock(20 * 86_400);
        assert_eq!(whoami(addr, &boss.token).await, 200);
    }
    // left alone for longer than the idle time, it expires
    let idle = login_as(addr, "boss@example.com", "ua", "idle").await;
    state.advance_clock(SESSION_SECS + 5);
    let r = call(addr, Method::GET, "/v1/whoami", Some(&idle.token), None).await;
    assert_eq!(r.status, 401);
    assert!(r.body.contains("expired"), "{}", r.body);
    // the expired session no longer shows in the list by default (log in again: the admin's own
    // session was idle for just as long)
    let boss = login_as(addr, "boss@example.com", "ua", "again").await;
    let live = sessions(addr, &boss.token, "").await;
    assert!(live.iter().all(|s| s.label.as_deref() != Some("idle")));
}

#[tokio::test(flavor = "multi_thread")]
async fn rolling_a_key_revokes_the_old_secret_at_once_and_keeps_label_role_and_expiry_policy() {
    let (addr, state) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    let old = new_key(addr, &boss.token, "github-ci", Some(90)).await;
    assert_eq!(whoami(addr, &old.key).await, 200);

    let r = call(
        addr,
        Method::POST,
        &format!("/v1/keys/{}/roll", old.id),
        Some(&boss.token),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let rolled: RollKeyResponse = serde_json::from_str(&r.body).unwrap();
    assert_ne!(rolled.key, old.key);
    assert_eq!(
        (rolled.label.as_str(), rolled.role.as_str()),
        ("github-ci", "developer")
    );
    assert_eq!(rolled.rolled_from, old.id);
    assert!(rolled.old_revoked && rolled.old_valid_until.is_none());
    assert_eq!(
        whoami(addr, &old.key).await,
        401,
        "the old secret stops at once"
    );
    assert_eq!(whoami(addr, &rolled.key).await, 200);
    // the same 90 day policy, counted from the roll
    state.advance_clock(89 * 86_400);
    assert_eq!(whoami(addr, &rolled.key).await, 200);
    state.advance_clock(2 * 86_400);
    assert_eq!(
        whoami(addr, &rolled.key).await,
        401,
        "expired after 90 days"
    );

    // the lineage is visible in the list (the admin's own session idled out during the jump)
    let boss = login_as(addr, "boss@example.com", "ua", "again").await;
    let r = call(addr, Method::GET, "/v1/keys?all=1", Some(&boss.token), None).await;
    let keys = serde_json::from_str::<KeysResponse>(&r.body).unwrap().keys;
    let new_row = keys.iter().find(|k| k.id == rolled.id).unwrap();
    assert_eq!(new_row.rolled_from.as_deref(), Some(old.id.as_str()));
    assert!(keys.iter().find(|k| k.id == old.id).unwrap().revoked);

    // a roll with a new lifetime, and no expiry kept when there was none
    let forever = new_key(addr, &boss.token, "forever", None).await;
    let r = call(
        addr,
        Method::POST,
        &format!("/v1/keys/{}/roll", forever.id),
        Some(&boss.token),
        Some("{}"),
    )
    .await;
    let r2: RollKeyResponse = serde_json::from_str(&r.body).unwrap();
    assert!(
        r2.expires_at.is_none(),
        "a key without expiry stays without"
    );
    let r = call(
        addr,
        Method::POST,
        &format!("/v1/keys/{}/roll", r2.id),
        Some(&boss.token),
        Some(r#"{"expires_in_days":7}"#),
    )
    .await;
    let r3: RollKeyResponse = serde_json::from_str(&r.body).unwrap();
    assert!(r3.expires_at.is_some());
    state.advance_clock(8 * 86_400);
    assert_eq!(whoami(addr, &r3.key).await, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grace_period_keeps_both_secrets_working_until_it_ends() {
    let (addr, state) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    let old = new_key(addr, &boss.token, "ci", None).await;
    let r = call(
        addr,
        Method::POST,
        &format!("/v1/keys/{}/roll", old.id),
        Some(&boss.token),
        Some(r#"{"grace_secs":600}"#),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let rolled: RollKeyResponse = serde_json::from_str(&r.body).unwrap();
    assert!(!rolled.old_revoked && rolled.old_valid_until.is_some());
    // both work during the grace period
    assert_eq!(
        (
            whoami(addr, &old.key).await,
            whoami(addr, &rolled.key).await
        ),
        (200, 200)
    );
    state.advance_clock(599);
    assert_eq!(
        (
            whoami(addr, &old.key).await,
            whoami(addr, &rolled.key).await
        ),
        (200, 200)
    );
    // after it, only the new one
    state.advance_clock(2);
    let r = call(addr, Method::GET, "/v1/whoami", Some(&old.key), None).await;
    assert_eq!(r.status, 401);
    assert!(r.body.contains("expired"), "{}", r.body);
    assert_eq!(whoami(addr, &rolled.key).await, 200);

    // a grace period never extends an old key that was due to expire sooner
    let short = new_key(addr, &boss.token, "short", Some(1)).await;
    state.advance_clock(86_400 - 100);
    let r = call(
        addr,
        Method::POST,
        &format!("/v1/keys/{}/roll", short.id),
        Some(&boss.token),
        Some(r#"{"grace_secs":3600}"#),
    )
    .await;
    let r: RollKeyResponse = serde_json::from_str(&r.body).unwrap();
    state.advance_clock(150);
    assert_eq!(
        whoami(addr, &short.key).await,
        401,
        "it was due at the end of its day"
    );
    assert_eq!(whoami(addr, &r.key).await, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn rolls_and_bulk_revokes_are_admin_only_and_refuse_bad_input() {
    let (addr, _) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    add_user(addr, &boss.token, "dev@example.com", "member").await;
    let dev = login_as(addr, "dev@example.com", "ua", "d").await;
    let k = new_key(addr, &boss.token, "ci", None).await;

    // a member can do none of it
    for (m, p, b) in [
        (Method::POST, format!("/v1/keys/{}/roll", k.id), "{}"),
        (
            Method::POST,
            "/v1/keys/revoke".to_owned(),
            r#"{"label":"ci"}"#,
        ),
        (Method::DELETE, format!("/v1/keys/{}", k.id), ""),
    ] {
        let r = call(addr, m.clone(), &p, Some(&dev.token), Some(b)).await;
        assert_eq!(r.status, 403, "{m} {p}: {}", r.body);
    }
    assert_eq!(whoami(addr, &k.key).await, 200, "nothing changed");
    // and without a login: 401
    assert_eq!(
        call(
            addr,
            Method::POST,
            &format!("/v1/keys/{}/roll", k.id),
            None,
            Some("{}")
        )
        .await
        .status,
        401
    );

    // bad input
    let roll = |id: String, body: &'static str, tok: String| async move {
        call(
            addr,
            Method::POST,
            &format!("/v1/keys/{id}/roll"),
            Some(&tok),
            Some(body),
        )
        .await
    };
    assert_eq!(
        roll(
            k.id.clone(),
            r#"{"grace_secs":99999999}"#,
            boss.token.clone()
        )
        .await
        .status,
        400
    );
    assert_eq!(
        roll(k.id.clone(), r#"{"expires_in_days":0}"#, boss.token.clone())
            .await
            .status,
        400
    );
    assert_eq!(
        roll("t_missing".into(), "{}", boss.token.clone())
            .await
            .status,
        404
    );
    // a session id is not a key id, and a revoked key cannot be rolled
    let sid = sessions(addr, &boss.token, "").await[0].id.clone();
    assert_eq!(roll(sid, "{}", boss.token.clone()).await.status, 404);
    call(
        addr,
        Method::DELETE,
        &format!("/v1/keys/{}", k.id),
        Some(&boss.token),
        None,
    )
    .await;
    assert_eq!(
        roll(k.id.clone(), "{}", boss.token.clone()).await.status,
        409
    );
    // revoking every key at once needs a filter
    let r = call(
        addr,
        Method::POST,
        "/v1/keys/revoke",
        Some(&boss.token),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);

    // by label and by user
    let a1 = new_key(addr, &boss.token, "deploy", None).await;
    let a2 = new_key(addr, &boss.token, "deploy", None).await;
    let b1 = new_key(addr, &boss.token, "other", None).await;
    let r = call(
        addr,
        Method::POST,
        "/v1/keys/revoke",
        Some(&boss.token),
        Some(r#"{"label":"deploy"}"#),
    )
    .await;
    let r: RevokedResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(r.revoked, 2);
    assert_eq!(
        (
            whoami(addr, &a1.key).await,
            whoami(addr, &a2.key).await,
            whoami(addr, &b1.key).await
        ),
        (401, 401, 200)
    );
    let r = call(
        addr,
        Method::POST,
        "/v1/keys/revoke",
        Some(&boss.token),
        Some(r#"{"user":"boss@example.com"}"#),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<RevokedResponse>(&r.body)
            .unwrap()
            .revoked,
        1
    );
    assert_eq!(whoami(addr, &b1.key).await, 401);
    // nothing left to revoke is a success with zero
    let r = call(
        addr,
        Method::POST,
        "/v1/keys/revoke",
        Some(&boss.token),
        Some(r#"{"user":"boss@example.com"}"#),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<RevokedResponse>(&r.body)
            .unwrap()
            .revoked,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_audit_log_records_rolls_and_revokes_but_never_a_secret() {
    let (addr, _) = server().await;
    let boss = first_admin(addr, "boss@example.com").await;
    add_user(addr, &boss.token, "dev@example.com", "member").await;
    let dev = login_as(addr, "dev@example.com", "ua", "d").await;
    let k = new_key(addr, &boss.token, "ci", None).await;
    let rolled: RollKeyResponse = serde_json::from_str(
        &call(
            addr,
            Method::POST,
            &format!("/v1/keys/{}/roll", k.id),
            Some(&boss.token),
            Some(r#"{"grace_secs":60}"#),
        )
        .await
        .body,
    )
    .unwrap();
    let sid = sessions(addr, &boss.token, "?user=dev@example.com").await[0]
        .id
        .clone();
    call(
        addr,
        Method::DELETE,
        &format!("/v1/sessions/{sid}"),
        Some(&boss.token),
        None,
    )
    .await;
    call(
        addr,
        Method::POST,
        "/v1/keys/revoke",
        Some(&boss.token),
        Some(r#"{"label":"ci"}"#),
    )
    .await;
    // a member's refused attempt is recorded as denied
    call(
        addr,
        Method::DELETE,
        &format!(
            "/v1/sessions/{}",
            sessions(addr, &boss.token, "").await[0].id
        ),
        Some(&dev.token),
        None,
    )
    .await;

    let audit = call(
        addr,
        Method::GET,
        "/v1/audit?limit=200",
        Some(&boss.token),
        None,
    )
    .await
    .body;
    for action in ["key.add", "key.roll", "session.revoke", "key.revoke-many"] {
        assert!(
            audit.contains(action),
            "{action} missing from the audit log: {audit}"
        );
    }
    assert!(
        audit.contains(&format!("replaces {}", k.id)),
        "the lineage is recorded: {audit}"
    );
    for secret in [&k.key, &rolled.key, &boss.token, &dev.token] {
        assert!(
            !audit.contains(secret.as_str()),
            "a secret is in the audit log"
        );
    }
}
