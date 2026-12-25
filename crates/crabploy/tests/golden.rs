//! Task S1.10: golden-file tests of `crabploy --json` output and exit codes, for success and for
//! each failure in the spec's table (1.9), against a mock daemon.
//! Set UPDATE_GOLDEN=1 to rewrite the golden files, then review the diff.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

/// method, path, authorization header, body.
pub(super) type Request4 = (String, String, String, String);

/// What the mock daemon saw.
#[derive(Default, Clone)]
pub(super) struct Seen {
    pub(super) requests: Arc<Mutex<Vec<Request4>>>,
}

pub(super) type Handler = Arc<dyn Fn(&str, &str) -> (u16, String) + Send + Sync>;

pub(super) async fn mock(handler: Handler) -> (SocketAddr, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Seen::default();
    let seen2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (handler, seen) = (handler.clone(), seen2.clone());
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                    let (handler, seen) = (handler.clone(), seen.clone());
                    async move {
                        let (parts, body) = req.into_parts();
                        let body =
                            String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes())
                                .into_owned();
                        let auth = parts
                            .headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_owned();
                        let path = parts
                            .uri
                            .path_and_query()
                            .map(|p| p.as_str().to_owned())
                            .unwrap_or_default();
                        let (status, out) = handler(parts.method.as_str(), &path);
                        seen.requests.lock().unwrap().push((
                            parts.method.to_string(),
                            path,
                            auth,
                            body,
                        ));
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .status(status)
                                .body(Full::new(Bytes::from(out)))
                                .unwrap(),
                        )
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (addr, seen)
}

pub(super) struct Run {
    pub(super) code: i32,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

fn crabploy(
    addr: Option<SocketAddr>,
    token: &str,
    cwd: &std::path::Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> Run {
    let cfg_dir = cwd.join("cfg");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_crabploy"));
    cmd.current_dir(cwd)
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("CRABPLOY_CONFIG_DIR", &cfg_dir)
        .env("CRABPLOY_TOKEN", token);
    if let Some(a) = addr {
        cmd.env("CRABPLOY_SERVER", format!("http://{a}"));
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let o = cmd.output().unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

pub(super) fn workdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "crabploy-golden-{name}-{}-{}",
        std::process::id(),
        nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("crabploy.toml"),
        "name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"\n",
    )
    .unwrap();
    d
}

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

fn golden(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing golden file {name}; run with UPDATE_GOLDEN=1"));
    assert_eq!(actual, expected, "golden file {name} differs");
}

pub(super) fn fixed(status: u16, body: &str) -> Handler {
    let body = body.to_owned();
    Arc::new(move |_, _| (status, body.clone()))
}

const OK_STREAM: &str = concat!(
    "{\"event\":\"pull\",\"status\":\"started\",\"message\":\"ghcr.io/x/myapp:1.4.2\"}\n",
    "{\"event\":\"pull\",\"status\":\"ok\"}\n",
    "{\"event\":\"start\",\"status\":\"ok\"}\n",
    "{\"event\":\"health\",\"status\":\"waiting\",\"attempt\":1}\n",
    "{\"event\":\"health\",\"status\":\"ok\"}\n",
    "{\"event\":\"swap\",\"status\":\"ok\"}\n",
    "{\"event\":\"drain\",\"status\":\"ok\"}\n",
    "{\"ok\":true,\"app\":\"myapp\",\"deploy_id\":\"d_01HZ\",\"image\":\"ghcr.io/x/myapp:1.4.2\",\"url\":\"https://myapp.example.com\",\"previous\":\"d_01HY\"}\n",
);

#[tokio::test(flavor = "multi_thread")]
async fn deploy_success_passes_the_stream_through_and_exits_0() {
    let (addr, seen) = mock(fixed(200, OK_STREAM)).await;
    let dir = workdir("ok");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(addr),
            "cb_key",
            &dir,
            &[],
            &["deploy", "--tag", "1.4.2", "--json"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("deploy_ok.jsonl", &r.stdout);
    let (method, path, auth, body) = seen.requests.lock().unwrap()[0].clone();
    assert_eq!(
        (method.as_str(), path.as_str(), auth.as_str()),
        ("POST", "/v1/apps/myapp/deploys", "Bearer cb_key")
    );
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sent["tag"], "1.4.2");
    assert_eq!(sent["app"]["domain"], "myapp.example.com");
    assert_eq!(sent["env"], serde_json::json!({}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_deploy_saves_the_app_id_in_the_file_and_later_deploys_send_it() {
    let body = concat!(
        "{\"ok\":true,\"app\":\"myapp\",\"app_id\":\"myapp\",\"deploy_id\":\"d_01HZ\",",
        "\"image\":\"ghcr.io/x/myapp:latest\",\"url\":\"https://myapp.example.com\"}\n",
    );
    let (addr, seen) = mock(fixed(200, body)).await;
    let dir = workdir("app-id");
    let dir2 = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "cb_key", &dir2, &[], &["deploy"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.contains("saved the app id"), "{}", r.stderr);
    let file = std::fs::read_to_string(dir.join("crabploy.toml")).unwrap();
    assert_eq!(
        file,
        "name = \"myapp\"\nid = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"\n"
    );
    let first =
        serde_json::from_str::<serde_json::Value>(&seen.requests.lock().unwrap()[0].3).unwrap();
    assert!(
        first["app"].get("id").is_none(),
        "a file without an id sends none: {first}"
    );
    let dir3 = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "cb_key", &dir3, &[], &["deploy", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    let second =
        serde_json::from_str::<serde_json::Value>(&seen.requests.lock().unwrap()[1].3).unwrap();
    assert_eq!(second["app"]["id"], "myapp");
    let after = std::fs::read_to_string(dir.join("crabploy.toml")).unwrap();
    assert_eq!(
        after.matches("id = ").count(),
        1,
        "the id is not added twice"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_rejection_in_the_failure_table_has_its_exit_code_and_json() {
    let cases: [(&str, u16, &str, i32, &str); 5] = [
        ("deploy_pull_failed.jsonl", 200, "{\"event\":\"pull\",\"status\":\"started\"}\n{\"ok\":false,\"error\":{\"code\":\"pull_failed\",\"message\":\"could not pull ghcr.io/x/myapp:nope: not found\",\"hint\":\"Check the image name and tag. The previous version is still serving.\"}}\n", 4, "pull fails"),
        ("deploy_health_failed.jsonl", 200, "{\"event\":\"health\",\"status\":\"waiting\",\"attempt\":1}\n{\"ok\":false,\"error\":{\"code\":\"health_check_failed\",\"message\":\"the new version never returned 2xx on /up within 60s. The previous version is still serving.\",\"hint\":\"Check `crabploy logs myapp`.\",\"last_logs\":[\"listening on 8080\"]}}\n", 4, "never healthy"),
        ("deploy_conflict.jsonl", 200, "{\"ok\":false,\"error\":{\"code\":\"deploy_in_progress\",\"message\":\"another deploy of myapp is already running\"}}\n", 4, "concurrent deploy"),
        ("deploy_unauthorized.json", 401, "{\"ok\":false,\"error\":{\"code\":\"unauthorized\",\"message\":\"missing or invalid token\",\"hint\":\"Run `crabploy login <server-url> --token <key>`.\"}}", 3, "bad token"),
        ("deploy_docker_down.json", 503, "{\"ok\":false,\"error\":{\"code\":\"docker_unavailable\",\"message\":\"cannot reach Docker: /var/run/docker.sock\"}}", 1, "docker down"),
    ];
    for (file, status, body, want_code, what) in cases {
        let (addr, _) = mock(fixed(status, body)).await;
        let dir = workdir("fail");
        let r = tokio::task::spawn_blocking(move || {
            crabploy(Some(addr), "cb_key", &dir, &[], &["deploy", "--json"])
        })
        .await
        .unwrap();
        assert_eq!(
            r.code, want_code,
            "{what}: stdout {} stderr {}",
            r.stdout, r.stderr
        );
        golden(file, &r.stdout);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn human_output_is_short_and_says_what_to_do_next() {
    let body = "{\"event\":\"health\",\"status\":\"waiting\",\"attempt\":1}\n{\"ok\":false,\"error\":{\"code\":\"health_check_failed\",\"message\":\"the new version never returned 2xx on /up.\",\"hint\":\"Check `crabploy logs myapp`.\",\"last_logs\":[\"boom\"]}}\n";
    let (addr, _) = mock(fixed(200, body)).await;
    let dir = workdir("human");
    let r = tokio::task::spawn_blocking(move || crabploy(Some(addr), "k", &dir, &[], &["deploy"]))
        .await
        .unwrap();
    assert_eq!(r.code, 4);
    assert!(
        r.stderr
            .contains("error: the new version never returned 2xx"),
        "{}",
        r.stderr
    );
    assert!(r.stderr.contains("  | boom"), "{}", r.stderr);
    assert!(
        r.stderr.contains("hint: Check `crabploy logs myapp`."),
        "{}",
        r.stderr
    );
    assert!(
        r.stdout.contains("waiting for the health check"),
        "{}",
        r.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_server_is_exit_5_with_a_json_error() {
    let free = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    }; // nothing listens here any more
    let dir = workdir("down");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(free), "k", &dir, &[], &["status", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 5, "{}", r.stderr);
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap();
    assert_eq!(
        (v["ok"].as_bool(), v["error"]["code"].as_str()),
        (Some(false), Some("unreachable"))
    );
    assert!(v["error"]["hint"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_that_ends_without_a_result_is_exit_5_not_success() {
    let (addr, _) = mock(fixed(200, "{\"event\":\"pull\",\"status\":\"started\"}\n")).await;
    let dir = workdir("cut");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "k", &dir, &[], &["deploy", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 5);
    assert!(r
        .stdout
        .contains("before the server said whether the deploy finished"));
}

#[tokio::test(flavor = "multi_thread")]
async fn status_json_shape_and_filtering() {
    let body = "{\"apps\":[{\"name\":\"myapp\",\"kind\":\"app\",\"protected\":false,\"domain\":\"myapp.example.com\",\"deploy_id\":\"d_01HZ\",\"image\":\"ghcr.io/x/myapp:1.4.2\",\"health\":\"healthy\",\"since\":\"2026-12-17T10:02:11Z\"},{\"name\":\"db\",\"kind\":\"app\",\"protected\":true,\"domain\":\"db.example.com\",\"deploy_id\":\"d_02\",\"image\":\"postgres:17\",\"health\":\"unhealthy\",\"since\":\"2026-12-16T09:00:00Z\"}]}";
    let (addr, _) = mock(fixed(200, body)).await;
    let dir = workdir("status");
    let d2 = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "k", &dir, &[], &["status", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0);
    golden("status.json", &r.stdout);
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "k", &d2, &[], &["status", "nope", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 1);
    assert!(r.stdout.contains("\"code\":\"not_found\""), "{}", r.stdout);
}

/// A multi-service app keeps its deploys per service: each is asked for by its own name, and the
/// rollback command it prints names the service's app, not the group.
#[tokio::test(flavor = "multi_thread")]
async fn history_lists_every_service_and_the_ids_to_roll_back_to() {
    let status = r#"{"apps":[
        {"name":"shop-db","kind":"database","protected":true,"domain":"","deploy_id":"d_9","image":"postgres:17","health":"healthy","since":"2026-12-17T10:00:00Z","group":"shop","service":"db"},
        {"name":"shop-web","kind":"app","protected":false,"domain":"shop.example.com","deploy_id":"d_2","image":"x:2","health":"healthy","since":"2026-12-17T10:00:00Z","group":"shop","service":"web"}]}"#;
    let web = r#"{"deploys":[
        {"deploy_id":"d_3","image":"x:3","status":"failed","created_at":"2026-12-18T10:00:00Z","error":"the container exited with code 1","last_logs":["boom"]},
        {"deploy_id":"d_2","image":"x:2","status":"live","created_at":"2026-12-17T10:00:00Z","created_by":"ana@example.com"},
        {"deploy_id":"d_1","image":"x:1","status":"superseded","created_at":"2026-12-16T10:00:00Z"}]}"#;
    let db = r#"{"deploys":[{"deploy_id":"d_9","image":"postgres:17","status":"live","created_at":"2026-12-16T10:00:00Z"}]}"#;
    let (addr, _) = mock(Arc::new(move |_, p| match p {
        "/v1/status" => (200, status.into()),
        "/v1/apps/shop-web/deploys" => (200, web.into()),
        "/v1/apps/shop-db/deploys" => (200, db.into()),
        _ => (
            404,
            r#"{"ok":false,"error":{"code":"not_found","message":"no app"}}"#.into(),
        ),
    }))
    .await;
    let run = |args: Vec<&'static str>| {
        let dir = workdir("history");
        tokio::task::spawn_blocking(move || crabploy(Some(addr), "k", &dir, &[], &args))
    };
    let r = run(vec!["history", "shop"]).await.unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    let (web_part, db_part) = r.stdout.split_once("service db").expect("both services");
    assert!(web_part.starts_with("service web\n"), "{}", r.stdout);
    for expected in ["d_3", "exited with code 1", "| boom", "d_1", "earlier"] {
        assert!(web_part.contains(expected), "{expected}: {}", r.stdout);
    }
    assert!(
        web_part.contains("crabploy rollback shop-web --to <deploy id>"),
        "{}",
        r.stdout
    );
    assert!(
        !db_part.contains("rollback"),
        "nothing to go back to: {db_part}"
    );

    // one service, cut short, for a script: the server's own words and how many there are in all
    let r = run(vec![
        "history", "shop", "-s", "web", "--limit", "1", "--json",
    ])
    .await
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&r.stdout).expect("one JSON line");
    assert_eq!(v["app"], "shop-web");
    assert_eq!(v["total"], 3);
    assert_eq!(v["deploys"].as_array().unwrap().len(), 1);
    assert_eq!(v["deploys"][0]["status"], "failed");

    // an app that is not there is the server's answer, not an empty list
    let r = run(vec!["history", "nope"]).await.unwrap();
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn rollback_and_destroy_exit_codes() {
    let (addr, seen) = mock(Arc::new(|m, p| match (m, p) {
        ("POST", "/v1/apps/myapp/rollback") => (200, "{\"ok\":true,\"app\":\"myapp\",\"deploy_id\":\"d_3\",\"image\":\"i:1\",\"url\":\"https://x\",\"previous\":\"d_2\"}\n".into()),
        ("POST", "/v1/apps/other/rollback") => (200, "{\"ok\":false,\"error\":{\"code\":\"no_previous_deploy\",\"message\":\"other has no earlier version to go back to\"}}\n".into()),
        ("DELETE", "/v1/apps/db") => (403, "{\"ok\":false,\"error\":{\"code\":\"protected\",\"message\":\"db is protected and will not be destroyed\",\"hint\":\"If you really mean it, run the command again with --force-protected.\"}}".into()),
        ("DELETE", "/v1/apps/db?force_protected=1") => (200, "{\"ok\":true,\"app\":\"db\"}".into()),
        _ => (404, "{\"ok\":false,\"error\":{\"code\":\"not_found\",\"message\":\"no such route\"}}".into()),
    }))
    .await;
    let run = |args: Vec<&'static str>| {
        let dir = workdir("rd");
        tokio::task::spawn_blocking(move || crabploy(Some(addr), "k", &dir, &[], &args))
    };
    assert_eq!(
        run(vec!["rollback", "myapp", "--json"]).await.unwrap().code,
        0
    );
    assert_eq!(
        run(vec!["rollback", "other", "--json"]).await.unwrap().code,
        1
    );
    assert_eq!(
        run(vec!["destroy", "db", "--yes", "--json"])
            .await
            .unwrap()
            .code,
        3,
        "protected is 'not allowed'"
    );
    assert_eq!(
        run(vec![
            "destroy",
            "db",
            "--yes",
            "--force-protected",
            "--json"
        ])
        .await
        .unwrap()
        .code,
        0
    );
    // without --yes and without a terminal it refuses instead of guessing
    let r = run(vec!["destroy", "db", "--json"]).await.unwrap();
    assert_eq!(r.code, 2);
    assert!(r.stdout.contains("without --yes"));
    let reqs = seen.requests.lock().unwrap();
    let destroys: Vec<&str> = reqs
        .iter()
        .filter(|r| r.0 == "DELETE")
        .map(|r| r.1.as_str())
        .collect();
    assert_eq!(
        destroys,
        ["/v1/apps/db", "/v1/apps/db?force_protected=1"],
        "the flag is sent only when asked for"
    );
}

/// `crabploy status` says "`crabploy restart` applies them": in the app's folder that is enough.
/// Without an app or a file nothing is sent, and the message names the command to run.
#[tokio::test(flavor = "multi_thread")]
async fn logs_rollback_and_restart_take_the_app_from_the_folder() {
    let ok = r#"{"ok":true,"app":"x","deploy_id":"d_3","image":"i:1","url":""}"#;
    let (addr, seen) = mock(Arc::new(move |_, p| match p {
        "/v1/status" => (200, "{\"apps\":[]}".into()),
        _ => (200, format!("{ok}\n")),
    }))
    .await;
    let run = |file: bool, args: Vec<&'static str>| {
        let dir = workdir("here");
        if !file {
            std::fs::remove_file(dir.join("crabploy.toml")).unwrap();
        }
        tokio::task::spawn_blocking(move || crabploy(Some(addr), "k", &dir, &[], &args))
    };
    let sent = || -> Vec<String> {
        let mut all = seen.requests.lock().unwrap();
        all.drain(..)
            .map(|r| r.1)
            .filter(|p| p != "/v1/status")
            .collect()
    };
    for (args, path) in [
        (vec!["logs"], "/v1/apps/myapp/logs?lines=100"),
        (vec!["logs", "other"], "/v1/apps/other/logs?lines=100"),
        (vec!["rollback"], "/v1/apps/myapp/rollback"),
        (vec!["rollback", "other"], "/v1/apps/other/rollback"),
        (vec!["restart"], "/v1/apps/myapp/restart"),
        (
            vec!["restart", "--preview", "pr-4"],
            "/v1/apps/myapp--pr-4/restart",
        ),
    ] {
        let r = run(true, args.clone()).await.unwrap();
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.stdout, r.stderr);
        assert_eq!(sent(), [path], "{args:?}");
    }
    for command in ["logs", "rollback", "restart"] {
        let r = run(false, vec![command]).await.unwrap();
        assert_eq!(r.code, 2, "{command}: {}", r.stderr);
        assert!(
            r.stderr.contains(&format!("crabploy {command} <app>")),
            "{}",
            r.stderr
        );
        assert!(sent().is_empty(), "{command} sent something");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_errors_are_exit_2_and_json_when_asked() {
    let dir = workdir("usage");
    std::fs::remove_file(dir.join("crabploy.toml")).unwrap();
    let r =
        tokio::task::spawn_blocking(move || crabploy(None, "k", &dir, &[], &["deploy", "--json"]))
            .await
            .unwrap();
    assert_eq!(r.code, 2);
    golden("usage_missing_file.json", &r.stdout);

    let dir = workdir("usage2");
    let r =
        tokio::task::spawn_blocking(move || crabploy(None, "", &dir, &[], &["status", "--json"]))
            .await
            .unwrap();
    assert_eq!(r.code, 3, "not logged in is exit 3: {}", r.stdout);
    golden("not_logged_in.json", &r.stdout);

    let dir = workdir("usage3");
    let r = tokio::task::spawn_blocking(move || crabploy(None, "k", &dir, &[], &["frobnicate"]))
        .await
        .unwrap();
    assert_eq!(r.code, 2);
}

// S1.11 / ADR 0033: the .env.schema is the allowlist of names; a plain shell variable is sent
// only when named (`forward`, `--env KEY`); nothing else from the environment leaves.
/// What `init` writes is what `deploy` reads: no server is involved in either, and a second run
/// leaves the first file as it was.
#[test]
fn init_writes_a_file_that_deploy_accepts_and_never_replaces_one() {
    let dir = workdir("init").join("My Shop");
    std::fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| crabploy(None, "", &dir, &[], args);

    // nothing to build and no image: the two ways on, and no file
    let r = run(&["init"]);
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert!(r.stderr.contains("crabploy init --image"), "{}", r.stderr);
    assert!(!dir.join("crabploy.toml").exists());

    std::fs::write(dir.join("Dockerfile"), "FROM scratch\nEXPOSE 8080\n").unwrap();
    let r = run(&["init"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let written = std::fs::read_to_string(dir.join("crabploy.toml")).unwrap();
    assert!(r.stdout.contains(&written), "{}", r.stdout);
    let file: toml::Table = written.parse().unwrap();
    assert_eq!(file["name"].as_str(), Some("my-shop"));
    assert_eq!(file["build"].as_str(), Some("."));
    assert_eq!(file["domain"].as_str(), Some("auto"));
    assert_eq!(file["port"].as_integer(), Some(8080));
    let r = run(&["deploy", "--dry-run"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);

    let r = run(&["init", "--name", "other"]);
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert_eq!(
        std::fs::read_to_string(dir.join("crabploy.toml")).unwrap(),
        written
    );

    // everything said on the command line
    std::fs::remove_file(dir.join("crabploy.toml")).unwrap();
    let r = run(&[
        "init",
        "--name",
        "web",
        "--image",
        "ghcr.io/x/web",
        "--domain",
        "web.example.com",
        "--port",
        "80",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert_eq!(json_of(&r)["image"], "ghcr.io/x/web");
    let r = run(&["deploy", "--dry-run"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_schema_keys_and_named_shell_variables_are_sent() {
    let (addr, seen) = mock(fixed(200, OK_STREAM)).await;
    let dir = workdir("env");
    std::fs::write(
        dir.join(".env.schema"),
        "# @required\nFROM_SCHEMA=\nOPTIONAL_UNSET=\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("crabploy.toml"),
        "name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"\nforward = [\"EXPLICIT\"]\n",
    )
    .unwrap();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(addr),
            "k",
            &dir,
            &[
                ("EXPLICIT", "two words"),
                ("FROM_SCHEMA", "1"),
                ("ON_THE_COMMAND_LINE", "named with --env"),
                ("UNLISTED_SECRET", "must-not-leave-the-laptop"),
            ],
            &["deploy", "--json", "--env", "ON_THE_COMMAND_LINE"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    let body = seen.requests.lock().unwrap()[0].3.clone();
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    let env: BTreeMap<String, String> = serde_json::from_value(sent["env"].clone()).unwrap();
    assert_eq!(
        env.keys().collect::<Vec<_>>(),
        ["EXPLICIT", "FROM_SCHEMA", "ON_THE_COMMAND_LINE"]
    );
    assert_eq!(env["EXPLICIT"], "two words");
    assert_eq!(env["ON_THE_COMMAND_LINE"], "named with --env");
    assert!(!body.contains("must-not-leave-the-laptop") && !body.contains("PATH"));
    // the schema's required names go along as names (varlock: required unless it says
    // otherwise), set or not: the server tells which have no value
    assert_eq!(
        sent["app"]["required_env"],
        serde_json::json!(["FROM_SCHEMA", "OPTIONAL_UNSET"])
    );

    // a forwarded name that is not set is an error, before anything is sent
    let (addr2, seen2) = mock(fixed(200, OK_STREAM)).await;
    let dir = workdir("env2");
    std::fs::write(
        dir.join("crabploy.toml"),
        "name = \"myapp\"\nimage = \"i\"\ndomain = \"a.b\"\nforward = [\"NEEDED\"]\n",
    )
    .unwrap();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr2), "k", &dir, &[], &["deploy", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 2);
    assert!(r.stdout.contains("NEEDED"), "{}", r.stdout);
    // the only thing it may do is ask which names the server holds (a read); no deploy goes out
    assert!(
        seen2
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.0 == "GET" && r.1.ends_with("/envs")),
        "nothing may be deployed when a required variable is missing"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn how_an_image_reaches_the_server_follows_the_keys_then_the_flag_then_the_environment() {
    // (keys in crabploy.toml, CRABPLOY_BUILD, extra arguments, build_mode or None for refused)
    type Case<'a> = (&'a str, Option<&'a str>, &'a [&'a str], Option<&'a str>);
    let cases: [Case; 10] = [
        (
            "image = \"ghcr.io/x/a:1\"\n",
            Some("local"),
            &[],
            Some("pull"),
        ),
        ("build = \".\"\n", None, &[], Some("server")),
        ("build = \".\"\n", Some("local"), &[], Some("local-upload")),
        (
            "build = \".\"\n",
            Some("local"),
            &["--build", "server"],
            Some("server"),
        ),
        (
            "build = \".\"\n",
            None,
            &["--local-build"],
            Some("local-upload"),
        ),
        // deprecated, still honoured; the flag and the environment win over it
        (
            "build = \".\"\nbuild_where = \"local\"\n",
            None,
            &[],
            Some("local-upload"),
        ),
        (
            "build = \".\"\nbuild_where = \"local\"\n",
            Some("server"),
            &[],
            Some("server"),
        ),
        (
            "build = \".\"\nimage = \"ghcr.io/x/a\"\n",
            None,
            &[],
            Some("local-push-registry"),
        ),
        (
            "build = \".\"\nimage = \"ghcr.io/x/a\"\n",
            None,
            &["--build", "local"],
            Some("local-push-registry"),
        ),
        (
            "build = \".\"\nimage = \"ghcr.io/x/a\"\n",
            None,
            &["--build", "server"],
            None,
        ),
    ];
    for (keys, env, extra, want) in cases {
        let dir = workdir("build-mode");
        std::fs::write(dir.join("Dockerfile"), "FROM scratch\n").unwrap();
        std::fs::write(
            dir.join("crabploy.toml"),
            format!("name = \"myapp\"\n{keys}domain = \"myapp.example.com\"\n"),
        )
        .unwrap();
        let mut args = vec!["deploy", "--dry-run", "--json"];
        args.extend_from_slice(extra);
        let envs: Vec<(&str, &str)> = env.map(|e| ("CRABPLOY_BUILD", e)).into_iter().collect();
        let r = tokio::task::spawn_blocking(move || crabploy(None, "", &dir, &envs, &args))
            .await
            .unwrap();
        let case = format!("{keys:?} {env:?} {extra:?}");
        match want {
            Some(mode) => {
                assert_eq!(r.code, 0, "{case}: {}", r.stderr);
                assert_eq!(json_of(&r)["build_mode"], mode, "{case}");
            }
            None => {
                assert_eq!(r.code, 2, "{case}: refused");
                assert!(
                    r.stdout.contains("cannot be built on the server"),
                    "{case}: {}",
                    r.stdout
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_and_image_deploy_asks_the_server_to_pull_the_pushed_tag() {
    let dir = workdir("push-plan");
    std::fs::write(dir.join("Dockerfile.prod"), "FROM scratch\n").unwrap();
    std::fs::write(
        dir.join("crabploy.toml"),
        "name = \"myapp\"\nbuild = \"Dockerfile.prod\"\nimage = \"ghcr.io/x/myapp:main\"\ndomain = \"myapp.example.com\"\n",
    )
    .unwrap();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(None, "", &dir, &[], &["deploy", "--dry-run", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = json_of(&r);
    let tag = v["tag"].as_str().unwrap();
    assert!(
        tag.starts_with("main-") && tag.len() > 5,
        "the written tag, then an id: {tag}"
    );
    assert_eq!(
        v["app"]["image"], "ghcr.io/x/myapp",
        "the server pulls the pushed name"
    );
    assert!(
        v["app"].get("build").is_none(),
        "nothing is built on the server: {v}"
    );
    assert_eq!(v["build"]["dockerfile"], "Dockerfile.prod");
    assert_eq!(v["build"]["push_to"], format!("ghcr.io/x/myapp:{tag}"));
    assert_eq!(
        v["mode_line"],
        format!("▸ Build: on this machine → push to ghcr.io/x/myapp:{tag} → the server pulls it")
    );
    assert_eq!(
        v["steps"],
        serde_json::json!(["build", "push", "pull", "start", "health", "swap"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deprecated_keys_warn_with_their_replacement_and_still_deploy() {
    let (addr, seen) = mock(fixed(200, OK_STREAM)).await;
    let dir = workdir("deprecated");
    let toml = "name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\nports = [\"7777:7777/udp\"]\nenv = [\"OLD_STYLE\"]\n";
    std::fs::write(dir.join("crabploy.toml"), toml).unwrap();
    let d = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "k", &d, &[("OLD_STYLE", "v")], &["deploy"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr.contains("write `publish = [\"7777:7777/udp\"]`"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("write `forward = [\"OLD_STYLE\"]`"),
        "{}",
        r.stderr
    );
    let (env, body) = sent_env(&seen);
    assert_eq!(env["OLD_STYLE"], "v", "the old list still forwards");
    assert!(
        body.contains("7777:7777/udp"),
        "the old ports still publish: {body}"
    );

    // `config check` says the same without a server, and is quiet about a clean file
    let d = dir.clone();
    let r = tokio::task::spawn_blocking(move || cli(&d, &[], &["config", "check"]))
        .await
        .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("2 deprecated keys"), "{}", r.stdout);
    assert!(r.stdout.contains("write `publish"), "{}", r.stdout);
    std::fs::write(
        dir.join("crabploy.toml"),
        "name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\npublish = [\"7777:7777/udp\"]\n",
    )
    .unwrap();
    let r = tokio::task::spawn_blocking(move || cli(&dir, &[], &["config", "check"]))
        .await
        .unwrap();
    assert!(r.stdout.contains("nothing deprecated"), "{}", r.stdout);
    assert!(!r.stdout.contains("warning"), "{}", r.stdout);
}

/// A folder with `.env`, `.env.production`, `.env.preview` and `extra.env`, each giving `DB` its
/// own value, and a crabploy.toml that lists no names: the files say what is sent.
fn env_files_dir(name: &str) -> PathBuf {
    let dir = workdir(name);
    std::fs::write(
        dir.join("crabploy.toml"),
        "name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"\n",
    )
    .unwrap();
    for (file, text) in [
        (".env", "DB=base\nSHARED=shared\n"),
        (".env.production", "DB=prod-file\n"),
        (".env.preview", "DB=preview-file\n"),
        ("extra.env", "DB=extra-file\n"),
    ] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn sent_env(seen: &Seen) -> (BTreeMap<String, String>, String) {
    let reqs = seen.requests.lock().unwrap();
    let body = reqs
        .iter()
        .find(|r| r.0 == "POST")
        .expect("a deploy was sent")
        .3
        .clone();
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    (serde_json::from_value(sent["env"].clone()).unwrap(), body)
}

#[tokio::test(flavor = "multi_thread")]
async fn each_kind_of_deploy_takes_its_values_from_the_right_env_file() {
    // (arguments, process environment, the DB value the deploy must send); a shell variable no
    // file or `forward` names never leaves
    const SHELL: (&str, &str) = ("ONLY_IN_THE_SHELL", "stays-on-the-laptop");
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], &'a str);
    let cases: [Case; 4] = [
        (&["deploy", "--json"], &[SHELL], "prod-file"),
        (
            &["deploy", "--json", "--preview", "pr-1"],
            &[SHELL],
            "preview-file",
        ),
        (
            &["deploy", "--json", "--env-file", "extra.env"],
            &[SHELL],
            "extra-file",
        ),
        (
            &["deploy", "--json"],
            &[("DB", "from-shell"), SHELL],
            "from-shell",
        ),
    ];
    for (args, envs, want) in cases {
        let (addr, seen) = mock(fixed(200, OK_STREAM)).await;
        let dir = env_files_dir("envfiles");
        let r = tokio::task::spawn_blocking(move || crabploy(Some(addr), "k", &dir, envs, args))
            .await
            .unwrap();
        assert_eq!(r.code, 0, "{args:?}: {}", r.stderr);
        let (env, body) = sent_env(&seen);
        assert_eq!(env["DB"], want, "{args:?}");
        assert_eq!(
            env["SHARED"], "shared",
            "{args:?}: the shared .env still applies"
        );
        assert!(
            !body.contains("stays-on-the-laptop"),
            "{args:?}: a shell variable nothing names is not sent"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dry_run_names_the_env_files_it_read_but_shows_no_values() {
    let dir = env_files_dir("envfiles-dry");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            None,
            "",
            &dir,
            &[],
            &["deploy", "--dry-run", "--json", "--preview", "pr-1"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = json_of(&r);
    assert_eq!(v["env_files"], serde_json::json!([".env", ".env.preview"]));
    assert_eq!(v["env_names"], serde_json::json!(["DB", "SHARED"]));
    assert_eq!(
        v["env_sources"],
        serde_json::json!([".env", ".env.preview"])
    );
    // the human form: the mode line, the steps, the names and where they came from
    let dir = env_files_dir("envfiles-dry-human");
    let human = tokio::task::spawn_blocking(move || {
        crabploy(
            None,
            "",
            &dir,
            &[],
            &["deploy", "--dry-run", "--preview", "pr-1"],
        )
    })
    .await
    .unwrap();
    assert_eq!(human.code, 0, "{}", human.stderr);
    // a person reads the summary, not the machine form (that is `--json`)
    assert!(human.stdout.trim().is_empty(), "{}", human.stdout);
    assert!(
        human.stderr.contains("Nothing was sent."),
        "{}",
        human.stderr
    );
    assert!(
        human.stderr.contains("▸ Image: pull ghcr.io/x/myapp:latest from the registry\n  steps: pull → start → health → swap\n  env: DB, SHARED (from .env, .env.preview)"),
        "{}",
        human.stderr
    );
    for value in ["base", "shared", "preview-file", "prod-file"] {
        assert!(
            !r.stdout.contains(value)
                && !human.stdout.contains(value)
                && !human.stderr.contains(value),
            "a value leaked into --dry-run: {value}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_varlock_function_in_an_env_file_is_never_sent_as_a_value() {
    let make = |name: &str| {
        let dir = env_files_dir(name);
        std::fs::write(
            dir.join(".env.schema"),
            "# @currentEnv=$APP_ENV\n# ---\nDB=\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".env.production"),
            "DB=op(op://app-production/db/url)\n",
        )
        .unwrap();
        dir
    };
    // run without varlock: the raw reference would be sent, so the deploy stops first
    let (addr, seen) = mock(fixed(200, OK_STREAM)).await;
    let dir = make("varlock-raw");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(Some(addr), "k", &dir, &[], &["deploy", "--json"])
    })
    .await
    .unwrap();
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert!(r.stdout.contains("DB (in .env.production)"), "{}", r.stdout);
    assert!(r.stdout.contains("varlock run"), "{}", r.stdout);
    assert!(
        !r.stdout.contains("op://"),
        "the reference itself is not echoed"
    );
    assert!(
        seen.requests.lock().unwrap().iter().all(|r| r.0 != "POST"),
        "nothing was deployed"
    );

    // through varlock the resolved value is in the environment and wins over the file
    let (addr, seen) = mock(fixed(200, OK_STREAM)).await;
    let dir = make("varlock-resolved");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(addr),
            "k",
            &dir,
            &[("DB", "postgres://resolved")],
            &["deploy", "--json"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(sent_env(&seen).0["DB"], "postgres://resolved");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_checks_the_key_then_saves_the_profile_and_the_profile_commands_work() {
    let (addr, _) = mock(Arc::new(|_, path| {
        if path == "/v1/whoami" {
            (
                200,
                "{\"ok\":true,\"user\":\"carlo@example.com\",\"role\":\"admin\",\"kind\":\"api_key\",\"token_id\":\"t_1\"}".into(),
            )
        } else {
            (200, "{\"apps\":[]}".into())
        }
    }))
    .await;
    let dir = workdir("login");
    let url = format!("http://{addr}");
    let (d1, u1) = (dir.clone(), url.clone());
    let r = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_crabploy"))
            .current_dir(&d1)
            .env_clear()
            .env("CRABPLOY_CONFIG_DIR", d1.join("cfg"))
            .args([
                "login", &u1, "--name", "prod", "--token", "cb_saved", "--json",
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let cfg_text = std::fs::read_to_string(dir.join("cfg/config.toml")).unwrap();
    assert!(cfg_text.contains("current = \"prod\"") && !cfg_text.contains("cb_saved"));
    assert!(std::fs::read_to_string(dir.join("cfg/tokens.toml"))
        .unwrap()
        .contains("cb_saved"));

    // later commands work with no env at all
    let d2 = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_crabploy"))
            .current_dir(&d2)
            .env_clear()
            .env("CRABPLOY_CONFIG_DIR", d2.join("cfg"))
            .args(["status", "--json"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(r.status.success());
    assert!(String::from_utf8_lossy(&r.stdout).contains("\"server\":\"prod\""));

    // a wrong key is rejected and nothing is saved
    let (bad, _) = mock(fixed(401, "{\"ok\":false,\"error\":{\"code\":\"unauthorized\",\"message\":\"missing or invalid token\"}}")).await;
    let dir2 = workdir("login2");
    let d3 = dir2.clone();
    let r = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_crabploy"))
            .current_dir(&d3)
            .env_clear()
            .env("CRABPLOY_CONFIG_DIR", d3.join("cfg"))
            .args(["login", &format!("http://{bad}"), "--token", "cb_wrong"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(r.status.code(), Some(3));
    assert!(
        !dir2.join("cfg/config.toml").exists(),
        "a failed login must not save anything"
    );

    // the profile list, under both its names, and the old command name still works
    for args in [
        vec!["profiles", "--json"],
        vec!["servers", "--json"],
        vec!["context", "ls", "--json"],
    ] {
        let d4 = dir.clone();
        let a2 = args.clone();
        let r = tokio::task::spawn_blocking(move || {
            Command::new(env!("CARGO_BIN_EXE_crabploy"))
                .env_clear()
                .env("CRABPLOY_CONFIG_DIR", d4.join("cfg"))
                .args(a2)
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(
            (
                v["current"].as_str(),
                v["profiles"][0]["name"].as_str(),
                v["profiles"][0]["user"].as_str(),
                v["profiles"][0]["role"].as_str()
            ),
            (
                Some("prod"),
                Some("prod"),
                Some("carlo@example.com"),
                Some("admin")
            ),
            "{args:?}: {v}"
        );
    }
    // the profile list holds no secret
    assert!(!std::fs::read_to_string(dir.join("cfg/config.toml"))
        .unwrap()
        .contains("cb_saved"));
}

/// A mock server that answers `whoami` as `user` and everything else with a good deploy.
async fn named_server(user: &str, role: &str) -> (SocketAddr, Seen) {
    let who = format!(
        "{{\"ok\":true,\"user\":\"{user}\",\"role\":\"{role}\",\"kind\":\"api_key\",\"token_id\":\"t_1\"}}"
    );
    mock(Arc::new(move |_, path| {
        if path == "/v1/whoami" {
            (200, who.clone())
        } else if path == "/v1/logout" {
            (200, "{\"ok\":true}".into())
        } else {
            (200, OK_STREAM.into())
        }
    }))
    .await
}

fn cli(dir: &std::path::Path, envs: &[(&str, &str)], args: &[&str]) -> Run {
    run_with(dir, envs, "", args)
}

fn json_of(r: &Run) -> serde_json::Value {
    serde_json::from_str(r.stdout.lines().last().unwrap_or("{}"))
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.stdout))
}

#[tokio::test(flavor = "multi_thread")]
async fn several_servers_are_remembered_switched_and_chosen_per_command() {
    let (a, seen_a) = named_server("alice", "admin").await;
    let (b, seen_b) = named_server("bob", "member").await;
    let dir = workdir("profiles");
    let (url_a, url_b) = (format!("http://{a}"), format!("http://{b}"));
    let (name_a, host_b) = (
        format!("127.0.0.1:{}", a.port()),
        format!("127.0.0.1:{}", b.port()),
    );
    let (d, name_a1) = (dir.clone(), name_a.clone());
    tokio::task::spawn_blocking(move || {
        // logging in IS adding the server: two logins, two profiles; the default name is the host
        let r = cli(&d, &[], &["login", &url_a, "--token", "ka", "--json"]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(json_of(&r)["profile"], name_a1.as_str());
        let r = cli(
            &d,
            &[],
            &[
                "login", &url_b, "--token", "kb", "--name", "second", "--json",
            ],
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(json_of(&r)["profile"], "second");

        // the last login is current; the list shows host, user, role and which is current
        let v = json_of(&cli(&d, &[], &["profiles", "--json"]));
        assert_eq!(v["current"], "second");
        let list = v["profiles"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        let get = |n: &str| list.iter().find(|p| p["name"] == n).unwrap().clone();
        assert_eq!(
            (
                get("second")["user"].as_str(),
                get("second")["role"].as_str(),
                get("second")["current"].as_bool()
            ),
            (Some("bob"), Some("developer"), Some(true))
        );
        assert_eq!(
            (
                get(&name_a1)["user"].as_str(),
                get(&name_a1)["current"].as_bool()
            ),
            (Some("alice"), Some(false))
        );

        // no flag: the current profile. A flag or the environment picks another for one command
        let who = |envs: &[(&str, &str)], args: &[&str]| -> String {
            let mut a = vec!["whoami", "--json"];
            a.extend_from_slice(args);
            let r = cli(&d, envs, &a);
            assert_eq!(r.code, 0, "{args:?} {envs:?}: {}{}", r.stdout, r.stderr);
            json_of(&r)["user"].as_str().unwrap().to_owned()
        };
        assert_eq!(who(&[], &[]), "bob");
        assert_eq!(who(&[], &["--profile", &name_a1]), "alice");
        assert_eq!(
            who(&[], &["--context", &name_a1]),
            "alice",
            "the old flag still works"
        );
        assert_eq!(
            who(&[], &["--server", &name_a1]),
            "alice",
            "a host picks the profile of that server"
        );
        assert_eq!(who(&[("CRABPLOY_PROFILE", &name_a1)], &[]), "alice");
        assert_eq!(
            who(&[("CRABPLOY_CONTEXT", &name_a1)], &[]),
            "alice",
            "the old variable still works"
        );
        assert_eq!(who(&[("CRABPLOY_SERVER", &name_a1)], &[]), "alice");
        assert_eq!(
            who(&[("CRABPLOY_SERVER", &name_a1)], &["--profile", "second"]),
            "bob",
            "a flag beats the environment"
        );

        // a host with no profile says how to log in; CI may bring a token instead
        let r = cli(
            &d,
            &[],
            &["whoami", "--server", "new.example.com", "--json"],
        );
        assert_eq!(r.code, 3, "{}", r.stdout);
        assert!(
            r.stdout.contains("crabploy login new.example.com"),
            "{}",
            r.stdout
        );
        let r = cli(&d, &[], &["whoami", "--profile", "nope", "--json"]);
        assert_eq!(r.code, 3);
        assert!(r.stdout.contains("crabploy profiles"), "{}", r.stdout);

        // `use` switches the current profile (and the old spelling still works)
        let r = cli(&d, &[], &["use", &name_a1, "--json"]);
        assert_eq!(r.code, 0);
        assert_eq!(who(&[], &[]), "alice");
        assert_eq!(cli(&d, &[], &["context", "use", "second"]).code, 0);
        assert_eq!(who(&[], &[]), "bob");
        assert_eq!(cli(&d, &[], &["use", "nope"]).code, 2);
        // a name already used for another server is not overwritten by accident
        let r = cli(
            &d,
            &[],
            &[
                "login",
                &format!("http://{}", host_b.replace(&b.port().to_string(), "1")),
                "--token",
                "kx",
                "--name",
                "second",
                "--json",
            ],
        );
        assert_ne!(r.code, 0);
    })
    .await
    .unwrap();

    // a deploy goes to the server the app file names, or the one a flag names, else the current one
    let (name_a2, d) = (name_a.clone(), dir.clone());
    tokio::task::spawn_blocking(move || {
        let count = |s: &Seen| s.requests.lock().unwrap().iter().filter(|r| r.1 == "/v1/apps/myapp/deploys").count();
        assert_eq!((count(&seen_a), count(&seen_b)), (0, 0));
        let r = cli(&d, &[], &["deploy", "--json"]); // current profile is "second" = server B
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        assert_eq!((count(&seen_a), count(&seen_b)), (0, 1));
        let r = cli(&d, &[], &["deploy", "--server", &name_a2, "--json"]);
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        assert_eq!((count(&seen_a), count(&seen_b)), (1, 1));
        // the credentials of each server went to that server only
        assert!(seen_a.requests.lock().unwrap().iter().all(|r| r.2 == "Bearer ka"));
        assert!(seen_b.requests.lock().unwrap().iter().all(|r| r.2 == "Bearer kb"));
        // crabploy.toml names a profile, then a host
        let file = |server: &str| std::fs::write(d.join("crabploy.toml"), format!("name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"\nserver = \"{server}\"\n")).unwrap();
        file(&name_a2);
        assert_eq!(cli(&d, &[], &["deploy", "--json"]).code, 0);
        assert_eq!((count(&seen_a), count(&seen_b)), (2, 1), "the app file named server A by its host");
        file("second");
        assert_eq!(cli(&d, &[], &["deploy", "--json"]).code, 0);
        assert_eq!((count(&seen_a), count(&seen_b)), (2, 2), "and server B by its profile name");
        // a command that takes the app from the file takes the server from it too, not the
        // current one; with a name on the command line the file does not matter
        assert_eq!(cli(&d, &[], &["use", &name_a2]).code, 0);
        let rolled = |s: &Seen| s.requests.lock().unwrap().iter().filter(|r| r.1 == "/v1/apps/myapp/rollback").count();
        cli(&d, &[], &["rollback"]);
        assert_eq!((rolled(&seen_a), rolled(&seen_b)), (0, 1), "the file's server");
        cli(&d, &[], &["rollback", "myapp"]);
        assert_eq!((rolled(&seen_a), rolled(&seen_b)), (1, 1), "the current server");
        assert_eq!(cli(&d, &[], &["use", "second"]).code, 0);
        // a flag beats the app file
        assert_eq!(cli(&d, &[], &["deploy", "--server", &name_a2, "--json"]).code, 0);
        assert_eq!((count(&seen_a), count(&seen_b)), (3, 2));
        // an app file naming a server we hold no profile for says so and shows the command
        file("other.example.com");
        let r = cli(&d, &[], &["deploy", "--json"]);
        assert_eq!(r.code, 3, "{}", r.stdout);
        assert!(r.stdout.contains("crabploy.toml names the server other.example.com"), "{}", r.stdout);
        assert!(r.stdout.contains("crabploy login other.example.com"), "{}", r.stdout);
        assert_eq!((count(&seen_a), count(&seen_b)), (3, 2), "nothing was sent anywhere");
    })
    .await
    .unwrap();

    // logout removes one profile; with exactly one left it becomes current
    let d = dir.clone();
    tokio::task::spawn_blocking(move || {
        let r = cli(&d, &[], &["logout", "second", "--json"]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        let v = json_of(&r);
        assert_eq!(
            (v["profile"].as_str(), v["revoked_on_server"].as_bool()),
            (Some("second"), Some(true))
        );
        let v = json_of(&cli(&d, &[], &["profiles", "--json"]));
        assert_eq!(v["profiles"].as_array().unwrap().len(), 1);
        assert_eq!(
            v["current"].as_str(),
            Some(name_a.as_str()),
            "the only one left is current"
        );
        let tokens = std::fs::read_to_string(d.join("cfg/tokens.toml")).unwrap();
        assert!(!tokens.contains("kb") && tokens.contains("ka"), "{tokens}");
        // logging out of the last one leaves none
        assert_eq!(cli(&d, &[], &["logout", "--json"]).code, 0);
        let v = json_of(&cli(&d, &[], &["profiles", "--json"]));
        assert_eq!(
            (
                v["profiles"].as_array().unwrap().len(),
                v["current"].is_null()
            ),
            (0, true)
        );
        assert_eq!(cli(&d, &[], &["whoami", "--json"]).code, 3);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_config_from_an_earlier_version_keeps_its_logins() {
    let (a, _) = named_server("alice", "admin").await;
    let dir = workdir("migrate");
    std::fs::create_dir_all(dir.join("cfg")).unwrap();
    std::fs::write(
        dir.join("cfg/config.toml"),
        format!("current = \"old\"\n\n[contexts.old]\nserver = \"http://{a}\"\n"),
    )
    .unwrap();
    std::fs::write(dir.join("cfg/tokens.toml"), "[tokens]\nold = \"ktoken\"\n").unwrap();
    let d = dir.clone();
    tokio::task::spawn_blocking(move || {
        let r = cli(&d, &[], &["whoami", "--json"]);
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        assert_eq!(json_of(&r)["profile"], "old");
        let v = json_of(&cli(&d, &[], &["profiles", "--json"]));
        assert_eq!(v["profiles"][0]["name"], "old");
        let text = std::fs::read_to_string(d.join("cfg/config.toml")).unwrap();
        assert!(
            text.contains("[profiles.old]") && !text.contains("contexts"),
            "{text}"
        );
    })
    .await
    .unwrap();
}

// ---- slice 2: accounts, keys, audit ----------------------------------------------------------

const WHOAMI: &str = "{\"ok\":true,\"user\":\"carlo@example.com\",\"email\":\"carlo@example.com\",\"role\":\"admin\",\"kind\":\"session\",\"token_id\":\"t_ab12\",\"expires_at\":\"2027-01-16T03:48:19Z\"}";
const LOGIN_OK: &str = "{\"ok\":true,\"token\":\"cbs_secret_session_token\",\"user\":\"carlo@example.com\",\"role\":\"admin\",\"expires_at\":\"2027-01-16T03:48:19Z\",\"first_admin\":false}";

/// Run the CLI with the given environment and (optionally) lines on stdin.
pub(super) fn run_with(
    dir: &std::path::Path,
    envs: &[(&str, &str)],
    stdin: &str,
    args: &[&str],
) -> Run {
    use std::io::Write;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_crabploy"));
    cmd.current_dir(dir)
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("CRABPLOY_CONFIG_DIR", dir.join("cfg"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn password_login_sends_the_credentials_saves_the_token_and_never_prints_it() {
    let (addr, seen) = mock(fixed(200, LOGIN_OK)).await;
    let dir = workdir("pwlogin");
    let url = format!("http://{addr}");
    let d = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "correct horse battery\n",
            &[
                "login",
                &url,
                "--email",
                "carlo@example.com",
                "--password-stdin",
                "--name",
                "prod",
                "--json",
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden(
        "login_password.json",
        &r.stdout.replace(&format!("http://{addr}"), "http://SERVER"),
    );
    assert!(!r.stdout.contains("cbs_secret") && !r.stderr.contains("cbs_secret"));
    let tokens = std::fs::read_to_string(dir.join("cfg/tokens.toml")).unwrap();
    assert!(tokens.contains("cbs_secret_session_token"));
    let cfg_text = std::fs::read_to_string(dir.join("cfg/config.toml")).unwrap();
    assert!(!cfg_text.contains("cbs_secret"));
    let reqs = seen.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        (reqs[0].0.as_str(), reqs[0].1.as_str()),
        ("POST", "/v1/login")
    );
    let body: serde_json::Value = serde_json::from_str(&reqs[0].3).unwrap();
    assert_eq!(body["email"], "carlo@example.com");
    assert_eq!(body["password"], "correct horse battery");
    assert!(body.get("code").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_admin_logs_in_with_the_setup_code_and_the_code_is_sent() {
    let first = LOGIN_OK.replace("\"first_admin\":false", "\"first_admin\":true");
    let (addr, seen) = mock(fixed(200, &first)).await;
    let dir = workdir("firstadmin");
    let url = format!("http://{addr}");
    let d = dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "a long enough password\n",
            &[
                "login",
                &url,
                "--code",
                "ABCDE-23456",
                "--email",
                "carlo@example.com",
                "--password-stdin",
                "--json",
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("\"first_admin\":true"), "{}", r.stdout);
    let reqs = seen.requests.lock().unwrap().clone();
    let body: serde_json::Value = serde_json::from_str(&reqs[0].3).unwrap();
    assert_eq!(body["code"], "ABCDE-23456");
    // a weak first password never leaves the machine
    let (addr2, seen2) = mock(fixed(200, &first)).await;
    let url2 = format!("http://{addr2}");
    let d = workdir("firstadmin-weak");
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "short\n",
            &[
                "login",
                &url2,
                "--code",
                "ABCDE-23456",
                "--email",
                "carlo@example.com",
                "--password-stdin",
                "--json",
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert!(seen2.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_login_exits_3_saves_nothing_and_a_missing_password_is_a_usage_error() {
    let (addr, _) = mock(fixed(
        401,
        "{\"ok\":false,\"error\":{\"code\":\"unauthorized\",\"message\":\"wrong email or password\"}}",
    ))
    .await;
    let dir = workdir("badpw");
    let (d, url) = (dir.clone(), format!("http://{addr}"));
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "wrong password here\n",
            &[
                "login",
                &url,
                "-e",
                "carlo@example.com",
                "--password-stdin",
                "--json",
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 3);
    assert!(r.stdout.contains("wrong email or password"));
    assert!(!dir.join("cfg/config.toml").exists());

    // rate limited is also exit 3
    let (addr, _) = mock(fixed(
        429,
        "{\"ok\":false,\"error\":{\"code\":\"rate_limited\",\"message\":\"too many failed logins\"}}",
    ))
    .await;
    let (d, url) = (workdir("limited"), format!("http://{addr}"));
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "x\n",
            &[
                "login",
                &url,
                "-e",
                "carlo@example.com",
                "--password-stdin",
                "--json",
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 3);

    // no terminal, no password source: a clear usage error (exit 2) and no request
    let (addr, seen) = mock(fixed(200, LOGIN_OK)).await;
    let (d, url) = (workdir("nopw"), format!("http://{addr}"));
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "",
            &["login", &url, "-e", "carlo@example.com", "--json"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert!(seen.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn whoami_users_keys_and_audit_have_stable_json() {
    let handler: Handler = Arc::new(|m, path| {
        match (m, path) {
        ("GET", "/v1/whoami") => (200, WHOAMI.into()),
        ("GET", "/v1/users") => (200, "{\"ok\":true,\"users\":[{\"user\":\"carlo@example.com\",\"role\":\"admin\",\"created_at\":\"2026-12-18T01:00:00Z\",\"last_login\":\"2026-12-18T02:00:00Z\"},{\"user\":\"dev@example.com\",\"role\":\"member\",\"created_at\":\"2026-12-18T01:30:00Z\"}]}".into()),
        ("POST", "/v1/users") => (201, "{\"ok\":true,\"user\":\"dev@example.com\",\"password\":true}".into()),
        ("DELETE", "/v1/users/dev@example.com") => (200, "{\"ok\":true,\"sessions_ended\":2,\"keys_revoked\":0,\"keys_left\":1}".into()),
        ("GET", "/v1/sessions") => (200, "{\"ok\":true,\"sessions\":[{\"id\":\"t_ab12\",\"user\":\"carlo@example.com\",\"created_at\":\"2026-12-18T01:00:00Z\",\"last_used\":\"2026-12-18T02:00:00Z\",\"expires_at\":\"2027-01-17T02:00:00Z\",\"label\":\"laptop\",\"user_agent\":\"crabploy/0.0.1\",\"ip\":\"203.0.113.9\",\"current\":true,\"revoked\":false},{\"id\":\"t_cd34\",\"user\":\"dev@example.com\",\"created_at\":\"2026-12-17T01:00:00Z\",\"expires_at\":\"2027-01-16T01:00:00Z\",\"current\":false,\"revoked\":false}]}".into()),
        ("DELETE", "/v1/sessions/t_cd34") => (200, "{\"ok\":true}".into()),
        ("DELETE", "/v1/users/dev@example.com/sessions") => (200, "{\"ok\":true,\"revoked\":3}".into()),
        ("POST", "/v1/keys/t_9f8e7d6c5b/roll") => (201, "{\"ok\":true,\"id\":\"t_1a2b3c4d5e\",\"key\":\"cbk_rolled_secret\",\"label\":\"github-ci\",\"role\":\"member\",\"expires_at\":\"2027-03-18T00:00:00Z\",\"rolled_from\":\"t_9f8e7d6c5b\",\"old_revoked\":false,\"old_valid_until\":\"2026-12-18T01:10:00Z\"}".into()),
        ("POST", "/v1/keys/revoke") => (200, "{\"ok\":true,\"revoked\":2,\"ids\":[\"t_1\",\"t_2\"]}".into()),
        ("POST", "/v1/keys") => (201, "{\"ok\":true,\"id\":\"t_9f8e7d6c5b\",\"key\":\"cbk_new_key_secret\",\"label\":\"github-ci\",\"role\":\"member\",\"expires_at\":\"2027-03-18T00:00:00Z\"}".into()),
        ("GET", "/v1/keys") => (200, "{\"ok\":true,\"keys\":[{\"id\":\"t_9f8e7d6c5b\",\"label\":\"github-ci\",\"role\":\"member\",\"kind\":\"api_key\",\"owner\":\"carlo\",\"created_at\":\"2026-12-18T01:00:00Z\",\"revoked\":false}]}".into()),
        ("DELETE", "/v1/keys/t_9f8e7d6c5b") => (200, "{\"ok\":true}".into()),
        ("POST", "/v1/logout") => (200, "{\"ok\":true}".into()),
        (_, p) if p.starts_with("/v1/audit") => (200, "{\"ok\":true,\"entries\":[{\"id\":2,\"at\":\"2026-12-18T02:00:00Z\",\"actor\":\"dev@example.com\",\"action\":\"destroy\",\"target\":\"myapp\",\"result\":\"denied\",\"detail\":\"admin only\"},{\"id\":1,\"at\":\"2026-12-18T01:00:00Z\",\"actor\":\"-\",\"action\":\"login\",\"target\":\"carlo@example.com\",\"result\":\"failed\",\"detail\":\"wrong email or password\",\"ip\":\"203.0.113.9\"}]}".into()),
        _ => (404, "{\"ok\":false,\"error\":{\"code\":\"not_found\",\"message\":\"no such route\"}}".into()),
    }
    });
    let (addr, seen) = mock(handler).await;
    let dir = workdir("accounts");
    let run = |envs: Vec<(&'static str, String)>, args: Vec<&'static str>, stdin: &'static str| {
        let (d, url) = (dir.clone(), format!("http://{addr}"));
        async move {
            tokio::task::spawn_blocking(move || {
                let mut e: Vec<(&str, &str)> = vec![("CRABPLOY_TOKEN", "tok")];
                let owned: Vec<(String, String)> = envs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect();
                for (k, v) in &owned {
                    e.push((k.as_str(), v.as_str()));
                }
                e.push(("CRABPLOY_SERVER", url.as_str()));
                run_with(&d, &e, stdin, &args)
            })
            .await
            .unwrap()
        }
    };
    let r = run(vec![], vec!["whoami", "--json"], "").await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden(
        "whoami.json",
        &r.stdout.replace(&format!("http://{addr}"), "http://SERVER"),
    );

    let r = run(vec![], vec!["user", "ls", "--json"], "").await;
    assert_eq!(r.code, 0);
    golden("user_ls.json", &r.stdout);

    let r = run(
        vec![],
        vec![
            "key",
            "add",
            "--label",
            "github-ci",
            "--expires",
            "90d",
            "--json",
        ],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("key_add.json", &r.stdout);
    let sent: serde_json::Value = serde_json::from_str(
        &seen
            .requests
            .lock()
            .unwrap()
            .iter()
            .find(|x| x.1 == "/v1/keys" && x.0 == "POST")
            .unwrap()
            .3,
    )
    .unwrap();
    assert_eq!(sent["label"], "github-ci");
    assert_eq!(sent["role"], "developer");
    assert_eq!(sent["expires_in_days"], 90);
    // human output prints the key once with the warning
    let r = run(vec![], vec!["key", "add", "--label", "github-ci"], "").await;
    assert!(
        r.stdout.contains("cbk_new_key_secret") && r.stdout.contains("Shown once"),
        "{}",
        r.stdout
    );

    let r = run(vec![], vec!["key", "ls", "--json"], "").await;
    assert_eq!(r.code, 0);
    assert!(!r.stdout.contains("cbk_"), "listing never shows secrets");
    golden("key_ls.json", &r.stdout);
    assert_eq!(
        run(vec![], vec!["key", "revoke", "t_9f8e7d6c5b", "--json"], "")
            .await
            .code,
        0
    );

    let r = run(
        vec![],
        vec!["audit", "--since", "1d", "--limit", "10", "--json"],
        "",
    )
    .await;
    assert_eq!(r.code, 0);
    golden("audit.json", &r.stdout);
    assert!(seen
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|x| x.1 == "/v1/audit?limit=10&since=86400"));

    // user add: the password comes from the environment, a weak one never reaches the server
    let r = run(
        vec![("CRABPLOY_NEW_PASSWORD", "a long enough password".into())],
        vec!["user", "add", "dev@example.com", "--json"],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run(
        vec![("CRABPLOY_NEW_PASSWORD", "short".into())],
        vec!["user", "add", "dev2@example.com", "--json"],
        "",
    )
    .await;
    assert_eq!(r.code, 2);
    assert!(!seen
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|x| x.3.contains("dev2")));
    // removing needs --yes when there is no terminal
    assert_eq!(
        run(vec![], vec!["user", "rm", "dev@example.com", "--json"], "")
            .await
            .code,
        2
    );
    let r = run(
        vec![],
        vec!["user", "rm", "dev@example.com", "--yes", "--json"],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("user_rm.json", &r.stdout);

    // sessions and key rolls: stable JSON, and the exact requests that were sent
    let r = run(vec![], vec!["session", "ls", "--json"], "").await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("session_ls.json", &r.stdout);
    let r = run(vec![], vec!["session", "revoke", "t_cd34", "--json"], "").await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("session_revoke.json", &r.stdout);
    let r = run(
        vec![],
        vec![
            "session",
            "revoke",
            "--user",
            "dev@example.com",
            "--all",
            "--json",
        ],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("session_revoke_all.json", &r.stdout);
    // a bare id and --all together, or --user without --all, are usage errors that send nothing
    assert_eq!(
        run(vec![], vec!["session", "revoke", "--json"], "")
            .await
            .code,
        2
    );
    assert_eq!(
        run(
            vec![],
            vec!["session", "revoke", "--user", "dev@example.com", "--json"],
            ""
        )
        .await
        .code,
        2
    );
    let r = run(
        vec![],
        vec![
            "key",
            "roll",
            "t_9f8e7d6c5b",
            "--grace",
            "10m",
            "--expires",
            "90d",
            "--json",
        ],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("key_roll.json", &r.stdout);
    let sent: serde_json::Value = {
        let reqs = seen.requests.lock().unwrap();
        let (_, _, _, body) = reqs
            .iter()
            .rev()
            .find(|x| x.1 == "/v1/keys/t_9f8e7d6c5b/roll")
            .unwrap();
        serde_json::from_str(body).unwrap()
    };
    assert_eq!(
        sent,
        serde_json::json!({"grace_secs": 600, "expires_in_days": 90})
    );
    let r = run(
        vec![],
        vec!["key", "roll", "t_9f8e7d6c5b", "--grace", "31d", "--json"],
        "",
    )
    .await;
    assert_eq!(
        r.code, 2,
        "a grace period over 30 days is refused before anything is sent"
    );
    let r = run(
        vec![],
        vec!["key", "revoke", "--label", "github-ci", "--yes", "--json"],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    golden("key_revoke_many.json", &r.stdout);
    // bulk revoke without --yes in a script is refused; no filter at all is a usage error
    assert_eq!(
        run(vec![], vec!["key", "revoke", "--label", "x", "--json"], "")
            .await
            .code,
        2
    );
    assert_eq!(
        run(vec![], vec!["key", "revoke", "--json"], "").await.code,
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn logout_revokes_on_the_server_and_forgets_the_token_here() {
    let (addr, seen) = mock(Arc::new(|_, path| {
        if path == "/v1/whoami" {
            (200, WHOAMI.into())
        } else {
            (200, "{\"ok\":true}".into())
        }
    }))
    .await;
    let dir = workdir("logout");
    let url = format!("http://{addr}");
    let d = dir.clone();
    let u = url.clone();
    let r = tokio::task::spawn_blocking(move || {
        run_with(
            &d,
            &[],
            "",
            &[
                "login",
                &u,
                "--token",
                "cbk_ci_key",
                "--name",
                "prod",
                "--json",
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(std::fs::read_to_string(dir.join("cfg/tokens.toml"))
        .unwrap()
        .contains("cbk_ci_key"));
    let d = dir.clone();
    let r = tokio::task::spawn_blocking(move || run_with(&d, &[], "", &["logout", "--json"]))
        .await
        .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("\"revoked_on_server\":true"),
        "{}",
        r.stdout
    );
    assert!(!std::fs::read_to_string(dir.join("cfg/tokens.toml"))
        .unwrap()
        .contains("cbk_ci_key"));
    assert!(seen
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|x| x.0 == "POST" && x.1 == "/v1/logout"));
    // after logout, commands say you are not logged in (exit 3)
    let d = dir.clone();
    let r = tokio::task::spawn_blocking(move || run_with(&d, &[], "", &["status", "--json"]))
        .await
        .unwrap();
    assert_eq!(r.code, 3);
}

// ADR 0036: `crabploy version` shows both sides, says which one to update when their minor
// versions differ, and still works with a server from before the version endpoint.
#[tokio::test(flavor = "multi_thread")]
async fn version_shows_both_sides_and_warns_which_to_update_when_minor_versions_differ() {
    let this = env!("CARGO_PKG_VERSION");
    let (newer, _) = mock(Arc::new(|_, path| match path {
        "/v1/server/version" => (
            200,
            serde_json::json!({
                "ok": true, "version": "0.99.0", "schema": 20, "update_available": false,
                "github_token": false, "upgrade_service": true,
            })
            .to_string(),
        ),
        "/repos/Blankeos/crabploy/releases/latest" => {
            (200, "{\"tag_name\":\"v0.99.0\",\"assets\":[]}".into())
        }
        _ => (404, "{}".into()),
    }))
    .await;
    let dir = workdir("version");
    let api = format!("http://{newer}");
    let d = dir.clone();
    let api1 = api.clone();
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(newer),
            "k",
            &d,
            &[("CRABPLOY_API_URL", api1.as_str())],
            &["version"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("0.99.0 available: crabploy upgrade"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("crabployd 0.99.0"), "{}", r.stdout);
    assert!(
        r.stderr.contains("warning:") && r.stderr.contains("`crabploy upgrade`"),
        "{}",
        r.stderr
    );
    let d = dir.clone();
    let api2 = api.clone();
    let j = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(newer),
            "k",
            &d,
            &[("CRABPLOY_API_URL", api2.as_str())],
            &["version", "--json"],
        )
    })
    .await
    .unwrap();
    let v = json_of(&j);
    assert_eq!(
        (
            v["compatible"].as_bool(),
            v["client"]["update_available"].as_bool()
        ),
        (Some(false), Some(true))
    );

    // a server from before /v1/server/version: its health answer gives the version
    let (older, _) = mock(Arc::new(move |_, path| match path {
        "/v1/health" => (200, format!("{{\"ok\":true,\"version\":\"{this}\"}}")),
        _ => (
            404,
            "{\"ok\":false,\"error\":{\"code\":\"not_found\",\"message\":\"no such route\"}}"
                .into(),
        ),
    }))
    .await;
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(older),
            "k",
            &dir,
            &[("CRABPLOY_API_URL", api.as_str())],
            &["version", "--json"],
        )
    })
    .await
    .unwrap();
    let v = json_of(&r);
    assert_eq!(v["server"]["version"], this, "{}", r.stdout);
    assert_eq!(v["compatible"], true);
}

// ADR 0036: `crabploy server upgrade` asks, then follows the upgrade through the server's
// restart (a moment without an answer) to its outcome; a rollback exits 4 like a rejected deploy.
#[tokio::test(flavor = "multi_thread")]
async fn server_upgrade_follows_the_restart_to_the_outcome_and_a_rollback_exits_4() {
    for (outcome, want) in [("succeeded", 0), ("rolled_back", 4)] {
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let p = polls.clone();
        let (addr, seen) = mock(Arc::new(move |method, path| match (method, path) {
            ("POST", "/v1/server/upgrade") => (
                202,
                "{\"ok\":true,\"id\":\"u1\",\"from\":\"0.3.1\",\"to\":\"0.4.0\"}".into(),
            ),
            ("GET", "/v1/server/upgrade") => {
                if p.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    (503, String::new()) // the proxy is restarting
                } else {
                    (200, serde_json::json!({
                        "id": "u1", "state": outcome, "from": "0.3.1", "to": "0.4.0", "by": "carlo",
                        "steps": ["upgrading 0.3.1 -> 0.4.0 (v0.4.0)", "installed 0.4.0"],
                        "message": format!("the outcome: {outcome}"),
                    }).to_string())
                }
            }
            _ => (404, "{}".into()),
        }))
        .await;
        let dir = workdir("server-upgrade");
        let r = tokio::task::spawn_blocking(move || {
            crabploy(Some(addr), "k", &dir, &[], &["server", "upgrade"])
        })
        .await
        .unwrap();
        assert_eq!(r.code, want, "{outcome}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stdout.contains("asked") && r.stdout.contains("0.3.1 -> 0.4.0"),
            "{}",
            r.stdout
        );
        assert!(
            r.stdout.contains("-> installed 0.4.0"),
            "the steps are shown: {}",
            r.stdout
        );
        assert!(r.stdout.contains("restarting"), "{}", r.stdout);
        let body = &seen.requests.lock().unwrap()[0].3;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap()["force"],
            false
        );
    }
}

#[test]
fn a_missing_template_input_prints_the_command_to_run() {
    let dir = workdir("env-init-missing");
    std::fs::write(
        dir.join("vars.toml"),
        "[inputs.DOMAIN]\ndescription = \"Public hostname\"\nrequired = true\n\n[inputs.ADMIN_EMAIL]\ndescription = \"Admin email\"\nrequired = true\n",
    )
    .unwrap();
    let r = crabploy(None, "", &dir, &[], &["env", "init"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("crabploy env init --set ADMIN_EMAIL=... --set DOMAIN=auto")
            || r.stderr
                .contains("crabploy env init --set DOMAIN=auto --set ADMIN_EMAIL=..."),
        "{}",
        r.stderr
    );
}

#[test]
fn signed_template_tokens_match_their_secret_across_runs() {
    let dir = workdir("env-init-jwt");
    std::fs::write(
        dir.join("vars.toml"),
        "[generate]\nANON_KEY = 'jwt:JWT_SECRET:{\"role\":\"anon\"}'\nJWT_SECRET = \"password:40\"\n",
    )
    .unwrap();
    let env = |dir: &std::path::Path| -> BTreeMap<String, String> {
        std::fs::read_to_string(dir.join(".env"))
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.trim_matches('\'').to_owned()))
            .collect()
    };
    // the token is signed with the secret written next to it
    let verifies = |e: &BTreeMap<String, String>| {
        let token = &e["ANON_KEY"];
        let body = token.split('.').nth(1).unwrap();
        // base64url without padding, decoded by hand to keep the check independent
        let (mut bits, mut n, mut bytes) = (0u32, 0, Vec::new());
        for c in body.bytes() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'-' => 62,
                _ => 63,
            };
            bits = bits << 6 | u32::from(v);
            n += 6;
            if n >= 8 {
                n -= 8;
                bytes.push((bits >> n) as u8);
            }
        }
        let claims: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(claims["role"], "anon");
        let iat = claims["iat"].as_u64().unwrap();
        assert_eq!(
            &crabploy::cli::sign_jwt(&e["JWT_SECRET"], r#"{"role":"anon"}"#, iat).unwrap(),
            token
        );
    };

    let r = crabploy(None, "", &dir, &[], &["env", "init"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let first = env(&dir);
    assert_eq!(first["JWT_SECRET"].len(), 40);
    verifies(&first);

    // a second run keeps both
    let r = crabploy(None, "", &dir, &[], &["env", "init"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(env(&dir), first);

    // a new secret signs a new token
    let r = crabploy(
        None,
        "",
        &dir,
        &[],
        &[
            "env",
            "init",
            "--set",
            "JWT_SECRET=another-secret-of-thirty-two-chars",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let after = env(&dir);
    assert_ne!(after["ANON_KEY"], first["ANON_KEY"]);
    verifies(&after);
}

#[tokio::test(flavor = "multi_thread")]
async fn env_set_with_the_app_name_first_points_at_the_app_flag() {
    let (addr, _seen) = mock(fixed(200, "{}")).await;
    let dir = workdir("env-set-app-first");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(addr),
            "tok",
            &dir,
            &[],
            &["env", "set", "myapp", "KEY=value"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("use --app myapp"), "{}", r.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn env_mv_asks_the_server_to_rename_and_never_reads_the_value() {
    let (addr, seen) = mock(fixed(
        200,
        r#"{"ok":true,"app":"myapp","set":[],"removed":[],"renamed":["OLD to NEW (production)"],"needs":"restart"}"#,
    ))
    .await;
    let dir = workdir("env-mv");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(addr),
            "tok",
            &dir,
            &[],
            &["env", "mv", "OLD", "NEW", "--target", "production"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("Renamed OLD to NEW (production).")
            && r.stdout.contains("must read NEW")
            && r.stdout.contains("restart needed"),
        "{}",
        r.stdout
    );
    let seen = seen.requests.lock().unwrap();
    assert_eq!(seen.len(), 1, "one request");
    assert_eq!(
        (seen[0].0.as_str(), seen[0].1.as_str()),
        ("PUT", "/v1/apps/myapp/envs")
    );
    let sent: serde_json::Value = serde_json::from_str(&seen[0].3).unwrap();
    assert_eq!(
        sent["rename"],
        serde_json::json!([{"key": "OLD", "to": "NEW", "target": "production"}])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn env_mv_with_only_a_target_keeps_the_name() {
    let (addr, seen) = mock(fixed(
        200,
        r#"{"ok":true,"app":"myapp","set":[],"removed":[],"moved":["KEY from production to all"],"needs":"restart"}"#,
    ))
    .await;
    let dir = workdir("env-mv-to");
    let r = tokio::task::spawn_blocking(move || {
        crabploy(
            Some(addr),
            "tok",
            &dir,
            &[],
            &["env", "mv", "KEY", "--target", "production", "--to", "all"],
        )
    })
    .await
    .unwrap();
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("Moved KEY from production to all.") && !r.stdout.contains("must read"),
        "{}",
        r.stdout
    );
    let seen = seen.requests.lock().unwrap();
    assert_eq!(seen.len(), 1, "one request");
    assert_eq!(
        (seen[0].0.as_str(), seen[0].1.as_str()),
        ("PUT", "/v1/apps/myapp/envs")
    );
    let sent: serde_json::Value = serde_json::from_str(&seen[0].3).unwrap();
    assert_eq!(
        sent["rename"],
        serde_json::json!([{"key": "KEY", "to": "KEY", "target": "production", "to_target": "all"}])
    );
}

/// `whoami` in a fresh folder with this config.toml (and no tokens file).
fn whoami_with(name: &str, config: &str, args: &[&str]) -> Run {
    let dir = workdir(name);
    std::fs::create_dir_all(dir.join("cfg")).unwrap();
    std::fs::write(dir.join("cfg/config.toml"), config).unwrap();
    run_with(&dir, &[], "", args)
}

fn one_login(server: &str) -> String {
    format!("current = \"gc\"\n[profiles.gc]\nserver = \"{server}\"\nusername = \"carlo@example.com\"\nrole = \"owner\"\n")
}

#[test]
fn whoami_without_a_token_shows_the_saved_login_and_the_command_to_log_in() {
    let cfg = one_login("https://gc.example.com");
    let r = whoami_with("whoami-no-token", &cfg, &["whoami"]);
    assert_eq!(r.code, 3);
    assert_eq!(
        r.stdout,
        "carlo@example.com (owner) on https://gc.example.com, profile \"gc\", as saved at login. Not confirmed by the server.\n"
    );
    assert!(
        r.stderr
            .contains("`crabploy login gc.example.com --name gc`"),
        "{}",
        r.stderr
    );
    let r = whoami_with("whoami-no-token-json", &cfg, &["whoami", "--json"]);
    assert_eq!(r.code, 3);
    golden("whoami_no_token.json", &r.stdout);
}

#[test]
fn whoami_without_a_profile_says_how_to_log_in() {
    let r = whoami_with("whoami-no-profile", "", &["whoami"]);
    assert_eq!((r.code, r.stdout.as_str()), (3, ""));
    assert!(r.stderr.contains("crabploy login <host>"), "{}", r.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn whoami_shows_the_saved_login_when_the_server_does_not_confirm_it() {
    let (refuses, _) = mock(Arc::new(|_, _| {
        (
            401,
            r#"{"ok":false,"error":{"code":"unauthorized","message":"expired"}}"#.into(),
        )
    }))
    .await;
    // nothing listens on port 1
    for (server, code, error) in [
        ("http://127.0.0.1:1".to_owned(), 5, "unreachable"),
        (format!("http://{refuses}"), 3, "unauthorized"),
    ] {
        let r = tokio::task::spawn_blocking(move || {
            let dir = workdir("whoami-unconfirmed");
            std::fs::create_dir_all(dir.join("cfg")).unwrap();
            std::fs::write(dir.join("cfg/config.toml"), one_login(&server)).unwrap();
            std::fs::write(dir.join("cfg/tokens.toml"), "[tokens]\ngc = \"tk\"\n").unwrap();
            run_with(&dir, &[], "", &["whoami", "--json"])
        })
        .await
        .unwrap();
        assert_eq!(r.code, code, "{}", r.stdout);
        let v: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(
            (&v["ok"], &v["error"]["code"]),
            (&false.into(), &error.into())
        );
        assert_eq!(
            (&v["saved"]["user"], &v["saved"]["role"]),
            (&"carlo@example.com".into(), &"owner".into())
        );
    }
}

/// CRABPLOY_TOKEN can belong to anyone, so the saved name is not shown next to it.
#[test]
fn whoami_with_an_unconfirmed_crabploy_token_names_no_saved_user() {
    let dir = workdir("whoami-env-token");
    std::fs::create_dir_all(dir.join("cfg")).unwrap();
    std::fs::write(dir.join("cfg/config.toml"), one_login("http://127.0.0.1:1")).unwrap();
    let r = crabploy(None, "cbk_ci", &dir, &[], &["whoami"]);
    assert_eq!(r.code, 5);
    assert_eq!(
        r.stdout,
        "CRABPLOY_TOKEN on http://127.0.0.1:1. Not confirmed by the server.\n"
    );
}
