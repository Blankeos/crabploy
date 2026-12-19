//! `crabploy ls` with real daemons and the real binaries: the empty message, two apps and a
//! preview, a rejected deploy shown as failed, the filters, `--json`, a Developer listing, and
//! `--all-servers` with one server that answers and one that does not. Needs Docker and the
//! local test registry from `common`; no internet.

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::*;

struct Server(Option<Child>);
impl Server {
    fn stop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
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

struct Daemon {
    server: Server,
    api: std::net::SocketAddr,
    key: String,
}

async fn daemon(dir: &Path, tag: &str) -> Daemon {
    let (http_port, api_port) = (free_port(), free_port());
    let config = dir.join(format!("{tag}.toml"));
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            dir.join(format!("{tag}-data")).to_str().unwrap(),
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
    let server = Server(Some(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    ));
    let api: std::net::SocketAddr = format!("127.0.0.1:{api_port}").parse().unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Daemon { server, api, key }
}

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn cli(client: &Path, cfg: &Path, work: &Path, envs: &[(&str, String)], args: &[&str]) -> Run {
    let mut c = Command::new(client);
    c.current_dir(work)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("CRABPLOY_CONFIG_DIR", cfg)
        .env("NO_COLOR", "1")
        .args(args)
        .stdin(Stdio::null());
    for (k, v) in envs {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn project(dir: &Path, app: &str, image_tag: &str) -> PathBuf {
    let w = dir.join(app);
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(
        w.join("crabploy.toml"),
        format!("name = \"{app}\"\nimage = \"{IMAGE}:{image_tag}\"\ndomain = \"{app}.test\"\nport = 3000\n"),
    )
    .unwrap();
    w
}

#[tokio::test(flavor = "multi_thread")]
async fn ls_lists_apps_previews_failures_and_every_server() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    ensure_test_images();
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir = std::env::temp_dir().join(format!("crabploy-ls-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    let mut a = daemon(&dir, "a").await;
    let mut b = daemon(&dir, "b").await;
    let cfg = dir.join("cfg");
    let url_a = format!("http://{}", a.api);
    let url_b = format!("http://{}", b.api);
    let envs_a = vec![
        ("CRABPLOY_SERVER", url_a.clone()),
        ("CRABPLOY_TOKEN", a.key.clone()),
    ];
    let run = |work: &Path, args: &[&str]| cli(&client, &cfg, work, &envs_a, args);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();

    // ---- nothing yet ---------------------------------------------------------------------------
    let r = run(&home, &["ls"]);
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    assert!(
        r.out.contains("No apps yet") && r.out.contains("crabploy deploy"),
        "{}",
        r.out
    );
    let r = run(&home, &["ls", "--json"]);
    assert_eq!((r.code, r.out.trim()), (0, "[]"));

    // ---- two apps, a preview, and a deploy the server rejects -------------------------------------
    let (w1, w2, w3) = (
        project(&dir, "lsapp-one", "v1"),
        project(&dir, "lsapp-two", "v2"),
        project(&dir, "lsbroken", "broken"),
    );
    for w in [&w1, &w2] {
        let r = run(w, &["deploy", "--json"]);
        assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    }
    let r = run(&w1, &["deploy", "--preview", "pr-4", "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    let r = run(&w3, &["deploy", "--json"]);
    assert_eq!(
        r.code, 4,
        "a broken image is rejected: {}\n{}",
        r.out, r.err
    );

    let r = run(&home, &["ls"]);
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    let table = r.out.clone();
    assert!(table.lines().next().unwrap().starts_with("NAME"), "{table}");
    for want in [
        "lsapp-one",
        "lsapp-two",
        "lsbroken",
        "running",
        "failed",
        "lsapp-one.test",
    ] {
        assert!(table.contains(want), "{want} in\n{table}");
    }
    assert!(
        table.contains(" ago") || table.contains("just now"),
        "when it was deployed: {table}"
    );
    assert!(!table.contains("pr-4"), "previews are hidden: {table}");
    assert!(table
        .lines()
        .all(|l| l.chars().count() <= 80 || !std::io::IsTerminal::is_terminal(&std::io::stdout())));
    // who deployed: the bootstrap key's identity
    assert!(table.contains("bootstrap"), "{table}");
    // the rejected deploy is not hidden, and the footnote only mentions apps that still serve
    assert!(
        table
            .lines()
            .any(|l| l.starts_with("lsbroken") && l.contains("failed")),
        "{table}"
    );

    // ---- --previews puts the preview under its app -----------------------------------------------
    let r = run(&home, &["ls", "--previews"]);
    let lines: Vec<&str> = r.out.lines().collect();
    let one = lines
        .iter()
        .position(|l| l.starts_with("lsapp-one"))
        .unwrap();
    assert!(
        lines[one + 1].contains("└ pr-4") && lines[one + 1].contains("expires in"),
        "{}",
        r.out
    );
    let r = run(&home, &["ls", "-a", "lsapp-o"]);
    assert!(
        r.out.contains("lsapp-one") && r.out.contains("pr-4") && !r.out.contains("lsapp-two"),
        "{}",
        r.out
    );

    // ---- --json: one object per app with stable fields -----------------------------------------------
    let r = run(&home, &["ls", "--json", "--previews"]);
    let v: serde_json::Value = serde_json::from_str(r.out.trim()).unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 4, "{v}");
    let by = |n: &str| list.iter().find(|x| x["name"] == n).unwrap().clone();
    assert_eq!(by("lsapp-one")["state"], "running");
    assert_eq!(by("lsapp-one")["url"], "lsapp-one.test");
    assert_eq!(by("lsapp-one")["services"], 1);
    assert!(by("lsapp-one")["deployed_at"]
        .as_str()
        .unwrap()
        .ends_with('Z'));
    assert_eq!(by("lsapp-one")["deployed_by"], "bootstrap");
    assert!(by("lsapp-one")["image"].as_str().unwrap().ends_with(":v1"));
    assert_eq!(by("lsbroken")["state"], "failed");
    let pv = by("lsapp-one--pr-4");
    assert_eq!(
        (pv["preview"].as_str(), pv["parent"].as_str()),
        (Some("pr-4"), Some("lsapp-one"))
    );
    assert!(pv["expires_at"].as_str().unwrap().ends_with('Z'));
    let keys = |x: &serde_json::Value| {
        let mut k: Vec<_> = x.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert!(
        list.iter().all(|x| keys(x) == keys(&list[0])),
        "every row has the same fields"
    );
    assert!(!r.out.contains(&a.key), "no secret in the list");

    // ---- filters -----------------------------------------------------------------------------------------
    let r = run(&home, &["ls", "--state", "failed", "--json"]);
    let v: serde_json::Value = serde_json::from_str(r.out.trim()).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(run(&home, &["ls", "--state", "nonsense"]).code, 2);
    let r = run(
        &home,
        &["ls", "--filter", "lsapp", "--sort", "deployed", "--json"],
    );
    let v: serde_json::Value = serde_json::from_str(r.out.trim()).unwrap();
    assert_eq!(v[0]["name"], "lsapp-two", "newest first: {v}");
    let r = run(&home, &["ls", "zzz"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("No apps match"), "{}", r.out);
    assert_eq!(run(&home, &["list", "--json"]).code, 0, "the alias");
    assert_eq!(run(&home, &["projects", "--json"]).code, 0, "the alias");

    // ---- a Developer may list ------------------------------------------------------------------------------
    let r = cli(
        &client,
        &cfg,
        &home,
        &envs_a
            .iter()
            .cloned()
            .chain([("CRABPLOY_NEW_PASSWORD", "developer password 1".to_owned())])
            .collect::<Vec<_>>(),
        &["user", "add", "dev@example.com", "--json"],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    let dev_cfg = dir.join("dev-cfg");
    let r = cli(
        &client,
        &dev_cfg,
        &home,
        &[("CRABPLOY_PASSWORD", "developer password 1".to_owned())],
        &["login", &url_a, "--email", "dev@example.com", "--json"],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    let r = cli(&client, &dev_cfg, &home, &[], &["ls", "--json"]);
    assert_eq!(r.code, 0, "a Developer may list: {}\n{}", r.out, r.err);
    assert!(r.out.contains("lsapp-one"), "{}", r.out);

    // ---- --all-servers: one login that answers, one that stops answering -------------------------------------
    let multi = dir.join("multi-cfg");
    for (name, url, key) in [("prod", &url_a, &a.key), ("staging", &url_b, &b.key)] {
        let r = cli(
            &client,
            &multi,
            &home,
            &[],
            &["login", url, "--token", key, "--name", name, "--json"],
        );
        assert_eq!(r.code, 0, "{name}: {}\n{}", r.out, r.err);
    }
    // deploy something on the second server too, so both have rows
    let r = cli(
        &client,
        &multi,
        &w2,
        &[],
        &["--profile", "staging", "deploy", "--json"],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    let r = cli(&client, &multi, &home, &[], &["ls", "--all-servers"]);
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    assert!(
        r.out.lines().next().unwrap().starts_with("SERVER"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("prod") && r.out.contains("staging") && r.out.contains("lsapp-one"),
        "{}",
        r.out
    );
    let r = cli(&client, &multi, &home, &[], &["ls", "-A", "--json"]);
    let v: serde_json::Value = serde_json::from_str(r.out.trim()).unwrap();
    let servers: std::collections::BTreeSet<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["server"].as_str().unwrap())
        .collect();
    assert_eq!(servers.into_iter().collect::<Vec<_>>(), ["prod", "staging"]);
    // staging goes away (after its app is removed): it is listed as unreachable and the command
    // still succeeds
    let r = cli(
        &client,
        &multi,
        &w2,
        &[],
        &[
            "--profile",
            "staging",
            "destroy",
            "lsapp-two",
            "--yes",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    b.server.stop();
    let t = std::time::Instant::now();
    let r = cli(&client, &multi, &home, &[], &["ls", "-A"]);
    assert_eq!(
        r.code, 0,
        "one server answering is enough: {}\n{}",
        r.out, r.err
    );
    assert!(
        t.elapsed() < Duration::from_secs(10),
        "it did not wait for a dead server"
    );
    assert!(
        r.out.contains("unreachable") && r.out.contains("staging") && r.out.contains("lsapp-one"),
        "{}",
        r.out
    );
    let r = cli(&client, &multi, &home, &[], &["ls", "-A", "--json"]);
    let v: serde_json::Value = serde_json::from_str(r.out.trim()).unwrap();
    let dead = v
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["server"] == "staging")
        .unwrap();
    assert_eq!(dead["state"], "unreachable");
    assert!(dead["error"].as_str().is_some());
    // no server answers: the exit code says so (the apps are removed first)
    for args in [
        vec![
            "destroy",
            "lsapp-one",
            "--preview",
            "pr-4",
            "--yes",
            "--json",
        ],
        vec!["destroy", "lsapp-one", "--yes", "--json"],
        vec!["destroy", "lsapp-two", "--yes", "--json"],
        vec!["destroy", "lsbroken", "--yes", "--json"],
    ] {
        let r = run(&home, &args);
        assert!(
            r.code == 0 || args[1] == "lsbroken",
            "{args:?}: {}\n{}",
            r.out,
            r.err
        );
    }
    a.server.stop();
    let r = cli(&client, &multi, &home, &[], &["ls", "--all-servers"]);
    assert_eq!(r.code, 5, "{}\n{}", r.out, r.err);
    assert!(
        r.out.contains("prod") && r.out.contains("unreachable"),
        "{}",
        r.out
    );
    let _ = std::fs::remove_dir_all(&dir);
}
