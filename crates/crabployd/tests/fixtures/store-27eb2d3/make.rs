//! Writes the store fixture with the store API of commit 27eb2d3 (the last build before Google
//! sign-in), so `tests/upgrade_store.rs` can check that a newer build opens a store an older one
//! made. Not compiled in this repository: `scripts/test-support/make-old-store-fixture.sh` copies it
//! into a checkout of that commit as an example and runs it there.
//!
//!   cargo run -p crabployd --example make_store_fixture -- <out dir>

use std::collections::BTreeMap;
use std::path::PathBuf;

use crabploy_types::{AppSpec, EnvScope, EnvTarget, Role};
use crabployd::store::{NewToken, Store};

/// Known secrets the test logs in with. Fixture values only, never used anywhere real.
pub const OWNER_PASSWORD: &str = "fixture owner password";
pub const CI_KEY: &str = "cb_fixture0000000000000000000000000000000000000000000000000000ci";

fn spec(v: serde_json::Value) -> AppSpec {
    serde_json::from_value(v).expect("a valid spec")
}

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("usage: make_store_fixture <out dir>"));
    std::fs::create_dir_all(&out).unwrap();
    let db = out.join("crabploy.db");
    assert!(!db.exists(), "{} exists", db.display());
    let store = Store::open(&db).unwrap();
    let t0 = 1_797_400_000; // 2026-12-16

    // accounts: an Owner, an Admin and a Developer
    for (name, role) in [("carlo", Role::Developer), ("ana", Role::Admin), ("dev", Role::Developer)] {
        let pw = crabployd::auth::hash_password(&format!("{name} {OWNER_PASSWORD}")).unwrap();
        store.create_user(name, role, &pw).unwrap().unwrap();
    }
    store
        .set_password("carlo", &crabployd::auth::hash_password(OWNER_PASSWORD).unwrap())
        .unwrap();
    store.make_owner("carlo").unwrap();
    store.meta_set("setup_code_spent", "create-owner").unwrap();

    // an API key for CI, a session, and a revoked key
    let ci_hash = crabployd::auth::hash_key(CI_KEY);
    store
        .create_token(&NewToken {
            id: "t_ci", hash: &ci_hash, kind: "api_key", owner: "carlo", label: "github-ci",
            role: Role::Developer, expires_at: Some(t0 + 90 * 86400), ip: None, user_agent: None,
            rolled_from: None, ttl_days: Some(90), now: t0,
        })
        .unwrap();
    let sess = crabployd::auth::hash_key("cb_fixture_session_token_value_0000000000000000000000000000");
    store
        .create_token(&NewToken {
            id: "t_sess", hash: &sess, kind: "session", owner: "ana", label: "laptop",
            role: Role::Admin, expires_at: Some(t0 + 30 * 86400), ip: Some("203.0.113.7"),
            user_agent: Some("crabploy/0.0.1"), rolled_from: None, ttl_days: Some(30), now: t0,
        })
        .unwrap();
    let old = crabployd::auth::hash_key("cb_fixture_revoked_key_0000000000000000000000000000000000000");
    store
        .create_token(&NewToken {
            id: "t_old", hash: &old, kind: "api_key", owner: "dev", label: "old-ci",
            role: Role::Developer, expires_at: None, ip: None, user_agent: None,
            rolled_from: None, ttl_days: None, now: t0,
        })
        .unwrap();
    store.revoke_token("t_old").unwrap();

    // a multi-service app: web + a protected Postgres with a backup table and a volume
    let web = spec(serde_json::json!({
        "name": "shop-web", "image": "ghcr.io/you/shop-web", "domain": "shop.example.com",
        "port": 3000, "group": "shop", "service": "web",
    }));
    let db_spec = spec(serde_json::json!({
        "name": "shop-db", "image": "postgres", "port": 5432, "health": "tcp", "protected": true,
        "group": "shop", "service": "db", "kind": "database", "strategy": "recreate",
        "volumes": ["pgdata:/var/lib/postgresql/data"],
        "backup": {"engine": "postgres", "database": "shop", "user": "shop"},
    }));
    // a single app with a preview, and a game server with raw ports
    let blog = spec(serde_json::json!({"name": "blog", "image": "ghcr.io/you/blog", "domain": "blog.example.com"}));
    let preview = spec(serde_json::json!({
        "name": "blog--pr-7", "image": "ghcr.io/you/blog", "domain": "pr-7.blog.example.com",
        "preview": "pr-7", "preview_ttl_secs": 604800,
    }));
    let game = spec(serde_json::json!({
        "name": "noray", "image": "ghcr.io/you/noray-go", "port": 8890, "health": "tcp",
        "strategy": "recreate", "ports": ["8890", "8809/udp", "49152-49351/udp"],
    }));
    let mut env = BTreeMap::new();
    env.insert("DATABASE_URL".to_owned(), "postgres://shop:fixture-db-pw@db:5432/shop".to_owned());
    for (i, (s, tag)) in [
        (&web, "1.0.0"), (&web, "1.1.0"), (&db_spec, "17-alpine"), (&blog, "v3"),
        (&preview, "pr-7-abc"), (&game, "v1"),
    ]
    .iter()
    .enumerate()
    {
        store.upsert_app(s).unwrap();
        let id = format!("d_fixture{i:02}");
        store
            .create_deploy(&id, s, &format!("{}:{tag}", s.image), &env)
            .unwrap();
        store.set_deploy_by(&id, if i % 2 == 0 { "carlo" } else { "github-ci" }).unwrap();
        store
            .set_deploy_container(&id, &format!("{}-{id}", s.name), "172.18.0.10:3000")
            .unwrap();
        store.mark_live(&id).unwrap();
    }
    store.set_preview_expiry("blog--pr-7", t0 + 7 * 86400).unwrap();
    // a failed deploy in the history
    store.create_deploy("d_fixture99", &blog, "ghcr.io/you/blog:broken", &env).unwrap();
    store.mark_failed("d_fixture99", "health check failed").unwrap();

    // server envs: runtime and build values, per target
    store
        .env_change(
            "blog",
            &[
                ("DATABASE_URL".into(), "postgres://blog:fixture@db/blog".into(), EnvScope::Runtime, EnvTarget::Production),
                ("DATABASE_URL".into(), "postgres://blog:fixture@db/blog_preview".into(), EnvScope::Runtime, EnvTarget::Preview),
                ("NEXT_PUBLIC_API_URL".into(), "https://api.example.com".into(), EnvScope::Build, EnvTarget::All),
            ],
            &[],
            "ana",
            t0,
        )
        .unwrap();

    // backups configured (fixture credentials)
    crabployd::backup::save_config(
        &store,
        &serde_json::from_value(serde_json::json!({
            "endpoint": "https://fixture.r2.cloudflarestorage.com", "bucket": "fixture-backups",
            "prefix": "crabploy/deploy.example.com", "access_key": "fixture-access",
            "secret_key": "fixture-secret",
            "recipients": ["age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p"],
            "interval_hours": 24, "keep_daily": 7, "keep_weekly": 4,
        }))
        .unwrap(),
    )
    .unwrap();

    // audit history
    store.add_audit("carlo", Some("t_ci"), "deploy", "blog", "ok", "", Some("198.51.100.4")).unwrap();
    store.add_audit("dev", None, "destroy", "shop-web", "denied", "needs Admin", None).unwrap();
    println!("schema {} written to {}", store.schema_version(), db.display());
}
