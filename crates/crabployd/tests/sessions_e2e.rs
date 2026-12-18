//! Sessions and key rolls end to end with the real binaries: two machines log in as the same
//! admin, one session is listed and ended and fails on its next call while the other keeps
//! working, a member manages only their own sessions, an API key is rolled with a short grace
//! period (both secrets work, then only the new one), and at the end no secret is in the daemon's
//! log, its database files or anything the list commands printed.
//!
//! No Docker is needed.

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

struct Machine {
    bin: PathBuf,
    cfg: PathBuf,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Machine {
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
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let o = child.wait_with_output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
    fn json(&self, args: &[&str]) -> (i32, serde_json::Value) {
        let o = self.run(&[], "", args);
        let v = serde_json::from_str(o.stdout.lines().last().unwrap_or("{}"))
            .unwrap_or_else(|e| panic!("{args:?}: not JSON ({e}): {}{}", o.stdout, o.stderr));
        (o.code, v)
    }
    /// The session token this machine saved at login (a secret, read only to check for leaks).
    fn saved_token(&self) -> String {
        let t = std::fs::read_to_string(self.cfg.join("tokens.toml")).unwrap();
        t.lines()
            .find_map(|l| l.split_once(" = "))
            .map(|(_, v)| v.trim().trim_matches('"').to_owned())
            .unwrap()
    }
}

fn contains(hay: &[u8], needle: &str) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn two_machines_one_session_ended_a_key_rolled_with_a_grace_period_and_no_secret_in_any_log() {
    let Some(bin) = Path::new(env!("CARGO_BIN_EXE_crabployd"))
        .parent()
        .map(|p| p.join("crabploy"))
        .filter(|p| p.exists())
    else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "crabploy-e2e-sess-{}",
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
    let (bootstrap, setup_code) = (after("Bootstrap key"), after("Setup code"));
    let log_path = dir.join("daemon.log");
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::from(std::fs::File::create(&log_path).unwrap()))
            .stderr(Stdio::from(
                std::fs::File::create(dir.join("daemon.err")).unwrap(),
            ))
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
    let machine = |n: &str| Machine {
        bin: bin.clone(),
        cfg: dir.join(format!("cfg-{n}")),
    };
    let (laptop, desktop, devbox, devphone) = (
        machine("laptop"),
        machine("desktop"),
        machine("devbox"),
        machine("devphone"),
    );
    let (pw, dev_pw) = ("a long enough password", "another long password");
    let mut secrets = vec![
        bootstrap.clone(),
        setup_code.clone(),
        pw.to_owned(),
        dev_pw.to_owned(),
    ];

    // the same admin logs in from two machines
    let o = laptop.run(
        &[],
        &format!("{pw}\n"),
        &[
            "login",
            &url,
            "--code",
            &setup_code,
            "--email",
            "boss@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = desktop.run(
        &[],
        &format!("{pw}\n"),
        &[
            "login",
            &url,
            "--email",
            "boss@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    secrets.push(laptop.saved_token());
    secrets.push(desktop.saved_token());

    // the laptop lists both, marks its own, and shows what it knows about each
    let (code, v) = laptop.json(&["session", "ls", "--json"]);
    assert_eq!(code, 0, "{v}");
    let list = v["sessions"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{v}");
    assert_eq!(list.iter().filter(|s| s["current"] == true).count(), 1);
    assert!(
        list.iter().all(|s| s["user"] == "boss@example.com"
            && s["ip"] == "127.0.0.1"
            && s["user_agent"]
                .as_str()
                .is_some_and(|u| u.starts_with("crabploy/"))),
        "{v}"
    );
    let desktop_id = list.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // the human table marks the current session
    let o = laptop.run(&[], "", &["session", "ls"]);
    assert!(
        o.stdout.contains("\n* ") || o.stdout.starts_with("* "),
        "{}",
        o.stdout
    );

    // end the desktop's session from the laptop: the desktop's very next call fails, the laptop's works
    assert_eq!(desktop.json(&["whoami", "--json"]).0, 0);
    let (code, v) = laptop.json(&["session", "revoke", &desktop_id, "--json"]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = desktop.json(&["whoami", "--json"]);
    assert_eq!(
        code, 3,
        "the revoked session must fail on its next call: {v}"
    );
    assert_eq!(laptop.json(&["whoami", "--json"]).0, 0);
    assert_eq!(
        laptop.json(&["session", "ls", "--json"]).1["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // a member: sees and ends only their own; an admin signs them out everywhere
    let o = laptop.run(
        &[("CRABPLOY_NEW_PASSWORD", dev_pw)],
        "",
        &["user", "add", "dev@example.com", "--json"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    for m in [&devbox, &devphone] {
        let o = m.run(
            &[],
            &format!("{dev_pw}\n"),
            &[
                "login",
                &url,
                "--email",
                "dev@example.com",
                "--password-stdin",
                "--json",
            ],
        );
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        secrets.push(m.saved_token());
    }
    let (_, v) = devbox.json(&["session", "ls", "--json"]);
    assert_eq!(v["sessions"].as_array().unwrap().len(), 2);
    assert!(v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["user"] == "dev@example.com"));
    // a member may not look at, or end, an admin's session
    assert_eq!(
        devbox
            .json(&["session", "ls", "--user", "boss@example.com", "--json"])
            .0,
        3
    );
    let (_, all) = laptop.json(&["session", "ls", "--user", "boss@example.com", "--json"]);
    let boss_id = all["sessions"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(devbox.json(&["session", "revoke", &boss_id, "--json"]).0, 3);
    assert_eq!(
        laptop.json(&["whoami", "--json"]).0,
        0,
        "the admin's session is untouched"
    );
    // a member signs out their other sessions, keeping this one
    let (code, v) = devbox.json(&["session", "revoke", "--all", "--keep-current", "--json"]);
    assert_eq!((code, v["revoked"].as_u64()), (0, Some(1)), "{v}");
    assert_eq!(devphone.json(&["whoami", "--json"]).0, 3);
    assert_eq!(devbox.json(&["whoami", "--json"]).0, 0);
    // the admin signs the member out everywhere
    let (code, v) = laptop.json(&[
        "session",
        "revoke",
        "--user",
        "dev@example.com",
        "--all",
        "--json",
    ]);
    assert_eq!((code, v["revoked"].as_u64()), (0, Some(1)), "{v}");
    assert_eq!(devbox.json(&["whoami", "--json"]).0, 3);

    // an API key rolled with a short grace period: both secrets work, then only the new one
    let (code, v) = laptop.json(&["key", "add", "--label", "ci", "--expires", "90d", "--json"]);
    assert_eq!(code, 0, "{v}");
    let (old_id, old_key) = (
        v["id"].as_str().unwrap().to_owned(),
        v["key"].as_str().unwrap().to_owned(),
    );
    secrets.push(old_key.clone());
    let ci = Machine {
        bin: bin.clone(),
        cfg: dir.join("cfg-ci"),
    };
    let ci_whoami = |key: &str| {
        ci.run(
            &[("CRABPLOY_SERVER", &url), ("CRABPLOY_TOKEN", key)],
            "",
            &["whoami", "--json"],
        )
        .code
    };
    assert_eq!(ci_whoami(&old_key), 0);
    let (code, v) = laptop.json(&["key", "roll", &old_id, "--grace", "4s", "--json"]);
    assert_eq!(code, 0, "{v}");
    let (new_id, new_key) = (
        v["id"].as_str().unwrap().to_owned(),
        v["key"].as_str().unwrap().to_owned(),
    );
    secrets.push(new_key.clone());
    assert_eq!(v["rolled_from"], old_id.as_str());
    assert_eq!(
        (v["old_revoked"].as_bool(), v["label"].as_str()),
        (Some(false), Some("ci"))
    );
    assert!(
        v["old_valid_until"].is_string() && v["expires_at"].is_string(),
        "{v}"
    );
    assert_eq!(
        (ci_whoami(&old_key), ci_whoami(&new_key)),
        (0, 0),
        "both work during the grace period"
    );
    // the 4 s grace ends: poll until the old key is refused (bounded), not a fixed pause
    let until = std::time::Instant::now() + Duration::from_secs(15);
    while ci_whoami(&old_key) != 3 {
        assert!(
            std::time::Instant::now() < until,
            "the old key still works after its grace"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(ci_whoami(&new_key), 0, "then only the new one");
    // a roll with no grace ends the old secret at once; the list shows the lineage
    let (code, v) = laptop.json(&["key", "roll", &new_id, "--json"]);
    assert_eq!(code, 0, "{v}");
    let third = v["key"].as_str().unwrap().to_owned();
    secrets.push(third.clone());
    assert_eq!((ci_whoami(&new_key), ci_whoami(&third)), (3, 0));
    let (_, keys) = laptop.json(&["key", "ls", "--all", "--json"]);
    assert!(
        keys["keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["rolled_from"] == new_id.as_str()),
        "{keys}"
    );
    // bulk revoke by label
    let o = laptop.run(
        &[],
        "",
        &["key", "revoke", "--label", "ci", "--yes", "--json"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(ci_whoami(&third), 3);

    // the audit log has the trail, without a secret
    let o = laptop.run(&[], "", &["audit", "--json", "--limit", "500"]);
    for action in [
        "session.revoke",
        "session.revoke-all",
        "key.roll",
        "key.revoke-many",
    ] {
        assert!(
            o.stdout.contains(action),
            "{action} missing from the audit log: {}",
            o.stdout
        );
    }

    // no secret in: the daemon's log, its database files, or anything the list commands printed
    let mut seen: Vec<(String, Vec<u8>)> = vec![
        ("daemon stdout".into(), std::fs::read(&log_path).unwrap()),
        (
            "daemon stderr".into(),
            std::fs::read(dir.join("daemon.err")).unwrap(),
        ),
        ("audit output".into(), o.stdout.clone().into_bytes()),
    ];
    let db = dir.join("data/crabploy.db");
    for suffix in ["", "-wal", "-shm"] {
        if let Ok(b) = std::fs::read(format!("{}{suffix}", db.display())) {
            seen.push((format!("database{suffix}"), b));
        }
    }
    let (_, ls) = laptop.json(&["session", "ls", "--all", "--json"]);
    let (_, keys) = laptop.json(&["key", "ls", "--all", "--json"]);
    let (_, users) = laptop.json(&["user", "ls", "--json"]);
    for (n, v) in [("session ls", ls), ("key ls", keys), ("user ls", users)] {
        seen.push((n.into(), v.to_string().into_bytes()));
    }
    for s in &secrets {
        for (name, bytes) in &seen {
            assert!(
                !contains(bytes, s),
                "a secret appears in {name}: {}…",
                &s[..4.min(s.len())]
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
