//! A store made by an older build, opened by this one (ADR 0036). The fixture in
//! `tests/fixtures/store-27eb2d3/` was written by commit 27eb2d3's own store code (the last build
//! before Google sign-in; regenerate with `scripts/test-support/make-old-store-fixture.sh`): an
//! Owner, an Admin and a Developer, an API key, a session and a revoked key, a multi-service app
//! with a protected database and a backup table, a preview with its expiry, a game server, deploy
//! history with a failure, server envs per target and scope, backup settings and audit entries.
//! The test copies it, lets this build migrate it, and checks through the API that everything is
//! still there and still works: logins, keys, sealed values and settings. No Docker.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::common::*;
use crabploy_types::{
    AuditResponse, DeploysResponse, EnvListResponse, EnvTarget, LoginResponse, Role,
    ServerVersionResponse, UsersResponse,
};
use crabployd::state::State;
use crabployd::store::Store;
use hyper::Method;

/// The fixture's known secrets (see `fixtures/store-27eb2d3/make.rs`).
const OWNER_PASSWORD: &str = "fixture owner password";
const CI_KEY: &str = "cb_fixture0000000000000000000000000000000000000000000000000000ci";
const REVOKED_KEY: &str = "cb_fixture_revoked_key_0000000000000000000000000000000000000";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/store-27eb2d3")
}

/// A copy of the fixture in a data directory of its own (the fixture itself is never written).
fn data_dir_with_fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crabploy-old-store-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["crabploy.db", "master.key"] {
        std::fs::copy(fixture().join(f), dir.join(f)).unwrap();
    }
    dir
}

async fn as_(addr: std::net::SocketAddr, m: Method, path: &str, token: &str) -> Reply {
    call(addr, m, path, Some(token), None).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_store_made_by_an_older_build_is_migrated_and_everything_in_it_still_works() {
    let dir = data_dir_with_fixture();
    let db = dir.join("crabploy.db");
    let before = Store::schema_of(&db).unwrap();
    assert!(
        before < Store::latest_schema(),
        "the fixture must predate migrations this build has, or it proves nothing ({before})"
    );

    // its accounts have no email, which every account needs now (ADR 0038): the daemon refuses
    // to start, names them and the fix, and changes nothing (a safe upgrade puts the old version
    // back with this store as it was)
    let refused = Store::open(&db).err().expect("refused");
    let msg = refused.to_string();
    assert!(
        matches!(&refused, crabployd::store::StoreError::AccountsWithoutEmail(n) if n.len() == 3),
        "{msg}"
    );
    assert!(
        msg.contains("ana, carlo, dev")
            && msg.contains("sudo crabployd user email ana you@example.com"),
        "{msg}"
    );
    assert_eq!(
        Store::schema_of(&db).unwrap(),
        before,
        "nothing was migrated"
    );
    // `sudo crabployd user email <name> <email>` for each, as on the server
    {
        let fix = Store::open_to_add_emails(&db).unwrap();
        for name in ["carlo", "ana", "dev"] {
            let set = fix.set_email(name, &format!("{name}@example.com")).unwrap();
            assert_eq!(set.unwrap(), Some(format!("{name}@example.com")));
        }
    }

    // the daemon's own start: open (migrations run), then serve
    let mut cfg = test_config(0);
    cfg.data_dir = dir.clone();
    let store = Store::open(&db).unwrap();
    assert_eq!(store.schema_version(), Store::latest_schema());
    let state: Arc<State> = State::new(
        cfg,
        store,
        crabployd::docker::Docker::new("/nonexistent/docker.sock"),
        Arc::new(crabploy_proxy::router::Router::new()),
        crabploy_proxy::tls::CertStore::new(),
    );
    let api = start_api(state.clone()).await;

    // the Owner logs in with the password the old build stored, by the email it now has
    let r = call(
        api,
        Method::POST,
        "/v1/login",
        None,
        Some(
            &serde_json::json!({"email": "carlo@example.com", "password": OWNER_PASSWORD})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let owner = serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token;

    // accounts and roles
    let users: UsersResponse =
        serde_json::from_str(&as_(api, Method::GET, "/v1/users", &owner).await.body).unwrap();
    let role = |n: &str| users.users.iter().find(|u| u.user == n).map(|u| u.role);
    assert_eq!(
        (
            role("carlo@example.com"),
            role("ana@example.com"),
            role("dev@example.com")
        ),
        (Some(Role::Owner), Some(Role::Admin), Some(Role::Developer))
    );

    // the API key made by the old build still works, with its role; the revoked one does not
    let r = as_(api, Method::GET, "/v1/apps/blog/deploys", CI_KEY).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let deploys: DeploysResponse = serde_json::from_str(&r.body).unwrap();
    let statuses: Vec<&str> = deploys.deploys.iter().map(|d| d.status.as_str()).collect();
    assert!(
        statuses.contains(&"live") && statuses.contains(&"failed"),
        "{statuses:?}"
    );
    assert_eq!(
        as_(api, Method::GET, "/v1/whoami", REVOKED_KEY)
            .await
            .status,
        401
    );
    let r = as_(api, Method::GET, "/v1/apps/blog/envs?reveal=1", CI_KEY).await;
    assert_eq!(
        r.status, 403,
        "a Developer key still cannot read values: {}",
        r.body
    );

    // server envs, sealed by the old build, open with the same master key
    let r = as_(api, Method::GET, "/v1/apps/blog/envs?reveal=1", &owner).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let envs: EnvListResponse = serde_json::from_str(&r.body).unwrap();
    let value = |k: &str, t: EnvTarget| {
        envs.envs
            .iter()
            .find(|e| e.key == k && e.target == t)
            .and_then(|e| e.value.clone())
    };
    assert_eq!(
        value("DATABASE_URL", EnvTarget::Production).as_deref(),
        Some("postgres://blog:fixture@db/blog")
    );
    assert_eq!(
        value("DATABASE_URL", EnvTarget::Preview).as_deref(),
        Some("postgres://blog:fixture@db/blog_preview")
    );
    assert_eq!(
        value("NEXT_PUBLIC_API_URL", EnvTarget::All).as_deref(),
        Some("https://api.example.com")
    );

    // apps, groups, the preview with its expiry, the game server's ports, the backup table
    let apps = state.store.list_apps().unwrap();
    let app = |n: &str| {
        apps.iter()
            .find(|a| a.spec.name == n)
            .unwrap_or_else(|| panic!("{n} missing"))
    };
    assert_eq!(
        (
            app("shop-web").spec.group.as_str(),
            app("shop-db").spec.service.as_str()
        ),
        ("shop", "db")
    );
    assert!(app("shop-db").spec.protected);
    assert_eq!(
        app("shop-db")
            .spec
            .backup
            .as_ref()
            .map(|b| b.engine.as_str()),
        Some("postgres")
    );
    assert_eq!(app("blog--pr-7").spec.preview, "pr-7");
    assert!(
        app("blog--pr-7").expires_at.is_some(),
        "the preview keeps its expiry"
    );
    assert_eq!(
        app("noray").spec.ports,
        ["8890", "8809/udp", "49152-49351/udp"]
    );
    for a in &apps {
        assert!(
            a.live_deploy.is_some(),
            "{} keeps its live deploy",
            a.spec.name
        );
    }

    // a deploy's environment, sealed by the old build, still opens (rollback needs it)
    let live = state
        .store
        .get_deploy(app("shop-web").live_deploy.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        live.env.get("DATABASE_URL").map(String::as_str),
        Some("postgres://shop:fixture-db-pw@db:5432/shop")
    );

    // backup settings and the audit history
    let backup = crabployd::backup::load_config(&state.store).expect("backup settings kept");
    assert_eq!(backup.bucket, "fixture-backups");
    let audit: AuditResponse =
        serde_json::from_str(&as_(api, Method::GET, "/v1/audit", &owner).await.body).unwrap();
    assert!(
        audit
            .entries
            .iter()
            .any(|e| e.action == "destroy" && e.result == "denied"),
        "old audit entries are kept"
    );

    // the server reports the schema it migrated to
    let v: ServerVersionResponse = serde_json::from_str(
        &as_(api, Method::GET, "/v1/server/version", CI_KEY)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(v.schema, Store::latest_schema());

    let _ = std::fs::remove_dir_all(dir);
}
