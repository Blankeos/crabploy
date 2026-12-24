//! Server envs (ADR 0029) through the real HTTP API, in process (no Docker): who may see names
//! and who may read or edit values, the audit trail without values, the limits, the scope rules,
//! the precedence of a deploy's values over a server env, and what a running version still needs.

use crate::common::*;
use crabploy_types::{
    AuditResponse, EnvChangeResponse, EnvListResponse, EnvScope, EnvTarget, EnvValue,
    ErrorResponse, LoginResponse, Role,
};
use crabployd::auth::hash_key;
use hyper::Method;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";
const SECRET: &str = "s3cr3t-value-XYZ-123";

struct Rig {
    addr: std::net::SocketAddr,
    state: std::sync::Arc<crabployd::state::State>,
    owner: String,
    admin: String,
    dev: String,
}

async fn call_as(
    addr: std::net::SocketAddr,
    m: Method,
    path: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> Reply {
    let text = body.map(|b| b.to_string());
    call(addr, m, path, Some(token), text.as_deref()).await
}

async fn login_as(addr: std::net::SocketAddr, user: &str) -> String {
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&serde_json::json!({"email": user, "password": PASSWORD}).to_string()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token
}

fn message_of(r: &Reply) -> String {
    serde_json::from_str::<ErrorResponse>(&r.body)
        .unwrap()
        .error
        .message
}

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
        Some(
            &serde_json::json!({"code": CODE, "email": "carlo@example.com", "password": PASSWORD})
                .to_string(),
        ),
    )
    .await;
    let l: LoginResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(l.role, Role::Owner);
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
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let admin = login_as(addr, "ada@example.com").await;
    let dev = login_as(addr, "dev@example.com").await;
    Rig {
        addr,
        state,
        owner,
        admin,
        dev,
    }
}

async fn set(rig: &Rig, token: &str, app: &str, pairs: &[(&str, &str, Option<&str>)]) -> Reply {
    let set: Vec<_> = pairs
        .iter()
        .map(|(k, v, s)| match s {
            Some(sc) => serde_json::json!({"key": k, "value": v, "scope": sc}),
            None => serde_json::json!({"key": k, "value": v}),
        })
        .collect();
    call_as(
        rig.addr,
        Method::PUT,
        &format!("/v1/apps/{app}/envs"),
        token,
        Some(serde_json::json!({ "set": set })),
    )
    .await
}

#[tokio::test]
async fn each_role_gets_what_the_table_says_and_a_developer_never_sees_a_value() {
    let r = rig().await;
    let put = set(
        &r,
        &r.admin,
        "shop",
        &[("DATABASE_URL", SECRET, None), ("PORT", "3000", None)],
    )
    .await;
    assert_eq!(put.status, 200, "{}", put.body);
    // every role lists names and scope
    for (who, token) in [
        ("owner", &r.owner),
        ("admin", &r.admin),
        ("dev@example.com", &r.dev),
    ] {
        let l = call_as(r.addr, Method::GET, "/v1/apps/shop/envs", token, None).await;
        assert_eq!(l.status, 200, "{who}: {}", l.body);
        assert!(
            !l.body.contains(SECRET),
            "{who} must not see a value in a name list: {}",
            l.body
        );
        let list: EnvListResponse = serde_json::from_str(&l.body).unwrap();
        assert_eq!(list.envs.len(), 2);
        assert!(list.envs.iter().all(|e| e.value.is_none()));
    }
    // a Developer cannot reveal, read one value, or edit: the refusal names the role
    for (m, path, body) in [
        (Method::GET, "/v1/apps/shop/envs?reveal=1", None),
        (Method::GET, "/v1/apps/shop/envs/DATABASE_URL", None),
        (
            Method::PUT,
            "/v1/apps/shop/envs",
            Some(serde_json::json!({"set": [{"key": "X", "value": "1"}]})),
        ),
    ] {
        let reply = call_as(r.addr, m, path, &r.dev, body).await;
        assert_eq!(reply.status, 403, "{path}: {}", reply.body);
        let msg = message_of(&reply);
        assert!(msg.contains("Admin role") && !msg.contains(SECRET), "{msg}");
        assert!(!reply.body.contains(SECRET));
    }
    // an Admin and the Owner read and edit
    for token in [&r.admin, &r.owner] {
        let one = call_as(
            r.addr,
            Method::GET,
            "/v1/apps/shop/envs/DATABASE_URL",
            token,
            None,
        )
        .await;
        assert_eq!(one.status, 200, "{}", one.body);
        let v: EnvValue = serde_json::from_str(&one.body).unwrap();
        assert_eq!((v.value.as_str(), v.scope), (SECRET, EnvScope::Runtime));
        let all = call_as(
            r.addr,
            Method::GET,
            "/v1/apps/shop/envs?reveal=1",
            token,
            None,
        )
        .await;
        let list: EnvListResponse = serde_json::from_str(&all.body).unwrap();
        assert_eq!(
            list.envs
                .iter()
                .find(|e| e.key == "PORT")
                .unwrap()
                .value
                .as_deref(),
            Some("3000")
        );
    }
    let rm = call_as(
        r.addr,
        Method::PUT,
        "/v1/apps/shop/envs",
        &r.owner,
        Some(serde_json::json!({"remove": [{"key": "PORT"}]})),
    )
    .await;
    let c: EnvChangeResponse = serde_json::from_str(&rm.body).unwrap();
    assert_eq!(c.removed, ["PORT"]);
    // a missing variable is a plain 404
    assert_eq!(
        call_as(
            r.addr,
            Method::GET,
            "/v1/apps/shop/envs/NOPE",
            &r.admin,
            None
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn the_audit_log_says_who_changed_which_name_and_never_a_value() {
    let r = rig().await;
    set(
        &r,
        &r.admin,
        "shop",
        &[
            ("API_KEY", SECRET, None),
            ("NEXT_PUBLIC_X", "https://x", None),
        ],
    )
    .await;
    call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs/API_KEY",
        &r.owner,
        None,
    )
    .await;
    call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs?reveal=1",
        &r.owner,
        None,
    )
    .await;
    call_as(
        r.addr,
        Method::PUT,
        "/v1/apps/shop/envs",
        &r.admin,
        Some(serde_json::json!({"remove": [{"key": "API_KEY"}]})),
    )
    .await;
    // a refused attempt is recorded too
    call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs?reveal=1",
        &r.dev,
        None,
    )
    .await;
    let log = call_as(r.addr, Method::GET, "/v1/audit?limit=500", &r.owner, None).await;
    assert!(
        !log.body.contains(SECRET) && !log.body.contains("https://x"),
        "no value in the audit log: {}",
        log.body
    );
    let a: AuditResponse = serde_json::from_str(&log.body).unwrap();
    let find = |action: &str| {
        a.entries
            .iter()
            .filter(|e| e.action == action)
            .collect::<Vec<_>>()
    };
    let set = find("env.set");
    assert_eq!(set.len(), 1);
    assert_eq!(
        (set[0].actor.as_str(), set[0].target.as_str()),
        ("ada@example.com", "shop")
    );
    assert!(
        set[0].detail.contains("API_KEY (runtime, all)")
            && set[0].detail.contains("NEXT_PUBLIC_X (build, all)"),
        "{}",
        set[0].detail
    );
    assert_eq!(find("env.rm")[0].detail, "API_KEY");
    assert_eq!(
        find("env.read").iter().filter(|e| e.result == "ok").count(),
        2,
        "reads are audited"
    );
    assert!(
        find("env.read")
            .iter()
            .any(|e| e.result == "denied" && e.actor == "dev@example.com"),
        "a refused read is audited"
    );
}

#[tokio::test]
async fn scopes_defaults_limits_and_names_are_checked() {
    let r = rig().await;
    // public-looking names default to the build scope; others to runtime; an explicit scope wins
    let put = set(
        &r,
        &r.admin,
        "web",
        &[
            ("NEXT_PUBLIC_API", "https://api", None),
            ("VITE_URL", "u", None),
            ("DATABASE_URL", "d", None),
            ("PUBLIC_SECRET_TOKEN", "t", Some("runtime")),
            ("FEATURE", "on", Some("build")),
        ],
    )
    .await;
    assert_eq!(put.status, 200, "{}", put.body);
    let list: EnvListResponse = serde_json::from_str(
        &call_as(r.addr, Method::GET, "/v1/apps/web/envs", &r.admin, None)
            .await
            .body,
    )
    .unwrap();
    let scope = |k: &str| list.envs.iter().find(|e| e.key == k).unwrap().scope;
    assert_eq!(scope("NEXT_PUBLIC_API"), EnvScope::Build);
    assert_eq!(scope("VITE_URL"), EnvScope::Build);
    assert_eq!(scope("DATABASE_URL"), EnvScope::Runtime);
    assert_eq!(scope("PUBLIC_SECRET_TOKEN"), EnvScope::Runtime);
    assert_eq!(scope("FEATURE"), EnvScope::Build);
    // a name that already exists keeps its scope when none is named
    set(&r, &r.admin, "web", &[("FEATURE", "off", None)]).await;
    let one: EnvValue = serde_json::from_str(
        &call_as(
            r.addr,
            Method::GET,
            "/v1/apps/web/envs/FEATURE",
            &r.admin,
            None,
        )
        .await
        .body,
    )
    .unwrap();
    assert_eq!((one.value.as_str(), one.scope), ("off", EnvScope::Build));
    // a secret-looking name in the build scope is warned about, not refused
    let w = set(
        &r,
        &r.admin,
        "web",
        &[("STRIPE_SECRET", "x", Some("build"))],
    )
    .await;
    assert_eq!(w.status, 200);
    let c: EnvChangeResponse = serde_json::from_str(&w.body).unwrap();
    assert!(
        c.warnings
            .iter()
            .any(|m| m.contains("STRIPE_SECRET") && m.contains("written into the image")),
        "{:?}",
        c.warnings
    );
    // names the build tool cannot take as build arguments are refused in the build scope only
    assert_eq!(
        set(&r, &r.admin, "web", &[("PATH", "x", Some("build"))])
            .await
            .status,
        400
    );
    assert_eq!(
        set(&r, &r.admin, "web", &[("PATH", "x", Some("runtime"))])
            .await
            .status,
        200
    );
    // bad names, NUL in a value, an empty request, a name twice
    assert_eq!(
        set(&r, &r.admin, "web", &[("1BAD", "x", None)])
            .await
            .status,
        400
    );
    assert_eq!(
        set(&r, &r.admin, "web", &[("A-B", "x", None)]).await.status,
        400
    );
    assert_eq!(
        set(&r, &r.admin, "web", &[("OK", "a\0b", None)])
            .await
            .status,
        400
    );
    assert_eq!(
        set(&r, &r.admin, "web", &[("T", "1", None), ("T", "2", None)])
            .await
            .status,
        400
    );
    let empty = call_as(
        r.addr,
        Method::PUT,
        "/v1/apps/web/envs",
        &r.admin,
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(empty.status, 400);
    // a value that is too long, and an unreasonable app name
    let long = "x".repeat(crabploy_types::MAX_ENV_VALUE_BYTES + 1);
    assert_eq!(
        set(&r, &r.admin, "web", &[("BIG", &long, None)])
            .await
            .status,
        400
    );
    assert_eq!(
        set(&r, &r.admin, "../etc", &[("A", "1", None)])
            .await
            .status,
        404
    );
    // the number of variables is bounded
    let many: Vec<(String, String)> = (0..crabploy_types::MAX_ENV_KEYS + 1)
        .map(|i| (format!("K{i}"), "v".into()))
        .collect();
    let body = serde_json::json!({"set": many.iter().map(|(k, v)| serde_json::json!({"key": k, "value": v})).collect::<Vec<_>>()});
    let over = call_as(
        r.addr,
        Method::PUT,
        "/v1/apps/many/envs",
        &r.admin,
        Some(body),
    )
    .await;
    assert_eq!(over.status, 400, "{}", over.body);
    let _ = &r.state;
}

#[tokio::test]
async fn what_a_running_version_needs_follows_the_scope_of_the_change() {
    let r = rig().await;
    // an app that is live with revisions 0/0
    let spec = spec("shop", "shop.test");
    r.state.store.upsert_app(&spec).unwrap();
    r.state
        .store
        .create_deploy_with(
            "d1",
            &spec,
            "img:1",
            &Default::default(),
            &Default::default(),
            0,
            0,
        )
        .unwrap();
    r.state.store.mark_live("d1").unwrap();
    let needs = |token: String| {
        let addr = r.addr;
        async move {
            let l: EnvListResponse = serde_json::from_str(
                &call_as(addr, Method::GET, "/v1/apps/shop/envs", &token, None)
                    .await
                    .body,
            )
            .unwrap();
            l.needs
        }
    };
    assert_eq!(needs(r.admin.clone()).await, "", "nothing changed yet");
    set(&r, &r.admin, "shop", &[("MODE", "a", None)]).await;
    assert_eq!(
        needs(r.dev.clone()).await,
        "restart",
        "everyone can see that a restart is needed"
    );
    // status says so too
    let st = call_as(r.addr, Method::GET, "/v1/status", &r.dev, None).await;
    assert!(st.body.contains("\"needs\":\"restart\""), "{}", st.body);
    // a build-scope change only asks for a rebuild when the service builds on the server
    set(&r, &r.admin, "shop", &[("NEXT_PUBLIC_A", "x", None)]).await;
    assert_eq!(
        needs(r.admin.clone()).await,
        "restart",
        "this image is pulled, so a build value has nothing to rebuild"
    );
    // a deploy made now has seen both
    let cur = r
        .state
        .store
        .env_revs("shop", crabploy_types::EnvTarget::Production)
        .unwrap();
    r.state
        .store
        .create_deploy_with(
            "d2",
            &spec,
            "img:1",
            &Default::default(),
            &Default::default(),
            cur.0,
            cur.1,
        )
        .unwrap();
    r.state.store.mark_live("d2").unwrap();
    assert_eq!(needs(r.admin.clone()).await, "");
    // the same value again changes nothing
    set(&r, &r.admin, "shop", &[("MODE", "a", None)]).await;
    assert_eq!(needs(r.admin.clone()).await, "");
}

#[tokio::test]
async fn a_value_sent_with_a_deploy_wins_over_the_server_env_for_that_deploy_only() {
    let r = rig().await;
    set(
        &r,
        &r.admin,
        "shop",
        &[
            ("MODE", "server", None),
            ("ONLY_SERVER", "s", None),
            ("NEXT_PUBLIC_B", "built", None),
        ],
    )
    .await;
    let spec = spec("shop", "shop.test");
    let sent: std::collections::BTreeMap<String, String> = [
        ("MODE".to_owned(), "deployer".to_owned()),
        ("ONLY_DEPLOY".to_owned(), "d".to_owned()),
    ]
    .into();
    let m = crabployd::engine::merge_envs(&r.state, &spec, sent.clone()).unwrap();
    assert_eq!(m.env["MODE"], "deployer", "the deployer's value wins");
    assert_eq!(m.env["ONLY_SERVER"], "s", "the server fills in the rest");
    assert_eq!(m.env["ONLY_DEPLOY"], "d");
    assert!(
        !m.env.contains_key("NEXT_PUBLIC_B"),
        "a build-scope value is not a runtime variable"
    );
    assert_eq!(m.server_build_env["NEXT_PUBLIC_B"], "built");
    assert_eq!(
        m.sent_env, sent,
        "a restart starts from what the deployer sent"
    );
    // the server env itself is untouched
    let one: EnvValue = serde_json::from_str(
        &call_as(
            r.addr,
            Method::GET,
            "/v1/apps/shop/envs/MODE",
            &r.admin,
            None,
        )
        .await
        .body,
    )
    .unwrap();
    assert_eq!(one.value, "server");
    // a preview inherits the app's server envs, whatever its own name is
    let mut pv = spec.clone();
    pv.name = "shop--pr-9".into();
    pv.preview = "pr-9".into();
    let m = crabployd::engine::merge_envs(
        &r.state,
        &pv,
        [("MODE".to_owned(), "preview".to_owned())].into(),
    )
    .unwrap();
    assert_eq!(
        (m.env["MODE"].as_str(), m.env["ONLY_SERVER"].as_str()),
        ("preview", "s")
    );
    // an app with no server envs gets exactly what was sent
    let other = crabploy_types::AppSpec {
        name: "other".into(),
        ..spec.clone()
    };
    let m = crabployd::engine::merge_envs(&r.state, &other, sent.clone()).unwrap();
    assert_eq!(m.env, sent);
}

#[tokio::test]
async fn destroying_an_app_removes_its_server_envs_but_a_preview_leaves_its_parents() {
    let r = rig().await;
    set(&r, &r.admin, "shop", &[("A", "1", None)]).await;
    let mut pv = spec("shop--pr-1", "pr-1.shop.test");
    pv.preview = "pr-1".into();
    r.state.store.upsert_app(&pv).unwrap();
    // a preview is destroyed by a Developer, and the parent's envs stay
    let d = call_as(r.addr, Method::DELETE, "/v1/apps/shop--pr-1", &r.dev, None).await;
    assert_eq!(d.status, 200, "{}", d.body);
    assert_eq!(r.state.store.env_list("shop").unwrap().len(), 1);
    // the app itself goes with its envs
    let real = spec("shop", "shop.test");
    r.state.store.upsert_app(&real).unwrap();
    let d = call_as(r.addr, Method::DELETE, "/v1/apps/shop", &r.admin, None).await;
    assert_eq!(d.status, 200, "{}", d.body);
    assert!(r.state.store.env_list("shop").unwrap().is_empty());
}

// ---- targets: production and preview (ADR 0029) ----------------------------------------------

async fn set_for(
    rig: &Rig,
    token: &str,
    app: &str,
    key: &str,
    value: &str,
    scope: Option<&str>,
    target: &str,
) -> Reply {
    let mut item = serde_json::json!({"key": key, "value": value, "target": target});
    if let Some(sc) = scope {
        item["scope"] = serde_json::json!(sc);
    }
    call_as(
        rig.addr,
        Method::PUT,
        &format!("/v1/apps/{app}/envs"),
        token,
        Some(serde_json::json!({ "set": [item] })),
    )
    .await
}

async fn list(rig: &Rig, token: &str, app: &str, reveal: bool) -> EnvListResponse {
    let q = if reveal { "?reveal=1" } else { "" };
    let r = call_as(
        rig.addr,
        Method::GET,
        &format!("/v1/apps/{app}/envs{q}"),
        token,
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test]
async fn production_and_previews_get_their_own_values_and_the_target_beats_all() {
    let r = rig().await;
    for (k, v, t) in [
        ("DATABASE_URL", "postgres://all", "all"),
        ("DATABASE_URL", "postgres://prod", "production"),
        ("DATABASE_URL", "postgres://preview", "preview"),
        ("ONLY_ALL", "a", "all"),
        ("ONLY_PROD", "p", "production"),
        ("ONLY_PREVIEW", "v", "preview"),
    ] {
        let put = set_for(&r, &r.admin, "shop", k, v, None, t).await;
        assert_eq!(put.status, 200, "{k} {t}: {}", put.body);
    }
    let prod = spec("shop", "shop.test");
    let mut preview = spec("shop--pr-3", "pr-3.shop.test");
    preview.preview = "pr-3".into();
    let sent: std::collections::BTreeMap<String, String> =
        [("ONLY_ALL".to_owned(), "from-deploy".to_owned())].into();
    // production: production rows and all rows, production over all
    let m = crabployd::engine::merge_envs(&r.state, &prod, Default::default()).unwrap();
    assert_eq!(m.env["DATABASE_URL"], "postgres://prod");
    assert_eq!(
        (m.env["ONLY_ALL"].as_str(), m.env["ONLY_PROD"].as_str()),
        ("a", "p")
    );
    assert!(
        !m.env.contains_key("ONLY_PREVIEW"),
        "a preview value never reaches production"
    );
    // a preview: preview rows and all rows, preview over all
    let m = crabployd::engine::merge_envs(&r.state, &preview, Default::default()).unwrap();
    assert_eq!(m.env["DATABASE_URL"], "postgres://preview");
    assert_eq!(
        (m.env["ONLY_ALL"].as_str(), m.env["ONLY_PREVIEW"].as_str()),
        ("a", "v")
    );
    assert!(
        !m.env.contains_key("ONLY_PROD"),
        "a production value never reaches a preview"
    );
    // a value sent with the preview deploy still wins, for that deploy only
    let m = crabployd::engine::merge_envs(&r.state, &preview, sent.clone()).unwrap();
    assert_eq!(m.env["ONLY_ALL"], "from-deploy");
    assert_eq!(m.env["DATABASE_URL"], "postgres://preview");
    // with only an all row for a name, both use it
    set_for(&r, &r.admin, "shop", "SHARED", "s", None, "all").await;
    for sp in [&prod, &preview] {
        assert_eq!(
            crabployd::engine::merge_envs(&r.state, sp, Default::default())
                .unwrap()
                .env["SHARED"],
            "s"
        );
    }
    // the list says which row is for which target, and a Developer sees that but no value
    let l = list(&r, &r.dev, "shop", false).await;
    let db: Vec<_> = l
        .envs
        .iter()
        .filter(|e| e.key == "DATABASE_URL")
        .map(|e| e.target)
        .collect();
    assert!(
        db.contains(&EnvTarget::Production)
            && db.contains(&EnvTarget::Preview)
            && db.contains(&EnvTarget::All)
    );
    assert_eq!(db.len(), 3);
    assert!(l.envs.iter().all(|e| e.value.is_none()));
    let l = list(&r, &r.admin, "shop", true).await;
    let val = |t: EnvTarget| {
        l.envs
            .iter()
            .find(|e| e.key == "DATABASE_URL" && e.target == t)
            .unwrap()
            .value
            .clone()
            .unwrap()
    };
    assert_eq!(
        (
            val(EnvTarget::Production).as_str(),
            val(EnvTarget::Preview).as_str(),
            val(EnvTarget::All).as_str()
        ),
        ("postgres://prod", "postgres://preview", "postgres://all")
    );
    // the audit log names the target and never the value
    let log = call_as(r.addr, Method::GET, "/v1/audit?limit=500", &r.owner, None).await;
    assert!(
        log.body.contains("DATABASE_URL (runtime, preview)") && !log.body.contains("postgres://"),
        "{}",
        log.body
    );
}

#[tokio::test]
async fn a_name_for_several_targets_needs_the_target_to_read_or_remove_it() {
    let r = rig().await;
    set_for(
        &r,
        &r.admin,
        "shop",
        "DATABASE_URL",
        "postgres://prod",
        None,
        "production",
    )
    .await;
    // one row: no target needed
    let one = call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs/DATABASE_URL",
        &r.admin,
        None,
    )
    .await;
    assert_eq!(one.status, 200, "{}", one.body);
    let v: EnvValue = serde_json::from_str(&one.body).unwrap();
    assert_eq!(
        (v.value.as_str(), v.target),
        ("postgres://prod", EnvTarget::Production)
    );
    set_for(
        &r,
        &r.admin,
        "shop",
        "DATABASE_URL",
        "postgres://preview",
        None,
        "preview",
    )
    .await;
    // two rows: the question is ambiguous, and the answer lists the targets
    let amb = call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs/DATABASE_URL",
        &r.admin,
        None,
    )
    .await;
    assert_eq!(amb.status, 400, "{}", amb.body);
    let msg = message_of(&amb);
    assert!(
        msg.contains("production") && msg.contains("preview") && msg.contains("--target"),
        "{msg}"
    );
    assert!(
        !amb.body.contains("postgres://"),
        "an error never carries a value: {}",
        amb.body
    );
    // with the target it is answered
    let p = call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs/DATABASE_URL?target=preview",
        &r.admin,
        None,
    )
    .await;
    assert_eq!(
        serde_json::from_str::<EnvValue>(&p.body).unwrap().value,
        "postgres://preview"
    );
    // there is no row for `all`
    let none = call_as(
        r.addr,
        Method::GET,
        "/v1/apps/shop/envs/DATABASE_URL?target=all",
        &r.admin,
        None,
    )
    .await;
    assert_eq!(none.status, 404);
    // removing without a target is refused with the same list; with one it removes just that row
    let rm = |body: serde_json::Value| {
        let addr = r.addr;
        let token = r.admin.clone();
        async move { call_as(addr, Method::PUT, "/v1/apps/shop/envs", &token, Some(body)).await }
    };
    let amb = rm(serde_json::json!({"remove": [{"key": "DATABASE_URL"}]})).await;
    assert_eq!(amb.status, 400, "{}", amb.body);
    assert!(message_of(&amb).contains("several targets"));
    assert_eq!(
        r.state
            .store
            .env_rows_of("shop", "DATABASE_URL")
            .unwrap()
            .len(),
        2,
        "nothing was removed"
    );
    let ok =
        rm(serde_json::json!({"remove": [{"key": "DATABASE_URL", "target": "preview"}]})).await;
    let c: EnvChangeResponse = serde_json::from_str(&ok.body).unwrap();
    assert_eq!(c.removed, ["DATABASE_URL (preview)"]);
    // one row left: removing without a target is fine now
    let ok = rm(serde_json::json!({"remove": [{"key": "DATABASE_URL"}]})).await;
    assert_eq!(ok.status, 200);
    assert!(r
        .state
        .store
        .env_rows_of("shop", "DATABASE_URL")
        .unwrap()
        .is_empty());
    // the same name set twice for one target in a request is refused; for two targets it is fine
    let dup = call_as(
        r.addr,
        Method::PUT,
        "/v1/apps/shop/envs",
        &r.admin,
        Some(serde_json::json!({"set": [{"key": "A", "value": "1", "target": "preview"}, {"key": "A", "value": "2", "target": "preview"}]})),
    )
    .await;
    assert_eq!(dup.status, 400);
    let two = call_as(
        r.addr,
        Method::PUT,
        "/v1/apps/shop/envs",
        &r.admin,
        Some(serde_json::json!({"set": [{"key": "A", "value": "1", "target": "preview"}, {"key": "A", "value": "2", "target": "production"}]})),
    )
    .await;
    assert_eq!(two.status, 200, "{}", two.body);
}

#[tokio::test]
async fn restart_and_rebuild_are_tracked_per_target() {
    let r = rig().await;
    // production is live and was built on the server; one preview of it is live too
    let mut prod = spec("shop", "shop.test");
    prod.image = String::new();
    prod.build = Some(crabploy_types::BuildSpec {
        dockerfile: "Dockerfile".into(),
    });
    let mut pv = spec("shop--pr-7", "pr-7.shop.test");
    pv.image = String::new();
    pv.build = prod.build.clone();
    pv.preview = "pr-7".into();
    for (id, sp) in [("dp", &prod), ("dv", &pv)] {
        r.state.store.upsert_app(sp).unwrap();
        r.state
            .store
            .create_deploy_with(
                id,
                sp,
                "crabploy-build/x:1",
                &Default::default(),
                &Default::default(),
                0,
                0,
            )
            .unwrap();
        r.state.store.mark_live(id).unwrap();
    }
    let status = || {
        let (addr, token) = (r.addr, r.dev.clone());
        async move {
            let st: serde_json::Value = serde_json::from_str(
                &call_as(addr, Method::GET, "/v1/status", &token, None)
                    .await
                    .body,
            )
            .unwrap();
            let need = |name: &str| {
                st["apps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["name"] == name)
                    .and_then(|a| a["needs"].as_str())
                    .unwrap_or("")
                    .to_owned()
            };
            (need("shop"), need("shop--pr-7"))
        }
    };
    assert_eq!(status().await, ("".into(), "".into()));
    // a preview-only runtime change: production is untouched, the preview is behind
    set_for(&r, &r.admin, "shop", "MODE", "p", None, "preview").await;
    assert_eq!(status().await, ("".into(), "restart".into()));
    let l = list(&r, &r.dev, "shop", false).await;
    assert_eq!(l.needs, "", "production needs nothing");
    assert_eq!(l.previews.len(), 1);
    assert_eq!(
        (l.previews[0].preview.as_str(), l.previews[0].needs.as_str()),
        ("pr-7", "restart")
    );
    // a production-only runtime change: production is behind too
    set_for(&r, &r.admin, "shop", "MODE", "q", None, "production").await;
    assert_eq!(status().await, ("restart".into(), "restart".into()));
    // an all-target change moves both: a name nobody overrides
    set_for(&r, &r.admin, "shop", "COMMON", "c", None, "all").await;
    // the previews list in a change answer says so too
    let again = set_for(&r, &r.admin, "shop", "COMMON", "c2", None, "all").await;
    let c: EnvChangeResponse = serde_json::from_str(&again.body).unwrap();
    assert_eq!(c.needs, "restart");
    assert_eq!(c.previews.len(), 1);
    // a deploy made now (of each target) has seen everything
    for (id, sp) in [("dp2", &prod), ("dv2", &pv)] {
        let t = EnvTarget::of_spec(sp);
        let cur = r.state.store.env_revs("shop", t).unwrap();
        r.state
            .store
            .create_deploy_with(
                id,
                sp,
                "crabploy-build/x:1",
                &Default::default(),
                &Default::default(),
                cur.0,
                cur.1,
            )
            .unwrap();
        r.state.store.mark_live(id).unwrap();
    }
    assert_eq!(status().await, ("".into(), "".into()));
    // a build-scope change for previews only: previews need a rebuild, production nothing
    set_for(
        &r,
        &r.admin,
        "shop",
        "NEXT_PUBLIC_API",
        "https://api-preview",
        None,
        "preview",
    )
    .await;
    assert_eq!(status().await, ("".into(), "rebuild".into()));
    // and for production only
    set_for(
        &r,
        &r.admin,
        "shop",
        "NEXT_PUBLIC_API",
        "https://api",
        None,
        "production",
    )
    .await;
    assert_eq!(status().await, ("rebuild".into(), "rebuild".into()));
    // a change that a target's own row shadows does not ask that target for anything
    for (id, sp) in [("dp3", &prod), ("dv3", &pv)] {
        let t = EnvTarget::of_spec(sp);
        let cur = r.state.store.env_revs("shop", t).unwrap();
        r.state
            .store
            .create_deploy_with(
                id,
                sp,
                "crabploy-build/x:1",
                &Default::default(),
                &Default::default(),
                cur.0,
                cur.1,
            )
            .unwrap();
        r.state.store.mark_live(id).unwrap();
    }
    set_for(&r, &r.admin, "shop", "MODE", "all-v", None, "all").await;
    assert_eq!(
        status().await,
        ("".into(), "".into()),
        "both targets have their own MODE row"
    );
}

#[tokio::test]
async fn a_required_name_is_missing_until_a_deploy_sends_it_or_a_server_env_holds_it() {
    let r = rig().await;
    let deploy = |id: &str, app: &str, preview: &str, sent: &[&str]| {
        let mut s = spec(app, &format!("{app}.test"));
        s.preview = preview.into();
        s.required_env = vec!["STRIPE_KEY".into(), "DATABASE_URL".into()];
        r.state.store.upsert_app(&s).unwrap();
        let sent: std::collections::BTreeMap<String, String> = sent
            .iter()
            .map(|k| (k.to_string(), "v".to_string()))
            .collect();
        r.state
            .store
            .create_deploy_with(id, &s, "img:1", &sent, &sent, 0, 0)
            .unwrap();
    };
    let missing = |l: EnvListResponse| -> Vec<(String, EnvTarget, Vec<String>)> {
        l.missing
            .into_iter()
            .map(|m| (m.key, m.target, m.previews))
            .collect()
    };
    // production sent DATABASE_URL with the deploy; two previews sent nothing
    deploy("d1", "shop", "", &["DATABASE_URL"]);
    deploy("p1", "shop--pr-1", "pr-1", &[]);
    deploy("p2", "shop--pr-2", "pr-2", &["DATABASE_URL"]);
    let prs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // a Developer sees the names too: they are names, never values
    assert_eq!(
        missing(list(&r, &r.dev, "shop", false).await),
        [
            ("STRIPE_KEY".into(), EnvTarget::Production, vec![]),
            (
                "STRIPE_KEY".into(),
                EnvTarget::Preview,
                prs(&["pr-1", "pr-2"])
            ),
            ("DATABASE_URL".into(), EnvTarget::Preview, prs(&["pr-1"])),
        ]
    );
    // a server env for previews covers the previews, not production
    set_for(&r, &r.admin, "shop", "STRIPE_KEY", "sk", None, "preview").await;
    assert_eq!(
        missing(list(&r, &r.admin, "shop", false).await),
        [
            ("STRIPE_KEY".into(), EnvTarget::Production, vec![]),
            ("DATABASE_URL".into(), EnvTarget::Preview, prs(&["pr-1"])),
        ]
    );
    // a preview's own page lists only itself
    assert_eq!(
        missing(list(&r, &r.admin, "shop--pr-1", false).await),
        [("DATABASE_URL".into(), EnvTarget::Preview, prs(&["pr-1"]))]
    );
    // one for both targets covers the rest; the newest deploy decides what is required
    set_for(&r, &r.admin, "shop", "DATABASE_URL", "u", None, "all").await;
    set_for(&r, &r.admin, "shop", "STRIPE_KEY", "sk", None, "production").await;
    assert!(list(&r, &r.admin, "shop", false).await.missing.is_empty());
    let mut s = spec("shop", "shop.test");
    s.required_env = vec!["MAILER_KEY".into()];
    r.state
        .store
        .create_deploy_with(
            "d2",
            &s,
            "img:2",
            &Default::default(),
            &Default::default(),
            0,
            0,
        )
        .unwrap();
    assert_eq!(
        missing(list(&r, &r.admin, "shop", false).await),
        [("MAILER_KEY".into(), EnvTarget::Production, vec![])]
    );
}

async fn change(rig: &Rig, token: &str, app: &str, body: serde_json::Value) -> Reply {
    let path = format!("/v1/apps/{app}/envs");
    call_as(rig.addr, Method::PUT, &path, token, Some(body)).await
}

/// The rows of `shop` with their values: `KEY scope target value`.
async fn rows(rig: &Rig) -> Vec<String> {
    list(rig, &rig.admin, "shop", true)
        .await
        .envs
        .iter()
        .map(|e| {
            format!(
                "{} {} {} {}",
                e.key,
                e.scope.as_str(),
                e.target.as_str(),
                e.value.as_deref().unwrap_or("?")
            )
        })
        .collect()
}

#[tokio::test]
async fn a_rename_keeps_the_value_scope_and_target_and_only_that_row_moves() {
    let r = rig().await;
    set_for(
        &r,
        &r.admin,
        "shop",
        "OLD",
        SECRET,
        Some("build"),
        "production",
    )
    .await;
    set_for(&r, &r.admin, "shop", "OLD", "for-previews", None, "preview").await;
    // two rows of that name: say which
    let which = change(
        &r,
        &r.admin,
        "shop",
        serde_json::json!({"rename": [{"key": "OLD", "to": "NEW"}]}),
    )
    .await;
    assert_eq!(which.status, 400, "{}", which.body);
    assert!(message_of(&which).contains("--target"), "{}", which.body);

    let done = change(
        &r,
        &r.admin,
        "shop",
        serde_json::json!({"rename": [{"key": "OLD", "to": "NEW", "target": "production"}]}),
    )
    .await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(
        !done.body.contains(SECRET),
        "a rename never answers with the value"
    );
    let answer: EnvChangeResponse = serde_json::from_str(&done.body).unwrap();
    assert_eq!(answer.renamed, ["OLD to NEW (production)"]);
    assert_eq!(
        rows(&r).await,
        [
            format!("NEW build production {SECRET}"),
            "OLD runtime preview for-previews".to_owned()
        ]
    );
    // the new name with a new value, and a scope on its own, are one step too
    let both = change(
        &r,
        &r.admin,
        "shop",
        serde_json::json!({
            "rename": [
                {"key": "OLD", "to": "RENAMED", "scope": "build"},
                {"key": "NEW", "to": "NEW", "scope": "runtime"},
            ],
            "set": [{"key": "RENAMED", "value": "changed", "scope": "build", "target": "preview"}],
        }),
    )
    .await;
    assert_eq!(both.status, 200, "{}", both.body);
    assert_eq!(
        rows(&r).await,
        [
            format!("NEW runtime production {SECRET}"),
            "RENAMED build preview changed".to_owned()
        ]
    );
}

#[tokio::test]
async fn a_refused_rename_changes_nothing() {
    let r = rig().await;
    set_for(&r, &r.admin, "shop", "A", "a-value", None, "production").await;
    set_for(&r, &r.admin, "shop", "B", "b-value", None, "production").await;
    set_for(&r, &r.admin, "shop", "C", "c-value", None, "preview").await;
    let before = rows(&r).await;
    // the first rename and the set are fine; the clash after them takes them back
    let clash = change(
        &r,
        &r.admin,
        "shop",
        serde_json::json!({
            "rename": [{"key": "C", "to": "D"}, {"key": "A", "to": "B"}],
            "set": [{"key": "E", "value": "e"}],
        }),
    )
    .await;
    assert_eq!(clash.status, 400, "{}", clash.body);
    assert_eq!(
        message_of(&clash),
        "B already exists for production. Nothing was changed."
    );
    assert!(!clash.body.contains("-value"), "{}", clash.body);
    for (key, to, status) in [("NOPE", "X", 404), ("A", "1BAD", 400), ("A", "", 400)] {
        let no = change(
            &r,
            &r.admin,
            "shop",
            serde_json::json!({"rename": [{"key": key, "to": to}]}),
        )
        .await;
        assert_eq!(no.status, status, "{key} to {to:?}: {}", no.body);
    }
    // a Developer may not rename, as they may not edit
    let dev = change(
        &r,
        &r.dev,
        "shop",
        serde_json::json!({"rename": [{"key": "A", "to": "X"}]}),
    )
    .await;
    assert_eq!(dev.status, 403, "{}", dev.body);
    assert_eq!(rows(&r).await, before);
    // the same name for another target is another variable, not a clash
    let ok = change(
        &r,
        &r.admin,
        "shop",
        serde_json::json!({"rename": [{"key": "C", "to": "A"}]}),
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.body);
}

#[tokio::test]
async fn the_audit_log_names_both_sides_of_a_rename_and_never_the_value() {
    let r = rig().await;
    set(&r, &r.admin, "shop", &[("OLD", SECRET, None)]).await;
    change(
        &r,
        &r.admin,
        "shop",
        serde_json::json!({"rename": [{"key": "OLD", "to": "NEW"}]}),
    )
    .await;
    let log = call_as(r.addr, Method::GET, "/v1/audit?limit=500", &r.owner, None).await;
    assert!(!log.body.contains(SECRET), "{}", log.body);
    let a: AuditResponse = serde_json::from_str(&log.body).unwrap();
    let e = a
        .entries
        .iter()
        .find(|e| e.action == "env.rename")
        .expect("an entry");
    assert_eq!(
        (e.actor.as_str(), e.target.as_str(), e.detail.as_str()),
        ("ada@example.com", "shop", "OLD -> NEW (runtime, all)")
    );
    // it is not logged as someone reading the value
    assert!(!a.entries.iter().any(|e| e.action == "env.read"));
}

/// Which deployments then need a restart is proven in the store's tests.
#[tokio::test]
async fn a_variable_moves_between_all_three_targets_and_keeps_its_value() {
    let r = rig().await;
    set_for(
        &r,
        &r.admin,
        "shop",
        "K",
        SECRET,
        Some("build"),
        "production",
    )
    .await;
    for (from, to) in [
        ("production", "preview"),
        ("preview", "all"),
        ("all", "production"),
        ("production", "all"),
        ("all", "preview"),
        ("preview", "production"),
    ] {
        let done = change(
            &r,
            &r.admin,
            "shop",
            serde_json::json!({"rename": [{"key": "K", "to": "K", "target": from, "to_target": to}]}),
        )
        .await;
        assert_eq!(done.status, 200, "{from} to {to}: {}", done.body);
        assert!(!done.body.contains(SECRET), "{}", done.body);
        let answer: EnvChangeResponse = serde_json::from_str(&done.body).unwrap();
        assert_eq!(answer.moved, [format!("K from {from} to {to}")]);
        assert!(answer.renamed.is_empty());
        assert_eq!(rows(&r).await, [format!("K build {to} {SECRET}")]);
    }
}

#[tokio::test]
async fn a_move_is_refused_only_when_that_very_target_has_the_name() {
    let r = rig().await;
    set_for(&r, &r.admin, "shop", "K", "both", None, "all").await;
    set_for(&r, &r.admin, "shop", "K", "prod", None, "production").await;
    let before = rows(&r).await;
    let mv = |from: &'static str, to: &'static str, name: &'static str| serde_json::json!({"rename": [{"key": "K", "to": name, "target": from, "to_target": to}]});
    // either way round, one value would be lost
    for (from, to, says) in [
        (
            "all",
            "production",
            "K already exists for production. Nothing was changed.",
        ),
        (
            "production",
            "all",
            "K already exists for production and previews. Nothing was changed.",
        ),
    ] {
        let no = change(&r, &r.admin, "shop", mv(from, to, "K")).await;
        assert_eq!(no.status, 400, "{}", no.body);
        assert_eq!(message_of(&no), says);
    }
    let dev = change(&r, &r.dev, "shop", mv("all", "preview", "K")).await;
    assert_eq!(dev.status, 403, "{}", dev.body);
    assert_eq!(rows(&r).await, before);
    // next to the production value there is room for one for previews
    let ok = change(&r, &r.admin, "shop", mv("all", "preview", "K")).await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    // a value for both may come back next to the one for previews, which keeps winning there,
    // and it takes a new name and a new value in the same step
    let mut all = mv("production", "all", "NEW");
    all["set"] = serde_json::json!([{"key": "NEW", "value": "changed", "target": "all"}]);
    let ok = change(&r, &r.admin, "shop", all).await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    assert_eq!(
        rows(&r).await,
        ["K runtime preview both", "NEW runtime all changed"]
    );
}

#[tokio::test]
async fn the_audit_log_says_where_a_variable_moved_and_never_its_value() {
    let r = rig().await;
    set_for(&r, &r.admin, "shop", "K", SECRET, None, "production").await;
    for body in [
        serde_json::json!({"rename": [{"key": "K", "to": "K", "to_target": "all"}]}),
        serde_json::json!({"rename": [{"key": "K", "to": "NEW", "to_target": "preview"}]}),
    ] {
        let done = change(&r, &r.admin, "shop", body).await;
        assert_eq!(done.status, 200, "{}", done.body);
    }
    let log = call_as(r.addr, Method::GET, "/v1/audit?limit=500", &r.owner, None).await;
    assert!(!log.body.contains(SECRET), "{}", log.body);
    let a: AuditResponse = serde_json::from_str(&log.body).unwrap();
    let detail = |action: &str| {
        a.entries
            .iter()
            .filter(|e| e.action == action)
            .map(|e| e.detail.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(detail("env.move"), ["K (runtime, production -> all)"]);
    assert_eq!(detail("env.rename"), ["K -> NEW (runtime, all -> preview)"]);
}
