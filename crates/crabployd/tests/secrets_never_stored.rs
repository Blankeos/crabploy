//! The server never holds a usable secret (ADR 0010). After logins, API keys, rolls, revokes and
//! password changes, every secret that was ever handed out (session tokens, API keys, rolled
//! keys, passwords, the setup code, the Google sign-in client secret, the S3 secret key of the backup
//! settings) must be absent from: the SQLite store on disk (database,
//! write-ahead log and shared memory files), a snapshot of it, the backup state archive, the
//! API's list and audit answers, and the daemon's log output.
//!
//! The daemon's log output is covered in `sessions_e2e.rs`, which runs the real binary.


use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use crate::common::*;
use crabploy_types::{LoginResponse, NewKeyResponse, RollKeyResponse};
use crabployd::auth::hash_key;
use crabployd::docker::Docker;
use crabployd::state::State;
use crabployd::store::Store;
use hyper::Method;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "first password, long enough";
const PASSWORD2: &str = "second password, long enough";
const PASSWORD3: &str = "a changed password, long";

fn j(v: serde_json::Value) -> String {
    v.to_string()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|w| w == needle.as_bytes())
}

/// Every file of the SQLite store, as bytes.
fn store_files(db: &Path) -> Vec<(String, Vec<u8>)> {
    ["", "-wal", "-shm"]
        .iter()
        .filter_map(|suffix| {
            let p = std::path::PathBuf::from(format!("{}{suffix}", db.display()));
            std::fs::read(&p).ok().map(|b| (p.display().to_string(), b))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_secret_is_in_the_store_a_snapshot_the_backup_archive_or_any_list_or_audit_answer() {
    let dir = std::env::temp_dir().join(format!(
        "crabploy-secrets-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("crabploy.db");
    let mut cfg = test_config(18083);
    cfg.setup_code_hash = Some(hash_key(CODE));
    cfg.data_dir = dir.clone();
    let state = State::new(
        cfg.clone(),
        Store::open(&db).unwrap(),
        Docker::new("/nonexistent/docker.sock"),
        Arc::new(crabploy_proxy::router::Router::new()),
        crabploy_proxy::tls::CertStore::new(),
    );
    let addr: SocketAddr = start_api(state.clone()).await;

    // ---- hand out secrets in every way there is ----
    let mut secrets: Vec<String> = vec![
        CODE.into(),
        PASSWORD.into(),
        PASSWORD2.into(),
        PASSWORD3.into(),
        KEY.into(), // the bootstrap key (its hash is in the config, never the key)
    ];
    // a Google client secret as an older build kept it in the database (ADR 0032; it moves to
    // server.env on start, ADR 0039): sealed with the master key while it is there
    let google_secret = "GOCSPX-never-in-the-clear-0123456789";
    state
        .store
        .oidc_set(&crabployd::store::OidcSettings {
            provider: "google".into(),
            issuer: "https://accounts.google.com".into(),
            client_id: "id.apps.googleusercontent.com".into(),
            client_secret: google_secret.into(),
            updated_at: 1,
        })
        .unwrap();
    assert_eq!(
        state.store.oidc_get().unwrap().unwrap().client_secret,
        google_secret
    );
    secrets.push(google_secret.into());
    // the S3 secret key of the backup settings: sealed with the master key too
    let s3_secret = "s3-secret-never-in-the-clear-0123456789";
    let backup_cfg: crabploy_types::BackupConfig = serde_json::from_value(serde_json::json!({
        "endpoint": "https://example.r2.cloudflarestorage.com",
        "bucket": "b",
        "access_key": "access",
        "secret_key": s3_secret,
        "recipients": ["age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq"],
    }))
    .unwrap();
    crabployd::backup::save_config(&state.store, &backup_cfg).unwrap();
    assert_eq!(
        crabployd::backup::load_config(&state.store)
            .unwrap()
            .secret_key,
        s3_secret
    );
    secrets.push(s3_secret.into());
    let login = |body: serde_json::Value| async move {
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
    };
    let boss =
        login(serde_json::json!({"code": CODE, "email": "boss@example.com", "password": PASSWORD}))
            .await;
    secrets.push(boss.clone());
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&boss),
        Some(&j(
            serde_json::json!({"email": "dev@example.com", "password": PASSWORD2, "role": "member"}),
        )),
    )
    .await;
    assert_eq!(r.status, 201);
    for label in ["laptop", "phone"] {
        secrets.push(
            login(serde_json::json!({"email": "dev@example.com", "password": PASSWORD2, "label": label}))
                .await,
        );
    }
    // keys, a roll with no grace, a roll with a grace period, a roll of a roll
    let key = |label: &str| {
        let label = label.to_owned();
        let boss = boss.clone();
        async move {
            let r = call(
                addr,
                Method::POST,
                "/v1/keys",
                Some(&boss),
                Some(&j(
                    serde_json::json!({"label": label, "role": "member", "expires_in_days": 30}),
                )),
            )
            .await;
            serde_json::from_str::<NewKeyResponse>(&r.body).unwrap()
        }
    };
    let (k1, k2) = (key("one").await, key("two").await);
    secrets.extend([k1.key.clone(), k2.key.clone()]);
    let roll = |id: String, body: &'static str| {
        let boss = boss.clone();
        async move {
            let r = call(
                addr,
                Method::POST,
                &format!("/v1/keys/{id}/roll"),
                Some(&boss),
                Some(body),
            )
            .await;
            assert_eq!(r.status, 201, "{}", r.body);
            serde_json::from_str::<RollKeyResponse>(&r.body).unwrap()
        }
    };
    let r1 = roll(k1.id.clone(), "{}").await;
    let r2 = roll(k2.id.clone(), r#"{"grace_secs":600}"#).await;
    let r3 = roll(r1.id.clone(), "{}").await;
    secrets.extend([r1.key, r2.key, r3.key]);
    // a session revoked, a user signed out everywhere, a password changed, a key revoked
    let sessions = call(
        addr,
        Method::GET,
        "/v1/sessions?user=dev@example.com",
        Some(&boss),
        None,
    )
    .await;
    let sid = serde_json::from_str::<crabploy_types::SessionsResponse>(&sessions.body)
        .unwrap()
        .sessions[0]
        .id
        .clone();
    call(
        addr,
        Method::DELETE,
        &format!("/v1/sessions/{sid}"),
        Some(&boss),
        None,
    )
    .await;
    call(
        addr,
        Method::DELETE,
        "/v1/users/dev@example.com/sessions",
        Some(&boss),
        None,
    )
    .await;
    let r = call(
        addr,
        Method::PUT,
        "/v1/users/dev@example.com/password",
        Some(&boss),
        Some(&j(serde_json::json!({"password": PASSWORD3}))),
    )
    .await;
    assert_eq!(r.status, 200);
    call(
        addr,
        Method::DELETE,
        &format!("/v1/keys/{}", k2.id),
        Some(&boss),
        None,
    )
    .await;
    // a wrong login attempt that includes a password
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&j(
            serde_json::json!({"email": "dev@example.com", "password": "wrong guess password"}),
        )),
    )
    .await;
    assert_eq!(r.status, 401);
    secrets.push("wrong guess password".into());
    // the admin's session may have idled out of the clock jump; log in again to read the lists
    let reader =
        login(serde_json::json!({"email": "boss@example.com", "password": PASSWORD})).await;
    secrets.push(reader.clone());

    // ---- what the API shows ----
    let mut shown = String::new();
    for path in [
        "/v1/keys?all=1",
        "/v1/sessions?all=1",
        "/v1/users",
        "/v1/audit?limit=1000",
        "/v1/whoami",
    ] {
        let r = call(addr, Method::GET, path, Some(&reader), None).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        shown.push_str(&r.body);
    }
    // ---- what is on disk and in a backup ----
    let snap = dir.join("snapshot.db");
    state.store.snapshot_to(&snap).unwrap();
    let mut tar = Vec::new();
    crabployd::backup::write_state_tar(
        &mut tar,
        &snap,
        &dir,
        &cfg.to_file_text(),
        None,
        &state.store.master_key_text(),
    )
    .unwrap();
    let mut files = store_files(&db);
    files.push(("snapshot".into(), std::fs::read(&snap).unwrap()));
    files.push(("state archive (tar)".into(), tar));
    // the store is not empty: SQLite may keep recent writes in the write-ahead log, so count it
    assert!(
        files.iter().map(|(_, b)| b.len()).sum::<usize>() > 4096,
        "the store files are empty, so the scan would prove nothing"
    );

    assert!(secrets.len() >= 15, "{} secrets collected", secrets.len());
    for s in &secrets {
        assert!(s.len() >= 8);
        assert!(
            !contains(shown.as_bytes(), s),
            "a secret appears in an API answer: {}…",
            &s[..4]
        );
        for (name, bytes) in &files {
            assert!(
                !contains(bytes, s),
                "a secret appears in {name}: {}…",
                &s[..4]
            );
        }
    }
    // the check can fail: a deliberately planted secret is found
    let mut planted = files[0].1.clone();
    planted.extend_from_slice(b"cbk_planted_secret_value");
    assert!(contains(&planted, "cbk_planted_secret_value"));
    // and what the store does hold is hashes, not secrets
    let tokens = state.store.list_tokens(true).unwrap();
    assert!(tokens.len() >= 9, "{} token rows", tokens.len());
    let _ = std::fs::remove_dir_all(&dir);
}
