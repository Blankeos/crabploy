//! Deploys native templates (from a templates folder) for real with the real binaries, and checks
//! that each app answers an HTTP request through the proxy.
//!
//! Needs Docker, pulls public images, and takes minutes, so it only runs when
//! `CRABPLOY_TEST_TEMPLATES_DIR` points at a `templates/` folder (one folder per template, each
//! with `crabploy.toml` and optionally `vars.toml` and `files/`). `CRABPLOY_TEST_TEMPLATES` is a
//! comma-separated list of template names (default: every template in the folder).
//! `CRABPLOY_TEST_TEMPLATES_REPORT` is a path where a JSON report is written.
//! `CRABPLOY_TEST_TEMPLATES_REQUIRE` is a comma-separated list that must pass for the test to pass.
//!
//! Templates run one at a time and are destroyed (containers, network and volumes) afterwards.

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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

struct Cli {
    bin: PathBuf,
    cfg: PathBuf,
    api: std::net::SocketAddr,
    key: String,
}

impl Cli {
    fn run(&self, work: &Path, args: &[&str]) -> (i32, String, String) {
        let o = Command::new(&self.bin)
            .current_dir(work)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("CRABPLOY_CONFIG_DIR", &self.cfg)
            .env("CRABPLOY_SERVER", format!("http://{}", self.api))
            .env("CRABPLOY_TOKEN", &self.key)
            .args(args)
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
}

/// One plain HTTP/1.1 GET with a Host header; returns the status code, or None if nothing answered.
async fn get(addr: std::net::SocketAddr, host: &str) -> Option<u16> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    s.write_all(format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .ok()?;
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut buf)).await;
    let text = String::from_utf8_lossy(&buf);
    text.lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()
}

fn docker(args: &[&str]) -> String {
    let o = Command::new("docker").args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

struct Outcome {
    name: String,
    deployed: bool,
    status: Option<u16>,
    note: String,
}

#[tokio::test(flavor = "multi_thread")]
async fn native_templates_deploy_and_answer_http() {
    let Ok(dir) = std::env::var("CRABPLOY_TEST_TEMPLATES_DIR") else {
        eprintln!("SKIPPED: set CRABPLOY_TEST_TEMPLATES_DIR to a templates/ folder");
        return;
    };
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let templates_dir = PathBuf::from(dir);
    let mut names: Vec<String> = match std::env::var("CRABPLOY_TEST_TEMPLATES") {
        Ok(list) => list
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        Err(_) => std::fs::read_dir(&templates_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().join("crabploy.toml").exists())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
    };
    names.sort();

    let root =
        std::env::temp_dir().join(format!("crabploy-tpl-{}", crabployd::util::random_hex(4)));
    let (http_port, api_port) = (free_port(), free_port());
    let config = root.join("server.toml");
    std::fs::create_dir_all(&root).unwrap();
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            root.join("data").to_str().unwrap(),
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
    let cli = std::sync::Arc::new(Cli {
        bin: client,
        cfg: root.join("cfg"),
        api,
        key,
    });
    let proxy: std::net::SocketAddr = format!("127.0.0.1:{http_port}").parse().unwrap();

    let mut outcomes = Vec::new();
    for name in &names {
        let work = root.join("work").join(name);
        copy_dir(&templates_dir.join(name), &work);
        // a real top-level domain: some apps validate emails built from it (directus rejects `.test`)
        let host = format!("{name}.example.com");
        let run = |args: Vec<String>| {
            let cli = cli.clone();
            let work = work.clone();
            async move {
                tokio::task::spawn_blocking(move || {
                    let a: Vec<&str> = args.iter().map(String::as_str).collect();
                    cli.run(&work, &a)
                })
                .await
                .unwrap()
            }
        };
        let mut o = Outcome {
            name: name.clone(),
            deployed: false,
            status: None,
            note: String::new(),
        };
        let mut init: Vec<String> = vec![
            "env".into(),
            "init".into(),
            "--set".into(),
            format!("DOMAIN={host}"),
        ];
        // other required inputs (a second public hostname, for example) get their own test hostname
        for key in required_inputs(&work) {
            if key != "DOMAIN" {
                init.push("--set".into());
                init.push(format!(
                    "{key}={}.{host}",
                    key.to_lowercase().replace('_', "-")
                ));
            }
        }
        init.push("--yes".into());
        let (c, out, err) = run(init).await;
        if c != 0 && work.join("vars.toml").exists() {
            o.note = format!("env init failed: {out} {err}");
        } else {
            let (c, out, err) = run(vec!["deploy".into(), "--json".into(), "--yes".into()]).await;
            if c == 0 {
                o.deployed = true;
                // give the app time to start serving; many first runs run migrations
                for _ in 0..90 {
                    if let Some(s) = get(proxy, &host).await {
                        o.status = Some(s);
                        if s < 500 {
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                if o.status.is_none() {
                    o.note = "deployed, but nothing answered through the proxy".into();
                }
            } else {
                let tail: String = format!("{out}\n{err}")
                    .lines()
                    .rev()
                    .take(6)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join(" | ");
                o.note = format!("deploy exit {c}: {tail}");
            }
        }
        // tear everything down, including volumes
        let _ = run(vec![
            "destroy".into(),
            "--yes".into(),
            "--force-protected".into(),
            "--json".into(),
            name.clone(),
        ])
        .await;
        // services of a multi-service app are named <app>-<service>; remove any leftovers
        let leftovers = docker(&[
            "ps",
            "-aq",
            "--filter",
            &format!("label=crabploy.group={name}"),
        ]);
        for id in leftovers.lines() {
            let _ = docker(&["rm", "-f", id]);
        }
        eprintln!(
            "TEMPLATE {} deployed={} status={:?} {}",
            o.name, o.deployed, o.status, o.note
        );
        outcomes.push(o);
        // reclaim disk between templates: only untagged images left by this template's builds
        // and pulls (`prune` without `-a` never removes a tagged image another run uses)
        let _ = docker(&["image", "prune", "-f"]);
    }

    if let Ok(path) = std::env::var("CRABPLOY_TEST_TEMPLATES_REPORT") {
        let rows: Vec<String> = outcomes
            .iter()
            .map(|o| {
                format!(
                    "{{\"name\":{:?},\"deployed\":{},\"status\":{},\"answered\":{},\"note\":{:?}}}",
                    o.name,
                    o.deployed,
                    o.status.map(|s| s.to_string()).unwrap_or("null".into()),
                    o.status.is_some_and(|s| s < 500),
                    o.note
                )
            })
            .collect();
        std::fs::write(path, format!("[{}]", rows.join(",\n"))).unwrap();
    }
    if let Ok(req) = std::env::var("CRABPLOY_TEST_TEMPLATES_REQUIRE") {
        for name in req.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let o = outcomes
                .iter()
                .find(|o| o.name == name)
                .unwrap_or_else(|| panic!("{name} was not run"));
            assert!(
                o.deployed && o.status.is_some_and(|s| s < 500),
                "{name} did not deploy and answer: {} {:?} {}",
                o.deployed,
                o.status,
                o.note
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The names of the inputs a template's `vars.toml` marks as required (all inputs are required unless
/// they say `required = false`).
fn required_inputs(template: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(template.join("vars.toml")) else {
        return Vec::new();
    };
    let Ok(doc) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Some(inputs) = doc.get("inputs").and_then(|v| v.as_table()) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = inputs
        .iter()
        .filter(|(_, v)| v.get("required").and_then(|r| r.as_bool()).unwrap_or(true))
        .map(|(k, _)| k.clone())
        .collect();
    keys.sort();
    keys
}
