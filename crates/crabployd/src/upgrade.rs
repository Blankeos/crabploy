//! Server upgrades (ADR 0036). One mechanism, three ways in:
//!
//! - `sudo crabployd upgrade` on the server runs [`run`] directly;
//! - `POST /v1/server/upgrade` (Owner, from `crabploy server upgrade` or the dashboard) writes a
//!   request file; the `crabployd-upgrade.path` systemd unit sees it and starts
//!   `crabployd-upgrade.service`, which runs the same [`run`] as root;
//! - the server installer, re-run, also replaces the binary (without the backup and rollback).
//!
//! The daemon runs as the unprivileged `crabploy` user and cannot replace its own binary or
//! restart itself, which is why the work happens in a root process outside it. Steps: find the
//! release, download it and check its checksum, check the new binary runs, back up the store,
//! the master key, the config and the current binary, refuse new deploys, stop the daemon (it
//! waits for deploys in progress), swap the binary atomically, run the store migrations with the
//! new binary, start it and wait for it to report the new version. If migrating or starting
//! fails, the previous binary and the copy of the store are put back and started, and the status
//! says what happened.
//!
//! Root never opens the store itself: SQLite would leave files the daemon's user cannot write.
//! Store work (the copy, the migrations, reading the stored GitHub token) runs as the owner of the
//! data directory (`setpriv`).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crabploy_release::{Release, Source, Version};
use crabploy_types::UpgradeStatus;

use crate::config::{Config, DEFAULT_CONFIG_PATH};
use crate::state::State;

/// The systemd unit of the daemon, and the two units that run an upgrade asked for through the API.
pub const SERVICE: &str = "crabployd";
pub const UPGRADE_SERVICE: &str = "crabployd-upgrade.service";
pub const UPGRADE_PATH_UNIT: &str = "crabployd-upgrade.path";
pub const SYSTEMD_DIR: &str = "/etc/systemd/system";
/// How many backups of earlier versions are kept.
const KEEP_BACKUPS: usize = 3;
/// A marker older than this belongs to an upgrade that died: deploys are no longer refused.
const MARKER_STALE_SECS: u64 = 30 * 60;
/// How long the new daemon may take to start and answer, unless `--wait` says otherwise.
const START_TIMEOUT: Duration = Duration::from_secs(90);
/// How often the daemon asks GitHub for the newest release.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

pub fn dir(data: &Path) -> PathBuf {
    data.join("upgrade")
}
fn request_path(data: &Path) -> PathBuf {
    dir(data).join("request.json")
}
fn status_path(data: &Path) -> PathBuf {
    dir(data).join("status.json")
}
fn marker_path(data: &Path) -> PathBuf {
    dir(data).join("in-progress")
}
fn backups_dir(data: &Path) -> PathBuf {
    dir(data).join("backups")
}

/// The upgrade service is installed, so an upgrade asked for through the API will run.
pub fn service_installed() -> bool {
    Path::new(SYSTEMD_DIR).join(UPGRADE_PATH_UNIT).exists()
}

/// An upgrade is under way: deploys are refused until it is done. A marker left by an upgrade
/// that died is ignored after half an hour.
pub fn in_progress(data: &Path) -> bool {
    std::fs::metadata(marker_path(data))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < MARKER_STALE_SECS)
}

pub fn read_status(data: &Path) -> Option<UpgradeStatus> {
    let text = std::fs::read_to_string(status_path(data)).ok()?;
    serde_json::from_str(&text).ok()
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Write a file through a temporary name and a rename, owner-only, owned by `owner`.
fn write_private(path: &Path, bytes: &[u8], owner: Option<(u32, u32)>) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    set_mode(&tmp, 0o600);
    chown_to(&tmp, owner);
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
}

/// The user and group that own the data directory (the daemon's user).
fn data_owner(data: &Path) -> Option<(u32, u32)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(data).ok().map(|m| (m.uid(), m.gid()))
    }
    #[cfg(not(unix))]
    {
        let _ = data;
        None
    }
}

/// The effective user id of this process.
fn euid() -> u32 {
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        if let Some(line) = s.lines().find(|l| l.starts_with("Uid:")) {
            if let Some(e) = line.split_whitespace().nth(2).and_then(|x| x.parse().ok()) {
                return e;
            }
        }
    }
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(u32::MAX)
}

/// Files root makes in the data directory go to the daemon's user.
fn chown_to(path: &Path, owner: Option<(u32, u32)>) {
    #[cfg(unix)]
    if let (Some((uid, gid)), 0) = (owner, euid()) {
        let _ = std::os::unix::fs::chown(path, Some(uid), Some(gid));
    }
    #[cfg(not(unix))]
    let _ = (path, owner);
}

/// `bin args...`, as the owner of the data directory when this runs as root.
fn as_owner(bin: &Path, owner: Option<(u32, u32)>) -> std::process::Command {
    match owner {
        Some((uid, gid)) if euid() == 0 && uid != 0 => {
            let mut c = std::process::Command::new("setpriv");
            c.arg(format!("--reuid={uid}"))
                .arg(format!("--regid={gid}"))
                .arg("--clear-groups")
                .arg("--")
                .arg(bin);
            c
        }
        _ => std::process::Command::new(bin),
    }
}

// ---------------------------------------------------------------------------------------------
// The daemon side: the release check, the API's request, the audit of the outcome.
// ---------------------------------------------------------------------------------------------

/// What the daemon knows about the newest release.
#[derive(Debug, Clone, Default)]
pub struct ReleaseCheck {
    pub latest: Option<String>,
    pub tag: Option<String>,
    pub url: Option<String>,
    pub checked_at: Option<i64>,
    pub error: Option<String>,
}

fn source_for(state: &State) -> Source {
    let token = std::env::var("CRABPLOY_DOWNLOAD_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
        .or_else(|| state.store.github_token_get().ok().flatten());
    Source::from_env(token)
}

/// Ask GitHub for the newest release now, and remember the answer.
pub async fn check_now(state: &State) -> ReleaseCheck {
    let src = source_for(state);
    let answer = tokio::time::timeout(Duration::from_secs(20), crabploy_release::latest(&src))
        .await
        .unwrap_or_else(|_| Err("GitHub did not answer within 20 s".into()));
    let mut c = state.release.lock().expect("release lock").clone();
    c.checked_at = Some(state.now());
    match answer {
        Ok(rel) => {
            c.latest = rel.version().map(|v| v.to_string());
            c.tag = Some(rel.tag_name.clone());
            c.url = Some(rel.html_url.clone()).filter(|u| !u.is_empty());
            c.error = None;
        }
        Err(e) => c.error = Some(e),
    }
    *state.release.lock().expect("release lock") = c.clone();
    c
}

/// Checks for a newer release a little after start, then every six hours.
pub async fn checker(state: Arc<State>) {
    tokio::time::sleep(Duration::from_secs(20)).await;
    loop {
        check_now(&state).await;
        tokio::time::sleep(CHECK_EVERY).await;
    }
}

/// `GET /v1/server/version`.
pub async fn version(state: &State, refresh: bool) -> crabploy_types::ServerVersionResponse {
    let mut c = state.release.lock().expect("release lock").clone();
    let stale = c.checked_at.is_none_or(|t| state.now() - t > 60);
    if refresh && stale {
        c = check_now(state).await;
    }
    let this = Version::this_build();
    let update_available = c
        .latest
        .as_deref()
        .and_then(Version::parse)
        .is_some_and(|l| l > this);
    crabploy_types::ServerVersionResponse {
        ok: true,
        version: this.to_string(),
        version_text: env!("CRABPLOY_VERSION").into(),
        schema: state.store.schema_version(),
        latest: c.latest,
        latest_url: c.url,
        update_available,
        checked_at: c.checked_at,
        check_error: c.error,
        github_token: state.store.github_token_get().ok().flatten().is_some()
            || std::env::var("CRABPLOY_DOWNLOAD_TOKEN").is_ok_and(|t| !t.is_empty()),
        upgrade_service: service_installed(),
        upgrade: read_status(&state.cfg.data_dir),
    }
}

/// `POST /v1/server/upgrade`: check the request, then leave it for the upgrade service.
pub async fn request(
    state: &State,
    by: &str,
    req: &crabploy_types::UpgradeRequest,
) -> Result<crabploy_types::UpgradeAccepted, (&'static str, String, Option<&'static str>)> {
    use crabploy_types::code;
    let data = &state.cfg.data_dir;
    if !service_installed() {
        return Err((
            code::STATE_CONFLICT,
            "the upgrade service is not installed on this server yet".into(),
            Some("Run once on the server: sudo crabployd upgrade (it installs the service). After that, upgrades can be started from here."),
        ));
    }
    if let Some(st) = read_status(data) {
        let pending = st.state == UpgradeStatus::REQUESTED && request_path(data).exists();
        if pending || (st.state == UpgradeStatus::RUNNING && in_progress(data)) {
            return Err((
                code::STATE_CONFLICT,
                format!("an upgrade to {} is already {}", st.to, st.state),
                Some("Follow it with: crabploy server upgrade --status"),
            ));
        }
    }
    let this = Version::this_build();
    let (tag, to) = match req.version.as_deref().filter(|v| !v.is_empty()) {
        Some(t) => {
            let v = Version::parse(t).ok_or((
                code::BAD_REQUEST,
                format!("{t:?} is not a release version (like v0.4.0)"),
                None,
            ))?;
            (
                if t.starts_with('v') {
                    t.to_owned()
                } else {
                    format!("v{t}")
                },
                v,
            )
        }
        None => {
            let c = check_now(state).await;
            match (c.tag, c.latest.as_deref().and_then(Version::parse)) {
                (Some(tag), Some(v)) => (tag, v),
                _ => {
                    return Err((
                        code::STATE_CONFLICT,
                        format!(
                            "cannot find the newest release: {}",
                            c.error.unwrap_or_else(|| "no answer".into())
                        ),
                        Some("While the repository is private the server needs a GitHub token: crabploy server github-token set"),
                    ))
                }
            }
        }
    };
    if !req.force && to <= this {
        return Err((
            code::STATE_CONFLICT,
            format!("this server already runs {this}, and {to} is not newer"),
            Some("Pass force to install it anyway."),
        ));
    }
    let id = crate::util::random_hex(6);
    let owner = data_owner(data);
    std::fs::create_dir_all(dir(data)).map_err(|e| (code::INTERNAL, e.to_string(), None))?;
    set_mode(&dir(data), 0o700);
    let status = UpgradeStatus {
        id: id.clone(),
        state: UpgradeStatus::REQUESTED.into(),
        from: this.to_string(),
        to: to.to_string(),
        by: by.into(),
        started_at: state.now(),
        steps: vec![format!("asked for by {by}")],
        message: "waiting for the upgrade service to pick it up".into(),
        ..Default::default()
    };
    let write = |p: &Path, v: &serde_json::Value| {
        write_private(p, v.to_string().as_bytes(), owner).map_err(|e| (code::INTERNAL, e, None))
    };
    write(
        &status_path(data),
        &serde_json::to_value(&status).expect("json"),
    )?;
    write(
        &request_path(data),
        &serde_json::json!({"id": id, "version": tag, "force": req.force, "by": by}),
    )?;
    Ok(crabploy_types::UpgradeAccepted {
        ok: true,
        id,
        from: this.to_string(),
        to: to.to_string(),
    })
}

/// At start: write the outcome of the last upgrade into the audit log, once.
pub fn audit_outcome(state: &std::sync::Arc<State>) {
    record_outcome(&state.store, &state.cfg.data_dir);
    // an upgrade that was put back tells the Owner and Admins, once (ADR 0042)
    let Some(st) = read_status(&state.cfg.data_dir) else {
        return;
    };
    if st.state != UpgradeStatus::ROLLED_BACK || !st.finished() {
        return;
    }
    let seen = format!("{}:{}", st.id, st.finished_at);
    if state.store.meta_get(META_ALERTED).ok().flatten().as_deref() == Some(seen.as_str()) {
        return;
    }
    let _ = state.store.meta_set(META_ALERTED, &seen);
    crate::alerts::once(
        state,
        &format!("upgrade:{}", st.to),
        crate::alerts::Kind::UpgradeRolledBack,
        &format!("The upgrade to {} was rolled back", st.to),
        &format!(
            "The server tried {} and put {} back: {} Your apps keep running on {}.",
            st.to, st.from, st.message, st.from
        ),
    );
}

/// The rolled-back upgrade the Owner and Admins were last told about.
const META_ALERTED: &str = "upgrade_rollback_alerted";

/// Write the outcome of the last upgrade into the audit log, unless it already is.
fn record_outcome(store: &crate::store::Store, data: &Path) {
    let Some(mut st) = read_status(data) else {
        return;
    };
    if !st.finished() || st.audited || st.state == UpgradeStatus::IDLE {
        return;
    }
    let result = match st.state.as_str() {
        UpgradeStatus::SUCCEEDED | UpgradeStatus::UP_TO_DATE => "ok",
        _ => "failed",
    };
    let detail = format!("{} -> {}: {}", st.from, st.to, st.message);
    let _ = store.add_audit(&st.by, None, "upgrade", "server", result, &detail, None);
    st.audited = true;
    let _ = write_private(
        &status_path(data),
        serde_json::to_string(&st).expect("json").as_bytes(),
        None,
    );
}

// ---------------------------------------------------------------------------------------------
// The upgrade itself: `crabployd upgrade`, as root on the server.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct Opts {
    pub config: PathBuf,
    /// A release tag; the newest when None.
    pub version: Option<String>,
    pub force: bool,
    /// Only say whether there is a newer release.
    pub check: bool,
    /// Run the request the API left (the upgrade service does this).
    pub from_request: bool,
    pub by: String,
    /// How long the new version may take to start and answer (default 90 s).
    pub wait: Option<Duration>,
}

/// Prints each step and keeps the status file up to date.
struct Progress {
    data: PathBuf,
    owner: Option<(u32, u32)>,
    st: UpgradeStatus,
}

impl Progress {
    fn step(&mut self, line: impl Into<String>) {
        let line = line.into();
        println!("-> {line}");
        self.st.steps.push(line);
        self.save();
    }
    fn save(&self) {
        let _ = write_private(
            &status_path(&self.data),
            serde_json::to_string(&self.st).expect("json").as_bytes(),
            self.owner,
        );
    }
    fn finish(&mut self, state: &str, message: impl Into<String>) {
        self.st.state = state.into();
        self.st.message = message.into();
        self.st.finished_at = now();
        self.st.audited = false;
        self.save();
    }
}

/// `crabployd upgrade [--check] [--version TAG] [--force] [--from-request] [--config PATH]`, and
/// its helpers (`token set|remove`, and the store work root hands to the daemon's user).
pub fn cli(args: &[String]) -> Result<(), String> {
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let has = |name: &str| args.iter().any(|a| a == name);
    let config = flag("--config")
        .map(PathBuf::from)
        .unwrap_or_else(|| DEFAULT_CONFIG_PATH.into());
    match args.get(1).map(String::as_str) {
        Some("token") => return token_cmd(args, &config),
        Some("store-copy") => {
            let to = args
                .get(2)
                .ok_or("usage: crabployd upgrade store-copy DEST")?;
            let cfg = Config::load(&config)?;
            return crate::store::Store::copy_to(&cfg.db_path(), Path::new(to))
                .map_err(|e| e.to_string());
        }
        Some("audit-outcome") => {
            let cfg = Config::load(&config)?;
            let store = crate::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
            record_outcome(&store, &cfg.data_dir);
            return Ok(());
        }
        Some("stored-token") => {
            let cfg = Config::load(&config)?;
            let store = crate::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
            if let Some(t) = store.github_token_get().map_err(|e| e.to_string())? {
                print!("{t}");
            }
            return Ok(());
        }
        _ => {}
    }
    let opts = Opts {
        config,
        version: flag("--version"),
        force: has("--force"),
        check: has("--check"),
        from_request: has("--from-request"),
        by: "root".into(),
        wait: match flag("--wait") {
            Some(w) => Some(Duration::from_secs(
                w.parse()
                    .map_err(|_| format!("--wait takes seconds, not {w:?}"))?,
            )),
            None => None,
        },
    };
    let installed = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    let config_path = opts.config.clone();
    let st = run(opts)?;
    // the outcome goes into the audit log now, by the daemon's user (the daemon also checks at
    // start, for when this could not run)
    if st.finished() {
        if let (Some(bin), Ok(cfg)) = (installed, Config::load(&config_path)) {
            let _ = as_owner(&bin, data_owner(&cfg.data_dir))
                .args(["upgrade", "audit-outcome", "--config"])
                .arg(&config_path)
                .output();
        }
    }
    match st.state.as_str() {
        UpgradeStatus::SUCCEEDED | UpgradeStatus::UP_TO_DATE | UpgradeStatus::IDLE => {
            println!("{}", st.message);
            Ok(())
        }
        _ => Err(st.message),
    }
}

/// `crabployd upgrade token set` (the token on standard input) and `token remove`: the GitHub
/// token used while the repository is private, sealed in the store like other secrets.
fn token_cmd(args: &[String], config: &Path) -> Result<(), String> {
    let cfg = Config::load(config)?;
    let owner = data_owner(&cfg.data_dir);
    if euid() == 0 && owner.is_some_and(|(uid, _)| uid != 0) {
        // the store belongs to the daemon's user: do it as that user
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let status = as_owner(&exe, owner)
            .args(args)
            .status()
            .map_err(|e| format!("cannot run setpriv: {e}"))?;
        return if status.success() {
            Ok(())
        } else {
            Err("could not change the token".into())
        };
    }
    let store = crate::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    match args.get(2).map(String::as_str) {
        Some("set") => {
            let mut t = String::new();
            std::io::stdin()
                .read_to_string(&mut t)
                .map_err(|e| format!("cannot read the token from standard input: {e}"))?;
            let t = t.trim();
            if t.is_empty() {
                return Err("no token on standard input (printf '%s' \"$TOKEN\" | sudo crabployd upgrade token set)".into());
            }
            store.github_token_set(Some(t)).map_err(|e| e.to_string())?;
            let _ = store.add_audit(
                "local-admin",
                None,
                "github-token-set",
                "server",
                "ok",
                "",
                None,
            );
            println!("Stored the GitHub token (sealed with the server's master key).");
            Ok(())
        }
        Some("remove") => {
            store.github_token_set(None).map_err(|e| e.to_string())?;
            let _ = store.add_audit(
                "local-admin",
                None,
                "github-token-remove",
                "server",
                "ok",
                "",
                None,
            );
            println!("Removed the GitHub token.");
            Ok(())
        }
        _ => Err(
            "usage: crabployd upgrade token set|remove   (set reads the token from standard input)"
                .into(),
        ),
    }
}

/// The whole upgrade. Returns the final status (also in `upgrade/status.json`).
pub fn run(mut opts: Opts) -> Result<UpgradeStatus, String> {
    let cfg = Config::load(&opts.config)?;
    let data = cfg.data_dir.clone();
    let owner = data_owner(&data);
    std::fs::create_dir_all(dir(&data))
        .map_err(|e| format!("cannot create {}: {e}", dir(&data).display()))?;
    set_mode(&dir(&data), 0o700);
    chown_to(&dir(&data), owner);

    let mut id = crate::util::random_hex(6);
    if opts.from_request {
        let req = request_path(&data);
        let Ok(text) = std::fs::read_to_string(&req) else {
            return Ok(UpgradeStatus {
                state: UpgradeStatus::IDLE.into(),
                message: "no upgrade was asked for".into(),
                ..Default::default()
            });
        };
        // taken: the path unit must not start the service again for the same request
        let _ = std::fs::rename(&req, dir(&data).join("request.taken.json"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        id = v["id"].as_str().unwrap_or(&id).to_owned();
        opts.version = v["version"].as_str().map(str::to_owned);
        opts.force = v["force"].as_bool().unwrap_or(false);
        opts.by = v["by"].as_str().unwrap_or("api").to_owned();
    }

    let bin = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| format!("cannot tell where crabployd is installed: {e}"))?;
    let this = Version::this_build();
    let mut p = Progress {
        data: data.clone(),
        owner,
        st: UpgradeStatus {
            id,
            state: UpgradeStatus::RUNNING.into(),
            from: this.to_string(),
            by: opts.by.clone(),
            started_at: now(),
            ..Default::default()
        },
    };
    if !opts.check {
        p.save();
    }

    // 1. which release
    let token = std::env::var("CRABPLOY_DOWNLOAD_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
        .or_else(|| stored_token(&bin, &opts.config, owner));
    let src = Source::from_env(token);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let release: Release =
        match rt.block_on(crabploy_release::release(&src, opts.version.as_deref())) {
            Ok(r) => r,
            Err(e) => {
                if !opts.check {
                    p.finish(UpgradeStatus::FAILED, format!("nothing changed: {e}"));
                }
                return Err(e);
            }
        };
    let to = release
        .version()
        .ok_or_else(|| format!("release {} has no version number", release.tag_name))?;
    p.st.to = to.to_string();
    if opts.check {
        return Ok(UpgradeStatus {
            state: UpgradeStatus::IDLE.into(),
            from: this.to_string(),
            to: to.to_string(),
            message: if to > this {
                format!("{to} is available (this server runs {this}): sudo crabployd upgrade")
            } else {
                format!("up to date: {this} (the newest release is {to})")
            },
            ..Default::default()
        });
    }
    if to <= this && !opts.force {
        p.finish(
            UpgradeStatus::UP_TO_DATE,
            format!("already up to date: {this} (the newest release is {to})"),
        );
        ensure_units(&bin, &opts.config, &data);
        return Ok(p.st);
    }
    p.step(format!("upgrading {this} -> {to} ({})", release.tag_name));

    // 2. download and check
    let target =
        crabploy_release::this_target().ok_or("this CPU and system have no release build")?;
    let work = dir(&data).join(format!("download-{}", p.st.id));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    set_mode(&work, 0o700);
    let fetched = rt.block_on(crabploy_release::fetch_binary(
        &src,
        &release,
        "crabployd",
        target,
        &work,
    ));
    let new_bin = match fetched {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&work);
            p.finish(UpgradeStatus::FAILED, format!("nothing changed: {e}"));
            return Ok(p.st);
        }
    };
    let reported = std::process::Command::new(&new_bin)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    match reported.as_deref().and_then(Version::parse) {
        Some(v) if v == to => p.step(format!(
            "downloaded and checked {} (checksum matches)",
            reported.unwrap_or_default()
        )),
        other => {
            let _ = std::fs::remove_dir_all(&work);
            p.finish(
                UpgradeStatus::FAILED,
                format!("nothing changed: the downloaded binary does not run here or is not {to} ({other:?})"),
            );
            return Ok(p.st);
        }
    }

    // 3. back up the store, the master key, the config and this binary
    let backup = match make_backup(&cfg, &opts.config, &bin, &this, &p.st.id, owner) {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&work);
            p.finish(
                UpgradeStatus::FAILED,
                format!("nothing changed: the backup failed: {e}"),
            );
            return Ok(p.st);
        }
    };
    p.st.backup_dir = backup.display().to_string();
    p.step(format!(
        "backed up the store, master key, config and binary to {}",
        backup.display()
    ));

    // 4. refuse new deploys, then stop the daemon (it waits for the deploys in progress)
    let _ = write_private(&marker_path(&data), now().to_string().as_bytes(), owner);
    let was_running = systemctl(&["is-active", "--quiet", SERVICE]).is_ok();
    if was_running {
        p.step("new deploys are refused; stopping crabployd (deploys in progress finish first)");
        if let Err(e) = systemctl(&["stop", SERVICE]) {
            let _ = std::fs::remove_file(marker_path(&data));
            let _ = std::fs::remove_dir_all(&work);
            let _ = systemctl(&["start", SERVICE]);
            p.finish(
                UpgradeStatus::FAILED,
                format!("nothing changed: could not stop crabployd: {e}"),
            );
            return Ok(p.st);
        }
    }
    let down_at = Instant::now();

    // 5. swap the binary (a rename in the same folder: never half a binary)
    if let Err(e) = install_binary(&new_bin, &bin) {
        p.step(format!("could not install the new binary: {e}"));
        return Ok(rollback(p, &cfg, &bin, &backup, &this, was_running, &work));
    }
    let _ = std::fs::remove_dir_all(&work);
    p.step(format!("installed {to} at {}", bin.display()));

    // 6. migrate the store with the new binary, as the daemon's user
    let migrated = as_owner(&bin, owner)
        .args(["migrate", "--config"])
        .arg(&opts.config)
        .output();
    match migrated {
        Ok(o) if o.status.success() => {
            p.step(String::from_utf8_lossy(&o.stdout).trim().to_owned());
        }
        Ok(o) => {
            p.step(format!(
                "the store migration failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ));
            return Ok(rollback(p, &cfg, &bin, &backup, &this, was_running, &work));
        }
        Err(e) => {
            p.step(format!("could not run the migration: {e}"));
            return Ok(rollback(p, &cfg, &bin, &backup, &this, was_running, &work));
        }
    }

    // 7. start it and wait for it to answer as the new version
    if was_running {
        let _ = systemctl(&["start", SERVICE]);
        match wait_healthy(&cfg, to, opts.wait.unwrap_or(START_TIMEOUT)) {
            Ok(()) => p.step(format!(
                "crabployd {to} is answering ({:.1} s after it stopped)",
                down_at.elapsed().as_secs_f64()
            )),
            Err(e) => {
                p.step(format!(
                    "the new version did not start: {e}{}",
                    journal_tail()
                ));
                return Ok(rollback(p, &cfg, &bin, &backup, &this, was_running, &work));
            }
        }
    }
    let _ = std::fs::remove_file(marker_path(&data));
    prune_backups(&data);
    ensure_units(&bin, &opts.config, &data);
    p.finish(
        UpgradeStatus::SUCCEEDED,
        if was_running {
            format!("upgraded {this} -> {to}")
        } else {
            format!("upgraded {this} -> {to} (crabployd was not running: start it with systemctl start crabployd)")
        },
    );
    Ok(p.st)
}

/// The stored GitHub token, read as the daemon's user.
fn stored_token(bin: &Path, config: &Path, owner: Option<(u32, u32)>) -> Option<String> {
    let o = as_owner(bin, owner)
        .args(["upgrade", "stored-token", "--config"])
        .arg(config)
        .output()
        .ok()?;
    let t = String::from_utf8_lossy(&o.stdout).trim().to_owned();
    (o.status.success() && !t.is_empty()).then_some(t)
}

fn make_backup(
    cfg: &Config,
    config_path: &Path,
    bin: &Path,
    this: &Version,
    id: &str,
    owner: Option<(u32, u32)>,
) -> Result<PathBuf, String> {
    // the time first (they sort by it), then the upgrade's id: two upgrades in one second differ
    let stamp = crabploy_types::backup_stamp(now());
    let b = backups_dir(&cfg.data_dir).join(format!("{stamp}-{this}-{id}"));
    std::fs::create_dir_all(&b).map_err(|e| format!("cannot create {}: {e}", b.display()))?;
    for d in [backups_dir(&cfg.data_dir), b.clone()] {
        set_mode(&d, 0o700);
        chown_to(&d, owner);
    }
    // a consistent copy of the live database (with what is still in its WAL), made by its owner
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = as_owner(&exe, owner)
        .args(["upgrade", "store-copy"])
        .arg(b.join("crabploy.db"))
        .arg("--config")
        .arg(config_path)
        .output()
        .map_err(|e| format!("cannot copy the store: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cannot copy the store: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let key = cfg.db_path().with_file_name("master.key");
    let server_env = crate::server_env::path_for(config_path);
    for (from, name) in [
        (key.as_path(), "master.key"),
        (config_path, "server.toml"),
        (server_env.as_path(), "server.env"),
        (bin, "crabployd"),
    ] {
        if from.exists() {
            let to = b.join(name);
            std::fs::copy(from, &to).map_err(|e| format!("cannot copy {}: {e}", from.display()))?;
            set_mode(&to, 0o600);
            chown_to(&to, if name == "crabployd" { None } else { owner });
        }
    }
    Ok(b)
}

/// Copy `new` next to `bin`, then rename it over `bin`.
fn install_binary(new: &Path, bin: &Path) -> Result<(), String> {
    let staged = bin.with_extension("new");
    std::fs::copy(new, &staged).map_err(|e| format!("cannot write {}: {e}", staged.display()))?;
    set_mode(&staged, 0o755);
    std::fs::File::open(&staged)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    std::fs::rename(&staged, bin).map_err(|e| format!("cannot replace {}: {e}", bin.display()))
}

/// Put the previous binary, store and key back, and start it again.
fn rollback(
    mut p: Progress,
    cfg: &Config,
    bin: &Path,
    backup: &Path,
    this: &Version,
    was_running: bool,
    work: &Path,
) -> UpgradeStatus {
    let _ = std::fs::remove_dir_all(work);
    let to = p.st.to.clone();
    let wait = START_TIMEOUT;
    p.step(format!("rolling back to {this}"));
    if was_running {
        let _ = systemctl(&["stop", SERVICE]);
    }
    let db = cfg.db_path();
    let mut problems = Vec::new();
    if let Err(e) = install_binary(&backup.join("crabployd"), bin) {
        problems.push(format!("the previous binary: {e}"));
    }
    let staged = db.with_extension("db.restore");
    match std::fs::copy(backup.join("crabploy.db"), &staged) {
        Ok(_) => {
            set_mode(&staged, 0o600);
            chown_to(&staged, p.owner);
            for side in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{side}", db.display()));
            }
            if let Err(e) = std::fs::rename(&staged, &db) {
                problems.push(format!("the store: {e}"));
            }
        }
        Err(e) => problems.push(format!("the store: {e}")),
    }
    let key = db.with_file_name("master.key");
    if backup.join("master.key").exists() && std::fs::copy(backup.join("master.key"), &key).is_ok()
    {
        set_mode(&key, 0o600);
        chown_to(&key, p.owner);
    }
    let _ = std::fs::remove_file(marker_path(&cfg.data_dir));
    if !problems.is_empty() {
        let msg = format!(
            "the upgrade to {to} failed, and putting {this} back failed too ({}). Everything needed is in {}: copy crabployd to {}, crabploy.db and master.key to {}, then systemctl start crabployd.",
            problems.join("; "),
            backup.display(),
            bin.display(),
            cfg.data_dir.display()
        );
        p.finish(UpgradeStatus::FAILED, msg);
        return p.st;
    }
    p.step(format!(
        "restored crabployd {this} and the store from before the upgrade"
    ));
    if was_running {
        let _ = systemctl(&["start", SERVICE]);
        if let Err(e) = wait_healthy(cfg, *this, wait) {
            p.finish(
                UpgradeStatus::FAILED,
                format!("the upgrade to {to} failed and {this} was put back, but it is not answering: {e}. See: journalctl -u crabployd -n 50"),
            );
            return p.st;
        }
        p.step(format!("crabployd {this} is answering again"));
    }
    let why = p
        .st
        .steps
        .iter()
        .rev()
        .find(|s| s.contains("failed") || s.contains("did not start") || s.contains("could not"))
        .cloned()
        .unwrap_or_default();
    p.finish(
        UpgradeStatus::ROLLED_BACK,
        format!("the upgrade to {to} failed and {this} is running again, with the store as it was: {why}"),
    );
    p.st
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new("systemctl")
        .args(args)
        .output()
        .map_err(|e| format!("cannot run systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

fn journal_tail() -> String {
    std::process::Command::new("journalctl")
        .args(["-u", SERVICE, "-n", "5", "--no-pager", "-o", "cat"])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .replace('\n', " | ")
        })
        .filter(|s| !s.is_empty())
        .map(|s| format!(" (journal: {s})"))
        .unwrap_or_default()
}

/// Wait until the API answers `/v1/health` with version `want`.
fn wait_healthy(cfg: &Config, want: Version, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last = String::from("no answer yet");
    while Instant::now() < deadline {
        match health_version(cfg.api_listen) {
            Ok(v) if Version::parse(&v) == Some(want) => return Ok(()),
            Ok(v) => last = format!("it answers as {v}"),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err(format!(
        "not answering as {want} within {} s ({last})",
        timeout.as_secs()
    ))
}

fn health_version(addr: std::net::SocketAddr) -> Result<String, String> {
    let addr = if addr.ip().is_unspecified() {
        std::net::SocketAddr::from(([127, 0, 0, 1], addr.port()))
    } else {
        addr
    };
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok();
    s.write_all(b"GET /v1/health HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut text = String::new();
    s.read_to_string(&mut text).map_err(|e| e.to_string())?;
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("unexpected answer: {e}"))?;
    v["version"]
        .as_str()
        .map(str::to_owned)
        .ok_or("no version in the answer".into())
}

fn prune_backups(data: &Path) {
    let Ok(rd) = std::fs::read_dir(backups_dir(data)) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    while dirs.len() > KEEP_BACKUPS {
        let _ = std::fs::remove_dir_all(dirs.remove(0));
    }
}

/// The two units that let the API start an upgrade: a path unit watching for the request file,
/// and the root service it starts. Written when this runs as root on a systemd machine.
pub fn ensure_units(bin: &Path, config: &Path, data: &Path) {
    let units = Path::new(SYSTEMD_DIR);
    if euid() != 0 || !units.is_dir() {
        return;
    }
    let service = format!(
        "[Unit]\nDescription=Crabploy upgrade asked for through the API (ADR 0036)\n\n[Service]\nType=oneshot\nExecStart={} upgrade --from-request --config {}\n",
        bin.display(),
        config.display()
    );
    let path = format!(
        "[Unit]\nDescription=Crabploy: start an upgrade the Owner asked for\n\n[Path]\nPathExists={}\nUnit={UPGRADE_SERVICE}\n\n[Install]\nWantedBy=multi-user.target\n",
        request_path(data).display()
    );
    let mut changed = false;
    for (name, text) in [(UPGRADE_SERVICE, &service), (UPGRADE_PATH_UNIT, &path)] {
        let f = units.join(name);
        if std::fs::read_to_string(&f).ok().as_deref() != Some(text.as_str())
            && std::fs::write(&f, text).is_ok()
        {
            changed = true;
        }
    }
    if changed {
        let _ = systemctl(&["daemon-reload"]);
    }
    let _ = systemctl(&["enable", "--now", UPGRADE_PATH_UNIT]);
}
