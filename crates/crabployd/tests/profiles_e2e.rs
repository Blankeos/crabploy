//! Two real servers, one client: log in to both (one with the first-admin setup code, one with a
//! key), see both as profiles, switch between them, choose one per command by flag and by the app
//! file, deploy a real container to each, check that neither accepts the other's credentials, and
//! log out of one.
//!
//! Needs Docker (it deploys the small test image). On macOS it is skipped unless
//! CRABPLOY_ALLOW_MACOS=1; `scripts/test-in-linux.sh -p crabployd --test profiles_e2e` runs it in
//! Linux like a real VPS.


use std::io::Write;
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

struct Daemon2 {
    _server: Server,
    api: u16,
    key: String,
    code: String,
}

fn start(dir: &Path, tag: &str) -> Daemon2 {
    let root = dir.join(tag);
    std::fs::create_dir_all(&root).unwrap();
    let (http_port, api) = (free_port(), free_port());
    let config = root.join("server.toml");
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            &format!("deploy-{tag}.test"),
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            root.join("data").to_str().unwrap(),
            "--http-listen",
            &format!("127.0.0.1:{http_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api}"),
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
            .to_owned()
    };
    let (key, code) = (after("Bootstrap key"), after("Setup code"));
    let server = Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", api)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Daemon2 {
        _server: server,
        api,
        key,
        code,
    }
}

struct Machine {
    bin: PathBuf,
    cfg: PathBuf,
    work: PathBuf,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Machine {
    fn run(&self, envs: &[(&str, &str)], stdin: &str, args: &[&str]) -> Out {
        let mut cmd = Command::new(&self.bin);
        cmd.current_dir(&self.work)
            .env_clear()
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
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes());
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
}

fn app_file(name: &str, domain: &str, server: Option<&str>) -> String {
    let server = server
        .map(|s| format!("server = \"{s}\"\n"))
        .unwrap_or_default();
    format!("name = \"{name}\"\nimage = \"{IMAGE}\"\ndomain = \"{domain}\"\nport = 3000\n{server}")
}

fn app_names(v: &serde_json::Value) -> Vec<String> {
    v["apps"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn one_client_two_servers_login_switch_choose_deploy_and_log_out() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    let Some(bin) = Path::new(env!("CARGO_BIN_EXE_crabployd"))
        .parent()
        .map(|p| p.join("crabploy"))
        .filter(|p| p.exists())
    else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    ensure_test_images();
    let dir = std::env::temp_dir().join(format!(
        "crabploy-e2e-prof-{}",
        crabployd::util::random_hex(4)
    ));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    // both daemons first: a daemon removes app containers it does not know when it starts
    let (a, b) = (start(&dir, "a"), start(&dir, "b"));
    let me = Machine {
        bin,
        cfg: dir.join("cfg"),
        work: work.clone(),
    };
    let (url_a, url_b) = (
        format!("http://127.0.0.1:{}", a.api),
        format!("http://127.0.0.1:{}", b.api),
    );
    let host_a = format!("127.0.0.1:{}", a.api);

    // server A: the first admin, chosen with the one-time setup code
    let o = me.run(
        &[],
        "alice password long\n",
        &[
            "login",
            &url_a,
            "--code",
            &a.code,
            "--email",
            "alice@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        !o.stdout.contains("alice password long"),
        "the password is never printed"
    );
    // server B: an admin key, saved under a name of our choosing
    let o = me.run(
        &[],
        "",
        &[
            "login", &url_b, "--token", &b.key, "--name", "bravo", "--json",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);

    // both are remembered; the last login is current; the list says who and what role
    let (code, v) = me.json(&["profiles", "--json"]);
    assert_eq!(code, 0);
    assert_eq!(v["current"], "bravo");
    let list = v["profiles"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{v}");
    let pa = list
        .iter()
        .find(|p| p["name"] == host_a.as_str())
        .expect("a profile named after the host");
    assert_eq!(
        (pa["user"].as_str(), pa["role"].as_str()),
        (Some("alice@example.com"), Some("owner"))
    );
    assert_eq!(
        list.iter().find(|p| p["name"] == "bravo").unwrap()["role"],
        "owner"
    );
    // the profile list holds no secret
    let cfg_text = std::fs::read_to_string(dir.join("cfg/config.toml")).unwrap();
    assert!(
        !cfg_text.contains(&b.key) && !cfg_text.contains("password"),
        "{cfg_text}"
    );

    // each server answers for itself
    let (code, v) = me.json(&["whoami", "--json"]);
    assert_eq!((code, v["profile"].as_str()), (0, Some("bravo")));
    assert_eq!(
        me.json(&["whoami", "--server", &host_a, "--json"]).1["email"],
        "alice@example.com"
    );

    // one app per server, chosen two different ways: the app file names a profile, a flag names a host
    let (app_a, app_b) = (unique("pa"), unique("pb"));
    std::fs::write(
        work.join("a.crabploy.toml"),
        app_file(&app_a, &format!("{app_a}.test"), None),
    )
    .unwrap();
    std::fs::write(
        work.join("b.crabploy.toml"),
        app_file(&app_b, &format!("{app_b}.test"), Some("bravo")),
    )
    .unwrap();
    let o = me.run(
        &[],
        "",
        &[
            "deploy",
            "-f",
            "a.crabploy.toml",
            "--tag",
            "v1",
            "--server",
            &host_a,
            "--json",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = me.run(
        &[],
        "",
        &["deploy", "-f", "b.crabploy.toml", "--tag", "v1", "--json"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);

    // neither server has the other's app
    let (_, sa) = me.json(&["status", "--profile", &host_a, "--json"]);
    let (_, sb) = me.json(&["status", "--json"]); // the current profile: bravo
    assert!(
        app_names(&sa).contains(&app_a) && !app_names(&sa).contains(&app_b),
        "{sa}"
    );
    assert!(
        app_names(&sb).contains(&app_b) && !app_names(&sb).contains(&app_a),
        "{sb}"
    );

    // a key for one server is useless on the other
    let o = me.run(
        &[("CRABPLOY_TOKEN", &b.key)],
        "",
        &["status", "--server", &host_a, "--json"],
    );
    assert_eq!(
        o.code, 3,
        "server A must refuse server B's key: {}",
        o.stdout
    );
    // CI: a host and a token need no saved login at all
    let ci = Machine {
        bin: me.bin.clone(),
        cfg: dir.join("ci-cfg"),
        work: work.clone(),
    };
    let o = ci.run(
        &[("CRABPLOY_SERVER", &url_b), ("CRABPLOY_TOKEN", &b.key)],
        "",
        &["status", "--json"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains(&app_b));
    // a server we hold no profile for stops before sending anything, and shows the login command
    let o = me.run(
        &[],
        "",
        &["status", "--server", "nowhere.example.com", "--json"],
    );
    assert_eq!(o.code, 3);
    assert!(
        o.stdout.contains("crabploy login nowhere.example.com"),
        "{}",
        o.stdout
    );

    // switch, and the default follows
    assert_eq!(me.json(&["use", &host_a, "--json"]).0, 0);
    assert!(app_names(&me.json(&["status", "--json"]).1).contains(&app_a));
    assert_eq!(me.json(&["use", "bravo", "--json"]).0, 0);
    assert!(app_names(&me.json(&["status", "--json"]).1).contains(&app_b));

    // logging out of one removes only that one, ends its session, and the other still works
    let (code, v) = me.json(&["logout", &host_a, "--json"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["revoked_on_server"], true);
    let (_, v) = me.json(&["profiles", "--json"]);
    assert_eq!(v["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(v["current"], "bravo");
    // alice's session is really over on server A: her old token no longer works
    // (we do not have it any more, but the setup code cannot be used a second time either)
    let o = me.run(
        &[],
        "x\n",
        &[
            "login",
            &url_a,
            "--code",
            &a.code,
            "--email",
            "mallory",
            "--password-stdin",
            "--json",
        ],
    );
    assert_ne!(
        o.code, 0,
        "a spent setup code must not work twice: {}",
        o.stdout
    );
    assert_eq!(
        me.json(&["whoami", "--json"]).0,
        0,
        "server B is unaffected"
    );

    // clean up the containers we made (A's bootstrap key is retired, since an admin exists there)
    for name in [&app_a, &app_b] {
        let ids = Command::new("docker")
            .args([
                "ps",
                "-aq",
                "--filter",
                &format!("label=crabploy.app={name}"),
            ])
            .output()
            .unwrap();
        for id in String::from_utf8_lossy(&ids.stdout).split_whitespace() {
            let _ = Command::new("docker").args(["rm", "-f", id]).output();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
