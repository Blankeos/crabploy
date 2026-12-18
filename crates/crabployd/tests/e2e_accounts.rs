//! Slice 2 end to end with the real binaries: `crabployd init` prints a setup code, the first
//! admin logs in with it from one "machine" (its own config directory), a teammate logs in from a
//! second one, CI uses an API key with no config at all, roles hold, revoking works on the next
//! call, the audit log shows it, and `crabployd reset-admin` recovers a lost password.
//!
//! No Docker is needed: none of these commands deploys anything.

use std::io::Write;
use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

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

struct Machine {
    bin: PathBuf,
    cfg: PathBuf,
    server: String,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Machine {
    /// Run the CLI as this machine, with extra environment and text on stdin.
    fn run(&self, envs: &[(&str, &str)], stdin: &str, args: &[&str]) -> Out {
        let mut cmd = Command::new(&self.bin);
        cmd.env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("CRABPLOY_CONFIG_DIR", &self.cfg)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        // a command that needs no input may exit before reading it (a broken pipe): what it
        // printed and its exit code are what the test checks
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        let o = child.wait_with_output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

fn field(line: &str, name: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(line.lines().last().unwrap_or("")).unwrap();
    v[name].as_str().unwrap_or_default().to_owned()
}

#[test]
fn setup_code_to_first_admin_teammate_ci_key_roles_revocation_audit_and_recovery() {
    let Some(bin) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "crabploy-e2e-acc-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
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
    let text = String::from_utf8_lossy(&init.stdout).into_owned();
    let after = |label: &str| -> String {
        text.lines()
            .find(|l| l.starts_with(label))
            .and_then(|l| l.rsplit(": ").next())
            .unwrap_or_else(|| panic!("no {label:?} line in:\n{text}"))
            .trim()
            .to_owned()
    };
    let bootstrap = after("Bootstrap key");
    let setup_code = after("Setup code");
    assert!(
        bootstrap.starts_with("cb_") && setup_code.len() == 11,
        "{text}"
    );
    // the config file stores only hashes
    let cfg_text = std::fs::read_to_string(&config).unwrap();
    assert!(cfg_text.contains("setup_code_hash") && !cfg_text.contains(&setup_code));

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
        std::thread::sleep(Duration::from_millis(100));
    }
    let url = format!("http://{api}");
    let machine = |name: &str| Machine {
        bin: bin.clone(),
        cfg: dir.join(format!("cfg-{name}")),
        server: url.clone(),
    };
    let (laptop, phone, ci) = (machine("laptop"), machine("phone"), machine("ci"));
    let pw = "a long enough password";

    // 1. the first admin logs in with the setup code, from the laptop
    let r = laptop.run(
        &[],
        &format!("{pw}\n"),
        &[
            "login",
            &url,
            "--code",
            &setup_code,
            "--email",
            "carlo@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    assert_eq!(field(&r.stdout, "role"), "owner");
    assert!(r.stdout.contains("\"first_admin\":true"));
    assert!(
        !r.stdout.contains("cbs_") && !r.stderr.contains("cbs_"),
        "the token is never printed"
    );
    let r = laptop.run(&[], "", &["whoami", "--json"]);
    assert_eq!(
        (r.code, field(&r.stdout, "email").as_str()),
        (0, "carlo@example.com"),
        "{}",
        r.stdout
    );

    // 2. the setup code is spent, and the slice 1 bootstrap key stops working
    let r = phone.run(
        &[],
        &format!("{pw}\n"),
        &[
            "login",
            &url,
            "--code",
            &setup_code,
            "--email",
            "mallory",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 2, "a spent code is refused: {}", r.stdout);
    let r = ci.run(
        &[("CRABPLOY_SERVER", &url), ("CRABPLOY_TOKEN", &bootstrap)],
        "",
        &["status", "--json"],
    );
    assert_eq!(r.code, 3, "{}", r.stdout);
    assert!(r.stdout.contains("retired"), "{}", r.stdout);

    // 3. the admin adds a teammate; the teammate logs in from the phone
    let r = laptop.run(
        &[("CRABPLOY_NEW_PASSWORD", "teammate password 1")],
        "",
        &[
            "user",
            "add",
            "dev@example.com",
            "--role",
            "member",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let r = phone.run(
        &[("CRABPLOY_PASSWORD", "teammate password 1")],
        "",
        &["login", &url, "--email", "dev@example.com", "--json"],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    assert_eq!(phone.run(&[], "", &["status", "--json"]).code, 0);

    // 4. roles: the member cannot manage users or keys, or destroy; it may read the audit log
    // (ADR 0035), which the API tests in roles.rs show without IPs or token ids.
    assert_eq!(phone.run(&[], "", &["audit", "--json"]).code, 0);
    for args in [
        vec!["user", "ls", "--json"],
        vec!["key", "ls", "--json"],
        vec!["destroy", "myapp", "--yes", "--json"],
    ] {
        let r = phone.run(&[], "", &args);
        assert_eq!(r.code, 3, "{args:?}: {}", r.stdout);
        assert!(r.stdout.contains("forbidden"), "{args:?}: {}", r.stdout);
    }

    // 5. CI: an API key, no config on the machine, only environment variables
    let r = laptop.run(
        &[],
        "",
        &[
            "key",
            "add",
            "--label",
            "github-ci",
            "--expires",
            "90d",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let (key, key_id) = (field(&r.stdout, "key"), field(&r.stdout, "id"));
    assert!(key.starts_with("cbk_"));
    let ci_env = [
        ("CRABPLOY_SERVER", url.as_str()),
        ("CRABPLOY_TOKEN", key.as_str()),
    ];
    let r = ci.run(&ci_env, "", &["whoami", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert_eq!(field(&r.stdout, "kind"), "api_key");
    assert_eq!(ci.run(&ci_env, "", &["status", "--json"]).code, 0);
    assert_eq!(
        ci.run(&ci_env, "", &["user", "ls", "--json"]).code,
        3,
        "a member key is not an admin"
    );

    // 6. revoke: the very next CI call fails
    let r = laptop.run(&[], "", &["key", "revoke", &key_id, "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let r = ci.run(&ci_env, "", &["status", "--json"]);
    assert_eq!(r.code, 3, "{}", r.stdout);
    assert!(r.stdout.contains("revoked"), "{}", r.stdout);

    // 7. the audit log has it all, newest first, with no secrets in it
    let r = laptop.run(&[], "", &["audit", "--limit", "100", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    for needle in [
        "\"action\":\"setup\"",
        "\"action\":\"user.add\"",
        "\"action\":\"key.add\"",
        "\"action\":\"key.revoke\"",
        "\"action\":\"login\"",
        "\"result\":\"denied\"",
    ] {
        assert!(
            r.stdout.contains(needle),
            "missing {needle} in {}",
            r.stdout
        );
    }
    for secret in [pw, "teammate password 1", key.as_str()] {
        assert!(
            !r.stdout.contains(secret),
            "a secret leaked into the audit log"
        );
    }

    // 8. a lost admin password is recoverable on the server
    let reset = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "reset-admin",
            "--email",
            "carlo@example.com",
            "--config",
            config.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        reset.status.success(),
        "{}",
        String::from_utf8_lossy(&reset.stderr)
    );
    let out = String::from_utf8_lossy(&reset.stdout).into_owned();
    let new_pw = out
        .lines()
        .find(|l| l.contains("New password"))
        .and_then(|l| l.rsplit(": ").next())
        .unwrap()
        .trim()
        .to_owned();
    // the old session ended, the old password no longer works, the new one does
    assert_eq!(laptop.run(&[], "", &["whoami", "--json"]).code, 3);
    let r = laptop.run(
        &[],
        &format!("{pw}\n"),
        &[
            "login",
            &url,
            "-e",
            "carlo@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 3, "{}", r.stdout);
    let r = laptop.run(
        &[],
        &format!("{new_pw}\n"),
        &[
            "login",
            &url,
            "-e",
            "carlo@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    // and logout ends the session on the server
    assert_eq!(laptop.run(&[], "", &["logout", "--json"]).code, 0);
    assert_eq!(laptop.run(&[], "", &["status", "--json"]).code, 3);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = &laptop.server;
}
