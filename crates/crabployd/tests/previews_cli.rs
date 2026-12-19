//! Previews through the real binaries: `crabploy deploy --preview`, `status`, `cleanup
//! --dry-run`, the daemon's own timer deleting an expired preview, and `destroy --preview`.
//! Uses the local test registry from `common`, so it needs Docker but not the internet.

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::*;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn client() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_BIN_EXE_crabployd"))
        .parent()?
        .join("crabploy");
    p.exists().then_some(p)
}

fn docker_ids(app: &str) -> String {
    let o = Command::new("docker")
        .args(["ps", "-q", "--filter", &format!("label=crabploy.app={app}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn previews_work_through_the_real_cli_and_the_daemons_own_timer() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    ensure_test_images();
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir =
        std::env::temp_dir().join(format!("crabploy-pvcli-{}", crabployd::util::random_hex(4)));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let app = unique("pvapp");
    let domain = format!("{app}.test");
    std::fs::write(
        work.join("crabploy.toml"),
        format!("name = \"{app}\"\nimage = \"{IMAGE}\"\ndomain = \"{domain}\"\nport = 3000\n"),
    )
    .unwrap();

    let (http_port, api_port) = (free_port(), free_port());
    let config = dir.join("server.toml");
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            dir.join("data").to_str().unwrap(),
            "--http-listen",
            &format!("127.0.0.1:{http_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api_port}"),
        ])
        .output()
        .unwrap();
    assert!(init.status.success());
    fast_health_probes(&config);
    let key = String::from_utf8_lossy(&init.stdout)
        .lines()
        .find_map(|l| {
            l.rsplit(": ")
                .next()
                .filter(|k| k.starts_with("cb_"))
                .map(str::to_owned)
        })
        .unwrap();
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let api: std::net::SocketAddr = format!("127.0.0.1:{api_port}").parse().unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let proxy: std::net::SocketAddr = format!("127.0.0.1:{http_port}").parse().unwrap();
    let cfg = dir.join("cfg");
    let cli = move |args: Vec<String>| {
        let (client, work, cfg, key) = (client.clone(), work.clone(), cfg.clone(), key.clone());
        async move {
            tokio::task::spawn_blocking(move || {
                let o = Command::new(client)
                    .current_dir(work)
                    .env_clear()
                    .env("PATH", std::env::var("PATH").unwrap_or_default())
                    .env("CRABPLOY_CONFIG_DIR", cfg)
                    .env("CRABPLOY_SERVER", format!("http://{api}"))
                    .env("CRABPLOY_TOKEN", key)
                    .args(args)
                    .output()
                    .unwrap();
                (
                    o.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&o.stdout).into_owned(),
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                )
            })
            .await
            .unwrap()
        }
    };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let pv_name = format!("{app}--pr-5");
    let pv_host = format!("pr-5.{domain}");

    // production and a preview with the shortest lifetime
    let (c, out, err) = cli(s(&["deploy", "--tag", "v1", "--json"])).await;
    assert_eq!(c, 0, "{out}\n{err}");
    let (c, out, err) = cli(s(&[
        "deploy",
        "--tag",
        "v2",
        "--preview",
        "pr-5",
        "--ttl",
        "6s",
        "--json",
    ]))
    .await;
    assert_eq!(c, 0, "{out}\n{err}");
    assert!(
        out.contains(&pv_host),
        "the preview url uses the label as a subdomain: {out}"
    );
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v1".into()));
    // previews need a sign-in by default (ADR 0043): a script without one gets 401, and the
    // app's bypass secret from the CLI opens it
    let (code, text) = get(proxy, &pv_host, "/").await.unwrap();
    assert_eq!(code, 401, "{text}");
    let (c, bypass, err) = cli(s(&["preview", "bypass", &app])).await;
    assert_eq!(c, 0, "{err}");
    let bypass = bypass.trim().to_owned();
    assert!(
        bypass.starts_with("cpb_"),
        "only the secret on stdout: {bypass}"
    );
    assert!(err.contains("x-crabploy-preview-bypass"), "{err}");
    assert_eq!(
        get_with(proxy, &pv_host, "/", &bypass).await,
        (200, "v2".into())
    );

    // status names the preview and its expiry; production has none
    let (c, out, _) = cli(s(&["status", "--json"])).await;
    assert_eq!(c, 0);
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let apps = v["apps"].as_array().unwrap();
    let prev = apps.iter().find(|a| a["name"] == pv_name.as_str()).unwrap();
    assert_eq!(prev["preview"], "pr-5");
    assert!(prev["expires_at"].as_str().unwrap().ends_with('Z'));
    let prod = apps.iter().find(|a| a["name"] == app.as_str()).unwrap();
    assert!(prod.get("preview").is_none() && prod.get("expires_at").is_none());

    // a bad label and a bad lifetime are usage errors that send nothing
    let (c, _, err) = cli(s(&["deploy", "--preview", "PR_5"])).await;
    assert_eq!(c, 2, "{err}");
    let (c, _, err) = cli(s(&["deploy", "--preview", "pr-6", "--ttl", "2s"])).await;
    assert_eq!(c, 2, "{err}");
    let (c, _, _) = cli(s(&["status", &format!("{app}--pr-6")])).await;
    assert_ne!(c, 0, "nothing was created");

    // the daemon's own timer removes the preview; cleanup --dry-run before that lists nothing
    let (c, out, _) = cli(s(&["cleanup", "--dry-run", "--json"])).await;
    assert_eq!(c, 0, "{out}");
    let r: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(r["dry_run"], true);
    let mut gone = false;
    for _ in 0..40 {
        if docker_ids(&pv_name).is_empty() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        gone,
        "the daemon did not remove the expired preview by itself"
    );
    // its route goes with it (a moment after the containers): the host then answers 404
    let wait = Deadline::new(
        "the expired preview's host to answer 404",
        Duration::from_secs(10),
    );
    while get(proxy, &pv_host, "/").await.unwrap().0 != 404 {
        wait.tick().await;
    }
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v1".into()));
    let (_, out, _) = cli(s(&["status", "--json"])).await;
    assert!(!out.contains(&pv_name), "{out}");

    // destroy --preview removes a live preview at once, and only that one
    let (c, out, err) = cli(s(&["deploy", "--tag", "v3", "--preview", "pr-8", "--json"])).await;
    assert_eq!(c, 0, "{out}\n{err}");
    assert_eq!(
        get_with(proxy, &format!("pr-8.{domain}"), "/", &bypass).await,
        (200, "v3".into())
    );
    // ls says who can open it
    let (_, out, _) = cli(s(&["ls", "--previews", "--json"])).await;
    assert!(out.contains("\"access\":\"sign-in\""), "{out}");
    // preview extend keeps it longer, never shorter, and checks the length before sending
    let (c, out, err) = cli(s(&[
        "preview", "extend", &app, "pr-8", "--for", "30d", "--json",
    ]))
    .await;
    assert_eq!(c, 0, "{out}\n{err}");
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["extended"], true, "{out}");
    let (c, out, _) = cli(s(&["preview", "extend", &app, "pr-8", "--for", "1d"])).await;
    assert_eq!(c, 0, "{out}");
    assert!(out.contains("already lives longer"), "{out}");
    let (c, _, err) = cli(s(&["preview", "extend", &app, "pr-8", "--for", "31d"])).await;
    assert_eq!(c, 2, "{err}");

    let (c, out, _) = cli(s(&[
        "destroy",
        &app,
        "--preview",
        "pr-8",
        "--yes",
        "--json",
    ]))
    .await;
    assert_eq!(c, 0, "{out}");
    assert!(docker_ids(&format!("{app}--pr-8")).is_empty());
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v1".into()));

    let (c, out, _) = cli(s(&["destroy", &app, "--yes", "--json"])).await;
    assert_eq!(c, 0, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// GET through the proxy with the preview bypass header.
async fn get_with(
    proxy: std::net::SocketAddr,
    host: &str,
    path: &str,
    bypass: &str,
) -> (u16, String) {
    use http_body_util::BodyExt;
    let client: hyper_util::client::legacy::Client<_, http_body_util::Empty<bytes::Bytes>> =
        hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .build_http();
    let req = hyper::Request::builder()
        .uri(format!("http://{proxy}{path}"))
        .header("host", host)
        .header("x-crabploy-preview-bypass", bypass)
        .body(http_body_util::Empty::new())
        .unwrap();
    let resp = client.request(req).await.unwrap();
    let code = resp.status().as_u16();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (code, String::from_utf8_lossy(&body).trim().to_owned())
}
