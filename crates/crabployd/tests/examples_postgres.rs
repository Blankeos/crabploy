//! The Postgres from `examples/ledger/db.crabploy.toml`, deployed for real with the real
//! binaries: tcp health, a volume that keeps its data across a redeploy (strategy recreate),
//! an internal app with no route, and a protected destroy that also removes the volume.
//!
//! Pulls `postgres:17-alpine` from Docker Hub, so it only runs with CRABPLOY_TEST_REAL_IMAGES=1
//! (CI does not set it: Docker Hub rate-limits shared runners).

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

fn docker(args: &[&str]) -> (bool, String) {
    let o = Command::new("docker").args(args).output().unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).trim().to_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ledger_postgres_example_deploys_keeps_its_data_and_is_protected() {
    if std::env::var("CRABPLOY_TEST_REAL_IMAGES").is_err() {
        eprintln!("SKIPPED: set CRABPLOY_TEST_REAL_IMAGES=1 to pull postgres from Docker Hub");
        return;
    }
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };

    let dir = std::env::temp_dir().join(format!("crabploy-pg-{}", crabployd::util::random_hex(4)));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    // the example, with a unique app name so parallel runs do not collide
    let app = unique("qdb");
    let example = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ledger/db.crabploy.toml"),
    )
    .unwrap();
    std::fs::write(
        work.join("db.crabploy.toml"),
        example.replace("ledger-db", &app),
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

    struct Cli {
        bin: PathBuf,
        work: PathBuf,
        cfg: PathBuf,
        api: std::net::SocketAddr,
        key: String,
    }
    impl Cli {
        fn run(&self, args: &[&str]) -> (i32, String, String) {
            let o = Command::new(&self.bin)
                .current_dir(&self.work)
                .env_clear()
                .env("PATH", std::env::var("PATH").unwrap_or_default())
                .env("CRABPLOY_CONFIG_DIR", &self.cfg)
                .env("CRABPLOY_SERVER", format!("http://{}", self.api))
                .env("CRABPLOY_TOKEN", &self.key)
                .env("LEDGER_DB_PASSWORD", "test-password")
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
    let cli = std::sync::Arc::new(Cli {
        bin: client,
        work: work.clone(),
        cfg: dir.join("cfg"),
        api,
        key,
    });
    let go = |cli: &std::sync::Arc<Cli>, args: Vec<&'static str>| {
        let cli = cli.clone();
        async move {
            tokio::task::spawn_blocking(move || cli.run(&args))
                .await
                .unwrap()
        }
    };
    let container =
        |app: &str| docker(&["ps", "-q", "--filter", &format!("label=crabploy.app={app}")]).1;
    let psql = |cid: &str, sql: &str| {
        docker(&[
            "exec", cid, "psql", "-U", "ledger", "-d", "ledger", "-tAc", sql,
        ])
    };

    // 1. first deploy: internal, tcp health
    let (code, out, err) = go(
        &cli,
        vec![
            "deploy",
            "-f",
            "db.crabploy.toml",
            "--tag",
            "17-alpine",
            "--json",
        ],
    )
    .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(
        out.contains(&format!("\"app\":\"{app}\"")) && !out.contains("\"url\""),
        "an internal app has no url: {out}"
    );
    let first = container(&app);
    assert!(
        !first.is_empty() && !first.contains('\n'),
        "exactly one container: {first:?}"
    );
    let mut ready = false;
    for _ in 0..60 {
        if psql(&first, "select 1").1.trim() == "1" {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(ready, "postgres never answered a query");
    assert!(psql(&first, "create table t(x int); insert into t values (42);").0);

    // 2. redeploy: the old one stops first (recreate); the data is still there
    let (code, out, err) = go(
        &cli,
        vec![
            "deploy",
            "-f",
            "db.crabploy.toml",
            "--tag",
            "17-alpine",
            "--json",
        ],
    )
    .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("\"event\":\"stop\""), "{out}");
    let second = container(&app);
    assert!(
        !second.is_empty() && !second.contains('\n') && second != first,
        "a new, single container: {second:?}"
    );
    let mut value = String::new();
    for _ in 0..60 {
        value = psql(&second, "select x from t").1;
        if value.trim() == "42" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(value.trim(), "42", "the data must survive a redeploy");

    // 3. status: healthy, no domain
    let (code, out, _) = go(&cli, vec!["status", "--json"]).await;
    assert_eq!(code, 0);
    assert!(
        out.contains(&format!("\"name\":\"{app}\""))
            && out.contains("\"health\":\"healthy\"")
            && out.contains("\"protected\":true"),
        "{out}"
    );

    // 4. protected: destroy refuses; with the flag it removes the app and its volume
    let (code, out, _) = go(&cli, vec!["destroy", "--yes", "--json", app_static(&app)]).await;
    assert_eq!(code, 3, "{out}");
    assert_eq!(container(&app), second, "a refused destroy changes nothing");
    let (code, out, _) = go(
        &cli,
        vec![
            "destroy",
            "--yes",
            "--force-protected",
            "--json",
            app_static(&app),
        ],
    )
    .await;
    assert_eq!(code, 0, "{out}");
    assert_eq!(container(&app), "");
    let vols = docker(&["volume", "ls", "-q"]).1;
    assert!(
        !vols.lines().any(|l| l == format!("crabploy_{app}_data")),
        "the volume is removed with the app: {vols}"
    );
}

/// The CLI test helper wants 'static strs for argument vectors; leak the app name (tests only).
fn app_static(app: &str) -> &'static str {
    Box::leak(app.to_owned().into_boxed_str())
}
