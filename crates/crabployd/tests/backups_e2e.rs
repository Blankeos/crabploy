//! Backups end to end with the real binaries, a real S3 server (Versity S3 Gateway), a real
//! Postgres and a real volume: set up, back up, verify, restore one service, then lose the whole
//! server and rebuild it from the bucket, the identity file and the storage keys alone.
//!
//! Needs Docker and CRABPLOY_TEST_REAL_IMAGES=1 (pulls postgres and the S3 server). Run it in
//! Linux with `scripts/test-in-linux.sh -p crabployd --test backups_e2e`.

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::*;

/// A daemon removes every Crabploy app container it does not know when it starts, so two
/// daemons must never overlap: these tests run one at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn docker(args: &[&str]) -> (bool, String) {
    let o = Command::new("docker").args(args).output().unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).trim().to_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

struct Env {
    dir: PathBuf,
    config: PathBuf,
    api: std::net::SocketAddr,
    http_port: u16,
    key: String,
    s3: S3Server,
}

impl Env {
    fn start_server(&self) -> Server {
        Server(Some(
            Command::new(env!("CARGO_BIN_EXE_crabployd"))
                .args(["run", "--config", self.config.to_str().unwrap()])
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        ))
    }

    async fn wait_api(&self) {
        for _ in 0..100 {
            if std::net::TcpStream::connect(self.api).is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the daemon never listened");
    }

    /// Run the CLI with this server and `token` (default: the bootstrap key).
    fn cli(&self, token: Option<&str>, args: &[&str]) -> (i32, String, String) {
        let bin = client().expect("build the whole workspace first");
        let o = Command::new(bin)
            .current_dir(self.dir.join("work"))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("CRABPLOY_CONFIG_DIR", self.dir.join("cfg"))
            .env("CRABPLOY_SERVER", format!("http://{}", self.api))
            .env("CRABPLOY_TOKEN", token.unwrap_or(&self.key))
            .env("CRABPLOY_BACKUP_ACCESS_KEY", S3_ACCESS)
            .env("CRABPLOY_BACKUP_SECRET_KEY", S3_SECRET)
            .args(args)
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    async fn go(&self, token: Option<&str>, args: Vec<&str>) -> (i32, String, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let me = Env {
            dir: self.dir.clone(),
            config: self.config.clone(),
            api: self.api,
            http_port: self.http_port,
            key: self.key.clone(),
            s3: S3Server {
                name: String::new(),
                port: self.s3.port,
            },
        };
        let token = token.map(str::to_owned);
        let out = tokio::task::spawn_blocking(move || {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let r = me.cli(token.as_deref(), &a);
            std::mem::forget(me.s3); // the real server owns the container
            r
        })
        .await
        .unwrap();
        out
    }
}

async fn setup(tag: &str) -> Option<(Env, Server)> {
    if std::env::var("CRABPLOY_TEST_REAL_IMAGES").is_err() {
        eprintln!("SKIPPED: set CRABPLOY_TEST_REAL_IMAGES=1 to pull postgres and the S3 server");
        return None;
    }
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return None;
    }
    if client().is_none() {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return None;
    }
    let s3 = S3Server::start()
        .await
        .expect("the S3 test server must start");
    let dir = std::env::temp_dir().join(format!(
        "crabploy-bk-{tag}-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(dir.join("work")).unwrap();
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
    let env = Env {
        dir,
        config,
        api: format!("127.0.0.1:{api_port}").parse().unwrap(),
        http_port,
        key,
        s3,
    };
    // the bucket the backups go to
    let cfg = env.s3.config("backups", vec![]);
    crabployd::s3::S3::new(&cfg)
        .unwrap()
        .create_bucket()
        .await
        .unwrap();
    let server = env.start_server();
    env.wait_api().await;
    Some((env, server))
}

fn container(app: &str) -> String {
    docker(&["ps", "-q", "--filter", &format!("label=crabploy.app={app}")]).1
}

async fn psql(cid: &str, sql: &str) -> String {
    docker(&["exec", cid, "psql", "-U", "app", "-d", "app", "-tAc", sql])
        .1
        .trim()
        .to_owned()
}

async fn wait_psql(cid: &str) {
    for _ in 0..80 {
        if psql(cid, "select 1").await == "1" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("postgres never answered a query");
}

fn write_db_file(env: &Env, app: &str) {
    std::fs::write(
        env.dir.join("work/db.crabploy.toml"),
        format!(
            r#"name = "{app}"
image = "postgres"
kind = "database"
port = 5432
health = "tcp"
volumes = ["data:/var/lib/postgresql/data"]

[env]
POSTGRES_DB = "app"
POSTGRES_USER = "app"
POSTGRES_PASSWORD = "bk-test-password"

[backup]
engine = "postgres"
"#
        ),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_is_backed_up_encrypted_verified_restored_and_a_lost_server_is_rebuilt() {
    let _one = ONE_AT_A_TIME.lock().await;
    let Some((env, mut server)) = setup("pg").await else {
        return;
    };
    let app = unique("bkdb");
    write_db_file(&env, &app);

    // a database with some rows
    let (code, out, err) = env
        .go(
            None,
            vec!["deploy", "-f", "db.crabploy.toml", "--tag", "17", "--json"],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    let first = container(&app);
    assert!(!first.is_empty() && !first.contains('\n'), "{first:?}");
    wait_psql(&first).await;
    assert!(
        docker(&[
            "exec",
            &first,
            "psql",
            "-U",
            "app",
            "-d",
            "app",
            "-c",
            "create table t(x int); insert into t values (42),(43);"
        ])
        .0
    );

    // an API key made before the disaster: it must still work after the rebuild
    let (code, out, _) = env
        .go(
            None,
            vec!["key", "add", "--label", "ci", "--role", "admin", "--json"],
        )
        .await;
    assert_eq!(code, 0, "{out}");
    let ci_key = out
        .split("\"key\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .to_owned();

    // before backups are set up, asking for one explains what to do
    let (code, out, _) = env.go(None, vec!["backup", "now", "--json"]).await;
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("backup init"), "{out}");

    // set up: a key pair is made on this machine, the first backup runs
    let identity = env.dir.join("identity.txt");
    let endpoint = env.s3.endpoint();
    let (code, out, err) = env
        .go(
            None,
            vec![
                "backup",
                "init",
                "--endpoint",
                &endpoint,
                "--bucket",
                "backups",
                "--region",
                "us-east-1",
                "--identity-file",
                identity.to_str().unwrap(),
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(
        out.contains("\"kind\":\"state\"") && out.contains("\"kind\":\"data\""),
        "{out}"
    );
    assert!(out.contains(&format!("\"app\":\"{app}\"")), "{out}");
    let id_text = std::fs::read_to_string(&identity).unwrap();
    assert!(id_text.contains("AGE-SECRET-KEY-1"));
    // init records the server's signer, so verify and restore below check every signature
    assert!(
        id_text.contains("\n# crabploy backup signer: cbsig1"),
        "{id_text}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&identity).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // the identity never reached the server's config or the bucket listing output
    let (code, out, _) = env.go(None, vec!["backup", "ls", "--json"]).await;
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("\"configured\":true") && out.contains(&format!("\"app\":\"{app}\"")),
        "{out}"
    );
    assert!(
        !out.contains(S3_SECRET),
        "the secret key must not be shown: {out}"
    );
    assert!(!out.contains("AGE-SECRET-KEY"), "{out}");

    // what the bucket holds is ciphertext: no dump marker, no password
    let cfg = env.s3.config("backups", vec![]);
    let s3 = crabployd::s3::S3::new(&cfg).unwrap();
    let objects = s3.list("crabploy/").await.unwrap();
    assert!(objects.len() >= 2, "{objects:?}");
    let names: Vec<&str> = objects.iter().map(|(k, _)| k.as_str()).collect();
    for (k, _) in &objects {
        if let Some(signed) = k.strip_suffix(".sig") {
            assert!(
                names.contains(&signed),
                "a signature without its backup: {k}"
            );
            continue;
        }
        assert!(
            names.contains(&format!("{k}.sig").as_str()),
            "{k} has no signature"
        );
        let bytes = s3.get_bytes(k, 200_000_000).await.unwrap();
        assert!(
            bytes.starts_with(b"age-encryption.org/v1"),
            "{k} is not an age file"
        );
        assert!(
            !bytes.windows(5).any(|w| w == b"PGDMP"),
            "{k} holds plaintext"
        );
        assert!(
            !bytes.windows(16).any(|w| w == b"bk-test-password"),
            "{k} holds a secret"
        );
    }

    // verify: the right identity passes, another one fails
    let (code, out, err) = env
        .go(
            None,
            vec![
                "backup",
                "verify",
                "-i",
                identity.to_str().unwrap(),
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("\"ok\":true"), "{out}");
    assert!(out.contains("signed by this server"), "{out}");
    let other = env.dir.join("other.txt");
    let (_, other_text) = (0, crabployd::crypto::new_identity().0);
    std::fs::write(&other, other_text).unwrap();
    let (code, out, _) = env
        .go(
            None,
            vec!["backup", "verify", "-i", other.to_str().unwrap(), "--json"],
        )
        .await;
    assert_ne!(code, 0, "a wrong identity must not verify: {out}");

    // changes after the backup, then a restore of that one service
    assert!(
        docker(&[
            "exec",
            &first,
            "psql",
            "-U",
            "app",
            "-d",
            "app",
            "-c",
            "insert into t values (44); create table later(y int);"
        ])
        .0
    );
    assert_eq!(psql(&first, "select count(*) from t").await, "3");
    let (code, out, err) = env
        .go(
            None,
            vec![
                "restore",
                &app,
                "-i",
                identity.to_str().unwrap(),
                "--yes",
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(
        psql(&first, "select count(*) from t").await,
        "2",
        "restored to the backup"
    );
    assert_eq!(
        psql(&first, "select to_regclass('later') is null").await,
        "t"
    );

    // restoring needs --yes when there is no terminal
    let (code, _, _) = env
        .go(
            None,
            vec!["restore", &app, "-i", identity.to_str().unwrap(), "--json"],
        )
        .await;
    assert_ne!(code, 0);

    // a second backup after a change, so the rebuild uses the newest
    assert!(
        docker(&[
            "exec",
            &first,
            "psql",
            "-U",
            "app",
            "-d",
            "app",
            "-c",
            "insert into t values (45);"
        ])
        .0
    );
    // a server env, sealed with this server's master key: it must open again after the rebuild
    let (code, out, err) = env
        .go(
            None,
            vec![
                "env",
                "set",
                "--app",
                &app,
                "SECRET_SAUCE=hunter2-sealed-value",
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    // sign-in settings in server.env travel in the state backup
    let server_env = env.config.parent().unwrap().join("server.env");
    std::fs::write(
        &server_env,
        "GITHUB_CLIENT_ID=Ov23liExample\nGITHUB_CLIENT_SECRET=example-secret\n",
    )
    .unwrap();
    // backups are named by the second: this one must come out newer than the one before
    next_second(crabployd::util::now_secs()).await;
    let (code, out, err) = env.go(None, vec!["backup", "now", "--json"]).await;
    assert_eq!(code, 0, "{out}\n{err}");

    // ---- the disaster: the server is gone: processes, containers, volume and all its state ----
    server.stop();
    for c in docker(&[
        "ps",
        "-aq",
        "--filter",
        &format!("label=crabploy.app={app}"),
    ])
    .1
    .lines()
    {
        docker(&["rm", "-f", c]);
    }
    docker(&["volume", "rm", "-f", &format!("crabploy_{app}_data")]);
    std::fs::remove_dir_all(env.dir.join("data")).unwrap();
    // a fresh install has no sign-in settings of its own
    std::fs::remove_file(&server_env).unwrap();

    // a fresh server: its own config stays; the state comes back from the bucket
    let out = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "restore",
            "--endpoint",
            &endpoint,
            "--bucket",
            "backups",
            "--region",
            "us-east-1",
            "--identity",
            identity.to_str().unwrap(),
            "--config",
            env.config.to_str().unwrap(),
        ])
        .env("CRABPLOY_BACKUP_ACCESS_KEY", S3_ACCESS)
        .env("CRABPLOY_BACKUP_SECRET_KEY", S3_SECRET)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("using crabploy/127.0.0.1/state/"), "{text}");
    // ...and the restore puts them back in place, so sign-in works without a hand copy
    assert!(text.contains("put back"), "{text}");
    assert!(std::fs::read_to_string(&server_env)
        .unwrap()
        .contains("GITHUB_CLIENT_ID=Ov23liExample"));
    // a wrong identity cannot rebuild anything
    let bad = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "restore",
            "--endpoint",
            &endpoint,
            "--bucket",
            "backups",
            "--region",
            "us-east-1",
            "--identity",
            other.to_str().unwrap(),
            "--config",
            env.config.to_str().unwrap(),
        ])
        .env("CRABPLOY_BACKUP_ACCESS_KEY", S3_ACCESS)
        .env("CRABPLOY_BACKUP_SECRET_KEY", S3_SECRET)
        .output()
        .unwrap();
    assert!(!bad.status.success());

    let mut server = env.start_server();
    env.wait_api().await;
    // the API key from before the disaster works again: the accounts came back
    let (code, out, err) = env.go(Some(&ci_key), vec!["status", "--json"]).await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains(&app), "the app definition came back: {out}");
    // the master key came back inside the backup, so the sealed value opens on the new server
    let (code, out, err) = env
        .go(
            Some(&ci_key),
            vec!["env", "get", "--app", &app, "SECRET_SAUCE"],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(
        out.trim(),
        "hunter2-sealed-value",
        "server envs survive the rebuild"
    );
    assert!(
        container(&app).is_empty(),
        "no container yet: the server is new"
    );

    // the whole server: databases start first, their data goes back, then everything else
    let (code, out, err) = env
        .go(
            // restoring is Owner-only (ADR 0030): the bootstrap key is the Owner while no account
            // exists, which is the case here, so no token is passed (the harness supplies it)
            None,
            vec![
                "restore",
                "--all",
                "-i",
                identity.to_str().unwrap(),
                "--yes",
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    let rebuilt = container(&app);
    assert!(
        !rebuilt.is_empty() && !rebuilt.contains('\n') && rebuilt != first,
        "{rebuilt:?}"
    );
    wait_psql(&rebuilt).await;
    assert_eq!(
        psql(&rebuilt, "select count(*) from t").await,
        "3",
        "all rows of the newest backup"
    );
    assert_eq!(psql(&rebuilt, "select max(x) from t").await, "45");

    // clean up
    let (code, _, _) = env
        .go(
            Some(&ci_key),
            vec!["destroy", &app, "--yes", "--force-protected", "--json"],
        )
        .await;
    assert_eq!(code, 0);
    server.stop();
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_volume_is_backed_up_and_restored_and_the_service_comes_back() {
    let _one = ONE_AT_A_TIME.lock().await;
    let Some((env, mut server)) = setup("vol").await else {
        return;
    };
    let app = unique("bkvol");
    std::fs::write(
        env.dir.join("work/vol.crabploy.toml"),
        format!(
            r#"name = "{app}"
image = "busybox"
port = 3000
health = "tcp"
command = ["httpd", "-f", "-p", "3000", "-h", "/data"]
volumes = ["data:/data"]

[backup]
engine = "volume"
"#
        ),
    )
    .unwrap();
    let (code, out, err) = env
        .go(
            None,
            vec![
                "deploy",
                "-f",
                "vol.crabploy.toml",
                "--tag",
                "1.37",
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    let cid = container(&app);
    assert!(
        docker(&[
            "exec",
            &cid,
            "sh",
            "-c",
            "echo hello > /data/a.txt; mkdir -p /data/sub; echo deep > /data/sub/b.txt"
        ])
        .0
    );

    let identity = env.dir.join("identity.txt");
    let endpoint = env.s3.endpoint();
    let (code, out, err) = env
        .go(
            None,
            vec![
                "backup",
                "init",
                "--endpoint",
                &endpoint,
                "--bucket",
                "backups",
                "--region",
                "us-east-1",
                "--identity-file",
                identity.to_str().unwrap(),
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("\"engine\":\"volume\""), "{out}");

    assert!(
        docker(&[
            "exec",
            &cid,
            "sh",
            "-c",
            "echo changed > /data/a.txt; rm /data/sub/b.txt"
        ])
        .0
    );
    let (code, out, err) = env
        .go(
            None,
            vec![
                "restore",
                &app,
                "-i",
                identity.to_str().unwrap(),
                "--yes",
                "--json",
            ],
        )
        .await;
    assert_eq!(code, 0, "{out}\n{err}");
    // the service was stopped for the restore and is running again, with the files back
    let cid = container(&app);
    assert!(!cid.is_empty(), "the service must be running again");
    let mut ok = false;
    for _ in 0..20 {
        let (a, b) = (
            docker(&["exec", &cid, "cat", "/data/a.txt"]),
            docker(&["exec", &cid, "cat", "/data/sub/b.txt"]),
        );
        if a.1.trim() == "hello" && b.1.trim() == "deep" {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(ok, "files are back");
    let (code, _, _) = env.go(None, vec!["destroy", &app, "--yes", "--json"]).await;
    assert_eq!(code, 0);
    server.stop();
    let _ = std::fs::remove_dir_all(&env.dir);
}
