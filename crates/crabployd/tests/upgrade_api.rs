//! The upgrade API (ADR 0036) in process, no Docker: who may ask for an upgrade and set the
//! GitHub token, that a refusal is audited, that nothing new starts while an upgrade runs (and
//! that a marker left by a dead upgrade stops blocking), and that the token is sealed and never
//! shown. The upgrade itself is `tests/upgrade_e2e.rs`.

mod common;

use std::time::{Duration, SystemTime};

use common::*;
use crabploy_types::{AuditResponse, LoginResponse, ServerVersionResponse};
use crabployd::auth::hash_key;
use hyper::Method;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";
const TOKEN: &str = "github_pat_fixture_value_never_shown_0123456789";

struct Rig {
    addr: std::net::SocketAddr,
    state: std::sync::Arc<crabployd::state::State>,
    owner: String,
    admin: String,
    dev: String,
}

async fn send(
    addr: std::net::SocketAddr,
    m: Method,
    path: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> Reply {
    let text = body.map(|b| b.to_string());
    call(addr, m, path, Some(token), text.as_deref()).await
}

async fn login(addr: std::net::SocketAddr, body: serde_json::Value) -> String {
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&body.to_string()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token
}

async fn rig() -> Rig {
    let mut cfg = test_config(18081);
    cfg.setup_code_hash = Some(hash_key(CODE));
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
    let owner = login(
        addr,
        serde_json::json!({"code": CODE, "email": "carlo@example.com", "password": PASSWORD}),
    )
    .await;
    for (name, role) in [
        ("ada@example.com", "admin"),
        ("dev@example.com", "developer"),
    ] {
        let r = send(
            addr,
            Method::POST,
            "/v1/users",
            &owner,
            Some(serde_json::json!({"email": name, "password": PASSWORD, "role": role})),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let admin = login(
        addr,
        serde_json::json!({"email": "ada@example.com", "password": PASSWORD}),
    )
    .await;
    let dev = login(
        addr,
        serde_json::json!({"email": "dev@example.com", "password": PASSWORD}),
    )
    .await;
    Rig {
        addr,
        state,
        owner,
        admin,
        dev,
    }
}

#[tokio::test]
async fn only_the_owner_may_upgrade_or_set_the_token_and_a_refusal_is_audited() {
    let r = rig().await;
    for token in [&r.admin, &r.dev] {
        for (m, path, body) in [
            (Method::POST, "/v1/server/upgrade", serde_json::json!({})),
            (Method::GET, "/v1/server/upgrade", serde_json::Value::Null),
            (
                Method::PUT,
                "/v1/server/github-token",
                serde_json::json!({"token": TOKEN}),
            ),
            (
                Method::DELETE,
                "/v1/server/github-token",
                serde_json::Value::Null,
            ),
        ] {
            let body = (!body.is_null()).then_some(body);
            let resp = send(r.addr, m.clone(), path, token, body).await;
            assert_eq!(resp.status, 403, "{m} {path}: {}", resp.body);
            assert!(
                resp.body.contains("Owner"),
                "the refusal names the role: {}",
                resp.body
            );
        }
    }
    // everyone signed in may see the version
    let v = send(r.addr, Method::GET, "/v1/server/version", &r.dev, None).await;
    assert_eq!(v.status, 200, "{}", v.body);
    let v: ServerVersionResponse = serde_json::from_str(&v.body).unwrap();
    assert_eq!(
        v.version,
        crabploy_release::Version::this_build().to_string()
    );
    assert_eq!(v.schema, crabployd::store::Store::latest_schema());

    let audit: AuditResponse = serde_json::from_str(
        &send(r.addr, Method::GET, "/v1/audit", &r.owner, None)
            .await
            .body,
    )
    .unwrap();
    assert!(
        audit.entries.iter().any(|e| e.action == "upgrade-request"
            && e.result == "denied"
            && e.actor == "dev@example.com"),
        "a refused upgrade request is in the audit log"
    );
}

#[tokio::test]
async fn an_owners_request_is_refused_with_what_to_do_when_this_server_cannot_run_it() {
    let r = rig().await;
    let resp = send(
        r.addr,
        Method::POST,
        "/v1/server/upgrade",
        &r.owner,
        Some(serde_json::json!({"version": "v0.0.0", "force": true})),
    )
    .await;
    if crabployd::upgrade::service_installed() {
        // (in the Linux test container after the end-to-end test installed the units)
        assert_eq!(resp.status, 202, "{}", resp.body);
    } else {
        assert_eq!(resp.status, 409, "{}", resp.body);
        assert!(
            resp.body.contains("sudo crabployd upgrade"),
            "the hint says how to install it: {}",
            resp.body
        );
        assert!(
            !r.state.cfg.data_dir.join("upgrade/request.json").exists(),
            "nothing is left for an upgrade service to pick up"
        );
    }
}

#[tokio::test]
async fn nothing_new_starts_while_an_upgrade_runs_and_a_dead_upgrades_marker_stops_blocking() {
    let r = rig().await;
    let marker = r.state.cfg.data_dir.join("upgrade/in-progress");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "0").unwrap();
    let req = serde_json::json!({"app": spec("shop", "shop.test"), "tag": "v1", "env": {}});
    for (m, path, body) in [
        (Method::POST, "/v1/apps/shop/deploys", Some(req.clone())),
        (
            Method::POST,
            "/v1/apps/shop/rollback",
            Some(serde_json::json!({})),
        ),
        (
            Method::POST,
            "/v1/apps/shop/restart",
            Some(serde_json::json!({})),
        ),
        (
            Method::POST,
            "/v1/apps/shop/redeploy",
            Some(serde_json::json!({})),
        ),
    ] {
        let resp = send(r.addr, m, path, &r.owner, body).await;
        assert_eq!(resp.status, 503, "{path}: {}", resp.body);
        assert!(resp.body.contains("\"upgrading\""), "{path}: {}", resp.body);
    }
    // reading still works
    assert_eq!(
        send(r.addr, Method::GET, "/v1/server/version", &r.dev, None)
            .await
            .status,
        200
    );
    // a marker from an upgrade that died half an hour ago no longer blocks deploys
    let old = SystemTime::now() - Duration::from_secs(31 * 60);
    std::fs::File::options()
        .write(true)
        .open(&marker)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let resp = send(
        r.addr,
        Method::POST,
        "/v1/apps/shop/deploys",
        &r.owner,
        Some(req),
    )
    .await;
    assert!(!resp.body.contains("\"upgrading\""), "{}", resp.body);
}

#[tokio::test]
async fn the_github_token_is_stored_sealed_and_never_shown_or_logged() {
    let r = rig().await;
    let put = send(
        r.addr,
        Method::PUT,
        "/v1/server/github-token",
        &r.owner,
        Some(serde_json::json!({"token": TOKEN})),
    )
    .await;
    assert_eq!(put.status, 200, "{}", put.body);
    assert!(!put.body.contains(TOKEN));
    assert_eq!(
        r.state.store.github_token_get().unwrap().as_deref(),
        Some(TOKEN)
    );
    let raw = r.state.store.meta_get("github_token").unwrap().unwrap();
    assert!(!raw.contains(TOKEN), "sealed at rest");
    let v: ServerVersionResponse = serde_json::from_str(
        &send(r.addr, Method::GET, "/v1/server/version", &r.owner, None)
            .await
            .body,
    )
    .unwrap();
    assert!(v.github_token);
    let audit = send(r.addr, Method::GET, "/v1/audit", &r.owner, None)
        .await
        .body;
    assert!(
        audit.contains("github-token") && !audit.contains(TOKEN),
        "{audit}"
    );

    let del = send(
        r.addr,
        Method::DELETE,
        "/v1/server/github-token",
        &r.owner,
        None,
    )
    .await;
    assert_eq!(del.status, 200, "{}", del.body);
    assert_eq!(r.state.store.github_token_get().unwrap(), None);
}
