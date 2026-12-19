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
/// The most files and folders a context may hold once unpacked (inodes are a disk too).
const MAX_UNPACKED_ENTRIES: u64 = 500_000;
/// How many unfinished or undeployed uploads one app may have at a time.
const MAX_PENDING_UPLOADS: usize = 4;
/// What an upload must leave free on the disk of the data folder, beyond its own size.
const MIN_FREE_AFTER_UPLOAD: u64 = 1024 * 1024 * 1024;
/// How much bigger than its upload limit an image may be once its layers are unpacked.
const IMAGE_UNPACK_RATIO: u64 = 4;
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

/// Present while an upload is an image (`kind=image`, ADR 0031) and not a build context: the
/// first piece decides, so a context can never claim the larger image limit, and a build never
/// unpacks an upload that was sent as an image.
fn image_marker(state: &State, app: &str, id: &str) -> PathBuf {
    state
        .cfg
        .builds_dir()
        .join(format!("{}.image", ctx_name(app, id)))
}

/// Remove a folder tree that an uploaded archive made, even when the archive took away its own
/// permissions (a folder set to 0000 cannot be emptied until it is opened again). Never follows
/// a link.
pub(crate) fn remove_tree(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            match std::fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_dir() => {
                    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                    if let Ok(rd) = std::fs::read_dir(&dir) {
                        stack.extend(rd.flatten().map(|e| e.path()));
                    }
                }
                _ => {}
            }
        }
    }
    let _ = std::fs::remove_dir_all(path);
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
                remove_tree(&e.path());
            }
        } else if (name.ends_with(".tgz") || name.ends_with(".part") || name.ends_with(".image"))
            && old
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// At start: no build is running, so every working copy is a leftover of a crash.
pub fn clean_on_start(state: &State) {
    if let Ok(rd) = std::fs::read_dir(state.cfg.builds_dir()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("work-") {
                remove_tree(&e.path());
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
    // its own, larger limit. The first piece decides; later pieces cannot change it.
    let image = if offset == 0 {
        query_value(query, "kind") == Some("image")
    } else {
        image_marker(state, app, id).exists()
    };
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
        if let Some(refusal) = upload_refusal(state, app, id, max_bytes).await {
            return refusal;
        }
        let marker = image_marker(state, app, id);
        let marked = if image {
            tokio::fs::write(&marker, b"").await
        } else {
            match tokio::fs::remove_file(&marker).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        };
        if let Err(e) = marked {
            return error_for(ErrorBody::new(
                code::INTERNAL,
                format!("cannot store the upload: {e}"),
            ));
        }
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

/// Before the first piece of an upload: refuse when the app already has too many uploads waiting,
/// or when the disk would be nearly full once this one reached its limit.
async fn upload_refusal(
    state: &State,
    app: &str,
    id: &str,
    max_bytes: u64,
) -> Option<Response<ApiBody>> {
    let dir = state.cfg.builds_dir();
    // `ctx-<app>-<id>`: ids are hex, so the app `web` does not count the uploads of `web-api`
    let prefix = ctx_name(app, "");
    let pending = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.strip_suffix(".part")
                        .or_else(|| n.strip_suffix(".tgz"))
                        .and_then(|stem| stem.strip_prefix(&prefix))
                        .is_some_and(|other| !other.contains('-') && other != id)
                })
                .count()
        })
        .unwrap_or(0);
    if pending >= MAX_PENDING_UPLOADS {
        return Some(error_for(
            ErrorBody::new(
                code::RATE_LIMITED,
                format!("{app} already has {pending} uploads waiting to be deployed"),
            )
            .hint("Wait for the running deploys of this app to finish (an upload nobody deploys is removed after an hour)."),
        ));
    }
    let free = free_bytes(&dir.to_string_lossy()).await?;
    upload_disk_refusal(free, max_bytes).map(|m| {
        error(
            StatusCode::INSUFFICIENT_STORAGE,
            ErrorBody::new(code::TOO_LARGE, m)
                .hint("Free space on the server (`docker system prune` removes unused images), or lower `build_max_context_mb` / `build_max_image_mb` in server.toml."),
        )
    })
}

/// An upload may grow to `max_bytes`; it is refused unless that still leaves
/// [`MIN_FREE_AFTER_UPLOAD`] free.
pub fn upload_disk_refusal(free: u64, max_bytes: u64) -> Option<String> {
    let need = max_bytes.saturating_add(MIN_FREE_AFTER_UPLOAD);
    (free < need).then(|| {
        let mb = |b: u64| b.div_ceil(1024 * 1024);
        format!(
            "this server has {} MB free, and an upload needs {} MB (its limit plus 1 GB to spare)",
            mb(free),
            mb(need)
        )
    })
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
/// outside it or point outside it, and anything that unpacks to more than
/// [`MAX_UNPACKED_BYTES`] or [`MAX_UNPACKED_ENTRIES`].
///
/// The archive comes from anyone who may deploy, and the daemon runs as its own user next to
/// `master.key` and the database: nothing in it may reach a file of the host. Permissions are not
/// kept (no setuid bits, no folder the daemon cannot remove), and a link may only point inside.
fn unpack(archive: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| format!("cannot read the upload: {e}"))?;
    let gz = flate2::read::GzDecoder::new(f);
    let mut tar = tar::Archive::new(gz);
    tar.set_preserve_permissions(false);
    tar.set_mask(0o022);
    tar.set_unpack_xattrs(false);
    tar.set_preserve_ownerships(false);
    let (mut total, mut count) = (0u64, 0u64);
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for entry in tar
        .entries()
        .map_err(|e| format!("the build context is not a valid .tar.gz: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("the build context is damaged: {e}"))?;
        count += 1;
        if count > MAX_UNPACKED_ENTRIES {
            return Err(format!(
                "the build context holds more than {MAX_UNPACKED_ENTRIES} files and folders"
            ));
        }
        // `size()` is the real size (a pax header can say more than the plain header does)
        total = total.saturating_add(entry.size().max(entry.header().size().unwrap_or(0)));
        if total > MAX_UNPACKED_BYTES {
            return Err("the build context unpacks to more than 4 GB".into());
        }
        let kind = entry.header().entry_type();
        // A GNU sparse entry is a regular file with holes (tar makes them from such files on
        // Linux); skipping it would leave the file out of the build.
        let file = kind.is_file() || kind.is_gnu_sparse();
        if !(file || kind.is_dir() || kind.is_symlink() || kind.is_hard_link()) {
            continue; // devices, fifos and the like are not part of a build context
        }
        let rel = entry
            .path()
            .map_err(|e| format!("the build context is damaged: {e}"))?
            .into_owned();
        let shown = rel.display().to_string();
        if kind.is_symlink() {
            let target = entry
                .link_name()
                .map_err(|e| format!("the build context is damaged: {e}"))?
                .unwrap_or_default();
            if !link_stays_inside(&rel, &target) {
                return Err(format!(
                    "the build context has a link {shown} -> {} that points outside it",
                    target.display()
                ));
            }
        }
        // a folder entry over an existing link would change the folder the link points to
        let at = dest.join(&rel);
        if kind.is_dir() && std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(format!(
                "the build context has both a link and a folder named {shown}"
            ));
        }
        // `unpack_in` refuses `..` and absolute paths, and anything that resolves outside `dest`.
        let unpacked = entry
            .unpack_in(dest)
            .map_err(|e| format!("cannot unpack the build context: {e}"))?;
        if !unpacked {
            continue;
        }
        if kind.is_dir() {
            // whatever mode the archive gave the folder, the daemon must be able to empty it
            #[cfg(unix)]
            if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_dir()) {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("cannot unpack the build context: {e}"))?;
            }
        } else if file {
            // what really landed on the disk, whatever the headers said
            let written = std::fs::symlink_metadata(&at).map(|m| m.len()).unwrap_or(0);
            total = total.saturating_add(written.saturating_sub(entry.size()));
            if total > MAX_UNPACKED_BYTES {
                return Err("the build context unpacks to more than 4 GB".into());
            }
        }
    }
    // A link checked on its own can still lead out through other links (`a -> .` makes `a/a/..`
    // shallower than it reads): with everything in place, every link must resolve inside.
    links_resolve_inside(dest)
}

/// Does a link at `at` (relative to the context root) to `target` stay inside the context, read
/// as plain path arithmetic?
fn link_stays_inside(at: &Path, target: &Path) -> bool {
    use std::path::Component;
    if target.has_root() {
        return false;
    }
    let mut depth: i64 = at
        .parent()
        .map(|p| {
            p.components()
                .filter(|c| matches!(c, Component::Normal(_)))
                .count() as i64
        })
        .unwrap_or(0);
    for c in target.components() {
        match c {
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            _ => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

/// Every link under `root` that leads somewhere must lead to a place under `root`.
fn links_resolve_inside(root: &Path) -> Result<(), String> {
    let base = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd =
            std::fs::read_dir(&dir).map_err(|e| format!("cannot read the build context: {e}"))?;
        for e in rd.flatten() {
            let p = e.path();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(p);
            } else if t.is_symlink() {
                // a link to nothing reaches nothing; one that resolves must stay inside
                if let Ok(real) = std::fs::canonicalize(&p) {
                    if !real.starts_with(&base) {
                        let rel = p.strip_prefix(root).unwrap_or(&p);
                        return Err(format!(
                            "the build context has a link {} that points outside it",
                            rel.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The Dockerfile and the ignore files the Docker CLI reads from the host must be plain files in
/// the context, reached without a link: the CLI reads them as the daemon's user, and a link could
/// make it read (and print) a file of the server.
fn check_build_files(work: &Path, dockerfile: &str) -> Result<(), ErrorBody> {
    let not_in = || {
        ErrorBody::new(
            code::BUILD_FAILED,
            format!("the Dockerfile {dockerfile:?} is not in the build context"),
        )
        .hint("Check `dockerfile` in crabploy.toml and your .dockerignore: it must not exclude the Dockerfile. The previous version is still serving.")
    };
    let linked = |what: &str| {
        ErrorBody::new(
            code::BAD_REQUEST,
            format!("{what} in the build context is a link: it must be a plain file"),
        )
        .hint("Replace the link with the file itself. The previous version is still serving.")
    };
    // every step of the Dockerfile's path, then the file itself
    let mut at = work.to_path_buf();
    for c in Path::new(dockerfile).components() {
        use std::path::Component;
        match c {
            Component::Normal(n) => at.push(n),
            Component::CurDir => continue,
            _ => return Err(not_in()),
        }
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return Err(linked(&format!("{dockerfile:?}"))),
            Ok(_) => {}
            Err(_) => return Err(not_in()),
        }
    }
    if !std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_file()) {
        return Err(not_in());
    }
    let own_ignore = format!("{}.dockerignore", at.display());
    for ignore in [work.join(".dockerignore"), PathBuf::from(own_ignore)] {
        if let Ok(m) = std::fs::symlink_metadata(&ignore) {
            if !m.file_type().is_file() {
                let name = ignore.strip_prefix(work).unwrap_or(&ignore);
                return Err(linked(&name.display().to_string()));
            }
        }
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
    let marker = image_marker(state, job.app, &job.request.context);
    if marker.exists() {
        // sent as an image (with the image's larger limit): it is never unpacked as a context
        let _ = std::fs::remove_file(&archive);
        let _ = std::fs::remove_file(&marker);
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            "this upload was sent as an image, not as a build context",
        )
        .hint("Run the deploy again: `crabploy deploy` uploads the build context first."));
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
            remove_tree(&self.1);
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
    check_build_files(&work, job.dockerfile)?;

    // 3. docker build
    let image = build_image_ref(job.app, job.deploy_id);
    let mut cmd = docker_command(state);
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
        .env("DOCKER_BUILDKIT", "1")
        .env("BUILDKIT_PROGRESS", "plain")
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

/// The Docker CLI with a clean environment: only what it needs to find itself and the daemon's
/// Docker, never whatever the daemon's own environment holds (the build arguments are added by
/// the caller, by name, after this).
fn docker_command(state: &State) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("docker");
    cmd.env_clear();
    for keep in ["PATH", "HOME", "TMPDIR", "LANG"] {
        if let Some(v) = std::env::var_os(keep) {
            cmd.env(keep, v);
        }
    }
    cmd.env(
        "DOCKER_HOST",
        format!("unix://{}", state.cfg.docker_socket.display()),
    )
    // The daemon's own place for the CLI's settings (`docker login` for a private base image is
    // done once with `sudo -u crabploy env DOCKER_CONFIG=... docker login`).
    .env("DOCKER_CONFIG", state.cfg.data_dir.join(".docker"))
    .env("DOCKER_CLI_HINTS", "false");
    cmd
}

/// What an uploaded image archive (`docker save`, gzipped or not) holds, read before Docker sees
/// it.
#[derive(Debug, PartialEq, Eq)]
pub struct ImageArchive {
    /// The bytes it takes once unpacked: the archive's files, with every compressed layer
    /// counted at its uncompressed size.
    pub unpacked_bytes: u64,
}

/// Read an image archive the way `docker load` will, and refuse it unless it holds exactly one
/// image named exactly `tag`. `docker load` applies every name the archive carries, so an archive
/// that also named another app's image (or `postgres:16`) would replace that image for everyone;
/// once loaded that cannot be undone, so the names are checked first. Stops counting past
/// `max_unpacked`.
pub fn inspect_image_archive(
    path: &Path,
    tag: &str,
    max_unpacked: u64,
) -> Result<ImageArchive, String> {
    use std::io::{BufRead, Read};
    let damaged = |e: std::io::Error| format!("the uploaded image is not a valid archive: {e}");
    let mut file = std::io::BufReader::new(std::fs::File::open(path).map_err(damaged)?);
    let gz = file.fill_buf().map_err(damaged)?.starts_with(&[0x1f, 0x8b]);
    let reader: Box<dyn Read> = if gz {
        Box::new(flate2::read::MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut tar = tar::Archive::new(reader);
    let (mut manifest, mut repositories, mut index) = (None, None, None);
    let mut total = 0u64;
    let too_big = || {
        format!(
            "the uploaded image unpacks to more than {} MB",
            max_unpacked / 1024 / 1024
        )
    };
    for entry in tar.entries().map_err(damaged)? {
        let entry = entry.map_err(damaged)?;
        let kind = entry.header().entry_type();
        let name = {
            use std::path::Component;
            let p = entry.path().map_err(damaged)?;
            let mut parts = Vec::new();
            for c in p.components() {
                match c {
                    Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
                    Component::CurDir => {}
                    _ => {
                        return Err(format!(
                            "the uploaded image has an entry {} outside it",
                            p.display()
                        ))
                    }
                }
            }
            parts.join("/")
        };
        let meta = match name.as_str() {
            "manifest.json" => Some(&mut manifest),
            "repositories" => Some(&mut repositories),
            "index.json" => Some(&mut index),
            _ => None,
        };
        if let Some(slot) = meta {
            if !kind.is_file() || slot.is_some() {
                return Err(format!(
                    "the uploaded image has more than one {name}, or one that is not a file"
                ));
            }
            let mut text = String::new();
            entry
                .take(1024 * 1024)
                .read_to_string(&mut text)
                .map_err(damaged)?;
            total += text.len() as u64;
            *slot = Some(text);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        // a compressed layer takes its uncompressed size in Docker's folder
        let mut body = std::io::BufReader::new(entry);
        let head = body.fill_buf().map_err(damaged)?;
        // never read more than what would already be too much
        let room = max_unpacked.saturating_add(1) - total.min(max_unpacked);
        let n = if head.starts_with(&[0x1f, 0x8b]) {
            let gz = flate2::read::MultiGzDecoder::new(body);
            std::io::copy(&mut gz.take(room), &mut std::io::sink())
                .map_err(|e| format!("the uploaded image has a damaged layer: {e}"))?
        } else if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
            return Err("the uploaded image has zstd-compressed layers, whose size cannot be checked before loading: export it with gzip layers (the default of `docker save`)".into());
        } else {
            std::io::copy(&mut body.take(room), &mut std::io::sink()).map_err(damaged)?
        };
        total = total.saturating_add(n);
        if total > max_unpacked {
            return Err(too_big());
        }
    }
    check_image_names(
        tag,
        manifest.as_deref(),
        repositories.as_deref(),
        index.as_deref(),
    )?;
    Ok(ImageArchive {
        unpacked_bytes: total,
    })
}

/// The names an image archive gives: exactly one image, called exactly `tag`, wherever a name is
/// written (`manifest.json`, the old `repositories` file, the OCI `index.json`).
fn check_image_names(
    tag: &str,
    manifest: Option<&str>,
    repositories: Option<&str>,
    index: Option<&str>,
) -> Result<(), String> {
    let wrong =
        |what: String| format!("the uploaded image must hold one image named {tag}, and {what}");
    let parse = |name: &str, text: &str| -> Result<serde_json::Value, String> {
        serde_json::from_str(text)
            .map_err(|e| format!("the uploaded image's {name} is not valid: {e}"))
    };
    let Some(manifest) = manifest else {
        return Err(wrong("it has no manifest.json".into()));
    };
    let m = parse("manifest.json", manifest)?;
    let images = m.as_array().map(Vec::as_slice).unwrap_or_default();
    if images.len() != 1 {
        return Err(wrong(format!("it holds {} images", images.len())));
    }
    let tags: Vec<&str> = images[0]["RepoTags"]
        .as_array()
        .map(|a| a.iter().map(|t| t.as_str().unwrap_or("?")).collect())
        .unwrap_or_default();
    if tags != [tag] {
        return Err(wrong(format!(
            "it is named {}",
            if tags.is_empty() {
                "nothing".into()
            } else {
                tags.join(", ")
            }
        )));
    }
    if let Some(text) = repositories {
        let r = parse("repositories", text)?;
        let mut names = Vec::new();
        for (repo, tags) in r.as_object().into_iter().flatten() {
            for (t, _) in tags.as_object().into_iter().flatten() {
                names.push(format!("{repo}:{t}"));
            }
        }
        if names != [tag] {
            return Err(wrong(format!(
                "its repositories file names {}",
                if names.is_empty() {
                    "nothing".into()
                } else {
                    names.join(", ")
                }
            )));
        }
    }
    if let Some(text) = index {
        let i = parse("index.json", text)?;
        let entries = i["manifests"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if entries.len() > 1 {
            return Err(wrong(format!(
                "its index.json lists {} images",
                entries.len()
            )));
        }
        let short = tag.rsplit_once(':').map(|(_, t)| t).unwrap_or(tag);
        for e in entries {
            for (key, ok) in [
                ("io.containerd.image.name", &[tag][..]),
                ("org.opencontainers.image.ref.name", &[tag, short][..]),
            ] {
                if let Some(v) = e["annotations"][key].as_str() {
                    if !ok.contains(&v) {
                        return Err(wrong(format!("its index.json names it {v}")));
                    }
                }
            }
        }
    }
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
    struct Cleanup(PathBuf, PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_file(&self.1);
        }
    }
    let _cleanup = Cleanup(
        archive.clone(),
        image_marker(state, job.app, &job.request.context),
    );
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
    // ... holds one image with the name it said, and its real size (not the size it claimed)
    let (a, t) = (archive.clone(), uploaded.tag.clone());
    let cap = state
        .cfg
        .build_max_image_mb
        .saturating_mul(1024 * 1024)
        .saturating_mul(IMAGE_UNPACK_RATIO);
    let inspected = tokio::task::spawn_blocking(move || inspect_image_archive(&a, &t, cap))
        .await
        .map_err(|e| ErrorBody::new(code::INTERNAL, e.to_string()))?
        .map_err(|m| ErrorBody::new(code::BAD_REQUEST, m).hint(still_serving))?;

    // 2. room on the disk
    if let Ok(root) = state.docker.root_dir().await {
        if let Some(free) = free_bytes(&root).await {
            if let Some(m) = disk_refusal(free, inspected.unpacked_bytes) {
                return Err(ErrorBody::new(code::BUILD_FAILED, m).hint(
                    "Free space on the server (`docker system prune` removes unused images), or deploy a smaller image. The previous version is still serving.",
                ));
            }
        }
    }

    // 3. docker load
    let mut cmd = docker_command(state);
    cmd.arg("load")
        .arg("-q")
        .arg("-i")
        .arg(&archive)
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
        // only ever an upload's own kind of name: never a name another image may carry
        if let Some(other) = loaded
            .as_deref()
            .filter(|o| o.starts_with("crabploy.local/"))
        {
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
    use std::io::Write;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "crabploy-build-{tag}-{}",
            crate::util::random_hex(6)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// One tar entry: a path, its kind, its mode, and its body or link target.
    enum E<'a> {
        Dir(&'a str, u32),
        File(&'a str, u32, &'a [u8]),
        Link(&'a str, &'a str),
    }

    fn tgz(dir: &Path, entries: &[E]) -> PathBuf {
        let path = dir.join("upload.tgz");
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut b = tar::Builder::new(gz);
        for e in entries {
            let mut h = tar::Header::new_gnu();
            match *e {
                E::Dir(p, mode) => {
                    h.set_entry_type(tar::EntryType::Directory);
                    h.set_mode(mode);
                    h.set_size(0);
                    b.append_data(&mut h, p, std::io::empty()).unwrap();
                }
                E::File(p, mode, body) => {
                    h.set_entry_type(tar::EntryType::Regular);
                    h.set_mode(mode);
                    h.set_size(body.len() as u64);
                    b.append_data(&mut h, p, body).unwrap();
                }
                E::Link(p, target) => {
                    h.set_entry_type(tar::EntryType::Symlink);
                    h.set_mode(0o777);
                    h.set_size(0);
                    b.append_link(&mut h, p, target).unwrap();
                }
            }
        }
        b.into_inner().unwrap().finish().unwrap();
        path
    }

    #[test]
    fn a_context_cannot_link_to_a_file_of_the_server() {
        let d = scratch("links");
        let secret = d.join("master.key");
        std::fs::write(&secret, "the server's key").unwrap();
        let server = d.to_string_lossy().into_owned();
        let up = format!("../{}", "x"); // one level above the context
        let cases: Vec<(&str, Vec<E>)> = vec![
            ("an absolute link", vec![E::Link("x", &server)]),
            ("a link up and out", vec![E::Link("sub/x", "../..")]),
            ("a link out of the root", vec![E::Link("x", &up)]),
            // each link alone reads as inside; together `c/c/c/../../..` leaves by three levels
            (
                "links that lead out together",
                vec![E::Link("c", "."), E::Link("out", "c/c/c/../../..")],
            ),
        ];
        for (what, entries) in cases {
            let case = scratch("case");
            let archive = tgz(&case, &entries);
            let err = unpack(&archive, &case.join("work")).expect_err(what);
            assert!(err.contains("points outside"), "{what}: {err}");
        }
        // a link that stays inside is fine (node_modules/.bin does this)
        let case = scratch("inside");
        let archive = tgz(
            &case,
            &[
                E::File("pkg/bin/tool", 0o755, b"#!/bin/sh\n"),
                E::Link("node_modules/.bin/tool", "../../pkg/bin/tool"),
            ],
        );
        unpack(&archive, &case.join("work")).unwrap();
    }

    #[test]
    fn the_dockerfile_and_ignore_files_must_be_plain_files_reached_without_a_link() {
        let d = scratch("dockerfile");
        let archive = tgz(
            &d,
            &[
                E::File("sub/Dockerfile", 0o644, b"FROM scratch\n"),
                E::Link("x", "sub"),
                E::Link("Linked", "sub/Dockerfile"),
            ],
        );
        let work = d.join("work");
        unpack(&archive, &work).unwrap();
        check_build_files(&work, "sub/Dockerfile").unwrap();
        for through_a_link in ["x/Dockerfile", "Linked"] {
            let e = check_build_files(&work, through_a_link).expect_err(through_a_link);
            assert!(
                e.message.contains("is a link"),
                "{through_a_link}: {}",
                e.message
            );
        }
        assert!(check_build_files(&work, "missing")
            .expect_err("missing")
            .message
            .contains("is not in the build context"));
        // the ignore files the Docker CLI reads are held to the same rule
        std::os::unix::fs::symlink("sub/Dockerfile", work.join(".dockerignore")).unwrap();
        let e = check_build_files(&work, "sub/Dockerfile").expect_err(".dockerignore");
        assert!(e.message.contains(".dockerignore"), "{}", e.message);
        std::fs::remove_file(work.join(".dockerignore")).unwrap();
        std::os::unix::fs::symlink("Dockerfile", work.join("sub/Dockerfile.dockerignore")).unwrap();
        assert!(check_build_files(&work, "sub/Dockerfile").is_err());
    }

    #[test]
    fn a_pax_size_counts_toward_the_unpacked_limit() {
        // the plain header says 0 bytes, the pax record says 5 GB: the pax one is what unpacks
        let d = scratch("pax");
        let path = d.join("upload.tgz");
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut b = tar::Builder::new(gz);
        b.append_pax_extensions([("size", b"5000000000".as_slice())])
            .unwrap();
        let mut h = tar::Header::new_ustar();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(0o644);
        h.set_size(0);
        b.append_data(&mut h, "big", std::io::empty()).unwrap();
        b.into_inner().unwrap().finish().unwrap();
        let err = unpack(&path, &d.join("work")).unwrap_err();
        assert!(err.contains("more than 4 GB"), "{err}");
    }

    /// A file with holes, as GNU tar on Linux packs it (a sparse entry): it is unpacked whole.
    /// Skipping it left a sparse `bun.lockb` out of a build from a git push.
    #[test]
    fn sparse_files_are_unpacked() {
        let d = scratch("sparse");
        let archive = d.join("ctx.tgz");
        std::fs::write(&archive, include_bytes!("testdata/sparse-context.tgz")).unwrap();
        let work = d.join("work");
        unpack(&archive, &work).unwrap();
        let got = std::fs::read(work.join("holes.bin")).expect("the sparse file is unpacked");
        let mut want = vec![0u8; 65536];
        want.extend_from_slice(b"middle");
        want.resize(131072, 0);
        want.extend_from_slice(b"end");
        assert!(
            got == want,
            "holes.bin has {} bytes, not the original",
            got.len()
        );
        check_build_files(&work, "Dockerfile").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unpacked_files_keep_no_special_bits_and_folders_can_always_be_removed() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("perms");
        let archive = tgz(
            &d,
            &[
                E::Dir("locked", 0o755),
                E::File("locked/data", 0o644, b"data"),
                E::File("tool", 0o4755, b"#!/bin/sh\n"),
                // the same folder again, now closed to everyone, the daemon included
                E::Dir("locked", 0o000),
            ],
        );
        let work = d.join("work");
        unpack(&archive, &work).unwrap();
        let mode = |p: &str| {
            std::fs::metadata(work.join(p))
                .unwrap()
                .permissions()
                .mode()
        };
        assert_eq!(mode("tool") & 0o7000, 0, "no setuid bit on the host");
        assert_eq!(
            mode("locked") & 0o700,
            0o700,
            "the daemon can open the folder"
        );
        remove_tree(&work);
        assert!(!work.exists(), "the working copy is removed");
        // and the removal copes with a folder closed after unpacking (an old crash leftover)
        std::fs::create_dir_all(work.join("a/b")).unwrap();
        std::fs::set_permissions(work.join("a"), std::fs::Permissions::from_mode(0o000)).unwrap();
        remove_tree(&work);
        assert!(!work.exists());
    }

    const TAG: &str = "crabploy.local/web:0123456789abcdef";

    /// An image archive like `docker save | gzip` makes, with the given metadata files and one
    /// gzipped layer of `layer_bytes` zeros.
    fn image(dir: &Path, files: &[(&str, String)], layer_bytes: usize) -> PathBuf {
        let mut layer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        layer.write_all(&vec![0u8; layer_bytes]).unwrap();
        let layer = layer.finish().unwrap();
        let mut entries: Vec<(&str, &[u8])> =
            files.iter().map(|(n, t)| (*n, t.as_bytes())).collect();
        entries.push(("blobs/sha256/aaaa", &layer));
        let path = dir.join(format!("image-{}.tgz", crate::util::random_hex(4)));
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut b = tar::Builder::new(gz);
        for (name, body) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_mode(0o644);
            h.set_size(body.len() as u64);
            b.append_data(&mut h, name, body).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
        path
    }

    fn manifest(tags: &[&str]) -> (&'static str, String) {
        (
            "manifest.json",
            serde_json::json!([{"Config": "blobs/sha256/cfg", "RepoTags": tags, "Layers": ["blobs/sha256/aaaa"]}])
                .to_string(),
        )
    }

    #[test]
    fn an_image_archive_may_only_name_the_image_it_was_uploaded_as() {
        let d = scratch("image");
        let mb = 1024 * 1024;
        // the image `docker save` makes: one image, one name
        let ok = image(&d, &[manifest(&[TAG])], 3 * mb);
        let got = inspect_image_archive(&ok, TAG, 100 * mb as u64).unwrap();
        assert!(
            got.unpacked_bytes >= 3 * mb as u64,
            "the layer counts at its unpacked size: {got:?}"
        );
        // with the OCI index Docker 25+ writes next to it
        let index = |name: &str| {
            (
                "index.json",
                serde_json::json!({"manifests": [{"annotations": {
                    "io.containerd.image.name": name,
                    "org.opencontainers.image.ref.name": "0123456789abcdef"
                }}]})
                .to_string(),
            )
        };
        let oci = image(&d, &[manifest(&[TAG]), index(TAG)], 1024);
        inspect_image_archive(&oci, TAG, 100 * mb as u64).unwrap();

        let refused: Vec<(&str, Vec<(&str, String)>)> = vec![
            (
                "a second name for another app's image",
                vec![manifest(&[TAG, "crabploy-build/victim:abc"])],
            ),
            ("someone else's name", vec![manifest(&["postgres:16"])]),
            ("no name", vec![manifest(&[])]),
            ("no manifest", vec![]),
            (
                "two images",
                vec![(
                    "manifest.json",
                    serde_json::json!([{"RepoTags": [TAG]}, {"RepoTags": []}]).to_string(),
                )],
            ),
            (
                "the old repositories file naming another image",
                vec![
                    manifest(&[TAG]),
                    (
                        "repositories",
                        serde_json::json!({"postgres": {"16": "abc"}}).to_string(),
                    ),
                ],
            ),
            (
                "an index naming another image",
                vec![manifest(&[TAG]), index("docker.io/library/postgres:16")],
            ),
            (
                "a second manifest",
                vec![manifest(&[TAG]), manifest(&["postgres:16"])],
            ),
        ];
        for (what, files) in refused {
            let a = image(&d, &files, 1024);
            let err = inspect_image_archive(&a, TAG, 100 * mb as u64).expect_err(what);
            assert!(
                err.contains(TAG) || err.contains("more than one"),
                "{what}: {err}"
            );
        }
    }

    #[test]
    fn an_image_whose_layers_unpack_past_the_limit_is_refused_before_loading() {
        let d = scratch("bomb");
        let mb = 1024 * 1024;
        // 20 MB of zeros gzip to a few KB: what counts is what Docker would unpack
        let bomb = image(&d, &[manifest(&[TAG])], 20 * mb);
        assert!(std::fs::metadata(&bomb).unwrap().len() < mb as u64);
        let err = inspect_image_archive(&bomb, TAG, 8 * mb as u64).unwrap_err();
        assert!(err.contains("unpacks to more than 8 MB"), "{err}");
    }

    #[test]
    fn an_upload_must_leave_a_gigabyte_free_beyond_its_limit() {
        let mb = 1024 * 1024;
        assert!(upload_disk_refusal(1024 * mb + 256 * mb, 256 * mb).is_none());
        let m = upload_disk_refusal(1024 * mb, 256 * mb).expect("refused");
        assert!(m.contains("1024 MB free") && m.contains("1280 MB"), "{m}");
    }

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
