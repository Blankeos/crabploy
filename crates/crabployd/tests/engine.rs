//! Tasks S1.6 (deploy engine), S1.7 (rollback), S1.8 (status, logs, destroy), S1.9 (restart
//! safety), and the env part of S1.11, all against real Docker and a real (local) registry.
//!
//! Without Docker these tests pass trivially and say so; CI sets CRABPLOY_REQUIRE_DOCKER=1.

use crate::common::*;
use crabploy_types::{
    code, AppStatus, DeploysResponse, Health, RollbackRequest, StatusResponse, StreamLine,
};
use hyper::Method;

macro_rules! need_docker {
    () => {
        if let Some(why) = skip_reason() {
            eprintln!("SKIPPED: {why}");
            return;
        }
        ensure_test_images();
    };
}

fn ok(lines: &[StreamLine]) -> &crabploy_types::DeployOk {
    match result_of(lines) {
        StreamLine::Ok(o) => o,
        other => panic!("expected a successful deploy, got {other:?}\nall lines: {lines:#?}"),
    }
}

fn err(lines: &[StreamLine]) -> &crabploy_types::ErrorBody {
    match result_of(lines) {
        StreamLine::Err(e) => &e.error,
        other => panic!("expected a rejected deploy, got {other:?}"),
    }
}

fn events(lines: &[StreamLine]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|l| match l {
            StreamLine::Event(e) => Some(format!("{}:{}", e.event, e.status)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn first_deploy_serves_the_app_and_streams_progress() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("first"), format!("{}.test", unique("first")));
    let s = spec(&app, &host);

    let lines = deploy(&d, &s, "v1", &[]).await;
    let o = ok(&lines);
    assert_eq!((o.app.as_str(), o.previous.clone()), (app.as_str(), None));
    assert!(
        o.url
            .as_deref()
            .is_some_and(|u| u.starts_with("http://") && u.contains(&host)),
        "{:?}",
        o.url
    );
    let ev = events(&lines);
    for expected in [
        "pull:started",
        "pull:ok",
        "start:ok",
        "health:ok",
        "swap:ok",
    ] {
        assert!(
            ev.contains(&expected.to_string()),
            "missing {expected} in {ev:?}"
        );
    }
    assert!(ev.iter().any(|e| e == "health:waiting"), "{ev:?}");

    assert_eq!(get(d.proxy, &host, "/").await.unwrap(), (200, "v1".into()));
    assert_eq!(containers_of(&d, &app).await.len(), 1);
    cleanup(&d, &app).await;
}

// ADR 0021 rows: Zero-downtime swap, Draining.
#[tokio::test(flavor = "multi_thread")]
async fn deploy_during_a_curl_loop_has_zero_failures() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("zdt"), format!("{}.test", unique("zdt")));
    let s = spec(&app, &host);
    ok(&deploy(&d, &s, "v1", &[]).await);

    let curl_loop = Loop::start(d.proxy, &host, "/", 8);
    curl_loop
        .wait_for_more(50, std::time::Duration::from_secs(10))
        .await;
    let lines = deploy(&d, &s, "v2", &[]).await;
    let o = ok(&lines).clone();
    curl_loop
        .wait_for_body("v2", 20, std::time::Duration::from_secs(10))
        .await;
    let result = curl_loop.stop().await;

    assert_eq!(
        result.failed,
        0,
        "requests failed during the swap: {result:?}",
        result = (result.ok, result.failed, &result.bodies)
    );
    assert!(
        result.ok > 50,
        "the loop barely ran ({} requests)",
        result.ok
    );
    assert!(
        result.bodies.contains_key("v1") && result.bodies.contains_key("v2"),
        "saw {:?}",
        result.bodies
    );
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().1, "v2");
    assert!(o.previous.is_some());
    assert!(events(&lines).contains(&"drain:ok".to_string()));
    // the old container is gone, only the new one is left
    assert_eq!(containers_of(&d, &app).await.len(), 1);
    cleanup(&d, &app).await;
}

// ADR 0021 rows: Health checks, A failing target is never swapped in.
#[tokio::test(flavor = "multi_thread")]
async fn broken_image_is_rejected_and_the_old_version_keeps_serving() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.health_deadline_secs = 3; // a never-listening app should not make the test wait a minute
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let (app, host) = (unique("broken"), format!("{}.test", unique("broken")));
    let s = spec(&app, &host);
    ok(&deploy(&d, &s, "v1", &[]).await);

    let curl_loop = Loop::start(d.proxy, &host, "/", 6);
    curl_loop
        .wait_for_more(30, std::time::Duration::from_secs(10))
        .await;
    let lines = deploy(&d, &s, "broken", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::HEALTH_CHECK_FAILED);
    assert!(
        e.message.contains("previous version is still serving"),
        "{}",
        e.message
    );
    assert!(e.hint.is_some());
    let result = curl_loop.stop().await;

    assert_eq!(
        result.failed, 0,
        "the loop saw failures: {:?}",
        result.bodies
    );
    assert_eq!(
        result.bodies.keys().collect::<Vec<_>>(),
        ["v1"],
        "the broken version must never answer"
    );
    assert_eq!(
        containers_of(&d, &app).await.len(),
        1,
        "the failed container must be removed"
    );

    // and the record shows what happened
    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        None,
    )
    .await;
    let history: DeploysResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(history.deploys[0].status, "failed");
    assert_eq!(history.deploys[1].status, "live");
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn crashing_image_is_rejected_fast_with_its_last_logs() {
    need_docker!();
    let d = start_daemon().await; // default 20s deadline: the crash must be noticed far sooner
    let (app, host) = (unique("crash"), format!("{}.test", unique("crash")));
    let started = std::time::Instant::now();
    let lines = deploy(&d, &spec(&app, &host), "crash", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::HEALTH_CHECK_FAILED);
    assert!(e.message.contains("exited with code 1"), "{}", e.message);
    assert!(
        e.last_logs.iter().any(|l| l.contains("boom-from-app")),
        "logs: {:?}",
        e.last_logs
    );
    assert!(
        started.elapsed().as_secs() < 15,
        "took {:?}",
        started.elapsed()
    );
    assert!(containers_of(&d, &app).await.is_empty());
    assert_eq!(
        get(d.proxy, &host, "/").await.unwrap().0,
        404,
        "nothing was ever routed"
    );
    cleanup(&d, &app).await;
}

#[tokio::test]
async fn unpullable_image_is_rejected_as_pull_failed() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("nopull"), format!("{}.test", unique("nopull")));
    let s = spec(&app, &host);
    ok(&deploy(&d, &s, "v1", &[]).await);
    let lines = deploy(&d, &s, "no-such-tag", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::PULL_FAILED);
    assert_eq!(
        get(d.proxy, &host, "/").await.unwrap().1,
        "v1",
        "old version untouched"
    );
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_deploy_of_the_same_app_is_rejected_with_409() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("lock"), format!("{}.test", unique("lock")));
    let s = spec(&app, &host);
    let first = {
        let (api, s) = (d.api, s.clone());
        tokio::spawn(async move {
            let req = crabploy_types::DeployRequest {
                app: s.clone(),
                tag: "slow".into(),
                env: Default::default(),
                registry: None,
                build: None,
            };
            call(
                api,
                Method::POST,
                &format!("/v1/apps/{}/deploys", s.name),
                Some(KEY),
                Some(&serde_json::to_string(&req).unwrap()),
            )
            .await
        })
    };
    // the first deploy holds the app once its container exists (it then waits for the slow app)
    let wait = Deadline::new(
        "the first deploy's container",
        std::time::Duration::from_secs(30),
    );
    while containers_of(&d, &app).await.is_empty() {
        wait.tick().await;
    }
    let req = crabploy_types::DeployRequest {
        app: s.clone(),
        tag: "v1".into(),
        env: Default::default(),
        registry: None,
        build: None,
    };
    let second = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        Some(&serde_json::to_string(&req).unwrap()),
    )
    .await;
    let lines = parse_stream(&second.body);
    assert_eq!(err(&lines).code, code::CONFLICT);
    let first = first.await.unwrap();
    assert!(
        matches!(result_of(&parse_stream(&first.body)), StreamLine::Ok(_)),
        "the first deploy still succeeds"
    );
    cleanup(&d, &app).await;
}

// S1.7
#[tokio::test(flavor = "multi_thread")]
async fn rollback_under_a_curl_loop_has_zero_failures() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("roll"), format!("{}.test", unique("roll")));
    let s = spec(&app, &host);
    ok(&deploy(&d, &s, "v1", &[("COLOR", "blue")]).await);
    let v2 = ok(&deploy(&d, &s, "v2", &[("COLOR", "green")]).await)
        .deploy_id
        .clone();
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().1, "v2");

    let curl_loop = Loop::start(d.proxy, &host, "/", 8);
    curl_loop
        .wait_for_more(50, std::time::Duration::from_secs(10))
        .await;
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some("{}"),
    )
    .await;
    let lines = parse_stream(&r.body);
    let o = ok(&lines);
    assert_eq!(o.image, format!("{IMAGE}:v1"));
    curl_loop
        .wait_for_body("v1", 20, std::time::Duration::from_secs(10))
        .await;
    let result = curl_loop.stop().await;

    assert_eq!(result.failed, 0, "{:?}", result.bodies);
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().1, "v1");
    // the rolled-back container got the env of the old deploy, not the new one
    let env = get(d.proxy, &host, "/cgi-bin/env").await.unwrap().1;
    assert!(env.contains("COLOR=blue"), "env was: {env}");
    assert!(!env.contains("COLOR=green"));

    // explicit target by id: go forward again to v2, with its own env
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some(
            &serde_json::to_string(&RollbackRequest {
                to: Some(v2.clone()),
                ..Default::default()
            })
            .unwrap(),
        ),
    )
    .await;
    let lines = parse_stream(&r.body);
    assert_eq!(ok(&lines).image, format!("{IMAGE}:v2"));
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().1, "v2");
    assert!(get(d.proxy, &host, "/cgi-bin/env")
        .await
        .unwrap()
        .1
        .contains("COLOR=green"));

    // a deploy that is already live cannot be a target; an unknown id is a 404-ish error
    let live = ok(&lines).deploy_id.clone();
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some(
            &serde_json::to_string(&RollbackRequest {
                to: Some(live),
                ..Default::default()
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(err(&parse_stream(&r.body)).code, code::BAD_REQUEST);
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some(
            &serde_json::to_string(&RollbackRequest {
                to: Some("d_nope".into()),
                ..Default::default()
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(err(&parse_stream(&r.body)).code, code::NOT_FOUND);
    cleanup(&d, &app).await;
}

#[tokio::test]
async fn rollback_with_nothing_to_go_back_to_is_a_clear_error() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("noprev"), format!("{}.test", unique("noprev")));
    ok(&deploy(&d, &spec(&app, &host), "v1", &[]).await);
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some("{}"),
    )
    .await;
    assert_eq!(err(&parse_stream(&r.body)).code, code::NO_PREVIOUS);
    let r = call(
        d.api,
        Method::POST,
        "/v1/apps/nope/rollback",
        Some(KEY),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 404);
    cleanup(&d, &app).await;
}

// S1.8
#[tokio::test(flavor = "multi_thread")]
async fn status_logs_and_protected_destroy() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("stat"), format!("{}.test", unique("stat")));
    let mut s = spec(&app, &host);
    s.protected = true;
    ok(&deploy(&d, &s, "v1", &[]).await);
    get(d.proxy, &host, "/").await.unwrap(); // make httpd log something

    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    let a: &AppStatus = st
        .apps
        .iter()
        .find(|a| a.name == app)
        .expect("app in status");
    assert_eq!(
        (a.health, a.protected, a.domain.as_str()),
        (Health::Healthy, true, host.as_str())
    );
    assert!(a.since.ends_with('Z') && a.deploy_id.starts_with("d_"));

    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{app}/logs?lines=50"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 200);

    // protected: destroy refuses without the flag, and nothing changes
    let r = call(
        d.api,
        Method::DELETE,
        &format!("/v1/apps/{app}"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(r.body.contains("protected"), "{}", r.body);
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().1, "v1");
    assert_eq!(containers_of(&d, &app).await.len(), 1);

    // with the flag it is removed completely
    let r = call(
        d.api,
        Method::DELETE,
        &format!("/v1/apps/{app}?force_protected=1"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().0, 404);
    assert!(containers_of(&d, &app).await.is_empty());
    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 404);
}

// ADR 0021 row "Health monitoring over time" (simple version): `status` probes the live app each
// time it is asked, so a stopped app shows as unhealthy and a restarted one as healthy again.
#[tokio::test(flavor = "multi_thread")]
async fn status_notices_an_app_that_stops_and_one_that_comes_back() {
    need_docker!();
    let d = start_daemon().await;
    let (app, host) = (unique("mon"), format!("{}.test", unique("mon")));
    let _leftovers = Leftovers(app.clone());
    ok(&deploy(&d, &spec(&app, &host), "v1", &[]).await);
    let health = |d: &Daemon, app: String| {
        let api = d.api;
        async move {
            let r = call(api, Method::GET, "/v1/status", Some(KEY), None).await;
            let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
            st.apps.into_iter().find(|a| a.name == app).unwrap().health
        }
    };
    assert_eq!(health(&d, app.clone()).await, Health::Healthy);
    let container = containers_of(&d, &app).await.remove(0);
    d.state.docker.stop(&container, 1).await.unwrap();
    // status follows Docker's events, so it notices a moment after the stop, not at once
    let wait = Deadline::new(
        "status to report the stopped app",
        std::time::Duration::from_secs(10),
    );
    while health(&d, app.clone()).await != Health::Unhealthy {
        wait.tick().await;
    }
    d.state.docker.start(&container).await.unwrap();
    let mut back = false;
    for _ in 0..30 {
        if health(&d, app.clone()).await == Health::Healthy {
            back = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(
        back,
        "the app came back but status never saw it (did its address change?)"
    );
    cleanup(&d, &app).await;
}

#[tokio::test]
async fn deploy_requests_are_validated_before_anything_runs() {
    need_docker!();
    let d = start_daemon().await;
    let mut s = spec("Bad_Name", "x.test");
    let r = call(
        d.api,
        Method::POST,
        "/v1/apps/Bad_Name/deploys",
        Some(KEY),
        Some(
            &serde_json::to_string(&crabploy_types::DeployRequest {
                app: s.clone(),
                tag: "v1".into(),
                env: Default::default(),
                registry: None,
                build: None,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);

    s = spec("okname", "x.test");
    let mismatch = call(
        d.api,
        Method::POST,
        "/v1/apps/other/deploys",
        Some(KEY),
        Some(
            &serde_json::to_string(&crabploy_types::DeployRequest {
                app: s.clone(),
                tag: "v1".into(),
                env: Default::default(),
                registry: None,
                build: None,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(mismatch.status, 400);

    let mut bad_env = std::collections::BTreeMap::new();
    bad_env.insert("1BAD".to_string(), "x".to_string());
    let r = call(
        d.api,
        Method::POST,
        "/v1/apps/okname/deploys",
        Some(KEY),
        Some(
            &serde_json::to_string(&crabploy_types::DeployRequest {
                app: s,
                tag: "v1".into(),
                env: bad_env,
                registry: None,
                build: None,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(r.status, 400);

    // the API hostname cannot be taken by an app
    let api_host = spec("sneaky", &d.state.cfg.host);
    let r = call(
        d.api,
        Method::POST,
        "/v1/apps/sneaky/deploys",
        Some(KEY),
        Some(
            &serde_json::to_string(&crabploy_types::DeployRequest {
                app: api_host,
                tag: "v1".into(),
                env: Default::default(),
                registry: None,
                build: None,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(err(&parse_stream(&r.body)).code, code::BAD_REQUEST);
}

// ---- apps that talk to each other (what a database next to an app needs) -----------------------

async fn http_get(d: &Daemon, host: &str, path: &str) -> String {
    get(d.proxy, host, path)
        .await
        .map(|(_, b)| b)
        .unwrap_or_default()
}

// Internal app (no domain), tcp health, `command` as argv, a named volume that survives a
// redeploy, the `recreate` strategy, and another app reaching it by name on the shared network.
#[tokio::test(flavor = "multi_thread")]
async fn an_internal_app_with_a_volume_is_reachable_by_name_and_keeps_its_data() {
    need_docker!();
    let d = start_daemon().await;
    let (db, web) = (unique("db"), unique("web"));
    let web_host = format!("{web}.test");

    let mut dbspec = spec(&db, "");
    dbspec.port = 5432;
    dbspec.health = "tcp".into();
    dbspec.volumes = vec!["data:/data".into()];
    dbspec.strategy = crabploy_types::Strategy::Recreate;
    dbspec.command = Some(vec![
        "sh".into(),
        "-c".into(),
        "mkdir -p /data; [ -f /data/first ] || echo first-run > /data/first; echo run >> /data/runs; exec httpd -f -p 5432 -h /data".into(),
    ]);

    let lines = deploy(&d, &dbspec, "v1", &[]).await;
    let o = ok(&lines);
    assert_eq!(o.url, None, "an internal app has no public URL");
    assert_eq!(
        get(d.proxy, &format!("{db}.test"), "/").await.unwrap().0,
        404,
        "no route for an internal app"
    );

    // the web app finds the database by its name
    let upstream = format!("{db}:5432/runs");
    ok(&deploy(&d, &spec(&web, &web_host), "v1", &[("UPSTREAM", &upstream)]).await);
    let runs = http_get(&d, &web_host, "/cgi-bin/fetch").await;
    assert_eq!(
        runs.lines().filter(|l| l.trim() == "run").count(),
        1,
        "first run: {runs:?}"
    );

    // redeploy the database: the old one stops first, the volume (and its data) stays
    let lines = deploy(&d, &dbspec, "v2", &[]).await;
    ok(&lines);
    let ev = events(&lines);
    assert!(
        ev.contains(&"stop:ok".to_string()),
        "recreate stops the old version first: {ev:?}"
    );
    assert_eq!(
        containers_of(&d, &db).await.len(),
        1,
        "one database container, not two"
    );
    let runs = http_get(&d, &web_host, "/cgi-bin/fetch").await;
    assert_eq!(
        runs.lines().filter(|l| l.trim() == "run").count(),
        2,
        "data survived the redeploy: {runs:?}"
    );
    let first_url = format!("{db}:5432/first");
    ok(&deploy(
        &d,
        &spec(&web, &web_host),
        "v1",
        &[("UPSTREAM", &first_url)],
    )
    .await);
    assert_eq!(
        http_get(&d, &web_host, "/cgi-bin/fetch").await.trim(),
        "first-run"
    );

    // status shows both; the database is healthy through the tcp check
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    let a = st.apps.iter().find(|a| a.name == db).unwrap();
    assert_eq!((a.health, a.domain.as_str()), (Health::Healthy, ""));

    // destroy removes the app's volume too, and only then
    let vol = crabploy_types::volume_name(&db, "data");
    let volumes = || {
        std::process::Command::new("docker")
            .args(["volume", "ls", "-q"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    assert!(
        volumes().lines().any(|l| l == vol),
        "the volume exists while the app does"
    );
    cleanup(&d, &db).await;
    assert!(
        !volumes().lines().any(|l| l == vol),
        "destroy removed the volume"
    );
    cleanup(&d, &web).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tcp_health_rejects_an_app_that_never_listens() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.health_deadline_secs = 3;
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let app = unique("tcp");
    let mut s = spec(&app, "");
    s.health = "tcp".into();
    s.port = 5432;
    let lines = deploy(&d, &s, "broken", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::HEALTH_CHECK_FAILED);
    assert!(e.message.contains("tcp connect"), "{}", e.message);
    assert!(containers_of(&d, &app).await.is_empty());
    cleanup(&d, &app).await;
}

// ---- generated domains (wildcard DNS), ADR 0023 -------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn domain_auto_gets_a_generated_hostname_and_is_routed_like_any_domain() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.public_ip = Some("203.0.113.10".parse().unwrap());
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let app = unique("gen");
    let host = format!("{app}.203-0-113-10.sslip.io");

    let lines = deploy(&d, &spec(&app, "auto"), "v1", &[]).await;
    let o = ok(&lines);
    assert!(
        o.url.as_deref().is_some_and(|u| u.contains(&host)),
        "{:?}",
        o.url
    );
    assert_eq!(
        get(d.proxy, &host, "/").await.unwrap(),
        (200, "v1".into()),
        "routed by the generated host"
    );

    // a redeploy with `auto` lands on the same hostname and swaps in place
    ok(&deploy(&d, &spec(&app, "auto"), "v2", &[]).await);
    assert_eq!(get(d.proxy, &host, "/").await.unwrap().1, "v2");

    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        st.apps.iter().find(|a| a.name == app).unwrap().domain,
        host,
        "status shows the real hostname"
    );
    cleanup(&d, &app).await;
}

#[tokio::test]
async fn domain_auto_without_a_public_ip_is_a_clear_error_and_changes_nothing() {
    need_docker!();
    let d = start_daemon().await; // test_config has no public_ip
    let app = unique("noip");
    let lines = deploy(&d, &spec(&app, "auto"), "v1", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::BAD_REQUEST);
    assert!(e.message.contains("public_ip"), "{}", e.message);
    assert!(containers_of(&d, &app).await.is_empty());
    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 404, "no app record was created");
}

// Two services behind one host: the web service owns `/`, the api service owns `/api` (prefix
// stripped). Redeploying the api swaps only its route: requests to `/` and to `/api/` never fail.
#[tokio::test(flavor = "multi_thread")]
async fn path_routes_share_a_host_and_swap_independently_with_zero_failures() {
    need_docker!();
    let d = start_daemon().await;
    let (web, api) = (unique("pweb"), unique("papi"));
    let host = format!("{web}.test");

    ok(&deploy(&d, &spec(&web, &host), "v1", &[]).await);
    let mut api_spec = spec(&api, "");
    api_spec.routes = vec![crabploy_types::AppRoute {
        host: host.clone(),
        path: "/api/".into(),
        port: 0,
        strip_prefix: true,
    }];
    let o = ok(&deploy(&d, &api_spec, "v2", &[]).await).clone();
    assert_eq!(o.url.as_deref().map(|u| u.contains(&host)), Some(true));

    // longest prefix wins; the web service keeps the rest of the host
    assert_eq!(get(d.proxy, &host, "/").await.unwrap(), (200, "v1".into()));
    assert_eq!(
        get(d.proxy, &host, "/api/").await.unwrap(),
        (200, "v2".into())
    );
    assert_eq!(
        get(d.proxy, &host, "/api/up").await.unwrap().0,
        200,
        "the prefix is stripped before the request reaches the app"
    );

    let web_loop = Loop::start(d.proxy, &host, "/", 4);
    let api_loop = Loop::start(d.proxy, &host, "/api/", 4);
    web_loop
        .wait_for_more(20, std::time::Duration::from_secs(10))
        .await;
    api_loop
        .wait_for_more(20, std::time::Duration::from_secs(10))
        .await;
    let lines = deploy(&d, &api_spec, "v1", &[]).await;
    ok(&lines);
    web_loop
        .wait_for_more(20, std::time::Duration::from_secs(10))
        .await;
    api_loop
        .wait_for_more(20, std::time::Duration::from_secs(10))
        .await;
    let (w, a) = (web_loop.stop().await, api_loop.stop().await);

    assert_eq!(
        w.failed, 0,
        "the web route failed during the api swap: {:?}",
        w.bodies
    );
    assert_eq!(
        a.failed, 0,
        "the api route failed during its swap: {:?}",
        a.bodies
    );
    assert!(
        w.ok > 20 && a.ok > 20,
        "loops barely ran: {} {}",
        w.ok,
        a.ok
    );
    assert_eq!(
        w.bodies.keys().collect::<Vec<_>>(),
        vec!["v1"],
        "the web route never changed"
    );
    assert!(
        a.bodies.contains_key("v2") && a.bodies.contains_key("v1"),
        "the api route moved from v2 to v1: {:?}",
        a.bodies
    );
    assert!(events(&lines).contains(&"drain:ok".to_string()));
    assert_eq!(
        get(d.proxy, &host, "/api/").await.unwrap().1,
        "v1",
        "the swap landed"
    );

    // destroying the api removes only its route
    cleanup(&d, &api).await;
    assert_eq!(get(d.proxy, &host, "/").await.unwrap(), (200, "v1".into()));
    assert_eq!(
        get(d.proxy, &host, "/api/").await.unwrap().0,
        404,
        "the web service now answers /api/ and has no such page"
    );
    cleanup(&d, &web).await;
}

// Services of one grouped app reach each other by the service key from `crabploy.toml`, including
// keys with underscores (`rybbit_postgres`), not only by the generated app name.
#[tokio::test(flavor = "multi_thread")]
async fn grouped_services_resolve_each_other_by_service_key() {
    need_docker!();
    let d = start_daemon().await;
    let group = unique("grp");
    let (db_app, web_app) = (format!("{group}-my-db"), format!("{group}-web"));
    let web_host = format!("{web_app}.test");

    let mut db = spec(&db_app, "");
    db.group = group.clone();
    db.service = "my_db".into();
    ok(&deploy(&d, &db, "v1", &[]).await);

    let mut web = spec(&web_app, &web_host);
    web.group = group.clone();
    web.service = "web".into();
    ok(&deploy(&d, &web, "v1", &[("UPSTREAM", "my_db:3000/")]).await);
    let body = http_get(&d, &web_host, "/cgi-bin/fetch").await;
    assert_eq!(
        body.trim(),
        "v1",
        "the web service reached `my_db` by its service key: {body:?}"
    );
    cleanup(&d, &web_app).await;
    cleanup(&d, &db_app).await;
}

// Two daemons on one Docker host (or two test runs at once): at start a daemon removes leftover
// app containers that no live deploy owns, but only the ones it made itself.
#[tokio::test]
async fn at_start_a_daemon_removes_only_its_own_leftover_containers() {
    need_docker!();
    let d = start_daemon().await;
    let run = |name: &str, server: &str| {
        let ok = std::process::Command::new("docker")
            .args(["run", "-d", "--name", name])
            .args(["--label", "crabploy.kind=app"])
            .args(["--label", &format!("crabploy.app={name}")])
            .args(["--label", &format!("crabploy.server={server}")])
            .args([&busybox_image(), "sleep", "300"])
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "could not start {name}");
    };
    let exists = |name: &str| {
        std::process::Command::new("docker")
            .args(["inspect", name])
            .output()
            .unwrap()
            .status
            .success()
    };
    let (theirs, mine) = (unique("theirs"), unique("mine"));
    let _l1 = Leftovers(theirs.clone());
    let _l2 = Leftovers(mine.clone());
    run(&theirs, "another-daemon");
    run(&mine, &d.state.cfg.server_id);
    let notes = crabployd::engine::restore_on_start(&d.state).await;
    assert!(
        exists(&theirs),
        "another daemon's container was removed: {notes:?}"
    );
    assert!(!exists(&mine), "its own leftover stays: {notes:?}");
}
