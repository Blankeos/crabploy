//! Building on the server (ADR 0028), through the real binaries and real Docker: `crabploy
//! deploy` packs the folder, uploads it, the daemon builds the image with BuildKit and the engine
//! swaps it in. Needs Docker with the buildx plugin and the local `busybox` image; no internet.
//!
//! One long test on purpose: one daemon, one story, the builds cost seconds each. It prints
//! `MEASURED:` lines (upload size, build times, memory) for the report.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::common::*;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn client() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_BIN_EXE_crabployd"))
        .parent()?
        .join("crabploy");
    p.exists().then_some(p)
}

fn sh(cmd: &str) -> String {
    let o = Command::new("sh").args(["-c", cmd]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

fn images_of(app: &str) -> Vec<String> {
    sh(&format!(
        "docker images --format '{{{{.Repository}}}}:{{{{.Tag}}}}' 'crabploy-build/{app}'"
    ))
    .lines()
    .filter(|l| !l.is_empty())
    .map(str::to_owned)
    .collect()
}

fn docker_ids(app: &str) -> String {
    sh(&format!("docker ps -q --filter label=crabploy.app={app}"))
}

fn dockerfile(extra: &str) -> String {
    format!(
        "FROM {}\n\
         ARG TOKEN=none\n\
         RUN mkdir -p /www && echo ok > /www/up && echo \"building with token $TOKEN\"\n\
         COPY version.txt /www/index.html\n\
         COPY . /ctx\n\
         RUN ls -A /ctx > /www/ctx.txt\n\
         {extra}\
         STOPSIGNAL SIGKILL\n\
         CMD [\"httpd\",\"-f\",\"-p\",\"3000\",\"-h\",\"/www\"]\n",
        busybox_image()
    )
}

/// A project folder: Dockerfile, version.txt, crabploy.toml (four lines) and a .dockerignore.
fn project(root: &Path, app: &str, domain: &str, version: &str, args: &str) -> PathBuf {
    let dir = root.join(app);
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(dir.join("Dockerfile"), dockerfile("")).unwrap();
    std::fs::write(dir.join("version.txt"), format!("{version}\n")).unwrap();
    std::fs::write(dir.join("ignored.txt"), "left out\n").unwrap();
    std::fs::write(dir.join(".dockerignore"), "ignored.txt\n").unwrap();
    std::fs::write(
        dir.join("crabploy.toml"),
        if args.is_empty() {
            format!("name = \"{app}\"\nbuild = \".\"\nport = 3000\ndomain = \"{domain}\"\n")
        } else {
            format!("name = \"{app}\"\nport = 3000\ndomain = \"{domain}\"\n[build]\nargs = {{ {args} }}\n")
        },
    )
    .unwrap();
    dir
}

/// A running CLI with its output lines and the moment each arrived.
struct Running {
    child: Child,
    lines: Arc<Mutex<Vec<(Instant, String)>>>,
    readers: Vec<std::thread::JoinHandle<()>>,
}

impl Running {
    fn wait_for(&self, needle: &str, secs: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if self
                .lines
                .lock()
                .unwrap()
                .iter()
                .any(|(_, l)| l.contains(needle))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
    fn at(&self, needle: &str) -> Option<Instant> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .find(|(_, l)| l.contains(needle))
            .map(|(t, _)| *t)
    }
    fn finish(mut self) -> (i32, String) {
        let code = self.child.wait().unwrap().code().unwrap_or(-1);
        // the readers end when the process's output closes: then every line is in
        for r in self.readers.drain(..) {
            let _ = r.join();
        }
        let text = self
            .lines
            .lock()
            .unwrap()
            .iter()
            .map(|(_, l)| l.clone())
            .collect::<Vec<_>>()
            .join("\n");
        (code, text)
    }
}

/// Answer HTTP on this port from now on: what a build step that waits for it is waiting for.
fn open_gate(port: u16) {
    use std::io::{Read, Write};
    let gate = std::net::TcpListener::bind(("0.0.0.0", port)).unwrap();
    std::thread::spawn(move || {
        for mut s in gate.incoming().flatten() {
            let _ = s.read(&mut [0; 1024]);
            let _ = s.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 0\r\n\r\n");
        }
    });
}

/// The `docker build` processes of this test's apps (other tests build at the same time) end once
/// their builds are cancelled or fail.
async fn no_build_left_running(app: &str) {
    let wait = Deadline::new(
        "the docker builds of this test to end",
        Duration::from_secs(10),
    );
    while sh(&format!(
        "ps ax | grep '[d]ocker build' | grep -c 'crabploy-build/{app}'"
    )) != "0"
    {
        wait.tick().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn building_on_the_server_works_end_to_end() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    if !Command::new("docker")
        .args(["buildx", "version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        eprintln!("SKIPPED: the docker buildx plugin is not installed");
        return;
    }
    // the base image of the test Dockerfiles, so building needs no internet
    if sh(&format!(
        "docker image inspect {} >/dev/null 2>&1 && echo yes",
        busybox_image()
    )) != "yes"
    {
        assert!(Command::new("docker")
            .args(["pull", "-q", &busybox_image()])
            .status()
            .unwrap()
            .success());
    }
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir = std::env::temp_dir().join(format!("crabploy-bld-{}", crabployd::util::random_hex(4)));
    let projects = dir.join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let app = unique("bld");
    let domain = format!("{app}.test");
    let work = project(&projects, &app, &domain, "v1", "TOKEN = \"${BUILD_TOKEN}\"");

    // ---- a daemon, with a small keep count and upload limit so both can be tested ----------
    let (http_port, api_port) = (free_port(), free_port());
    let config = dir.join("server.toml");
    let data = dir.join("data");
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
            "--http-listen",
            &format!("127.0.0.1:{http_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api_port}"),
        ])
        .output()
        .unwrap();
    assert!(init.status.success());
    fast_health_probes(&config);
    // this test looks inside previews; who can open them is tested on its own (ADR 0043)
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("\n[previews]\nprotect = false\n");
    std::fs::write(&config, text).unwrap();
    let key = String::from_utf8_lossy(&init.stdout)
        .lines()
        .find_map(|l| {
            l.rsplit(": ")
                .next()
                .filter(|k| k.starts_with("cb_"))
                .map(str::to_owned)
        })
        .unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(
        text.contains("build_keep_images = 3") && text.contains("build_max_context_mb = 256"),
        "{text}"
    );
    let text = text
        .replace("build_keep_images = 3", "build_keep_images = 2")
        .replace("build_max_context_mb = 256", "build_max_context_mb = 1")
        .replace("build_timeout_secs = 900", "build_timeout_secs = 15");
    std::fs::write(&config, text).unwrap();
    let server = Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let daemon_pid = server.0.id();
    let api: std::net::SocketAddr = format!("127.0.0.1:{api_port}").parse().unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let proxy: std::net::SocketAddr = format!("127.0.0.1:{http_port}").parse().unwrap();
    let cfg = dir.join("cfg");

    let cli_env = {
        let (client, cfg, key) = (client.clone(), cfg.clone(), key.clone());
        move |work: PathBuf, args: Vec<String>| -> Command {
            let mut c = Command::new(&client);
            c.current_dir(work)
                .env_clear()
                .env("PATH", std::env::var("PATH").unwrap_or_default())
                .env("CRABPLOY_CONFIG_DIR", &cfg)
                .env("CRABPLOY_SERVER", format!("http://{api}"))
                .env("CRABPLOY_TOKEN", &key)
                .env("BUILD_TOKEN", "hunter2-super-secret")
                .args(args);
            c
        }
    };
    let cli = {
        let cli_env = cli_env.clone();
        move |work: PathBuf, args: &[&str]| {
            let c = cli_env(work, args.iter().map(|a| a.to_string()).collect());
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut c = c;
                    let o = c.output().unwrap();
                    (
                        o.status.code().unwrap_or(-1),
                        String::from_utf8_lossy(&o.stdout).into_owned(),
                        String::from_utf8_lossy(&o.stderr).into_owned(),
                    )
                })
                .await
                .unwrap()
            }
        }
    };
    let spawn_cli = {
        let cli_env = cli_env.clone();
        move |work: PathBuf, args: &[&str]| -> Running {
            let mut c = cli_env(work, args.iter().map(|a| a.to_string()).collect());
            let mut child = c
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let lines = Arc::new(Mutex::new(Vec::new()));
            let mut readers = Vec::new();
            for stream in [
                child
                    .stdout
                    .take()
                    .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                child
                    .stderr
                    .take()
                    .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            ]
            .into_iter()
            .flatten()
            {
                let lines = lines.clone();
                readers.push(std::thread::spawn(move || {
                    for l in BufReader::new(stream).lines().map_while(Result::ok) {
                        lines.lock().unwrap().push((Instant::now(), l));
                    }
                }));
            }
            Running {
                child,
                lines,
                readers,
            }
        }
    };

    // ---- 1. the first deploy: four lines of toml and a folder with a Dockerfile -------------
    let t0 = Instant::now();
    let (c, out, err) = cli(work.clone(), &["deploy", "--json"]).await;
    let cold = t0.elapsed();
    assert_eq!(c, 0, "{out}\n{err}");
    assert!(
        out.contains("\"event\":\"upload\""),
        "the upload is announced: {out}"
    );
    assert!(
        out.contains("\"event\":\"build\",\"status\":\"started\""),
        "{out}"
    );
    assert!(
        out.contains("\"event\":\"build\",\"status\":\"ok\""),
        "{out}"
    );
    let upload_bytes = out
        .lines()
        .find(|l| l.contains("\"event\":\"upload\""))
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .and_then(|v| v["bytes"].as_u64())
        .unwrap_or(0);
    eprintln!("MEASURED: first deploy (upload + cold build + health check + swap) {cold:?}, context upload {upload_bytes} bytes compressed");
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v1".into()));
    // .dockerignore and the default .git rule: the image holds what the context allowed
    let (_, listing) = get(proxy, &domain, "/ctx.txt").await.unwrap();
    assert!(
        listing.contains("version.txt") && listing.contains("Dockerfile"),
        "{listing}"
    );
    assert!(
        !listing.contains("ignored.txt"),
        ".dockerignore is honoured: {listing}"
    );
    assert!(
        !listing.contains(".git"),
        ".git is left out by default: {listing}"
    );
    assert_eq!(images_of(&app).len(), 1);

    // ---- 2. the secret build argument never shows up anywhere --------------------------------
    assert!(
        !out.contains("hunter2-super-secret"),
        "a build argument value must not appear in the deploy stream: {out}"
    );
    assert!(
        out.contains("building with token ***"),
        "it is replaced in the log: {out}"
    );
    let (c, log, _) = cli(work.clone(), &["logs", &app, "--build"]).await;
    assert_eq!(c, 0, "{log}");
    assert!(log.contains("building with token ***") && !log.contains("hunter2-super-secret"));
    let (c, audit, _) = cli(work.clone(), &["audit", "--json"]).await;
    assert_eq!(c, 0, "{audit}");
    assert!(
        audit.contains("\"action\":\"build\""),
        "a build is audited: {audit}"
    );
    assert!(
        audit.contains("build args: TOKEN"),
        "only the NAME is audited: {audit}"
    );
    assert!(!audit.contains("hunter2-super-secret"), "{audit}");
    let (c, st, _) = cli(work.clone(), &["status", "--json"]).await;
    assert_eq!(c, 0);
    assert!(!st.contains("hunter2-super-secret"));
    assert!(
        !String::from_utf8_lossy(&std::fs::read(data.join("crabploy.db")).unwrap())
            .contains("hunter2-super-secret"),
        "the stored definitions never hold a build argument value"
    );

    // ---- 3. change the code and redeploy under a curl loop: no failed request ----------------
    std::fs::write(work.join("version.txt"), "v2\n").unwrap();
    let curl = Loop::start(proxy, &domain, "/", 3);
    let t1 = Instant::now();
    let (c, out2, err) = cli(work.clone(), &["deploy", "--json"]).await;
    let cached = t1.elapsed();
    curl.wait_for_body("v2", 20, Duration::from_secs(10)).await;
    let r = curl.stop().await;
    assert_eq!(c, 0, "{out2}\n{err}");
    eprintln!(
        "MEASURED: redeploy with the layer cache {cached:?}; {} requests during it, {} failed",
        r.ok + r.failed,
        r.failed
    );
    assert_eq!(
        r.failed, 0,
        "no request fails during a build and swap: {:?}",
        r.bodies
    );
    assert!(
        r.bodies.contains_key("v1") && r.bodies.contains_key("v2"),
        "{:?}",
        r.bodies
    );
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v2".into()));
    assert_eq!(images_of(&app).len(), 2);

    // ---- 4. a broken Dockerfile: the build fails, the old version keeps serving --------------
    std::fs::write(
        work.join("Dockerfile"),
        dockerfile("RUN echo about-to-fail && false\n"),
    )
    .unwrap();
    std::fs::write(work.join("version.txt"), "v3-broken\n").unwrap();
    let (c, out3, err3) = cli(work.clone(), &["deploy", "--json"]).await;
    assert_eq!(
        c, 4,
        "a failed build is a rejected deploy (exit 4): {out3}\n{err3}"
    );
    assert!(out3.contains("\"code\":\"build_failed\""), "{out3}");
    assert!(
        out3.contains("about-to-fail"),
        "the failing step is in the error: {out3}"
    );
    assert!(out3.contains("still serving"), "{out3}");
    assert_eq!(
        get(proxy, &domain, "/").await.unwrap(),
        (200, "v2".into()),
        "the old version kept serving"
    );
    let (_, log, _) = cli(work.clone(), &["logs", &app, "--build"]).await;
    assert!(
        log.contains("about-to-fail"),
        "the build log keeps the failure: {log}"
    );
    let (_, st, _) = cli(work.clone(), &["status", "--json"]).await;
    assert!(
        st.contains(&format!("\"name\":\"{app}\"")) && st.contains("healthy"),
        "{st}"
    );
    // and a missing Dockerfile is a plain usage error before anything is sent
    std::fs::rename(work.join("Dockerfile"), work.join("Dockerfile.bak")).unwrap();
    let (c, out_nf, err_nf) = cli(work.clone(), &["deploy", "--json"]).await;
    assert_eq!(c, 2, "{out_nf}\n{err_nf}");
    assert!(out_nf.contains("no Dockerfile"), "{out_nf}");
    std::fs::rename(work.join("Dockerfile.bak"), work.join("Dockerfile")).unwrap();
    std::fs::write(work.join("Dockerfile"), dockerfile("")).unwrap();

    // ---- 5. rollback reuses the image: no build, back to v1 ---------------------------------
    let t2 = Instant::now();
    let (c, rb, err) = cli(work.clone(), &["rollback", &app, "--json"]).await;
    assert_eq!(c, 0, "{rb}\n{err}");
    eprintln!(
        "MEASURED: rollback to the previous build {:?}",
        t2.elapsed()
    );
    assert!(
        !rb.contains("\"event\":\"build\""),
        "a rollback never builds: {rb}"
    );
    assert!(!rb.contains("\"event\":\"upload\""), "{rb}");
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v1".into()));

    // ---- 6. pruning: only the newest `build_keep_images` (2) stay ----------------------------
    for v in ["v4", "v5", "v6"] {
        std::fs::write(work.join("version.txt"), format!("{v}\n")).unwrap();
        let (c, o, e) = cli(work.clone(), &["deploy", "--json"]).await;
        assert_eq!(c, 0, "{v}: {o}\n{e}");
    }
    assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v6".into()));
    let kept = images_of(&app);
    assert_eq!(
        kept.len(),
        2,
        "the server keeps the last 2 builds: {kept:?}"
    );
    // a rollback to an image that was pruned says so plainly
    let (_, deploys, _) = {
        let r = call(
            api,
            hyper::Method::GET,
            &format!("/v1/apps/{app}/deploys"),
            Some(&key),
            None,
        )
        .await;
        (r.status, r.body, ())
    };
    let first_id = serde_json::from_str::<serde_json::Value>(&deploys).unwrap()["deploys"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|d| d["status"] == "superseded" || d["status"] == "live")
        .map(|d| d["deploy_id"].as_str().unwrap().to_owned())
        .unwrap();
    let (c, o, _) = cli(
        work.clone(),
        &["rollback", &app, "--to", &first_id, "--json"],
    )
    .await;
    assert_ne!(c, 0, "that build was pruned: {o}");
    assert!(o.contains("no longer on this server"), "{o}");
    assert_eq!(
        get(proxy, &domain, "/").await.unwrap(),
        (200, "v6".into()),
        "still serving"
    );

    // ---- 7. a preview builds its own image and takes it away with it -------------------------
    std::fs::write(work.join("version.txt"), "pv\n").unwrap();
    let (c, o, e) = cli(work.clone(), &["deploy", "--preview", "pr-1", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    let pv_host = format!("pr-1.{domain}");
    assert_eq!(get(proxy, &pv_host, "/").await.unwrap(), (200, "pv".into()));
    assert_eq!(
        get(proxy, &domain, "/").await.unwrap(),
        (200, "v6".into()),
        "production untouched"
    );
    let pv_name = format!("{app}--pr-1");
    assert_eq!(images_of(&pv_name).len(), 1);
    let (c, o, _) = cli(
        work.clone(),
        &["destroy", &app, "--preview", "pr-1", "--yes", "--json"],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    assert!(
        images_of(&pv_name).is_empty(),
        "the preview's image is removed with it"
    );
    assert!(docker_ids(&pv_name).is_empty());

    // ---- 8. too big an upload is refused with a plain message --------------------------------
    {
        use std::io::Read;
        let mut junk = vec![0u8; 3 * 1024 * 1024];
        std::fs::File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut junk)
            .unwrap();
        std::fs::write(work.join("big.bin"), junk).unwrap();
        std::fs::write(work.join("version.txt"), "big\n").unwrap();
        let (c, o, e) = cli(work.clone(), &["deploy", "--json"]).await;
        assert_eq!(c, 2, "{o}\n{e}");
        assert!(o.contains("bigger than this server allows"), "{o}");
        assert!(o.contains("dockerignore"), "the hint says what to do: {o}");
        assert_eq!(get(proxy, &domain, "/").await.unwrap(), (200, "v6".into()));
        std::fs::remove_file(work.join("big.bin")).unwrap();
    }
    assert!(
        std::fs::read_dir(data.join("builds"))
            .map(|d| d
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().ends_with(".part")))
            .unwrap_or(true),
        "a refused upload leaves nothing behind"
    );

    // ---- 9. two deploys at once: one build at a time -----------------------------------------
    let first = project(
        &projects,
        &format!("{app}a"),
        &format!("{app}a.test"),
        "a",
        "",
    );
    let second = project(
        &projects,
        &format!("{app}b"),
        &format!("{app}b.test"),
        "b",
        "",
    );
    // A's build goes on until the test lets it finish, so B always finds it running
    let gate = free_port();
    std::fs::write(
        first.join("Dockerfile"),
        dockerfile(&format!(
            "RUN i=0; host=$(ip route | awk '/^default/ {{ print $3 }}'); \
             until wget -q -T 1 -O /dev/null http://$host:{gate}/; do \
             i=$((i+1)); [ $i -lt 600 ] || exit 1; sleep 0.1; done\n"
        )),
    )
    .unwrap();
    let a = spawn_cli(first.clone(), &["deploy", "--json"]);
    assert!(
        a.wait_for("\"status\":\"started\"", 30),
        "A started its build"
    );
    let b = spawn_cli(second.clone(), &["deploy", "--json"]);
    assert!(
        b.wait_for("\"status\":\"queued\"", 30),
        "B waits for A's build"
    );
    let (a_started, b_queued) = (
        a.at("\"event\":\"build\",\"status\":\"started\"").unwrap(),
        b.at("queued").unwrap(),
    );
    // while B waits, `status` shows who is building and who is queued
    let (_, st, _) = cli(work.clone(), &["status", "--json"]).await;
    assert!(
        st.contains("\"build\":\"building\"") && st.contains("\"build\":\"queued\""),
        "{st}"
    );
    open_gate(gate);
    // B's build must start only after A's build is over (the lines carry their arrival time)
    assert!(
        b.wait_for("\"event\":\"build\",\"status\":\"started\"", 60),
        "B's build started"
    );
    // A's and B's lines come from two processes, so A's may reach the test a moment after B's
    assert!(
        a.wait_for("\"event\":\"build\",\"status\":\"ok\"", 10),
        "A's build finished"
    );
    let a_build_ok = a.at("\"event\":\"build\",\"status\":\"ok\"").unwrap();
    let b_build_started = b.at("\"event\":\"build\",\"status\":\"started\"").unwrap();
    assert!(
        b_build_started + Duration::from_millis(300) >= a_build_ok,
        "two builds ran at once: B started {:?} before A finished",
        a_build_ok.saturating_duration_since(b_build_started)
    );
    eprintln!(
        "MEASURED: second build waited {:?} for the first",
        b_build_started.saturating_duration_since(b_queued)
    );
    let (ca, out_a) = a.finish();
    let (cb, out_b) = b.finish();
    assert_eq!((ca, cb), (0, 0), "{out_a}\n{out_b}");
    assert!(b_queued >= a_started);
    assert_eq!(
        get(proxy, &format!("{app}a.test"), "/").await.unwrap(),
        (200, "a".into())
    );
    assert_eq!(
        get(proxy, &format!("{app}b.test"), "/").await.unwrap(),
        (200, "b".into())
    );

    // ---- 10. Ctrl-C on the laptop cancels the build on the server ---------------------------
    let slow_c = project(
        &projects,
        &format!("{app}c"),
        &format!("{app}c.test"),
        "c",
        "",
    );
    std::fs::write(slow_c.join("Dockerfile"), dockerfile("RUN sleep 120\n")).unwrap();
    let mut cc = spawn_cli(slow_c.clone(), &["deploy", "--json"]);
    assert!(cc.wait_for("\"event\":\"build\",\"status\":\"started\"", 30));
    assert!(cc.wait_for("sleep 120", 30), "the slow step is running");
    cc.child.kill().unwrap();
    let _ = cc.child.wait();
    let mut freed = false;
    for _ in 0..60 {
        let (_, st, _) = cli(work.clone(), &["status", "--json"]).await;
        if !st.contains("\"build\":\"building\"") && !st.contains("\"build\":\"queued\"") {
            freed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        freed,
        "the build was cancelled and the build slot is free again"
    );
    no_build_left_running(&app).await;
    assert!(
        std::fs::read_dir(data.join("builds"))
            .map(|d| d.flatten().all(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                !n.starts_with("work-") && !n.ends_with(".tgz") && !n.ends_with(".part")
            }))
            .unwrap_or(true),
        "the working copy and the upload are gone"
    );
    // a deploy right after goes through: the queue is not stuck
    std::fs::write(slow_c.join("Dockerfile"), dockerfile("")).unwrap();
    let (c, o, e) = cli(slow_c.clone(), &["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert_eq!(
        get(proxy, &format!("{app}c.test"), "/").await.unwrap(),
        (200, "c".into())
    );

    // ---- 10b. a build that runs too long is stopped (the limit is 15 s in this test) ------------
    let t3 = Instant::now();
    std::fs::write(work.join("Dockerfile"), dockerfile("RUN sleep 120\n")).unwrap();
    std::fs::write(work.join("version.txt"), "slow\n").unwrap();
    let (c, o, e) = cli(work.clone(), &["deploy", "--json"]).await;
    assert_eq!(
        c, 4,
        "a build over the limit is a rejected deploy: {o}\n{e}"
    );
    assert!(
        o.contains("took longer than 15 seconds and was stopped"),
        "{o}"
    );
    assert!(
        t3.elapsed() < Duration::from_secs(40),
        "it stopped at the limit, not later"
    );
    assert_eq!(
        get(proxy, &domain, "/").await.unwrap(),
        (200, "v6".into()),
        "the old version kept serving"
    );
    no_build_left_running(&app).await;
    std::fs::write(work.join("Dockerfile"), dockerfile("")).unwrap();

    // ---- 11. what the server program cost ----------------------------------------------------
    let status = std::fs::read_to_string(format!("/proc/{daemon_pid}/status")).unwrap_or_default();
    let line = |k: &str| {
        status
            .lines()
            .find(|l| l.starts_with(k))
            .unwrap_or("")
            .to_owned()
    };
    eprintln!(
        "MEASURED: crabployd after all the builds: {} / {}",
        line("VmRSS"),
        line("VmHWM")
    );

    // ---- clean up ----------------------------------------------------------------------------
    for a in [
        app.clone(),
        format!("{app}a"),
        format!("{app}b"),
        format!("{app}c"),
    ] {
        let (c, o, _) = cli(work.clone(), &["destroy", &a, "--yes", "--json"]).await;
        assert_eq!(c, 0, "{o}");
        assert!(
            images_of(&a).is_empty(),
            "destroy removes the built images of {a}"
        );
    }
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
