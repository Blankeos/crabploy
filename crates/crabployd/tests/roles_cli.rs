//! Roles through the real binaries: the Owner made with the setup code, `user add --role`,
//! `user set-role`, `user transfer-owner`, `key add --role`, the refusal messages and exit codes,
//! the stable JSON, and `crabployd reset-admin` giving the Owner role back. No Docker needed.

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
        let v = serde_json::from_str(o.stdout.lines().last().unwrap_or("null"))
            .unwrap_or(serde_json::Value::Null);
        (o.code, v)
    }
}

#[test]
fn roles_from_the_command_line() {
    let Some(bin) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir =
        std::env::temp_dir().join(format!("crabploy-roles-{}", crabployd::util::random_hex(4)));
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
    let setup_code = text
        .lines()
        .find(|l| l.starts_with("Setup code"))
        .and_then(|l| l.rsplit(": ").next())
        .unwrap()
        .trim()
        .to_owned();
    let server = Server(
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
    let machine = |n: &str| Machine {
        bin: bin.clone(),
        cfg: dir.join(format!("cfg-{n}")),
    };
    let (owner, admin, dev) = (
        machine("owner"),
        machine("admin"),
        machine("dev@example.com"),
    );
    let pw = "a long enough password";

    // the setup code makes the Owner
    let r = owner.run(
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
    assert!(r.stdout.contains("\"role\":\"owner\""), "{}", r.stdout);
    let (_, me) = owner.json(&["whoami", "--json"]);
    assert_eq!(me["role"], "owner");

    // user add: developer by default, admin on request, never owner
    for (name, extra) in [
        ("dev@example.com", vec![]),
        ("ada@example.com", vec!["--role", "admin"]),
    ] {
        let mut args = vec!["user", "add", name, "--json"];
        args.extend(extra);
        let r = owner.run(
            &[("CRABPLOY_NEW_PASSWORD", "teammate password 1")],
            "",
            &args,
        );
        assert_eq!(r.code, 0, "{name}: {}\n{}", r.stdout, r.stderr);
    }
    let r = owner.run(
        &[("CRABPLOY_NEW_PASSWORD", "teammate password 1")],
        "",
        &[
            "user",
            "add",
            "boss@example.com",
            "--role",
            "owner",
            "--json",
        ],
    );
    assert_eq!(
        r.code, 2,
        "the Owner role is not given to a new account: {}",
        r.stdout
    );
    assert!(r.stdout.contains("transfer-owner"), "{}", r.stdout);
    let r = owner.run(
        &[],
        "",
        &["user", "add", "x@example.com", "--role", "root", "--json"],
    );
    assert_eq!(r.code, 2, "{}", r.stdout);
    let (c, v) = owner.json(&["user", "ls", "--json"]);
    assert_eq!(c, 0);
    let role_of = |n: &str| {
        v["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["email"] == n)
            .map(|u| u["role"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert_eq!(
        (
            role_of("carlo@example.com"),
            role_of("ada@example.com"),
            role_of("dev@example.com")
        ),
        ("owner".into(), "admin".into(), "developer".into()),
        "{v}"
    );
    // the human table says the roles too
    let r = owner.run(&[], "", &["user", "ls"]);
    assert!(
        r.stdout.contains("owner") && r.stdout.contains("developer"),
        "{}",
        r.stdout
    );

    // each logs in from their own machine
    for (m, who) in [(&admin, "ada@example.com"), (&dev, "dev@example.com")] {
        let r = m.run(
            &[("CRABPLOY_PASSWORD", "teammate password 1")],
            "",
            &["login", &url, "--email", who, "--json"],
        );
        assert_eq!(r.code, 0, "{who}: {}\n{}", r.stdout, r.stderr);
    }

    // a Developer: the refusal names the missing role and who to ask, exit code 3
    let r = dev.run(&[], "", &["key", "add", "--label", "x", "--json"]);
    assert_eq!(r.code, 3, "{}", r.stdout);
    assert!(
        r.stdout.contains("Admin role")
            && r.stdout.contains("manage API keys")
            && r.stdout.contains("carlo@example.com"),
        "{}",
        r.stdout
    );
    let r = dev.run(&[], "", &["user", "ls"]);
    assert_eq!(r.code, 3, "{}", r.stdout);
    assert!(
        r.stderr.contains("Admin role") && r.stderr.contains("Developer"),
        "{}",
        r.stderr
    );
    assert_eq!(dev.run(&[], "", &["status", "--json"]).code, 0);

    // an Admin: invites Developers, makes keys, cannot set roles or hand over
    let r = admin.run(
        &[],
        "",
        &["user", "set-role", "dev@example.com", "admin", "--json"],
    );
    assert_eq!(r.code, 3, "{}", r.stdout);
    assert!(r.stdout.contains("Owner role"), "{}", r.stdout);
    let r = admin.run(
        &[],
        "",
        &[
            "key", "add", "--label", "ada-ci", "--role", "admin", "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let ada_ci: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    let ada_ci = ada_ci["key"].as_str().unwrap().to_owned();
    let r = admin.run(
        &[],
        "",
        &["key", "add", "--label", "bad", "--role", "owner", "--json"],
    );
    assert_eq!(r.code, 2, "an API key is never an Owner: {}", r.stdout);
    assert_eq!(
        admin
            .run(
                &[("CRABPLOY_NEW_PASSWORD", "teammate password 1")],
                "",
                &["user", "add", "dev2@example.com", "--json"]
            )
            .code,
        0
    );
    assert_eq!(
        admin
            .run(
                &[("CRABPLOY_NEW_PASSWORD", "teammate password 1")],
                "",
                &[
                    "user",
                    "add",
                    "ada2@example.com",
                    "--role",
                    "admin",
                    "--json"
                ]
            )
            .code,
        3
    );
    // the Owner changes a role; the Developer's own machine sees it on the next call
    let r = owner.run(
        &[],
        "",
        &["user", "set-role", "dev@example.com", "admin", "--json"],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let (_, me) = dev.json(&["whoami", "--json"]);
    assert_eq!(me["role"], "admin", "no new login needed: {me}");
    assert_eq!(dev.run(&[], "", &["user", "ls", "--json"]).code, 0);
    let r = owner.run(
        &[],
        "",
        &["user", "set-role", "dev@example.com", "developer", "--json"],
    );
    assert_eq!(r.code, 0);
    assert_eq!(
        dev.run(&[], "", &["user", "ls", "--json"]).code,
        3,
        "demoted at once"
    );
    let r = owner.run(
        &[],
        "",
        &["user", "set-role", "carlo@example.com", "admin", "--json"],
    );
    assert_eq!(
        r.code, 2,
        "demoting the Owner through set-role is refused: {}",
        r.stdout
    );

    // hand-over: asks for the password, needs --yes without a terminal
    let r = owner.run(
        &[],
        "",
        &[
            "user",
            "transfer-owner",
            "ada@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 2, "without --yes a script is refused: {}", r.stdout);
    let r = owner.run(
        &[],
        "wrong password\n",
        &[
            "user",
            "transfer-owner",
            "ada@example.com",
            "--password-stdin",
            "--yes",
            "--json",
        ],
    );
    assert_eq!(r.code, 3, "a wrong password: {}", r.stdout);
    let (_, me) = owner.json(&["whoami", "--json"]);
    assert_eq!(me["role"], "owner", "nothing changed");
    let r = owner.run(
        &[],
        &format!("{pw}\n"),
        &[
            "user",
            "transfer-owner",
            "ada@example.com",
            "--password-stdin",
            "--yes",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let (_, me) = owner.json(&["whoami", "--json"]);
    assert_eq!(me["role"], "admin", "the former Owner is an Admin");
    let (_, me) = admin.json(&["whoami", "--json"]);
    assert_eq!(me["role"], "owner");
    let (_, v) = admin.json(&["audit", "--json"]);
    let log = v.to_string();
    assert!(
        log.contains("owner.transfer") && log.contains("user.set-role"),
        "{log}"
    );
    assert!(!log.contains(pw) && !log.contains("teammate password 1"));

    // reset-admin on the server gives the Owner role back to a named account
    let r = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "reset-admin",
            "--email",
            "carlo@example.com",
            "--revoke-keys",
            "--config",
            config.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let out = String::from_utf8_lossy(&r.stdout);
    assert!(out.contains("now the Owner"), "{out}");
    drop(server); // the daemon reads roles from the same file: look at them with a fresh start
    let server2 = Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let new_pw = out
        .lines()
        .find_map(|l| l.split("shown once, change it after logging in): ").nth(1))
        .unwrap()
        .trim()
        .to_owned();
    let r = owner.run(
        &[("CRABPLOY_PASSWORD", &new_pw)],
        "",
        &["login", &url, "--email", "carlo@example.com", "--json"],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let (_, me) = owner.json(&["whoami", "--json"]);
    assert_eq!(me["role"], "owner", "recovered");
    let (_, v) = owner.json(&["user", "ls", "--json"]);
    let owners = v["users"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| u["role"] == "owner")
        .count();
    assert_eq!(owners, 1, "only one Owner: {v}");
    // --revoke-keys: after a break-in, no API key made before the recovery still works
    assert!(out.contains("Revoked"), "{out}");
    let r = owner.run(
        &[("CRABPLOY_TOKEN", &ada_ci), ("CRABPLOY_SERVER", &url)],
        "",
        &["whoami", "--json"],
    );
    assert_ne!(
        r.code, 0,
        "a key from before the recovery still works: {}",
        r.stdout
    );
    drop(server2);
    let _ = std::fs::remove_dir_all(&dir);
}
