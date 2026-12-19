//! Building on the deployer's machine and uploading the image (`crabploy deploy --build local`,
//! ADR 0031), through the real binaries and real Docker: the CLI builds with buildx for the
//! server's platform, `docker save`s the image, uploads it, and the daemon loads it and swaps it
//! in like an image it built itself. The first test needs no Docker.

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use crate::common::*;
use crabployd::config::Config;
use crabployd::store::Store;
use hyper::Method;

fn config(http_port: u16, extra: &str) -> Config {
    let hash = crabployd::auth::hash_key(KEY);
    // a run of its own: this daemon only ever sweeps up containers it made
    let run = crabployd::util::random_hex(4);
    let dir = std::env::temp_dir().join(format!("crabploy-lb-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg: Config = toml::from_str(&format!(
        "host = \"deploy.test\"\nbootstrap_key_hash = \"{hash}\"\nserver_id = \"test-{run}\"\ntls = false\n\
         http_listen = \"127.0.0.1:{http_port}\"\napi_listen = \"127.0.0.1:0\"\n\
         data_dir = \"{}\"\ndrain_secs = 2\nhealth_deadline_secs = 20\nhealth_interval_ms = 50\n{extra}",
        dir.display()
    ))
    .unwrap();
    cfg.validate().unwrap();
    // this file looks inside previews; who can open them is tested on its own (ADR 0043)
    cfg.previews.protect = false;
    cfg
}

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

const UPLOAD_ID: &str = "0123456789abcdef0123456789abcdef";

async fn put_piece(api: std::net::SocketAddr, query: &str, bytes: usize) -> Reply {
    call(
        api,
        Method::PUT,
        &format!("/v1/apps/lbapp/context/{UPLOAD_ID}?offset=0&last=1{query}"),
        Some(KEY),
        Some(&"x".repeat(bytes)),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_uploaded_image_has_its_own_size_limit() {
    let state = test_state(config(free_port(), "build_max_image_mb = 1\n"));
    let api = start_api(state).await;
    let size = 1536 * 1024; // 1.5 MB: over the image limit, far under the context one
    let r = put_piece(api, "&kind=image", size).await;
    assert_eq!(r.status, 413, "{}", r.body);
    assert!(
        r.body.contains("the image is bigger") && r.body.contains("build_max_image_mb"),
        "{}",
        r.body
    );
    let r = put_piece(api, "", size).await;
    assert_eq!(
        r.status, 200,
        "the same bytes as a build context are fine: {}",
        r.body
    );
}

async fn put_at(
    api: std::net::SocketAddr,
    app: &str,
    id: &str,
    query: &str,
    bytes: usize,
) -> Reply {
    call(
        api,
        Method::PUT,
        &format!("/v1/apps/{app}/context/{id}?{query}"),
        Some(KEY),
        Some(&"x".repeat(bytes)),
    )
    .await
}

/// The first piece decides whether an upload is a build context or an image: a context cannot
/// switch to the larger image limit halfway.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_keeps_the_kind_of_its_first_piece() {
    let state = test_state(config(
        free_port(),
        "build_max_context_mb = 1\nbuild_max_image_mb = 8\n",
    ));
    let api = start_api(state).await;
    let piece = 600 * 1024;
    let r = put_at(api, "lbapp", UPLOAD_ID, "offset=0", piece).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // the second piece claims to be an image: still a context, and 1.2 MB is over its limit
    let r = put_at(
        api,
        "lbapp",
        UPLOAD_ID,
        &format!("offset={piece}&last=1&kind=image"),
        piece,
    )
    .await;
    assert_eq!(r.status, 413, "{}", r.body);
    assert!(r.body.contains("build_max_context_mb"), "{}", r.body);
}

/// An upload sent as an image (with the image's limit) is never unpacked as a build context.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_sent_as_an_image_is_never_built_as_a_context() {
    let state = test_state(config(free_port(), ""));
    let api = start_api(state.clone()).await;
    assert_eq!(put_piece(api, "&kind=image", 1024).await.status, 200);
    let mut app = spec("lbapp", "lbapp.test");
    app.image = String::new();
    app.build = Some(crabploy_types::BuildSpec {
        dockerfile: "Dockerfile".into(),
    });
    let req = crabploy_types::DeployRequest {
        app,
        tag: "latest".into(),
        env: Default::default(),
        registry: None,
        build: Some(crabploy_types::BuildRequest {
            context: UPLOAD_ID.into(),
            args: Default::default(),
            no_cache: false,
            image: None,
        }),
    };
    let r = call(
        api,
        Method::POST,
        "/v1/apps/lbapp/deploys",
        Some(KEY),
        Some(&serde_json::to_string(&req).unwrap()),
    )
    .await;
    assert!(r.body.contains("sent as an image"), "{}", r.body);
    assert!(!crabployd::build::context_file(&state, "lbapp", UPLOAD_ID).exists());
}

/// One app cannot pile up uploads nobody deploys until the disk is full; other apps are not
/// held back by it.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_may_have_only_a_few_uploads_waiting() {
    let state = test_state(config(free_port(), ""));
    let api = start_api(state).await;
    let id = |n: u32| format!("{n:032x}");
    for n in 0..4 {
        let r = put_at(api, "lbapp", &id(n), "offset=0&last=1", 1024).await;
        assert_eq!(r.status, 200, "upload {n}: {}", r.body);
    }
    let r = put_at(api, "lbapp", &id(4), "offset=0&last=1", 1024).await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert!(r.body.contains("4 uploads waiting"), "{}", r.body);
    // sending an upload again from the start is not a new one
    let r = put_at(api, "lbapp", &id(0), "offset=0&last=1", 1024).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // an app whose name starts the same is counted on its own
    let r = put_at(api, "lbapp-api", &id(4), "offset=0&last=1", 1024).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_uploaded_image_whose_checksum_does_not_match_is_never_loaded() {
    let state = test_state(config(free_port(), ""));
    let api = start_api(state.clone()).await;
    let size = 64 * 1024;
    assert_eq!(put_piece(api, "&kind=image", size).await.status, 200);
    let mut app = spec("lbapp", "lbapp.test");
    app.image = String::new();
    app.build = Some(crabploy_types::BuildSpec {
        dockerfile: "Dockerfile".into(),
    });
    let req = crabploy_types::DeployRequest {
        app,
        tag: "latest".into(),
        env: Default::default(),
        registry: None,
        build: Some(crabploy_types::BuildRequest {
            context: UPLOAD_ID.into(),
            args: Default::default(),
            no_cache: false,
            image: Some(crabploy_types::UploadedImage {
                tag: format!("crabploy.local/lbapp:{UPLOAD_ID}"),
                bytes: size as u64,
                sha256: "0".repeat(64),
            }),
        }),
    };
    let r = call(
        api,
        Method::POST,
        "/v1/apps/lbapp/deploys",
        Some(KEY),
        Some(&serde_json::to_string(&req).unwrap()),
    )
    .await;
    assert!(r.body.contains("damaged"), "{}", r.body);
    assert!(
        !crabployd::build::context_file(&state, "lbapp", UPLOAD_ID).exists(),
        "the damaged upload is removed"
    );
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

fn images(repo: &str) -> Vec<String> {
    sh(&format!(
        "docker images --format '{{{{.Repository}}}}:{{{{.Tag}}}}' '{repo}'"
    ))
    .lines()
    .filter(|l| !l.is_empty())
    .map(str::to_owned)
    .collect()
}

fn dockerfile(extra: &str) -> String {
    format!(
        "FROM {}\nRUN mkdir -p /www && echo ok > /www/up\nCOPY version.txt /www/index.html\n{extra}STOPSIGNAL SIGKILL\n\
         CMD [\"httpd\",\"-f\",\"-p\",\"3000\",\"-h\",\"/www\"]\n",
        busybox_image()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_built_here_is_uploaded_loaded_and_swapped_in() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    if sh("docker buildx version >/dev/null 2>&1 && echo yes") != "yes" {
        eprintln!("SKIPPED: the docker buildx plugin is not installed");
        return;
    }
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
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
    let d = start_daemon_with(config(free_port(), ""), Store::open_memory().unwrap()).await;
    let app = unique("lb");
    let domain = format!("{app}.test");
    let work = std::env::temp_dir().join(format!(
        "crabploy-lb-proj-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("Dockerfile.prod"), dockerfile("")).unwrap();
    std::fs::write(work.join("version.txt"), "v1\n").unwrap();
    // `build` names the Dockerfile; CRABPLOY_BUILD=local (as a CI job would set it) builds here
    std::fs::write(
        work.join("crabploy.toml"),
        format!(
            "name = \"{app}\"\nbuild = \"Dockerfile.prod\"\nport = 3000\ndomain = \"{domain}\"\n"
        ),
    )
    .unwrap();
    let cli = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let (client, work, api) = (client.clone(), work.clone(), d.api);
        async move {
            tokio::task::spawn_blocking(move || {
                let o = Command::new(&client)
                    .current_dir(&work)
                    .args(args)
                    .env_clear()
                    .env("PATH", std::env::var("PATH").unwrap_or_default())
                    .env("CRABPLOY_CONFIG_DIR", work.join(".cfg"))
                    .env("CRABPLOY_SERVER", format!("http://{api}"))
                    .env("CRABPLOY_TOKEN", KEY)
                    .env("CRABPLOY_BUILD", "local")
                    .output()
                    .unwrap();
                (
                    o.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&o.stdout).into_owned(),
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                )
            })
            .await
            .unwrap()
        }
    };
    let upload = |out: &str| -> (u64, u64) {
        let v: serde_json::Value = out
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find(|v| v["event"] == "upload")
            .unwrap_or_default();
        (
            v["bytes"].as_u64().unwrap_or(0),
            v["image_bytes"].as_u64().unwrap_or(0),
        )
    };

    // ---- 1. built here, uploaded, loaded, live ----------------------------------------------
    let t0 = Instant::now();
    let (c, out, err) = cli(&["deploy", "--json"]).await;
    assert_eq!(c, 0, "{out}\n{err}");
    assert!(
        out.lines()
            .next()
            .unwrap_or_default()
            .contains("\"build_mode\":\"local-upload\""),
        "the mode comes first: {out}"
    );
    assert!(out.contains("on this machine"), "the build ran here: {out}");
    assert!(
        out.contains("\"kind\":\"image\""),
        "the image was uploaded: {out}"
    );
    assert!(
        out.contains("\"event\":\"load\",\"status\":\"ok\""),
        "the server loaded it: {out}"
    );
    let (packed, raw) = upload(&out);
    eprintln!(
        "MEASURED: first local build + upload + load + swap {:?}; image {raw} bytes, uploaded {packed} bytes compressed",
        t0.elapsed()
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    assert_eq!(
        images(&format!("crabploy-build/{app}")).len(),
        1,
        "named like a server build"
    );
    assert!(
        images(&format!("crabploy.local/{app}")).is_empty(),
        "the upload's own tag is gone"
    );

    // ---- 2. a code change under a curl loop: no failed request ------------------------------
    std::fs::write(work.join("version.txt"), "v2\n").unwrap();
    let curl = Loop::start(d.proxy, &domain, "/", 3);
    let t1 = Instant::now();
    let (c, out2, err) = cli(&["deploy", "--json"]).await;
    let redeploy = t1.elapsed();
    assert_eq!(c, 0, "{out2}\n{err}");
    let r = curl.stop().await;
    let (packed2, _) = upload(&out2);
    eprintln!(
        "MEASURED: redeploy with a changed layer {redeploy:?}, uploaded {packed2} bytes; {} requests during it, {} failed",
        r.ok + r.failed,
        r.failed
    );
    assert_eq!(r.failed, 0, "{:?}", r.bodies);
    assert!(
        r.bodies.contains_key("v1"),
        "the loop ran across the swap: {:?}",
        r.bodies
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v2".into())
    );

    // ---- 3. a broken Dockerfile fails here: nothing is sent, the old version keeps serving --
    std::fs::write(
        work.join("Dockerfile.prod"),
        dockerfile("RUN echo about-to-fail && false\n"),
    )
    .unwrap();
    let (c, out3, err3) = cli(&["deploy", "--json"]).await;
    assert_eq!(c, 4, "{out3}\n{err3}");
    assert!(
        out3.contains("\"code\":\"build_failed\"") && out3.contains("on this machine"),
        "{out3}"
    );
    assert!(
        !out3.contains("\"event\":\"upload\""),
        "nothing was uploaded: {out3}"
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v2".into())
    );
    std::fs::write(work.join("Dockerfile.prod"), dockerfile("")).unwrap();

    // ---- 4. rollback reuses the loaded image: no build, no upload ---------------------------
    let (c, rb, err) = cli(&["rollback", app.as_str(), "--json"]).await;
    assert_eq!(c, 0, "{rb}\n{err}");
    assert!(
        !rb.contains("\"event\":\"build\"") && !rb.contains("\"event\":\"upload\""),
        "{rb}"
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );

    // ---- 5. a preview built here gets its own image and takes it away with it ---------------
    std::fs::write(work.join("version.txt"), "pv\n").unwrap();
    let (c, o, e) = cli(&["deploy", "--preview", "pr-1", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert_eq!(
        get(d.proxy, &format!("pr-1.{domain}"), "/").await.unwrap(),
        (200, "pv".into())
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into()),
        "production untouched"
    );
    let pv = format!("{app}--pr-1");
    assert_eq!(images(&format!("crabploy-build/{pv}")).len(), 1);
    let (c, o, _) = cli(&[
        "destroy",
        app.as_str(),
        "--preview",
        "pr-1",
        "--yes",
        "--json",
    ])
    .await;
    assert_eq!(c, 0, "{o}");
    assert!(
        images(&format!("crabploy-build/{pv}")).is_empty(),
        "the preview's image is removed with it"
    );

    // ---- 6. the audit log has the upload, with its size ------------------------------------
    let (c, audit, _) = cli(&["audit", "--json"]).await;
    assert_eq!(c, 0, "{audit}");
    assert!(
        audit.contains("image built elsewhere and uploaded"),
        "{audit}"
    );

    // ---- clean up ----------------------------------------------------------------------------
    let (c, o, _) = cli(&["destroy", app.as_str(), "--yes", "--json"]).await;
    assert_eq!(c, 0, "{o}");
    assert!(images(&format!("crabploy-build/{app}")).is_empty());
    let _ = std::fs::remove_dir_all(&work);
}

/// `build` + `image` (ADR 0033): the CLI builds here, pushes to the registry named by `image`
/// with the written tag plus an id, and the server pulls that tag like any image. Uses the local
/// test registry; the repository name is unique to this run.
#[tokio::test(flavor = "multi_thread")]
async fn an_image_built_here_is_pushed_to_the_registry_and_the_server_pulls_it() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    if sh("docker buildx version >/dev/null 2>&1 && echo yes") != "yes" {
        eprintln!("SKIPPED: the docker buildx plugin is not installed");
        return;
    }
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    ensure_test_images(); // starts the local registry
    let d = start_daemon_with(config(free_port(), ""), Store::open_memory().unwrap()).await;
    let app = unique("push");
    let _leftovers = Leftovers(app.clone());
    let repo = format!("{REGISTRY}/crabploy-test/{app}");
    let domain = format!("{app}.test");
    let work = std::env::temp_dir().join(format!(
        "crabploy-push-proj-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("Dockerfile"), dockerfile("")).unwrap();
    std::fs::write(work.join("version.txt"), "pushed\n").unwrap();
    std::fs::write(
        work.join("crabploy.toml"),
        format!("name = \"{app}\"\nbuild = \".\"\nimage = \"{repo}:main\"\nport = 3000\ndomain = \"{domain}\"\n"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let o = Command::new(&client)
            .current_dir(&work)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", std::env::var("HOME").unwrap_or_default())
            .env("CRABPLOY_CONFIG_DIR", work.join(".cfg"))
            .env("CRABPLOY_SERVER", format!("http://{}", d.api))
            .env("CRABPLOY_TOKEN", KEY)
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (c, out, err) = tokio::task::block_in_place(|| run(&["deploy", "--json"]));
    assert_eq!(c, 0, "{out}\n{err}");
    let events: Vec<serde_json::Value> = out
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert_eq!(events[0]["build_mode"], "local-push-registry", "{out}");
    let pushed = events
        .iter()
        .find(|e| e["event"] == "push" && e["status"] == "ok")
        .and_then(|e| e["message"].as_str())
        .unwrap_or_else(|| panic!("a push: {out}"))
        .to_owned();
    assert!(pushed.starts_with(&format!("{repo}:main-")), "{pushed}");
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "pull" && e["status"] == "started" && e["message"] == pushed),
        "the server pulled what was pushed: {out}"
    );
    assert!(
        !out.contains("\"event\":\"upload\""),
        "nothing was uploaded: {out}"
    );
    let tag = pushed.rsplit(':').next().unwrap();
    assert!(
        sh(&format!(
            "curl -s http://{REGISTRY}/v2/crabploy-test/{app}/tags/list"
        ))
        .contains(tag),
        "the tag is in the registry"
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "pushed".into())
    );

    let (c, o, _) =
        tokio::task::block_in_place(|| run(&["destroy", app.as_str(), "--yes", "--json"]));
    assert_eq!(c, 0, "{o}");
    sh(&format!("docker image rm -f {pushed} >/dev/null 2>&1"));
    let _ = std::fs::remove_dir_all(&work);
}
