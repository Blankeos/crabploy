//! The clean-up (ADR 0047) never removes what something needs, whatever it is asked. Against a
//! stand-in Docker that lets everything go and writes down each change it was asked for: the
//! refusals here are the daemon's own, not Docker's.

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use crabployd::docker::Docker;
use crabployd::state::State;
use http_body_util::Full;
use hyper::{Method, Response};
use serde_json::{json, Value};

use crate::common::*;

/// While a test holds it, clearing the build cache does not end.
type Hold = Arc<tokio::sync::Mutex<()>>;

/// What the stand-in Docker was asked to change, as `DELETE /images/x`.
type Changes = Arc<Mutex<Vec<String>>>;

fn image(id: &str, tags: &[&str], digests: &[&str]) -> Value {
    json!({"Id": id, "RepoTags": tags, "RepoDigests": digests, "Created": 1, "Size": 1000, "SharedSize": 200})
}

fn container(id: &str, image_id: &str, state: &str, labels: Value) -> Value {
    json!({"Id": id, "Names": [format!("/{id}")], "Image": image_id, "ImageID": image_id, "State": state,
           "Status": "Exited (0) 3 weeks ago", "Labels": labels, "SizeRw": 10})
}

fn answer(path: &str) -> Value {
    let days_ago = |d: i64| crabployd::util::rfc3339(crabployd::util::now_secs() - d * 86_400);
    match path {
        "/images/json" => json!([
            image("live", &["ghcr.io/x/shop:3"], &[]),
            image("rollback", &["ghcr.io/x/shop:2"], &[]),
            image("old", &["ghcr.io/x/shop:1"], &[]),
            image("old-pull", &[], &["ghcr.io/x/shop@sha256:1"]),
            image("untagged", &[], &[]),
            // built for a deploy that never went live: no rollback goes there
            image("never-live", &["crabploy-build/shop:d1"], &[]),
            // an app's old version that someone also gave a name of their own
            image("shared", &["ghcr.io/x/shop:0", "keep/me:1"], &[]),
            image("running", &["postgres:16"], &[]),
            image("of-stopped", &["job:1"], &[]),
            image("stranger", &["tool:1"], &[]),
        ]),
        "/containers/json" => json!([
            container("db", "running", "running", json!({})),
            container("job", "of-stopped", "exited", json!({})),
            container("paused", "running", "paused", json!({})),
            container(
                "mine",
                "live",
                "exited",
                json!({"crabploy.server": "s", "crabploy.app": "shop"})
            ),
        ]),
        // the store writes names its own way: only Docker knows which image they mean
        "/images/docker.io/x/shop:3/json" => json!({"Id": "live"}),
        "/images/ghcr.io/x/shop:2/json" => json!({"Id": "rollback"}),
        "/images/crabploy-build/shop:d1/json" => json!({"Id": "never-live"}),
        "/system/df" => json!({"LayersSize": 0, "BuildCache": [
            {"Size": 1 << 20, "InUse": true, "LastUsedAt": days_ago(30)},
            {"Size": 2 << 20, "InUse": false, "LastUsedAt": days_ago(1)},
            {"Size": 4 << 20, "InUse": false, "LastUsedAt": days_ago(30)},
        ]}),
        "/build/prune" => json!({"SpaceReclaimed": 1 << 30}),
        _ => Value::Null,
    }
}

async fn fake_docker(cfg: &crabployd::config::Config, prune: Hold) -> (Docker, Changes) {
    let socket = cfg.data_dir.join("d.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let changes = Changes::default();
    let log = changes.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (log, prune) = (log.clone(), prune.clone());
            let service = hyper::service::service_fn(move |req: hyper::Request<_>| {
                let _: &hyper::body::Incoming = req.body();
                if req.method() != Method::GET {
                    let line = format!("{} {}", req.method(), req.uri());
                    log.lock().unwrap().push(line);
                }
                let body = answer(req.uri().path());
                let prune = (req.uri().path() == "/build/prune").then(|| prune.clone());
                let status = if body.is_null() && req.method() == Method::GET {
                    404
                } else {
                    200
                };
                async move {
                    if let Some(p) = prune {
                        drop(p.lock().await);
                    }
                    Response::builder()
                        .status(status)
                        .body(Full::new(Bytes::from(body.to_string())))
                }
            });
            tokio::spawn(
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(stream), service),
            );
        }
    });
    (Docker::new(socket), changes)
}

/// A server with one app: version 3 is live, 2 is what a rollback goes back to.
async fn server() -> (std::net::SocketAddr, Arc<State>, Changes) {
    server_with(Hold::default()).await
}

async fn server_with(prune: Hold) -> (std::net::SocketAddr, Arc<State>, Changes) {
    let cfg = test_config(0);
    let (docker, changes) = fake_docker(&cfg, prune).await;
    let mut state = test_state(cfg);
    Arc::get_mut(&mut state).unwrap().docker = docker;
    let app = spec("shop", "shop.test");
    state.store.upsert_app(&app).unwrap();
    state
        .store
        .create_deploy("d1", &app, "crabploy-build/shop:d1", &Default::default())
        .unwrap();
    state
        .store
        .mark_failed("d1", "it never became healthy")
        .unwrap();
    for (id, image) in [("d2", "ghcr.io/x/shop:2"), ("d3", "docker.io/x/shop:3")] {
        state
            .store
            .create_deploy(id, &app, image, &Default::default())
            .unwrap();
        state.store.mark_live(id).unwrap();
    }
    (start_api(state.clone()).await, state, changes)
}

async fn finished(api: std::net::SocketAddr) -> Value {
    let wait = Deadline::new("the clean-up to finish", std::time::Duration::from_secs(10));
    loop {
        let r = call(api, Method::GET, "/v1/server/clean", Some(KEY), None).await;
        let v: Value = serde_json::from_str(&r.body).unwrap();
        if v["running"] == false && v["last"].is_object() {
            return v["last"].clone();
        }
        wait.tick().await;
    }
}

#[tokio::test]
async fn asked_for_everything_it_still_keeps_what_something_needs() {
    let (api, _, changes) = server().await;
    let r = call(api, Method::GET, "/v1/server/clean/plan", Some(KEY), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    let ids = |group: &str| -> Vec<String> {
        v["plan"][group]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        ids("app_images"),
        ["never-live", "old", "old-pull", "untagged"]
    );
    assert_eq!(ids("other_images"), ["shared", "stranger"]);
    assert_eq!(ids("containers"), ["job"]);
    assert_eq!(v["plan"]["build_cache"], 6 << 20);
    assert_eq!(v["plan"]["build_cache_old"], 4 << 20);
    assert_eq!(v["status"]["auto"], false, "off until someone turns it on");
    assert!(
        changes.lock().unwrap().is_empty(),
        "looking changes nothing"
    );

    // every id there is, needed or not
    let everything = json!({
        "images": ["live", "rollback", "old", "old-pull", "untagged", "never-live", "shared", "running", "of-stopped", "stranger"],
        "containers": ["db", "job", "paused", "mine"],
        "build_cache": true,
    });
    let r = call(
        api,
        Method::POST,
        "/v1/server/clean",
        Some(KEY),
        Some(&everything.to_string()),
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    let last = finished(api).await;
    assert_eq!(last["kept"], 7, "{last}");
    // not the gigabyte Docker claims, which counts layers the kept images still hold
    assert_eq!(last["build_cache"], 6 << 20, "{last}");
    let mut got = changes.lock().unwrap().clone();
    got.sort();
    assert_eq!(
        got,
        [
            // not forced, and its volumes stay (v=false)
            "DELETE /containers/job?force=false&v=false",
            "DELETE /images/crabploy-build%2Fshop%3Ad1?noprune=false",
            "DELETE /images/ghcr.io%2Fx%2Fshop%3A0?noprune=false",
            "DELETE /images/ghcr.io%2Fx%2Fshop%3A1?noprune=false",
            "DELETE /images/keep%2Fme%3A1?noprune=false",
            "DELETE /images/old-pull?noprune=false",
            "DELETE /images/tool%3A1?noprune=false",
            "DELETE /images/untagged?noprune=false",
            "POST /build/prune?all=true",
        ]
    );
}

#[tokio::test]
async fn the_daily_run_takes_only_app_leftovers_and_old_cache_and_only_when_on() {
    let (api, state, changes) = server().await;
    crabployd::clean::daily(&state).await;
    assert!(changes.lock().unwrap().is_empty(), "it is off by default");

    let on = Some(r#"{"auto":true}"#);
    let r = call(api, Method::PUT, "/v1/server/clean", Some(KEY), on).await;
    assert_eq!(r.status, 200, "{}", r.body);
    crabployd::clean::daily(&state).await;
    assert_eq!(
        *changes.lock().unwrap(),
        [
            "DELETE /images/crabploy-build%2Fshop%3Ad1?noprune=false",
            "DELETE /images/ghcr.io%2Fx%2Fshop%3A1?noprune=false",
            "DELETE /images/old-pull?noprune=false",
            "DELETE /images/untagged?noprune=false",
            "POST /build/prune?all=true&filters=%7B%22until%22%3A%5B%22168h%22%5D%7D",
        ]
    );
}

#[tokio::test]
async fn nothing_goes_while_a_deploy_or_a_backup_runs() {
    let (api, state, changes) = server().await;
    let all = Some(r#"{"images":["old"],"build_cache":true}"#);
    let deploy = state.try_lock_app("shop");
    let r = call(api, Method::POST, "/v1/server/clean", Some(KEY), all).await;
    assert_eq!(r.status, 409, "{}", r.body);
    drop(deploy);
    let backup = state.backup_lock.lock().await;
    let r = call(api, Method::POST, "/v1/server/clean", Some(KEY), all).await;
    assert_eq!(r.status, 409, "{}", r.body);
    drop(backup);
    assert!(changes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_run_says_where_it_is_until_it_is_over() {
    let hold = Hold::default();
    let held = hold.clone().lock_owned().await;
    let (api, _, _) = server_with(hold).await;
    let all = Some(r#"{"images":["old","untagged"],"containers":["job"],"build_cache":true}"#);
    let r = call(api, Method::POST, "/v1/server/clean", Some(KEY), all).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["running"], true, "the first answer already says so: {v}");

    // anyone who asks, not only who started it
    let wait = Deadline::new("the build cache step", std::time::Duration::from_secs(10));
    let p = loop {
        let r = call(api, Method::GET, "/v1/server/clean", Some(KEY), None).await;
        let v: Value = serde_json::from_str(&r.body).unwrap();
        if v["progress"]["step"] == "build_cache" {
            break v["progress"].clone();
        }
        wait.tick().await;
    };
    assert_eq!((&p["containers"], &p["images"]), (&json!(1), &json!(2)));
    drop(held);
    finished(api).await;
    let r = call(api, Method::GET, "/v1/server/clean", Some(KEY), None).await;
    assert!(!r.body.contains("progress"), "{}", r.body);
}
