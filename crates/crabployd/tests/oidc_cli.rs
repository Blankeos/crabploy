//! Sign in with Google through the real binaries (ADR 0032, 0039): `crabployd auth set|ls|unset`
//! on the server (server.env), an email invitation, and `crabploy login --google` end to end
//! against a fake OpenID Connect provider (the test plays the browser). No Docker and no real
//! Google.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::oidc_support::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;

struct Kill(Child);
impl Drop for Kill {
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

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(bin: &Path, envs: &[(&str, &str)], stdin: &str, args: &[&str]) -> Out {
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = child.wait_with_output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

async fn get(api: std::net::SocketAddr, path: &str) -> (u16, Option<String>, String) {
    let c: Client<HttpConnector, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("http://{api}{path}"));
    let req = match cookie_for(path) {
        Some(c) => req.header("cookie", c),
        None => req,
    }
    .body(Full::new(Bytes::new()))
    .unwrap();
    let r = c.request(req).await.unwrap();
    let status = r.status().as_u16();
    let loc = r
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned());
    let body =
        String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).into_owned();
    (status, loc, body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_sign_in_from_the_command_line() {
    let Some(cli) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let daemon = PathBuf::from(env!("CARGO_BIN_EXE_crabployd"));
    let idp = FakeProvider::start().await;
    let dir =
        std::env::temp_dir().join(format!("crabploy-oidc-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    let (http_port, api_port) = (free_port(), free_port());
    let config = dir.join("server.toml");
    let cfg = config.to_str().unwrap().to_owned();
    let data = dir.join("data");
    let init = run(
        &daemon,
        &[],
        "",
        &[
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            &cfg,
            "--data-dir",
            data.to_str().unwrap(),
            "--http-listen",
            &format!("127.0.0.1:{http_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api_port}"),
        ],
    );
    assert_eq!(init.code, 0, "{}", init.stderr);
    // the stand-in provider instead of Google (only tests change it)
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str(&format!("google_issuer = \"{}\"\n", idp.issuer));
    std::fs::write(&config, text).unwrap();
    let _server = Kill(
        Command::new(&daemon)
            .args(["run", "--config", &cfg])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let api: std::net::SocketAddr = format!("127.0.0.1:{api_port}").parse().unwrap();
    // wait for the daemon to listen (a bounded poll on the condition, not a fixed sleep)
    let until = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(api).is_err() {
        assert!(Instant::now() < until, "the daemon never listened");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let url = format!("http://{api}");
    let pw = "a long enough password";
    // the Owner, made on the server like the install wizard does
    let r = run(
        &daemon,
        &[],
        &format!("{pw}\n"),
        &[
            "create-owner",
            "--email",
            "carlo@example.com",
            "--config",
            &cfg,
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);

    // auth set: the client ID on the command line, the secret asked for (here on stdin)
    let r = run(
        &daemon,
        &[],
        &format!("{CLIENT_SECRET}\n"),
        &[
            "auth",
            "set",
            &format!("GOOGLE_CLIENT_ID={CLIENT_ID}"),
            "--config",
            &cfg,
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("http://deploy.test") && r.stdout.contains("/auth/oidc/google/callback"),
        "it prints the callback URL to register: {}",
        r.stdout
    );
    // this test server has no domain or HTTPS, which Google refuses: a warning, not a refusal
    assert!(r.stderr.contains("https"), "{}", r.stderr);
    let env_file = dir.join("server.env");
    {
        use std::os::unix::fs::PermissionsExt;
        let text = std::fs::read_to_string(&env_file).unwrap();
        assert!(
            text.contains(&format!("GOOGLE_CLIENT_ID={CLIENT_ID}")),
            "{text}"
        );
        assert_eq!(
            std::fs::metadata(&env_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let show = run(&daemon, &[], "", &["auth", "ls", "--config", &cfg]);
    assert_eq!(show.code, 0, "{}", show.stderr);
    assert!(
        show.stdout.contains(CLIENT_ID)
            && show.stdout.contains("set (hidden)")
            && show.stdout.contains("Google sign-in: on")
            && show.stdout.contains("GitHub sign-in: off"),
        "{}",
        show.stdout
    );
    // the secret is never printed
    for text in [&r.stdout, &r.stderr, &show.stdout] {
        assert!(!text.contains(CLIENT_SECRET));
    }
    // a typo is refused before it reaches the file
    let typo = run(
        &daemon,
        &[],
        "",
        &["auth", "set", "GOGLE_CLIENT_ID=x", "--config", &cfg],
    );
    assert_eq!(typo.code, 1);
    assert!(typo.stderr.contains("unknown key"), "{}", typo.stderr);

    // the Owner logs in with a password and invites a teammate by email
    let owner_cfg = dir.join("cfg-owner");
    let owner = |stdin: &str, args: &[&str]| {
        run(
            &cli,
            &[("CRABPLOY_CONFIG_DIR", owner_cfg.to_str().unwrap())],
            stdin,
            args,
        )
    };
    let r = owner(
        &format!("{pw}\n"),
        &[
            "login",
            &url,
            "--email",
            "carlo@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let r = owner("", &["user", "add", "dev@example.com", "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("\"user\":\"dev@example.com\"")
            && r.stdout.contains("\"password\":false"),
        "{}",
        r.stdout
    );

    // the teammate: `crabploy login --google`, then the browser part
    let dev_cfg = dir.join("cfg-dev");
    let mut login = Command::new(&cli)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("CRABPLOY_CONFIG_DIR", &dev_cfg)
        .env("HOSTNAME", "dev-laptop")
        .args(["login", &url, "--google", "--no-browser", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = login.stderr.take().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut code = None;
    let until = Instant::now() + Duration::from_secs(20);
    while code.is_none() {
        assert!(
            Instant::now() < until,
            "the CLI never printed the sign-in link"
        );
        if let Ok(Some(line)) = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await {
            if let Some(i) = line.find("/login/device?code=") {
                code = Some(line[i + "/login/device?code=".len()..].trim().to_owned());
            }
        }
    }
    let code = code.unwrap();
    let (status, _, page) = get(api, &format!("/login/device?code={code}")).await;
    assert_eq!(status, 200);
    assert!(
        page.contains("dev-laptop"),
        "the approval page names the machine: {page}"
    );
    let (_, status, location) = continue_with_google(api, &code).await;
    assert_eq!(status, 302);
    let back = idp.authorize(
        &location.unwrap(),
        Person {
            sub: "g-dev".into(),
            email: "dev@example.com".into(),
            email_verified: true,
        },
    );
    let (status, _, page) = get(api, &back).await;
    assert_eq!(status, 200, "{page}");
    let done = tokio::task::spawn_blocking(move || login.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let stdout = String::from_utf8_lossy(&done.stdout);
    assert_eq!(done.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains("\"user\":\"dev@example.com\"")
            && stdout.contains("\"role\":\"developer\""),
        "{stdout}"
    );
    let me = run(
        &cli,
        &[("CRABPLOY_CONFIG_DIR", dev_cfg.to_str().unwrap())],
        "",
        &["whoami", "--json"],
    );
    assert!(
        me.stdout.contains("\"user\":\"dev@example.com\""),
        "{}",
        me.stdout
    );

    // turning Google off would leave the Owner without a way in: refused unless --yes
    let r = owner(
        &format!("{pw}\n"),
        &[
            "--yes",
            "user",
            "transfer-owner",
            "dev@example.com",
            "--password-stdin",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let r = run(
        &daemon,
        &[],
        "",
        &["auth", "unset", "GOOGLE_CLIENT_ID", "--config", &cfg],
    );
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("reset-admin --email dev"), "{}", r.stderr);
    let r = run(
        &daemon,
        &[],
        "",
        &[
            "auth",
            "unset",
            "GOOGLE_CLIENT_ID",
            "--yes",
            "--config",
            &cfg,
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // the secret went with its ID: no half client left behind
    assert!(!std::fs::read_to_string(&env_file)
        .unwrap()
        .contains("GOOGLE_CLIENT"));
    // without Google the CLI says so instead of hanging
    let r = run(
        &cli,
        &[("CRABPLOY_CONFIG_DIR", dev_cfg.to_str().unwrap())],
        "",
        &["login", &url, "--google", "--json"],
    );
    assert_ne!(r.code, 0);
    assert!(r.stdout.contains("not set up"), "{}", r.stdout);
}
