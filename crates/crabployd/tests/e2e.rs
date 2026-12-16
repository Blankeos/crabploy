//! End to end with the two real binaries: `crabployd` (server) and `crabploy` (client), the way
//! a person or agent uses them: login, deploy with env from a schema file (what
//! `varlock run -- crabploy deploy` produces), status --json, rollback, logs, destroy.

mod common;

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::*;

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

fn client_binary() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_BIN_EXE_crabployd"))
        .parent()?
        .join("crabploy");
    p.exists().then_some(p)
}

struct Cli {
    bin: PathBuf,
    cfg_dir: PathBuf,
    work: PathBuf,
}
impl Cli {
    fn run(&self, envs: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
        let mut c = Command::new(&self.bin);
        c.current_dir(&self.work)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("CRABPLOY_CONFIG_DIR", &self.cfg_dir)
            .args(args);
        for (k, v) in envs {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_whole_flow_with_the_real_binaries() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    let Some(client) = client_binary() else {
        assert!(
            std::env::var("CRABPLOY_REQUIRE_DOCKER").is_err(),
            "build the whole workspace first: cargo test --workspace"
        );
        eprintln!("SKIPPED: the crabploy binary is not built (run `cargo build --workspace`)");
        return;
    };
    ensure_test_images();

    let dir = std::env::temp_dir().join(format!("crabploy-e2e-{}", crabployd::util::random_hex(4)));
    let work = dir.join("app");
    std::fs::create_dir_all(&work).unwrap();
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
    let proxy: std::net::SocketAddr = format!("127.0.0.1:{http_port}").parse().unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let cli = Cli {
        bin: client,
        cfg_dir: dir.join("client-config"),
        work: work.clone(),
    };
    let (app, host) = (unique("e2e"), format!("{}.test", unique("e2e")));
    std::fs::write(
        work.join("crabploy.toml"),
        format!(
            "name = \"{app}\"\nimage = \"{IMAGE}\"\ndomain = \"{host}\"\nenv_names_from = \".env.schema\"\nprotected = true\n"
        ),
    )
    .unwrap();
    std::fs::write(work.join(".env.schema"), "# @required\nGREETING=\nCOLOR=\n").unwrap();
    let cli = std::sync::Arc::new(cli);
    let blocking = |cli: &std::sync::Arc<Cli>,
                    envs: Vec<(&'static str, String)>,
                    args: Vec<String>| {
        let cli = cli.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                let envs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (*k, v.as_str())).collect();
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                cli.run(&envs, &args)
            })
            .await
            .unwrap()
        }
    };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();

    // login with the key the installer would have printed
    let (code, out, err) = blocking(
        &cli,
        vec![],
        s(&[
            "login",
            &format!("http://{api}"),
            "--name",
            "test",
            "--token",
            &key,
        ]),
    )
    .await;
    assert_eq!(code, 0, "{out} {err}");
    let (code, _, _) = blocking(
        &cli,
        vec![],
        s(&[
            "login",
            &format!("http://{api}"),
            "--name",
            "bad",
            "--token",
            "cb_wrong",
        ]),
    )
    .await;
    assert_eq!(code, 3, "a wrong key is refused");

    // deploy with variables from the environment (this is what `varlock run --` provides)
    let env = vec![
        ("GREETING", "hello world".to_string()),
        ("COLOR", "blue".to_string()),
        ("UNLISTED_SECRET", "nope".to_string()),
    ];
    let (code, out, err) =
        blocking(&cli, env.clone(), s(&["deploy", "--tag", "v1", "--json"])).await;
    assert_eq!(code, 0, "{out}\n{err}");
    let last: serde_json::Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert_eq!(
        (
            last["ok"].as_bool(),
            last["app"].as_str(),
            last["image"].as_str()
        ),
        (
            Some(true),
            Some(app.as_str()),
            Some(format!("{IMAGE}:v1").as_str())
        )
    );
    assert_eq!(get(proxy, &host, "/").await.unwrap().1, "v1");
    let container_env = get(proxy, &host, "/cgi-bin/env").await.unwrap().1;
    assert!(
        container_env.contains("GREETING=hello world") && container_env.contains("COLOR=blue"),
        "{container_env}"
    );
    assert!(
        !container_env.contains("UNLISTED_SECRET"),
        "an unlisted variable reached the container"
    );

    // status --json
    let (code, out, _) = blocking(&cli, vec![], s(&["status", "--json"])).await;
    assert_eq!(code, 0);
    let st: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(st["server"], "test");
    let a = st["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == app.as_str())
        .unwrap();
    assert_eq!(
        (a["health"].as_str(), a["protected"].as_bool()),
        (Some("healthy"), Some(true))
    );

    // second deploy, a broken one (exit 4, still v2 serving), rollback, logs
    let (code, _, _) = blocking(&cli, env.clone(), s(&["deploy", "--tag", "v2", "--json"])).await;
    assert_eq!(code, 0);
    let (code, out, _) = blocking(
        &cli,
        env.clone(),
        s(&["deploy", "--tag", "crash", "--json"]),
    )
    .await;
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("\"code\":\"health_check_failed\""));
    assert_eq!(
        get(proxy, &host, "/").await.unwrap().1,
        "v2",
        "a rejected deploy changes nothing"
    );
    let (code, out, _) = blocking(&cli, vec![], s(&["rollback", &app, "--json"])).await;
    assert_eq!(code, 0, "{out}");
    assert_eq!(get(proxy, &host, "/").await.unwrap().1, "v1");
    let (code, out, _) = blocking(&cli, vec![], s(&["logs", &app, "--lines", "20"])).await;
    assert_eq!(code, 0);

    // protected app: destroy refuses, then works with the flag
    let (code, out, _) = blocking(&cli, vec![], s(&["destroy", &app, "--yes", "--json"])).await;
    assert_eq!(code, 3, "{out}");
    assert_eq!(get(proxy, &host, "/").await.unwrap().1, "v1");
    let (code, _, _) = blocking(
        &cli,
        vec![],
        s(&["destroy", &app, "--yes", "--force-protected", "--json"]),
    )
    .await;
    assert_eq!(code, 0);
    assert_eq!(get(proxy, &host, "/").await.unwrap().0, 404);
}
