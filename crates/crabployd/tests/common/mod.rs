//! Helpers shared by the daemon integration tests.
#![allow(dead_code)]

pub mod github;

use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use crabployd::config::Config;
use crabployd::docker::Docker;
use crabployd::state::State;
use crabployd::store::Store;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use tokio::net::TcpListener;

pub const KEY: &str = "cb_test_key_for_integration_tests";

/// A port for a server that a test starts as its own process. Binding port 0 and letting go of it
/// is not enough: until the server binds it, the system may give the same port to another test or
/// to any outgoing connection. These come from below the range systems hand out by themselves
/// (32768 and up on Linux), and no port is given twice in a run.
pub fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    const FIRST: u32 = 20_000;
    const COUNT: u32 = 12_000;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // two test runs on one machine start at different places
    let start = std::process::id().wrapping_mul(97) % COUNT;
    for _ in 0..COUNT {
        let port = FIRST + (start + NEXT.fetch_add(1, Ordering::Relaxed)) % COUNT;
        if std::net::TcpListener::bind(("0.0.0.0", port as u16)).is_ok() {
            return port as u16;
        }
    }
    panic!("no free port between {FIRST} and {}", FIRST + COUNT);
}

pub fn test_config(tls_off_http_port: u16) -> Config {
    let hash = crabployd::auth::hash_key(KEY);
    // a run of its own: this daemon only ever sweeps up containers it made
    let run = crabployd::util::random_hex(4);
    let dir = std::env::temp_dir().join(format!("crabploy-it-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    toml_config(&format!(
        "host = \"deploy.test\"\nbootstrap_key_hash = \"{hash}\"\nserver_id = \"test-{run}\"\ntls = false\n\
         http_listen = \"127.0.0.1:{tls_off_http_port}\"\napi_listen = \"127.0.0.1:0\"\n\
         data_dir = \"{}\"\ndrain_secs = 3\nhealth_deadline_secs = 20\nhealth_interval_ms = 50\n",
        dir.display()
    ))
}

/// For a test that runs `crabployd init` and then the real binary: probe a new version's health
/// every 50 ms instead of the production 2 s (a deploy needs two good probes in a row), so each
/// deploy goes live in a fraction of a second instead of 2-4 s, and give a version that never
/// becomes healthy 10 s instead of the production 60 s. Also a `test-` server id, so the
/// containers it makes are swept up after the run (scripts/sweep-test-docker.sh). Top-level
/// keys, so they go first.
pub fn fast_health_probes(config: &std::path::Path) {
    let text = std::fs::read_to_string(config).unwrap();
    let rest: String = text
        .lines()
        .filter(|l| {
            let l = l.trim_start();
            !l.starts_with("health_interval_ms")
                && !l.starts_with("health_deadline_secs")
                && !l.starts_with("server_id")
        })
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(
        config,
        format!(
            "health_interval_ms = 50\nhealth_deadline_secs = 10\nserver_id = \"test-{}\"\n{rest}",
            crabployd::util::random_hex(4)
        ),
    )
    .unwrap();
}

fn toml_config(text: &str) -> Config {
    let mut cfg: Config = toml::from_str(text).unwrap();
    cfg.validate().unwrap();
    // Most tests look inside previews through the proxy; the ones about who can open a preview
    // (ADR 0043) turn the sign-in back on.
    cfg.previews.protect = false;
    cfg
}

/// A state with an in-memory store, and a Docker client pointed at the real socket
/// (or a bogus one when `CRABPLOY_DOCKER_SOCKET` is unset and there is no Docker).
pub fn test_state(cfg: Config) -> Arc<State> {
    let socket =
        std::env::var("CRABPLOY_DOCKER_SOCKET").unwrap_or_else(|_| "/var/run/docker.sock".into());
    State::new(
        cfg,
        Store::open_memory().unwrap(),
        Docker::new(socket),
        Arc::new(crabploy_proxy::router::Router::new()),
        crabploy_proxy::tls::CertStore::new(),
    )
}

/// The proxy token of each API started by `start_api`, so `call_from` can stand in for the
/// proxy (which is the only caller whose `X-Forwarded-For` the API believes).
static PROXY_TOKENS: std::sync::Mutex<Vec<(SocketAddr, String)>> =
    std::sync::Mutex::new(Vec::new());

pub async fn start_api(state: Arc<State>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    PROXY_TOKENS
        .lock()
        .unwrap()
        .push((addr, state.proxy_token.clone()));
    tokio::spawn(crabployd::api::serve(listener, state));
    addr
}

fn proxy_token_of(addr: SocketAddr) -> Option<String> {
    PROXY_TOKENS
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| *a == addr)
        .map(|(_, t)| t.clone())
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

pub async fn call(
    addr: SocketAddr,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Reply {
    call_from(addr, None, method, path, token, body).await
}

/// `call` as a client at `ip`, sent the way the proxy forwards it: the address in
/// `X-Forwarded-For`, marked with the daemon's proxy token.
pub async fn call_from(
    addr: SocketAddr,
    ip: Option<&str>,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Reply {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"));
    if let Some(ip) = ip {
        req = req.header("x-forwarded-for", ip);
        if let Some(t) = proxy_token_of(addr) {
            req = req.header(crabploy_proxy::router::INTERNAL_HEADER, t);
        }
    }
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let req = req
        .body(Full::new(Bytes::from(body.unwrap_or("").to_owned())))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    let status = resp.status().as_u16();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    Reply { status, body }
}

/// A request with exactly these headers, as any local process could send it to the API port.
pub async fn call_with_headers(
    addr: SocketAddr,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Reply {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = req
        .body(Full::new(Bytes::from(body.unwrap_or("").to_owned())))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    let status = resp.status().as_u16();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    Reply { status, body }
}

// ---------------------------------------------------------------------------------------
// Real Docker: a local registry plus tiny test images, so deploys exercise a real pull.
// ---------------------------------------------------------------------------------------

use std::process::{Command, Stdio};
use std::sync::Once;

pub const REGISTRY: &str = "localhost:5055";
pub const IMAGE: &str = "localhost:5055/crabploy-test/app";
static IMAGES: Once = Once::new();

fn docker_cli(args: &[&str]) -> bool {
    Command::new("docker")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Write a program at `to`, ready to run. Another process writes it: tests share this one, and a
/// child that another test starts while the file is open here holds it open too, so running it
/// would fail with "Text file busy".
pub fn install_program(content: &[u8], to: &std::path::Path) {
    let from = to.with_extension("src");
    std::fs::write(&from, content).unwrap();
    let done = Command::new("install")
        .args(["-m", "755"])
        .arg(&from)
        .arg(to)
        .status();
    assert!(done.unwrap().success(), "install {}", to.display());
    std::fs::remove_file(&from).unwrap();
}

/// The local registry's API answers `GET /v2/` with 200.
fn registry_answers() -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect("127.0.0.1:5055") else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    if s.write_all(b"GET /v2/ HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 32];
    matches!(s.read(&mut buf), Ok(n) if String::from_utf8_lossy(&buf[..n]).contains(" 200 "))
}

pub fn docker_available() -> bool {
    // The fast tier points the daemon at no Docker (scripts/test-fast.sh): the `docker` CLI may
    // still work on the machine (GitHub's runners), but the daemon under test cannot use it.
    if let Ok(socket) = std::env::var("CRABPLOY_DOCKER_SOCKET") {
        if !std::path::Path::new(&socket).exists() {
            return false;
        }
    }
    docker_cli(&["version"])
}

/// Why a Docker end-to-end test should not run here, if it should not.
/// On macOS, Docker Desktop and OrbStack stall existing host -> container connections for
/// about 5 s whenever another container starts or stops (reproduced with plain curl and
/// `docker run`, no Crabploy involved), which makes zero-downtime assertions meaningless.
/// `scripts/test-in-linux.sh` runs them inside Linux, like a real VPS.
pub fn skip_reason() -> Option<String> {
    if !docker_available() {
        return if std::env::var("CRABPLOY_REQUIRE_DOCKER").is_ok() {
            panic!("Docker is required but unavailable")
        } else {
            Some("no Docker".into())
        };
    }
    if cfg!(target_os = "macos") && std::env::var("CRABPLOY_ALLOW_MACOS").is_err() {
        return Some("macOS host networking stalls container traffic; run scripts/test-in-linux.sh (or set CRABPLOY_ALLOW_MACOS=1)".into());
    }
    None
}

/// Base images for the tests. CI fetches them before the tests and names its copies here
/// (scripts/ci-test-images.sh): registries limit how much GitHub's runners may download.
pub fn busybox_image() -> String {
    std::env::var("CRABPLOY_TEST_BUSYBOX").unwrap_or_else(|_| "busybox:1.37".into())
}
pub fn registry_image() -> String {
    std::env::var("CRABPLOY_TEST_REGISTRY_IMAGE").unwrap_or_else(|_| "registry:2".into())
}

/// A busybox web app. `index.html` says which version it is, `/up` is the health check and
/// `/cgi-bin/env` prints the container's environment. Its process runs as PID 1 with no signal
/// handler, so it would ignore Docker's SIGTERM and every stop would wait out the whole grace
/// period (10 s per swap, 30 s per recreate): `STOPSIGNAL SIGKILL` stops it at once.
fn dockerfile(version: &str, cmd: &str) -> String {
    let busybox = busybox_image();
    format!(
        "FROM {busybox}\n\
         RUN mkdir -p /www/cgi-bin && echo ok > /www/up && echo {version} > /www/index.html \
         && printf '#!/bin/sh\\necho \"Content-type: text/plain\"\\necho\\nenv\\n' > /www/cgi-bin/env \
         && printf '#!/bin/sh\\necho \"Content-type: text/plain\"\\necho\\nwget -qO- -T 3 \"http://$UPSTREAM\" 2>&1\\n' > /www/cgi-bin/fetch \
         && chmod +x /www/cgi-bin/env /www/cgi-bin/fetch\n\
         STOPSIGNAL SIGKILL\n\
         CMD {cmd}\n"
    )
}

/// Test binaries run as separate processes at the same time (`cargo test --workspace`), so the
/// registry and image setup is guarded by a lock directory that only one process can create.
struct SetupLock(std::path::PathBuf);
impl SetupLock {
    fn take() -> Self {
        let path = std::env::temp_dir().join("crabploy-test-images.lock");
        let started = std::time::Instant::now();
        loop {
            if std::fs::create_dir(&path).is_ok() {
                return Self(path);
            }
            // a lock older than 10 minutes belongs to a crashed run
            let stale = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > std::time::Duration::from_secs(600));
            if stale || started.elapsed() > std::time::Duration::from_secs(660) {
                let _ = std::fs::remove_dir(&path);
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
}
impl Drop for SetupLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Pushed last, so its presence means the whole current set is in the registry. Bump it when
/// `dockerfile` changes.
const IMAGE_REV: &str = "rev-2";

fn images_ready() -> bool {
    let out = Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "3",
            &format!("http://{REGISTRY}/v2/crabploy-test/app/tags/list"),
        ])
        .output();
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    // `rev-2`: the set built with `STOPSIGNAL SIGKILL`; an older set in the registry is rebuilt
    ["v1", "v2", "v3", "broken", "crash", "slow", IMAGE_REV]
        .iter()
        .all(|t| text.contains(&format!("\"{t}\"")))
}

pub fn ensure_test_images() {
    IMAGES.call_once(|| {
        let _lock = SetupLock::take();
        if images_ready() {
            return;
        }
        let running = Command::new("docker")
            .args(["ps", "-q", "-f", "name=crabploy-test-registry"])
            .output()
            .map(|o| !o.stdout.is_empty())
            .unwrap_or(false);
        if !running {
            docker_cli(&["rm", "-f", "crabploy-test-registry"]);
            let out = Command::new("docker")
                .args([
                    "run",
                    "-d",
                    "--name",
                    "crabploy-test-registry",
                    "-p",
                    "5055:5000",
                    &registry_image(),
                ])
                .output()
                .expect("run docker");
            assert!(
                out.status.success(),
                "could not start the local test registry: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            // the registry answers its API once it is up
            let wait = Deadline::new(
                "the local test registry to answer",
                std::time::Duration::from_secs(30),
            );
            while !registry_answers() {
                wait.tick_blocking();
            }
        }
        let serve = r#"["httpd","-f","-p","3000","-h","/www"]"#;
        let variants: [(&str, String); 5] = [
            ("v1", dockerfile("v1", serve)),
            ("v2", dockerfile("v2", serve)),
            ("v3", dockerfile("v3", serve)),
            // starts but never listens: must be rejected
            ("broken", dockerfile("broken", r#"["sleep","3600"]"#)),
            // exits at once: must be rejected fast
            (
                "crash",
                dockerfile("crash", r#"["sh","-c","echo boom-from-app; exit 1"]"#),
            ),
        ];
        let slow = dockerfile(
            "slow",
            r#"["sh","-c","sleep 2; exec httpd -f -p 3000 -h /www"]"#,
        );
        for (tag, df) in variants
            .iter()
            .map(|(t, d)| (*t, d.as_str()))
            .chain([("slow", slow.as_str()), (IMAGE_REV, variants[0].1.as_str())])
        {
            let dir = std::env::temp_dir().join(format!(
                "crabploy-img-{tag}-{}",
                crabployd::util::random_hex(3)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("Dockerfile"), df).unwrap();
            let reference = format!("{IMAGE}:{tag}");
            assert!(
                docker_cli(&["build", "-q", "-t", &reference, dir.to_str().unwrap()]),
                "build {tag}"
            );
            assert!(docker_cli(&["push", "-q", &reference]), "push {tag}");
            // so the test really pulls it again from the registry
            docker_cli(&["image", "rm", &reference]);
        }
    });
}

// ---------------------------------------------------------------------------------------
// A running daemon (API + proxy listener) for end-to-end tests.
// ---------------------------------------------------------------------------------------

use crabploy_types::{AppSpec, DeployRequest, StreamLine};

pub struct Daemon {
    pub state: Arc<State>,
    pub api: SocketAddr,
    pub proxy: SocketAddr,
}

pub async fn start_daemon_with(cfg: Config, store: Store) -> Daemon {
    let socket =
        std::env::var("CRABPLOY_DOCKER_SOCKET").unwrap_or_else(|_| "/var/run/docker.sock".into());
    let router = Arc::new(crabploy_proxy::router::Router::new());
    let certs = crabploy_proxy::tls::CertStore::new();
    let state = State::new(
        cfg,
        store,
        Docker::new(socket),
        router.clone(),
        certs.clone(),
    );
    let api = start_api(state.clone()).await;
    // As in `crabployd run`: routes and status follow a container that Docker restarts.
    tokio::spawn(crabployd::engine::follow_container_addresses(state.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    let opts = Arc::new(crabploy_proxy::server::HttpOpts {
        redirect_to_https: false,
        https_port: 443,
    });
    tokio::spawn(crabploy_proxy::server::serve_http(
        listener,
        router,
        certs,
        Arc::new(std::sync::RwLock::new(Default::default())),
        opts,
    ));
    Daemon { state, api, proxy }
}

pub async fn start_daemon() -> Daemon {
    start_daemon_with(test_config(18080), Store::open_memory().unwrap()).await
}

pub fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", crabployd::util::random_hex(3))
}

pub fn spec(app: &str, domain: &str) -> AppSpec {
    AppSpec {
        name: app.into(),
        id: String::new(),
        image: IMAGE.into(),
        domain: domain.into(),
        port: 3000,
        health: "/up".into(),
        protected: false,
        command: None,
        entrypoint: None,
        user: None,
        health_timeout: None,
        volumes: Vec::new(),
        strategy: Default::default(),
        group: String::new(),
        service: String::new(),
        kind: "app".into(),
        files: Vec::new(),
        preview: String::new(),
        preview_ttl_secs: 0,
        backup: None,
        routes: vec![],
        ports: vec![],
        network: None,
        build: None,
        required_env: Vec::new(),
        wanted_host: String::new(),
    }
}

pub fn parse_stream(body: &str) -> Vec<StreamLine> {
    body.lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).expect(l))
        .collect()
}

/// Deploy `tag` of the test image and return every line of the stream.
pub async fn deploy(
    d: &Daemon,
    spec: &AppSpec,
    tag: &str,
    env: &[(&str, &str)],
) -> Vec<StreamLine> {
    let req = DeployRequest {
        app: spec.clone(),
        tag: tag.into(),
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        registry: None,
        build: None,
    };
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{}/deploys", spec.name),
        Some(KEY),
        Some(&serde_json::to_string(&req).unwrap()),
    )
    .await;
    assert_eq!(r.status, 200, "deploy request failed: {}", r.body);
    parse_stream(&r.body)
}

pub fn result_of(lines: &[StreamLine]) -> &StreamLine {
    lines.last().expect("stream has a last line")
}

/// GET through the proxy with a Host header.
pub async fn get(proxy: SocketAddr, host: &str, path: &str) -> Result<(u16, String), String> {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let req = Request::builder()
        .uri(format!("http://{proxy}{path}"))
        .header("host", host)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = tokio::time::timeout(std::time::Duration::from_secs(5), client.request(req))
        .await
        .map_err(|_| "timeout".to_string())?
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    Ok((status, String::from_utf8_lossy(&body).trim().to_owned()))
}

/// A bounded wait on a condition: tests poll the real state with this instead of sleeping for
/// a guessed time.
///
/// ```ignore
/// let wait = Deadline::new("the container to exist", Duration::from_secs(30));
/// while containers_of(&d, &app).await.is_empty() {
///     wait.tick().await;
/// }
/// ```
pub struct Deadline {
    until: std::time::Instant,
    what: String,
}

impl Deadline {
    pub fn new(what: impl Into<String>, timeout: std::time::Duration) -> Deadline {
        Deadline {
            until: std::time::Instant::now() + timeout,
            what: what.into(),
        }
    }

    /// Fail if time is up, otherwise pause briefly before the next look.
    pub async fn tick(&self) {
        assert!(
            std::time::Instant::now() < self.until,
            "timed out waiting for {}",
            self.what
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    /// The same for code that runs on a plain thread.
    pub fn tick_blocking(&self) {
        assert!(
            std::time::Instant::now() < self.until,
            "timed out waiting for {}",
            self.what
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Wait until the wall clock is in a later second than `since` (Unix seconds): for state stamped
/// with one-second resolution (backup names, expiry times) that must come out later.
pub async fn next_second(since: i64) {
    let wait = Deadline::new("the next second", std::time::Duration::from_secs(3));
    while crabployd::util::now_secs() <= since {
        wait.tick().await;
    }
}

/// A curl loop: `workers` tasks hit `path` as fast as they can until `stop()`.
pub struct Loop {
    stop: Arc<std::sync::atomic::AtomicBool>,
    ok: Arc<std::sync::atomic::AtomicUsize>,
    failed: Arc<std::sync::atomic::AtomicUsize>,
    bodies: Arc<std::sync::Mutex<std::collections::BTreeMap<String, usize>>>,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

pub struct LoopResult {
    pub ok: usize,
    pub failed: usize,
    pub bodies: std::collections::BTreeMap<String, usize>,
}

impl Loop {
    pub fn start(proxy: SocketAddr, host: &str, path: &str, workers: usize) -> Loop {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let stop = Arc::new(AtomicBool::new(false));
        let ok = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
        let handles = (0..workers)
            .map(|_| {
                let (stop, ok, failed, bodies) =
                    (stop.clone(), ok.clone(), failed.clone(), bodies.clone());
                let (host, path) = (host.to_owned(), path.to_owned());
                tokio::spawn(async move {
                    while !stop.load(Ordering::SeqCst) {
                        match get(proxy, &host, &path).await {
                            Ok((200, body)) => {
                                ok.fetch_add(1, Ordering::SeqCst);
                                *bodies.lock().unwrap().entry(body).or_insert(0) += 1;
                            }
                            other => {
                                eprintln!("loop failure: {other:?}");
                                failed.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                })
            })
            .collect();
        Loop {
            stop,
            ok,
            failed,
            bodies,
            handles,
        }
    }

    /// Wait until `n` more requests than now have been answered with 200 (bounded): proof that
    /// traffic is flowing before or after whatever the test does next.
    pub async fn wait_for_more(&self, n: usize, timeout: std::time::Duration) {
        use std::sync::atomic::Ordering;
        let target = self.ok.load(Ordering::SeqCst) + n;
        let wait = Deadline::new(format!("{n} more answered requests"), timeout);
        while self.ok.load(Ordering::SeqCst) < target {
            wait.tick().await;
        }
    }

    /// Wait until the answer `body` has been seen `n` times: proof that traffic reached a version.
    pub async fn wait_for_body(&self, body: &str, n: usize, timeout: std::time::Duration) {
        let wait = Deadline::new(format!("{n} answers saying {body:?}"), timeout);
        while self.bodies.lock().unwrap().get(body).copied().unwrap_or(0) < n {
            wait.tick().await;
        }
    }

    /// Requests that failed so far (the loop keeps running).
    pub fn failed_so_far(&self) -> usize {
        self.failed.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn stop(self) -> LoopResult {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::SeqCst);
        for h in self.handles {
            let _ = h.await;
        }
        let bodies = self.bodies.lock().unwrap().clone();
        LoopResult {
            ok: self.ok.load(Ordering::SeqCst),
            failed: self.failed.load(Ordering::SeqCst),
            bodies,
        }
    }
}

/// Containers of an app that exist right now (any state).
pub async fn containers_of(d: &Daemon, app: &str) -> Vec<String> {
    d.state
        .docker
        .list_by_label(crabployd::docker::LABEL_APP, Some(app))
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect()
}

/// Remove everything an app left behind, so tests do not leak containers.
pub async fn cleanup(d: &Daemon, app: &str) {
    let _ = call(
        d.api,
        Method::DELETE,
        &format!("/v1/apps/{app}"),
        Some(KEY),
        None,
    )
    .await;
}

/// Removes an app's containers when dropped, also when the test fails before its own cleanup:
/// `let _leftovers = Leftovers(app.clone());` right after the app name is made.
pub struct Leftovers(pub String);

impl Drop for Leftovers {
    fn drop(&mut self) {
        let ids = Command::new("docker")
            .args([
                "ps",
                "-aq",
                "--filter",
                &format!("label={}={}", crabployd::docker::LABEL_APP, self.0),
            ])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        if !ids.is_empty() {
            let mut rm = Command::new("docker");
            rm.args(["rm", "-f"]).args(ids.split_whitespace());
            let _ = rm.stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

// ---------------------------------------------------------------------------------------
// A throwaway S3 server (Versity S3 Gateway) for the backup tests.
// ---------------------------------------------------------------------------------------

pub struct S3Server {
    pub name: String,
    pub port: u16,
}

pub const S3_ACCESS: &str = "crabploy-test-access";
pub const S3_SECRET: &str = "crabploy-test-secret-key";

impl S3Server {
    /// Start the server and wait until it answers. `None` if its image cannot be had.
    pub async fn start() -> Option<Self> {
        let image = std::env::var("CRABPLOY_TEST_S3_IMAGE")
            .unwrap_or_else(|_| "versity/versitygw:latest".into());
        let name = format!("crabploy-test-s3-{}", crabployd::util::random_hex(3));
        let port = free_port();
        let out = Command::new("docker")
            .args([
                "run",
                "-d",
                "--name",
                &name,
                "-p",
                &format!("127.0.0.1:{port}:7070"),
                "-v",
                "/data",
                "-e",
                &format!("ROOT_ACCESS_KEY={S3_ACCESS}"),
                "-e",
                &format!("ROOT_SECRET_KEY={S3_SECRET}"),
                &image,
                "posix",
                "/data",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            eprintln!(
                "S3 server did not start: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            return None;
        }
        let s = Self { name, port };
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                return Some(s);
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        eprintln!("S3 server never listened");
        None
    }

    pub fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn config(&self, bucket: &str, recipients: Vec<String>) -> crabploy_types::BackupConfig {
        crabploy_types::BackupConfig {
            endpoint: self.endpoint(),
            region: "us-east-1".into(),
            bucket: bucket.into(),
            prefix: "crabploy/test".into(),
            access_key: S3_ACCESS.into(),
            secret_key: S3_SECRET.into(),
            recipients,
            path_style: true,
            interval_hours: 24,
            keep_daily: 7,
            keep_weekly: 4,
        }
    }
}

impl Drop for S3Server {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", "-v", &self.name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}
