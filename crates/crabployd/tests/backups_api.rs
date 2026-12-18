//! The backup API without Docker or storage: who may use it, what it refuses, and that the
//! secrets stay out of its answers. (The real storage and Docker paths are in backups_s3.rs and
//! backups_e2e.rs.)

mod common;

use common::*;
use crabploy_types::{ErrorResponse, JobStarted, JobStatus, LoginResponse};
use crabployd::auth::hash_key;
use hyper::Method;

const CODE: &str = "ABCDE-23456";
const PASSWORD: &str = "a long enough password";

fn j(v: serde_json::Value) -> String {
    v.to_string()
}

async fn setup() -> (std::net::SocketAddr, String, String) {
    let mut cfg = test_config(18081);
    cfg.setup_code_hash = Some(hash_key(CODE));
    let state = test_state(cfg);
    let addr = start_api(state).await;
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&j(
            serde_json::json!({"code": CODE, "email": "boss@example.com", "password": PASSWORD}),
        )),
    )
    .await;
    let admin = serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token;
    let r = call(
        addr,
        Method::POST,
        "/v1/users",
        Some(&admin),
        Some(&j(
            serde_json::json!({"email": "dev@example.com", "password": PASSWORD, "role": "member"}),
        )),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = call(
        addr,
        Method::POST,
        "/v1/login",
        None,
        Some(&j(
            serde_json::json!({"email": "dev@example.com", "password": PASSWORD}),
        )),
    )
    .await;
    let member = serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token;
    (addr, admin, member)
}

fn code(r: &Reply) -> String {
    serde_json::from_str::<ErrorResponse>(&r.body)
        .unwrap()
        .error
        .code
}

#[tokio::test(flavor = "multi_thread")]
async fn only_admins_may_touch_backups() {
    let (addr, admin, member) = setup().await;
    for (m, path, body) in [
        (Method::GET, "/v1/backups", None),
        (Method::PUT, "/v1/backups/config", Some("{}")),
        (Method::POST, "/v1/backups/run", Some("{}")),
        (Method::POST, "/v1/backups/verify", Some("{}")),
        (Method::POST, "/v1/restore", Some("{}")),
        (Method::GET, "/v1/jobs/j_none", None),
    ] {
        let r = call(addr, m.clone(), path, Some(&member), body).await;
        assert_eq!(r.status, 403, "{m} {path}: {}", r.body);
        let r = call(addr, m.clone(), path, None, body).await;
        assert_eq!(r.status, 401, "{m} {path}: {}", r.body);
    }
    // an admin gets through to the real answer
    let r = call(addr, Method::GET, "/v1/backups", Some(&admin), None).await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("\"configured\":false"), "{}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_are_checked_before_anything_is_stored() {
    let (addr, admin, _) = setup().await;
    let (_, public) = crabployd::crypto::new_identity();
    let good = serde_json::json!({
        "endpoint": "http://127.0.0.1:1", "bucket": "b", "access_key": "a", "secret_key": "s",
        "recipients": [public],
    });
    // each of these is refused with a bad_request before any storage is contacted
    for (what, patch) in [
        ("no recipient", serde_json::json!({"recipients": []})),
        (
            "bad recipient",
            serde_json::json!({"recipients": ["age1nope"]}),
        ),
        ("bad endpoint", serde_json::json!({"endpoint": "ftp://x"})),
        ("bad bucket", serde_json::json!({"bucket": "UPPER"})),
        ("bad prefix", serde_json::json!({"prefix": "../x"})),
        ("no interval", serde_json::json!({"interval_hours": 0})),
    ] {
        let mut v = good.clone();
        for (k, val) in patch.as_object().unwrap() {
            v[k] = val.clone();
        }
        let r = call(
            addr,
            Method::PUT,
            "/v1/backups/config",
            Some(&admin),
            Some(&v.to_string()),
        )
        .await;
        assert_eq!(r.status, 400, "{what}: {}", r.body);
    }
    // storage that cannot be reached is a clear error, and nothing is saved
    let r = call(
        addr,
        Method::PUT,
        "/v1/backups/config",
        Some(&admin),
        Some(&good.to_string()),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        r.body.contains("do not work") && r.body.contains("cannot reach"),
        "{}",
        r.body
    );
    let r = call(addr, Method::GET, "/v1/backups", Some(&admin), None).await;
    assert!(r.body.contains("\"configured\":false"), "{}", r.body);
}

async fn poll(addr: std::net::SocketAddr, admin: &str, id: &str) -> JobStatus {
    for _ in 0..50 {
        let r = call(
            addr,
            Method::GET,
            &format!("/v1/jobs/{id}"),
            Some(admin),
            None,
        )
        .await;
        let st: JobStatus = serde_json::from_str(&r.body).unwrap();
        if !st.running {
            return st;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the job never ended");
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_report_what_went_wrong_and_the_identity_is_validated_and_never_echoed() {
    let (addr, admin, _) = setup().await;
    // a run before setup is a job that ends with an explanation
    let r = call(
        addr,
        Method::POST,
        "/v1/backups/run",
        Some(&admin),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    let id = serde_json::from_str::<JobStarted>(&r.body).unwrap().job;
    let st = poll(addr, &admin, &id).await;
    assert_eq!(st.ok, Some(false));
    assert!(
        st.error.as_deref().unwrap_or("").contains("backup init"),
        "{st:?}"
    );
    // a bad scope is refused at once
    let r = call(
        addr,
        Method::POST,
        "/v1/backups/run",
        Some(&admin),
        Some(r#"{"scope":"everything"}"#),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    // an identity that is not an age identity is refused before a job starts
    let r = call(
        addr,
        Method::POST,
        "/v1/backups/verify",
        Some(&admin),
        Some(r#"{"identity":"hello"}"#),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(code(&r), "bad_request");
    // restore needs exactly one of an app and --all
    let (identity, _) = crabployd::crypto::new_identity();
    for body in [
        serde_json::json!({"identity": identity}),
        serde_json::json!({"identity": identity, "app": "x", "all": true}),
    ] {
        let r = call(
            addr,
            Method::POST,
            "/v1/restore",
            Some(&admin),
            Some(&body.to_string()),
        )
        .await;
        assert_eq!(r.status, 400, "{}", r.body);
    }
    // a valid restore request starts a job; its status never contains the identity
    let body = serde_json::json!({"identity": identity, "app": "nothing"});
    let r = call(
        addr,
        Method::POST,
        "/v1/restore",
        Some(&admin),
        Some(&body.to_string()),
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    let id = serde_json::from_str::<JobStarted>(&r.body).unwrap().job;
    let st = poll(addr, &admin, &id).await;
    let shown = serde_json::to_string(&st).unwrap();
    assert!(!shown.contains("AGE-SECRET-KEY"), "{shown}");
    assert_eq!(st.ok, Some(false));
    // the audit log records the actions but not the identity
    let r = call(addr, Method::GET, "/v1/audit", Some(&admin), None).await;
    assert!(
        r.body.contains("restore") && r.body.contains("backup-run"),
        "{}",
        r.body
    );
    assert!(!r.body.contains("AGE-SECRET-KEY"), "{}", r.body);
    // an unknown job is a 404
    let r = call(addr, Method::GET, "/v1/jobs/j_unknown", Some(&admin), None).await;
    assert_eq!(r.status, 404);
}
