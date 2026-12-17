//! `crabployd upgrade` end to end (ADR 0036), with the real binary, real Docker and an app being
//! served: the success path (backup, swap, migrate, restart, the proxy gap measured), the
//! automatic rollback when the new version's migration fails and when it does not start, and the
//! upgrade asked for through the API.
//!
//! Two stand-ins replace what a test cannot have: a GitHub-shaped release server on loopback
//! (`CRABPLOY_API_URL`), and a `systemctl` on PATH that starts and stops the daemon as a process
//! (systemd's job on a real server; `tests/fixtures/fake-systemctl`). Neither is part of the
//! product: the upgrade calls `systemctl` as it would on a server.

mod common;

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener as StdListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use common::*;
use crabploy_types::{AuditResponse, UpgradeStatus};
use http_body_util::Full;
use hyper::Method;
use sha2::Digest;

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A GitHub-shaped release server: `/repos/Blankeos/crabploy/releases/latest` and the files.
/// `set` replaces the release it offers.
struct FakeGithub {
    addr: SocketAddr,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl FakeGithub {
    async fn start() -> FakeGithub {
        use hyper::service::service_fn;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let files: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Default::default();
        let f = files.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let f = f.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                        let body = f.lock().unwrap().get(req.uri().path()).cloned();
                        async move {
                            let (status, body) = match body {
                                Some(b) => (200, b),
                                None => (404, b"{\"message\":\"Not Found\"}".to_vec()),
                            };
                            Ok::<_, std::convert::Infallible>(
                                hyper::Response::builder()
                                    .status(status)
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(tcp), svc)
                        .await;
                });
            }
        });
        FakeGithub { addr, files }
    }

    /// Offer `crabployd` (these bytes) as release `tag`, with a correct checksum file.
    fn set(&self, tag: &str, binary: &[u8]) {
        let target = crabploy_release::this_target().expect("a release target");
        let name = crabploy_release::archive_name("crabployd", target);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut b = tar::Builder::new(&mut gz);
            let mut h = tar::Header::new_gnu();
            h.set_size(binary.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, format!("crabployd-{target}/crabployd"), binary)
                .unwrap();
            b.finish().unwrap();
        }
        let archive = gz.finish().unwrap();
        let sum: String = sha2::Sha256::digest(&archive)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let base = format!("http://{}/files", self.addr);
        let release = serde_json::json!({
            "tag_name": tag,
            "assets": [
                {"name": name, "url": format!("{base}/{name}"), "browser_download_url": format!("{base}/{name}")},
                {"name": format!("{name}.sha256"), "url": format!("{base}/{name}.sha256"),
                 "browser_download_url": format!("{base}/{name}.sha256")},
            ]
        });
        let mut f = self.files.lock().unwrap();
        f.insert(
            "/repos/Blankeos/crabploy/releases/latest".into(),
            release.to_string().into_bytes(),
        );
        f.insert(
            format!("/repos/Blankeos/crabploy/releases/tags/{tag}"),
            release.to_string().into_bytes(),
        );
        f.insert(format!("/files/{name}"), archive);
        f.insert(
            format!("/files/{name}.sha256"),
            format!("{sum}  {name}\n").into_bytes(),
        );
    }
}

/// A server laid out like a real one: an installed binary, a config, a data directory, and a
/// systemd stand-in that runs the daemon.
struct Server {
    work: PathBuf,
    bin: PathBuf,
    conf: PathBuf,
    data: PathBuf,
    api: SocketAddr,
    proxy: SocketAddr,
    github: SocketAddr,
}

impl Server {
    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        let path = format!(
            "{}:{}",
            self.work.join("fakebin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        c.env("PATH", path)
            .env("CRABPLOY_API_URL", format!("http://{}", self.github))
            .env("CRABPLOY_FAKE_SYSTEMD_DIR", &self.work)
            .env("CRABPLOY_FAKE_BIN", &self.bin)
            .env("CRABPLOY_FAKE_CONFIG", &self.conf)
            .env_remove("CRABPLOY_DOWNLOAD_TOKEN");
        c
    }

    fn systemctl(&self, args: &[&str]) -> bool {
        self.command(&self.work.join("fakebin/systemctl"))
            .args(args)
            .status()
            .unwrap()
            .success()
    }

    /// `crabployd upgrade ...` as the installed binary; returns (exit ok, output).
    async fn upgrade(&self, args: &[&str]) -> (bool, String) {
        let mut c = self.command(&self.bin);
        c.arg("upgrade").args(args).arg("--config").arg(&self.conf);
        let o = tokio::task::spawn_blocking(move || c.output().unwrap())
            .await
            .unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }

    fn status(&self) -> UpgradeStatus {
        crabployd::upgrade::read_status(&self.data).expect("a status file")
    }

    /// The version `/v1/health` reports, or None while nothing answers (a refused connection
    /// is expected during a restart).
    async fn version(&self) -> Option<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(self.api).await.ok()?;
        s.write_all(b"GET /v1/health HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await
            .ok()?;
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(5), s.read_to_string(&mut text))
            .await
            .ok()?
            .ok()?;
        let body = text.split("\r\n\r\n").nth(1)?;
        let v: serde_json::Value = serde_json::from_str(body).ok()?;
        v["version"].as_str().map(str::to_owned)
    }

    async fn wait_answering(&self) {
        let wait = Deadline::new("the daemon to answer", Duration::from_secs(60));
        while self.version().await.is_none() {
            wait.tick().await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.systemctl(&["stop", "crabployd"]);
    }
}

/// A shell script that answers `--version` like crabployd and fails at `fails_at`.
fn broken_crabployd(version: &str, fails_at: &str) -> Vec<u8> {
    format!(
        "#!/bin/sh\ncase \"$1\" in\n  --version) echo \"crabployd {version}\" ;;\n  {fails_at}) echo \"simulated failure in {fails_at}\" >&2; exit 1 ;;\n  migrate) echo \"store schema 0: nothing to migrate\" ;;\n  *) exit 1 ;;\nesac\n"
    )
    .into_bytes()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_backs_up_swaps_and_restarts_and_rolls_back_by_itself_while_apps_keep_serving() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    ensure_test_images();
    let work = std::env::temp_dir().join(format!(
        "crabploy-upgrade-{}",
        crabployd::util::random_hex(4)
    ));
    for d in ["bin", "fakebin", "data"] {
        std::fs::create_dir_all(work.join(d)).unwrap();
    }
    let original = std::fs::read(env!("CARGO_BIN_EXE_crabployd")).unwrap();
    let bin = work.join("bin/crabployd");
    std::fs::write(&bin, &original).unwrap();
    for (name, from) in [
        ("systemctl", "fake-systemctl"),
        ("journalctl", "fake-journalctl"),
    ] {
        let to = work.join("fakebin").join(name);
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(from),
            &to,
        )
        .unwrap();
        for p in [&to, &bin] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let (http_port, api_port) = (free_port(), free_port());
    let mut cfg = test_config(http_port);
    cfg.data_dir = work.join("data");
    cfg.api_listen = format!("127.0.0.1:{api_port}").parse().unwrap();
    let conf = work.join("server.toml");
    std::fs::write(&conf, cfg.to_file_text()).unwrap();
    let github = FakeGithub::start().await;
    let s = Server {
        bin: bin.clone(),
        conf,
        data: cfg.data_dir.clone(),
        api: cfg.api_listen,
        proxy: format!("127.0.0.1:{http_port}").parse().unwrap(),
        github: github.addr,
        work: work.clone(),
    };
    // in a test container as root, the upgrade also installs the upgrade units (phase 4)
    let in_container = Path::new("/.dockerenv").exists()
        && Command::new("id")
            .arg("-u")
            .output()
            .is_ok_and(|o| o.stdout.starts_with(b"0"));
    if in_container {
        std::fs::create_dir_all(crabployd::upgrade::SYSTEMD_DIR).unwrap();
    }
    assert!(s.systemctl(&["start", "crabployd"]));
    s.wait_answering().await;
    let this = crabploy_release::Version::this_build().to_string();
    let tag = format!("v{this}");

    // an app the whole time
    let app = unique("upg");
    let _leftovers = Leftovers(app.clone());
    let domain = format!("{app}.test");
    let req = crabploy_types::DeployRequest {
        app: spec(&app, &domain),
        tag: "v1".into(),
        env: Default::default(),
        registry: None,
        build: None,
    };
    let r = call(
        s.api,
        Method::POST,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        Some(&serde_json::to_string(&req).unwrap()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let curl = Loop::start(s.proxy, &domain, "/", 3);
    curl.wait_for_body("v1", 5, Duration::from_secs(30)).await;

    // ---- 1. success: backup, swap, migrate, restart ------------------------------------------
    github.set(&tag, &original);
    // how long visitors see no answer from the app: the first and the last failed request
    let meter_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let meter = tokio::spawn({
        let (stop, proxy, domain) = (meter_stop.clone(), s.proxy, domain.clone());
        async move {
            let (mut first, mut last) = (None, None);
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if !matches!(get(proxy, &domain, "/").await, Ok((200, _))) {
                    let now = std::time::Instant::now();
                    first.get_or_insert(now);
                    last = Some(now);
                }
                // a measurement interval, not a wait for a condition
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            first.zip(last).map(|(f, l)| l - f)
        }
    });
    let inode_before = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&bin).unwrap());
    let (ok, out) = s.upgrade(&["--force"]).await;
    assert!(ok, "{out}");
    let st = s.status();
    assert_eq!(st.state, UpgradeStatus::SUCCEEDED, "{out}");
    for step in [
        "checksum matches",
        "backed up",
        "stopping crabployd",
        "installed",
        "is answering",
    ] {
        assert!(
            st.steps.iter().any(|l| l.contains(step)),
            "no step {step:?} in {:#?}",
            st.steps
        );
    }
    assert_ne!(
        std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&bin).unwrap()),
        inode_before,
        "the binary was replaced by a rename, not written in place"
    );
    // the backup: owner-only, with everything needed to go back
    let backup = PathBuf::from(&st.backup_dir);
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for f in ["crabploy.db", "master.key", "server.toml", "crabployd"] {
            let m = std::fs::metadata(backup.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(m.permissions().mode() & 0o777, 0o600, "{f}");
        }
    }
    s.wait_answering().await;
    curl.wait_for_more(20, Duration::from_secs(30)).await;
    let gap = st
        .steps
        .iter()
        .find(|l| l.contains("after it stopped"))
        .cloned()
        .unwrap_or_default();
    meter_stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let unanswered = meter.await.unwrap();
    let refused_so_far = curl.failed_so_far();
    eprintln!(
        "MEASURED: upgrade restart: {gap}; the app was unanswered for {unanswered:?} (from the first to the last failed request); requests not answered with 200 during it: {refused_so_far}"
    );

    // ---- 2. the new version's migration fails: the previous one is put back -----------------
    github.set(&tag, &broken_crabployd(&this, "migrate"));
    let (ok, out) = s.upgrade(&["--force"]).await;
    assert!(!ok, "a failed upgrade exits non-zero: {out}");
    let st = s.status();
    assert_eq!(st.state, UpgradeStatus::ROLLED_BACK, "{out}");
    assert!(st.message.contains("migration failed"), "{}", st.message);
    assert_eq!(
        std::fs::read(&bin).unwrap(),
        original,
        "the previous binary is back"
    );
    assert_eq!(
        s.version().await.as_deref(),
        Some(this.as_str()),
        "and answering"
    );
    let r = call(
        s.api,
        Method::GET,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(
        r.status, 200,
        "the restored store still has the app: {}",
        r.body
    );

    // ---- 3. the new version does not start: the previous one is put back --------------------
    github.set(&tag, &broken_crabployd(&this, "run"));
    let (ok, out) = s.upgrade(&["--force", "--wait", "5"]).await;
    assert!(!ok, "{out}");
    let st = s.status();
    assert_eq!(st.state, UpgradeStatus::ROLLED_BACK, "{out}");
    assert!(
        st.steps.iter().any(|l| l.contains("did not start")),
        "{:#?}",
        st.steps
    );
    assert_eq!(std::fs::read(&bin).unwrap(), original);
    assert_eq!(s.version().await.as_deref(), Some(this.as_str()));

    // ---- 4. asked for through the API (the dashboard's button), run by the upgrade service ----
    if in_container {
        github.set(&tag, &original);
        let r = call(
            s.api,
            Method::POST,
            "/v1/server/upgrade",
            Some(KEY),
            Some(&serde_json::json!({"version": tag, "force": true}).to_string()),
        )
        .await;
        assert_eq!(r.status, 202, "{}", r.body);
        assert_eq!(s.status().state, UpgradeStatus::REQUESTED);
        // what crabployd-upgrade.path starts when the request file appears
        let (ok, out) = s.upgrade(&["--from-request"]).await;
        assert!(ok, "{out}");
        s.wait_answering().await;
        let st = s.status();
        assert_eq!(
            (st.state.as_str(), st.by.as_str()),
            (UpgradeStatus::SUCCEEDED, "bootstrap")
        );
        let audit: AuditResponse = serde_json::from_str(
            &call(s.api, Method::GET, "/v1/audit", Some(KEY), None)
                .await
                .body,
        )
        .unwrap();
        for action in ["upgrade-request", "upgrade"] {
            assert!(
                audit
                    .entries
                    .iter()
                    .any(|e| e.action == action && e.result == "ok"),
                "audit has {action}: {:?}",
                audit
                    .entries
                    .iter()
                    .map(|e| (&e.action, &e.result))
                    .collect::<Vec<_>>()
            );
        }
    } else {
        eprintln!("NOTE: the API-triggered upgrade runs only as root in the test container");
    }

    // only the newest backups are kept
    let kept = std::fs::read_dir(s.data.join("upgrade/backups"))
        .unwrap()
        .count();
    assert!(kept <= 3, "{kept} backups kept");

    // the app was never stopped: it answers its version through all of it
    curl.wait_for_more(20, Duration::from_secs(30)).await;
    let res = curl.stop().await;
    assert!(
        res.bodies.keys().all(|b| b == "v1"),
        "only the app's own answer: {:?}",
        res.bodies
    );
    eprintln!(
        "MEASURED: {} requests answered, {} refused across 4 upgrade runs (restarts)",
        res.ok, res.failed
    );
    drop(s);
    let _ = std::fs::remove_dir_all(work);
}
