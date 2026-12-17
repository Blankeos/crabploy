//! Building an app's image on the server from its Dockerfile (ADR 0028).
//!
//! The client uploads the build context in pieces (`PUT /v1/apps/{name}/context/{id}`), then
//! deploys with `build.context = {id}`. The engine calls [`run`] in place of the pull: it waits
//! for the one build slot, unpacks the context, runs `docker build` (BuildKit), streams the log
//! back, and leaves a tagged image behind. Nothing here touches a running version, so a failed
//! build is just a failed deploy.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crabploy_types::{
    build_image_ref, code, validate_app_name, validate_context_id, BuildRequest, ErrorBody, Event,
    StreamLine, CONTEXT_PART_MAX,
};
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc::UnboundedSender, watch};

use crate::api::{error, error_for, json, ApiBody};
use crate::state::State;

type Events = UnboundedSender<StreamLine>;

/// A context nobody deployed with is removed after this long.
const STALE_CONTEXT_SECS: u64 = 60 * 60;
/// The most a context may weigh once unpacked: a guard against a tiny archive that expands to
/// fill the disk.
const MAX_UNPACKED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// How many log lines are kept in memory for the error message.
const TAIL_LINES: usize = 24;

fn emit(tx: &Events, e: Event) {
    let _ = tx.send(StreamLine::Event(e));
}

fn ctx_name(app: &str, id: &str) -> String {
    format!("ctx-{app}-{id}")
}

/// The finished (uploaded) context archive.
pub fn context_file(state: &State, app: &str, id: &str) -> PathBuf {
    state
        .cfg
        .builds_dir()
        .join(format!("{}.tgz", ctx_name(app, id)))
}

fn part_file(state: &State, app: &str, id: &str) -> PathBuf {
    state
        .cfg
        .builds_dir()
        .join(format!("{}.part", ctx_name(app, id)))
}

/// The log of the last build of `app`.
pub fn log_file(state: &State, app: &str) -> PathBuf {
    state.cfg.builds_dir().join(format!("{app}.log"))
}

fn query_value<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?
        .split('&')
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
}

/// Remove uploads nobody deployed with, and working copies a crash left behind.
pub fn gc(state: &State) {
    let dir = state.cfg.builds_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d > Duration::from_secs(STALE_CONTEXT_SECS));
        if name.starts_with("work-") {
            // A working copy exists only while a build runs; an old one is a crash leftover.
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        } else if (name.ends_with(".tgz") || name.ends_with(".part")) && old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// At start: no build is running, so every working copy is a leftover of a crash.
pub fn clean_on_start(state: &State) {
    if let Ok(rd) = std::fs::read_dir(state.cfg.builds_dir()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("work-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    gc(state);
}

/// `PUT /v1/apps/{app}/context/{id}?offset=N[&last=1]`: append one piece of the archive. Pieces
/// arrive in order; `offset` is how many bytes the server must already have, so a repeated or
/// skipped piece is an error instead of a corrupt archive.
pub async fn upload_part(
    state: &Arc<State>,
    app: &str,
    id: &str,
    query: Option<&str>,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let bad = |m: String| error_for(ErrorBody::new(code::BAD_REQUEST, m));
    if let Err(m) = validate_app_name(app).and_then(|_| validate_context_id(id)) {
        return bad(m);
    }
    let Some(offset) = query_value(query, "offset").and_then(|v| v.parse::<u64>().ok()) else {
        return bad("offset is missing".into());
    };
    let last = matches!(query_value(query, "last"), Some("1" | "true"));
    // `kind=image`: a `docker save` archive of an image built elsewhere (ADR 0031), which has
    // its own, larger limit.
    let image = query_value(query, "kind") == Some("image");
    let (max_mb, what, setting, hint) = if image {
        (
            state.cfg.build_max_image_mb,
            "the image",
            "build_max_image_mb",
            "Make the image smaller (a slim base image, a multi-stage build), or raise `build_max_image_mb` in server.toml.",
        )
    } else {
        (
            state.cfg.build_max_context_mb,
            "the build context",
            "build_max_context_mb",
            "Add large files that the image does not need to .dockerignore (node_modules, .git, build output). The limit is `build_max_context_mb` in server.toml.",
        )
    };
    let max_bytes = max_mb * 1024 * 1024;
    let body = match Limited::new(req.into_body(), CONTEXT_PART_MAX + 1)
        .collect()
        .await
    {
        Ok(b) => b.to_bytes(),
        Err(_) => {
            return bad(format!(
                "a piece of the upload is bigger than {} MB, or the connection broke",
                CONTEXT_PART_MAX / 1024 / 1024
            ))
        }
    };
    if offset + body.len() as u64 > max_bytes {
        let _ = tokio::fs::remove_file(part_file(state, app, id)).await;
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorBody::new(
                code::TOO_LARGE,
                format!("{what} is bigger than this server allows ({max_mb} MB compressed, `{setting}`)"),
            )
            .hint(hint),
        );
    }
    let dir = state.cfg.builds_dir();
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return error_for(ErrorBody::new(
            code::INTERNAL,
            format!("cannot create {}: {e}", dir.display()),
        ));
    }
    if offset == 0 {
        gc(state);
    }
    let part = part_file(state, app, id);
    let have = if offset == 0 {
        0
    } else {
        tokio::fs::metadata(&part)
            .await
            .map(|m| m.len())
            .unwrap_or(0)
    };
    if have != offset {
        return error_for(
            ErrorBody::new(
                code::BAD_REQUEST,
                format!("the upload is out of order: the server has {have} bytes, the piece starts at {offset}"),
            )
            .hint("Run the deploy again."),
        );
    }
    let mut opts = tokio::fs::OpenOptions::new();
    opts.create(true).write(true);
    if offset == 0 {
        opts.truncate(true);
    } else {
        opts.append(true);
    }
    let write = async {
        let mut f = opts.open(&part).await?;
        f.write_all(&body).await?;
        f.flush().await
    };
    if let Err(e) = write.await {
        return error_for(ErrorBody::new(
            code::INTERNAL,
            format!("cannot store the upload: {e}"),
        ));
    }
    if last {
        let done = context_file(state, app, id);
        if let Err(e) = tokio::fs::rename(&part, &done).await {
            return error_for(ErrorBody::new(
                code::INTERNAL,
                format!("cannot finish the upload: {e}"),
            ));
        }
    }
    json(
        StatusCode::OK,
        &serde_json::json!({"ok": true, "received": offset + body.len() as u64, "complete": last}),
    )
}

/// Names and values the build log must never show.
fn redactor(args: &std::collections::BTreeMap<String, String>) -> impl Fn(&str) -> String {
    let mut secrets: Vec<String> = args.values().filter(|v| v.len() >= 3).cloned().collect();
    // longest first, so a value that contains another is replaced whole
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    move |line: &str| {
        let mut out = line.to_owned();
        for s in &secrets {
            if out.contains(s.as_str()) {
                out = out.replace(s.as_str(), "***");
            }
        }
        out
    }
}

/// Unpack the gzip-compressed tar at `archive` into `dest`, refusing anything that would land
/// outside it and anything that unpacks to more than [`MAX_UNPACKED_BYTES`].
fn unpack(archive: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| format!("cannot read the upload: {e}"))?;
    let gz = flate2::read::GzDecoder::new(f);
    let mut tar = tar::Archive::new(gz);
    tar.set_preserve_permissions(true);
    tar.set_unpack_xattrs(false);
    let mut total = 0u64;
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for entry in tar
        .entries()
        .map_err(|e| format!("the build context is not a valid .tar.gz: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("the build context is damaged: {e}"))?;
        total += entry.header().size().unwrap_or(0);
        if total > MAX_UNPACKED_BYTES {
            return Err("the build context unpacks to more than 4 GB".into());
        }
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink() || kind.is_hard_link()) {
            continue; // devices, fifos and the like are not part of a build context
        }
        // `unpack_in` refuses `..` and absolute paths, and anything that resolves outside `dest`.
        entry
            .unpack_in(dest)
            .map_err(|e| format!("cannot unpack the build context: {e}"))?;
    }
    Ok(())
}

/// Release the app's entry in the build state when the build ends, however it ends.
struct StateGuard {
    state: Arc<State>,
    app: String,
}

impl Drop for StateGuard {
    fn drop(&mut self) {
        self.state
            .build_state
            .lock()
            .expect("lock")
            .remove(&self.app);
    }
}

fn set_state(state: &State, app: &str, value: &'static str) {
    state
        .build_state
        .lock()
        .expect("lock")
        .insert(app.to_owned(), value);
}

/// What a deploy needs to build one service.
pub struct BuildJob<'a> {
    pub app: &'a str,
    pub deploy_id: &'a str,
    pub dockerfile: &'a str,
    pub request: &'a BuildRequest,
}

/// Build the image for a deploy and tag it `crabploy-build/<app>:<deploy id>`. `cancel` flips to
/// true when the client leaves; the build then stops. A failed or stopped build removes its
/// leftovers and changes nothing else.
pub async fn run(
    state: &Arc<State>,
    job: &BuildJob<'_>,
    tx: &Events,
    mut cancel: watch::Receiver<bool>,
) -> Result<(), ErrorBody> {
    let archive = context_file(state, job.app, &job.request.context);
    if !archive.is_file() {
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            "the build context was not uploaded, or it expired",
        )
        .hint("Run the deploy again: `crabploy deploy` uploads it first."));
    }
    let work = state
        .cfg
        .builds_dir()
        .join(format!("work-{}", job.deploy_id));
    let _state_guard = StateGuard {
        state: state.clone(),
        app: job.app.to_owned(),
    };
    // Whatever happens, the upload and the working copy go.
    struct Cleanup(PathBuf, PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let _cleanup = Cleanup(archive.clone(), work.clone());

    // 1. wait for the one build slot
    set_state(state, job.app, "queued");
    let ahead = {
        let s = state.build_state.lock().expect("lock");
        s.iter().filter(|(a, _)| a.as_str() != job.app).count()
    };
    if state.build_slot.available_permits() == 0 || ahead > 0 {
        emit(
            tx,
            Event::new("build", "queued")
                .message("waiting for another build on this server to finish"),
        );
    }
    let permit = tokio::select! {
        p = state.build_slot.acquire() => p.map_err(|_| ErrorBody::new(code::INTERNAL, "the build queue is closed"))?,
        _ = cancelled(&mut cancel) => {
            return Err(cancelled_error());
        }
    };
    set_state(state, job.app, "building");
    emit(tx, Event::new("build", "started"));

    // 2. unpack
    let (a, w) = (archive.clone(), work.clone());
    tokio::task::spawn_blocking(move || unpack(&a, &w))
        .await
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?
        .map_err(|m| ErrorBody::new(code::BAD_REQUEST, m))?;
    // The archive is not needed any more: free the disk before the build starts.
    let _ = std::fs::remove_file(&archive);
    let dockerfile = work.join(job.dockerfile);
    if !dockerfile.is_file() {
        return Err(ErrorBody::new(
            code::BUILD_FAILED,
            format!(
                "the Dockerfile {:?} is not in the build context",
                job.dockerfile
            ),
        )
        .hint("Check `dockerfile` in crabploy.toml and your .dockerignore: it must not exclude the Dockerfile. The previous version is still serving."));
    }

    // 3. docker build
    let image = build_image_ref(job.app, job.deploy_id);
    let mut cmd = tokio::process::Command::new("docker");
    cmd.arg("build")
        .arg("--progress=plain")
        .arg("-t")
        .arg(&image)
        .arg("-f")
        .arg(job.dockerfile)
        .arg("--label")
        .arg(format!("crabploy.app={}", job.app))
        .arg("--label")
        .arg("crabploy.build=1");
    if job.request.no_cache {
        cmd.arg("--no-cache");
    }
    for k in job.request.args.keys() {
        // No value on the command line: the CLI reads it from its environment, so it never
        // shows up in the process list.
        cmd.arg("--build-arg").arg(k);
    }
    for (k, v) in &job.request.args {
        crabploy_types::validate_build_arg_name(k)
            .map_err(|m| ErrorBody::new(code::BAD_REQUEST, m))?;
        cmd.env(k, v);
    }
    cmd.arg(".")
        .current_dir(&work)
        .env(
            "DOCKER_HOST",
            format!("unix://{}", state.cfg.docker_socket.display()),
        )
        .env("DOCKER_BUILDKIT", "1")
        .env("BUILDKIT_PROGRESS", "plain")
        .env("DOCKER_CLI_HINTS", "false")
        // The daemon's own place for the CLI's settings (`docker login` for a private base
        // image is done once with `sudo -u crabploy env DOCKER_CONFIG=... docker login`).
        .env("DOCKER_CONFIG", state.cfg.data_dir.join(".docker"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ErrorBody::new(
                code::DOCKER_UNAVAILABLE,
                "the `docker` command is not installed on this server, and building needs it",
            )
            .hint("Install Docker's command-line tool and its buildx plugin on the server (the Crabploy server installer does), or deploy a prebuilt image with `image = ...`.")
        } else {
            ErrorBody::new(code::INTERNAL, format!("cannot start docker build: {e}"))
        }
    })?;
    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(out) = child.stdout.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    drop(line_tx);

    let redact = redactor(&job.request.args);
    let log_path = log_file(state, job.app);
    let mut log = tokio::fs::File::create(&log_path).await.ok();
    let mut tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(state.cfg.build_timeout_secs);
    let mut outcome: Option<ErrorBody> = None;
    loop {
        tokio::select! {
            l = line_rx.recv() => {
                let Some(raw) = l else { break };
                let line = redact(&raw);
                if let Some(f) = log.as_mut() {
                    let _ = f.write_all(format!("{line}\n").as_bytes()).await;
                }
                if tail.len() == TAIL_LINES {
                    tail.pop_front();
                }
                tail.push_back(line.clone());
                emit(tx, Event::new("build", "log").message(line));
            }
            _ = tokio::time::sleep_until(deadline) => {
                let _ = child.kill().await;
                let secs = state.cfg.build_timeout_secs;
                let limit = if secs.is_multiple_of(60) { format!("{} minutes", secs / 60) } else { format!("{secs} seconds") };
                outcome = Some(ErrorBody::new(
                    code::BUILD_FAILED,
                    format!("the build took longer than {limit} and was stopped"),
                ).hint("Raise `build_timeout_secs` in server.toml, or build a smaller image. The previous version is still serving."));
                break;
            }
            _ = cancelled(&mut cancel) => {
                let _ = child.kill().await;
                outcome = Some(cancelled_error());
                break;
            }
        }
    }
    drop(permit);
    if let Some(e) = outcome {
        // Docker may have left a half-built image; it has no tag of ours yet, so nothing to remove.
        return Err(e.logs(tail.into_iter().collect()));
    }
    let status = child
        .wait()
        .await
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?;
    if !status.success() {
        let failing = tail
            .iter()
            .rev()
            .find(|l| l.contains("ERROR") || l.contains("error:"))
            .cloned()
            .unwrap_or_else(|| "docker build exited with an error".into());
        let failing = failing.trim_start_matches("ERROR:").trim().to_owned();
        return Err(ErrorBody::new(
            code::BUILD_FAILED,
            format!("the build failed: {failing}"),
        )
        .hint("The previous version is still serving. `crabploy logs --build <app>` shows the whole build log.")
        .logs(tail.into_iter().collect()));
    }
    emit(tx, Event::new("build", "ok").message(image));
    Ok(())
}

/// How much space Docker's folder has left, in bytes, as `df` sees it. `None` when that cannot be
/// told (the load then goes ahead and Docker says if the disk is full).
async fn free_bytes(dir: &str) -> Option<u64> {
    let out = tokio::process::Command::new("df")
        .args(["-Pk", dir])
        .output()
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let kb: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    Some(kb * 1024)
}

/// Loading an image needs room for the archive's contents and Docker's unpacked layers: ask for
/// twice the uncompressed size, so a full disk is a plain refusal and not a broken load.
pub fn disk_refusal(free: u64, image_bytes: u64) -> Option<String> {
    let need = image_bytes.saturating_mul(2);
    (free < need).then(|| {
        let mb = |b: u64| b.div_ceil(1024 * 1024);
        format!(
            "this server has {} MB free for Docker, and loading this image needs about {} MB (twice its {} MB)",
            mb(free),
            mb(need),
            mb(image_bytes)
        )
    })
}

/// An image built for one CPU does not run on another: say so before the swap tries it.
pub fn platform_refusal(image: &str, server: &str) -> Option<String> {
    (image != server)
        .then(|| format!("the image was built for {image}, but this server is {server}"))
}

/// Load an image that was built on the deployer's machine or in CI (ADR 0031) and tag it like a
/// build made here, `crabploy-build/<app>:<deploy id>`, so rollback, pruning and destroy treat it
/// the same. Nothing here touches a running version.
pub async fn load(
    state: &Arc<State>,
    job: &BuildJob<'_>,
    uploaded: &crabploy_types::UploadedImage,
    tx: &Events,
    mut cancel: watch::Receiver<bool>,
) -> Result<(), ErrorBody> {
    let archive = context_file(state, job.app, &job.request.context);
    if !archive.is_file() {
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            "the image was not uploaded, or it expired",
        )
        .hint("Run the deploy again: `crabploy deploy --build local` uploads it first."));
    }
    let _state_guard = StateGuard {
        state: state.clone(),
        app: job.app.to_owned(),
    };
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(archive.clone());
    set_state(state, job.app, "building");
    emit(tx, Event::new("load", "started").message(&uploaded.tag));
    let still_serving = "The previous version is still serving.";

    // 1. the archive is the one the client sent
    let a = archive.clone();
    let sum = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        use sha2::Digest;
        use std::io::Read;
        let mut f = std::fs::File::open(a)?;
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    })
    .await
    .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?
    .map_err(|e| ErrorBody::new(code::INTERNAL, format!("cannot read the upload: {e}")))?;
    if sum != uploaded.sha256 {
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            "the uploaded image is damaged: its checksum does not match",
        )
        .hint("Run the deploy again. The previous version is still serving."));
    }

    // 2. room on the disk
    if let Ok(root) = state.docker.root_dir().await {
        if let Some(free) = free_bytes(&root).await {
            if let Some(m) = disk_refusal(free, uploaded.bytes) {
                return Err(ErrorBody::new(code::BUILD_FAILED, m).hint(
                    "Free space on the server (`docker system prune` removes unused images), or deploy a smaller image. The previous version is still serving.",
                ));
            }
        }
    }

    // 3. docker load
    let mut cmd = tokio::process::Command::new("docker");
    cmd.arg("load")
        .arg("-q")
        .arg("-i")
        .arg(&archive)
        .env(
            "DOCKER_HOST",
            format!("unix://{}", state.cfg.docker_socket.display()),
        )
        .env("DOCKER_CONFIG", state.cfg.data_dir.join(".docker"))
        .env("DOCKER_CLI_HINTS", "false")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ErrorBody::new(
                code::DOCKER_UNAVAILABLE,
                "the `docker` command is not installed on this server, and loading an image needs it",
            )
            .hint("Install Docker's command-line tool on the server (the Crabploy server installer does).")
        } else {
            ErrorBody::new(code::INTERNAL, format!("cannot start docker load: {e}"))
        }
    })?;
    let out = tokio::select! {
        o = child.wait_with_output() => o.map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?,
        _ = cancelled(&mut cancel) => {
            // dropping the child kills it (kill_on_drop)
            return Err(ErrorBody::new(code::BUILD_FAILED, "the deploy was cancelled while the image was loading").hint(still_serving));
        }
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        return Err(ErrorBody::new(
            code::BUILD_FAILED,
            format!("the image could not be loaded: {}", text.trim()),
        )
        .hint(still_serving));
    }
    let loaded = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("Loaded image: "))
        .map(str::to_owned);
    if loaded.as_deref() != Some(uploaded.tag.as_str()) {
        if let Some(other) = &loaded {
            let _ = state.docker.remove_image(other).await;
        }
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            format!(
                "the upload did not hold the image {} (it held {})",
                uploaded.tag,
                loaded.as_deref().unwrap_or("no tagged image")
            ),
        )
        .hint(still_serving));
    }
    // From here on, whatever happens, the upload's own tag goes.
    struct Untag(Arc<State>, String);
    impl Drop for Untag {
        fn drop(&mut self) {
            let (state, tag) = (self.0.clone(), self.1.clone());
            tokio::spawn(async move {
                let _ = state.docker.remove_image(&tag).await;
            });
        }
    }
    let _untag = Untag(state.clone(), uploaded.tag.clone());

    // 4. the right CPU
    if let (Ok(img), Ok(server)) = (
        state.docker.image_platform(&uploaded.tag).await,
        state.docker.platform().await,
    ) {
        if let Some(m) = platform_refusal(&img, &server) {
            return Err(ErrorBody::new(code::BAD_REQUEST, m).hint(
                "`crabploy deploy --build local` builds for the server's platform; with plain `docker build` pass `--platform`. The previous version is still serving.",
            ));
        }
    }

    // 5. the same name as a build made here
    let image = build_image_ref(job.app, job.deploy_id);
    state
        .docker
        .tag_image(&uploaded.tag, &image)
        .await
        .map_err(|e| ErrorBody::new(code::INTERNAL, format!("cannot tag the image: {e}")))?;
    emit(tx, Event::new("load", "ok").message(image));
    Ok(())
}

fn cancelled_error() -> ErrorBody {
    ErrorBody::new(code::BUILD_FAILED, "the build was cancelled")
        .hint("The previous version is still serving.")
}

async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            // The sender is gone without cancelling: never fires.
            std::future::pending::<()>().await;
        }
    }
}

/// After a deploy went live: keep the newest `build_keep_images` images of this app, remove the
/// rest. Docker refuses to remove an image a container still uses, so the live version and a
/// version that is draining are safe whatever the count.
pub async fn prune(state: &Arc<State>, app: &str) {
    let Ok(images) = state.docker.list_build_images(app).await else {
        return;
    };
    for (tag, _) in images.into_iter().skip(state.cfg.build_keep_images) {
        let _ = state.docker.remove_image(&tag).await;
    }
}

/// When an app is destroyed: every image built for it, its build log and any upload.
pub async fn remove_all(state: &Arc<State>, app: &str) {
    if let Ok(images) = state.docker.list_build_images(app).await {
        for (tag, _) in images {
            let _ = state.docker.remove_image(&tag).await;
        }
    }
    let _ = tokio::fs::remove_file(log_file(state, app)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_an_image_needs_twice_its_size_free() {
        let mb = 1024 * 1024;
        assert!(
            disk_refusal(200 * mb, 100 * mb).is_none(),
            "exactly twice is enough"
        );
        let m = disk_refusal(150 * mb, 100 * mb).expect("refused below twice the size");
        assert!(
            m.contains("150 MB free") && m.contains("200 MB") && m.contains("100 MB"),
            "{m}"
        );
    }
}
