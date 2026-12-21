//! Encrypted off-server backups (ADR 0026): server state snapshots, application data backups,
//! retention, verification, restore and the recovery of a whole server.
//!
//! Nothing here runs unless backups are configured. The daemon's own timer starts a run;
//! dumps happen in short-lived helper containers that are removed afterwards. Large files are
//! streamed through temporary files in `<data_dir>/backup-tmp`, never held in memory.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crabploy_types::{
    app_network_name, backup_stamp, data_key, parse_backup_key, parse_volume, retention_deletes,
    state_key, volume_name, AppSpec, BackupConfig, BackupList, BackupObject, BackupRunResponse,
    BackupVerifyResponse, RestoreItem, RestoreResponse, VerifyItem,
};

use crate::crypto;
use crate::docker::{DockerError, HelperSpec};
use crate::engine::{self, DeployInput, PullMode};
use crate::s3::S3;
use crate::state::State;
use crate::store::{AppRow, DeployRow, Store};
use crate::util::{now_secs, random_hex};

pub const META_CONFIG: &str = "backup_config";
const META_LAST_RUN: &str = "backup_last_run";
const META_LAST_OK: &str = "backup_last_ok";
const META_LAST_ERROR: &str = "backup_last_error";
/// When backups were first set up (the overdue alert counts from here until the first run).
const META_CONFIGURED_AT: &str = "backup_configured_at";

/// A dump or restore that takes longer than this is abandoned.
const HELPER_TIMEOUT: Duration = Duration::from_secs(3 * 3600);
/// After a failed run the next try is this soon, not a whole interval later.
const RETRY_AFTER_FAILURE: i64 = 3600;
const VOLUME_MOUNT: &str = "/crabploy-backup-volume";
const DUMP_PATH: &str = "/tmp/crabploy.dump";

/// The backup settings, with the S3 secret key unsealed. Settings saved before the secret was
/// sealed still read; the next save seals it.
pub fn load_config(store: &Store) -> Option<BackupConfig> {
    let mut cfg: BackupConfig = store
        .meta_get(META_CONFIG)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())?;
    cfg.secret_key = store.open_secret(META_CONFIG, &cfg.secret_key).ok()?;
    Some(cfg)
}

/// Save the backup settings. The S3 secret key is sealed with the master key, like server envs
/// and the Google client secret: a copy of the database alone does not give the bucket away.
pub fn save_config(store: &Store, cfg: &BackupConfig) -> Result<(), String> {
    let mut sealed = cfg.clone();
    sealed.secret_key = store.seal_secret(META_CONFIG, &cfg.secret_key);
    let text = serde_json::to_string(&sealed).map_err(|e| e.to_string())?;
    if meta_i64(store, META_CONFIGURED_AT).is_none() {
        let _ = store.meta_set(META_CONFIGURED_AT, &now_secs().to_string());
    }
    store
        .meta_set(META_CONFIG, &text)
        .map_err(|e| e.to_string())
}

fn meta_i64(store: &Store, key: &str) -> Option<i64> {
    store.meta_get(key).ok().flatten()?.parse().ok()
}

/// When the last backup run finished with no failure.
pub fn last_ok(store: &Store) -> Option<i64> {
    meta_i64(store, META_LAST_OK)
}

/// When backups were first set up on this server.
pub fn configured_at(store: &Store) -> Option<i64> {
    meta_i64(store, META_CONFIGURED_AT)
}

/// Write a new file that only its owner can read (0600 from the moment it exists).
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(bytes)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// At startup: remove what a backup or restore left in `backup-tmp` when the daemon was killed in
/// the middle (`Tmp` cleans up in `Drop`, which a kill skips). Those files are a plain copy of the
/// database and plain database dumps.
pub fn clean_on_start(data_dir: &Path) {
    let dir = data_dir.join("backup-tmp");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => {
                let _ = std::fs::remove_dir_all(&p);
            }
            _ => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

/// Temporary files of one job; they are deleted when it ends, however it ends.
struct Tmp {
    dir: PathBuf,
    files: Vec<PathBuf>,
}

impl Tmp {
    fn new(state: &State) -> Result<Self, String> {
        let dir = state.cfg.data_dir.join("backup-tmp");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self {
            dir,
            files: Vec::new(),
        })
    }

    fn file(&mut self, name: &str) -> PathBuf {
        let p = self
            .dir
            .join(format!("crabploy-bk-{}-{name}", random_hex(4)));
        self.files.push(p.clone());
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
    }
}

fn s3_for(cfg: &BackupConfig) -> Result<S3, String> {
    S3::new(cfg)
}

/// The name of an object's signature.
fn sig_key(key: &str) -> String {
    format!("{key}.sig")
}

/// The public signer of this server's backups (for the operator's identity file).
pub fn signer_public(state: &State) -> String {
    crypto::signer_public(&crypto::backup_signer(&state.store.master_key_text()))
}

/// Upload an encrypted backup and its signature. Returns its size.
async fn put_signed(state: &State, s3: &S3, key: &str, enc: &Path) -> Result<u64, String> {
    let e = enc.to_owned();
    let (sha, size) = blocking(move || crypto::sha256_file(&e)).await?;
    let signer = crypto::backup_signer(&state.store.master_key_text());
    let sig = crypto::sign_object(&signer, key, &sha, size);
    let n = s3.put_file(key, enc).await?;
    s3.put_bytes(&sig_key(key), sig.into_bytes()).await?;
    Ok(n)
}

/// Whether an object's signature was checked.
enum Signed {
    Checked,
    /// The identity file has no signer line (made before backups were signed).
    NotChecked,
}

const SIGNATURE_NOT_CHECKED: &str = "signature not checked: your identity file has no `# crabploy backup signer:` line (run `crabploy backup signer` and add the line it prints)";

/// Check a downloaded object against the signer named in the identity file.
async fn check_signed(s3: &S3, key: &str, enc: &Path, identity: &str) -> Result<Signed, String> {
    let Some(signer) = crypto::signer_in_identity(identity) else {
        return Ok(Signed::NotChecked);
    };
    let sig = s3
        .get_bytes(&sig_key(key), 4096)
        .await
        .map_err(|_| format!("{key} has no signature from your server: don't restore it"))?;
    let e = enc.to_owned();
    let (sha, size) = blocking(move || crypto::sha256_file(&e)).await?;
    crypto::check_object(&signer, &String::from_utf8_lossy(&sig), key, &sha, size)?;
    Ok(Signed::Checked)
}

/// Run blocking work (tar, age) off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("internal error: {e}"))?
}

// ---------------------------------------------------------------------------------------------
// the state snapshot

fn add_dir_if_exists<W: std::io::Write>(
    b: &mut tar::Builder<W>,
    name: &str,
    dir: &Path,
) -> Result<(), String> {
    if dir.is_dir() {
        b.append_dir_all(name, dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Ok(())
}

/// Write the plaintext tar of the server state: the consistent database copy, the certificates,
/// the ACME account, the config text and `server.env` (the sign-in clients, ADR 0039) when there
/// is one.
pub fn write_state_tar(
    w: &mut dyn std::io::Write,
    db_copy: &Path,
    data_dir: &Path,
    config_text: &str,
    server_env_text: Option<&str>,
    master_key_text: &str,
) -> Result<(), String> {
    let mut b = tar::Builder::new(w);
    // Plain entries only (no GNU sparse ones for files with holes): simpler to read anywhere.
    b.sparse(false);
    b.append_path_with_name(db_copy, "crabploy.db")
        .map_err(|e| format!("{}: {e}", db_copy.display()))?;
    add_dir_if_exists(&mut b, "certs", &data_dir.join("certs"))?;
    add_dir_if_exists(&mut b, "acme", &data_dir.join("acme"))?;
    // The key that seals environment values (ADR 0029). It travels inside the age-encrypted
    // archive, so whoever can open the backup can read the values: protect the identity.
    let mut kh = tar::Header::new_gnu();
    kh.set_size(master_key_text.len() as u64);
    kh.set_mode(0o600);
    kh.set_mtime(now_secs() as u64);
    kh.set_cksum();
    b.append_data(&mut kh, "master.key", master_key_text.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut h = tar::Header::new_gnu();
    h.set_size(config_text.len() as u64);
    h.set_mode(0o600);
    h.set_mtime(now_secs() as u64);
    h.set_cksum();
    b.append_data(&mut h, "server.toml", config_text.as_bytes())
        .map_err(|e| e.to_string())?;
    if let Some(text) = server_env_text {
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(0o600);
        h.set_mtime(now_secs() as u64);
        h.set_cksum();
        b.append_data(&mut h, "server.env", text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    b.finish().map_err(|e| e.to_string())
}

async fn backup_state(
    state: &Arc<State>,
    cfg: &BackupConfig,
    s3: &S3,
    tmp: &mut Tmp,
    now: i64,
) -> Result<BackupObject, String> {
    let db_copy = tmp.file("crabploy.db");
    state
        .store
        .snapshot_to(&db_copy)
        .map_err(|e| format!("cannot snapshot the database: {e}"))?;
    let enc = tmp.file("state.tar.age");
    let (data_dir, text, recipients) = (
        state.cfg.data_dir.clone(),
        state.cfg.to_file_text(),
        cfg.recipients.clone(),
    );
    let key_text = state.store.master_key_text();
    let env_text = state
        .cfg
        .env_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok());
    let (dc, e2) = (db_copy.clone(), enc.clone());
    blocking(move || {
        crypto::encrypt_with(&e2, &recipients, |w| {
            write_state_tar(w, &dc, &data_dir, &text, env_text.as_deref(), &key_text)
        })
    })
    .await?;
    let key = state_key(&cfg.norm_prefix(), now);
    let size = put_signed(state, s3, &key, &enc).await?;
    Ok(BackupObject {
        key,
        kind: "state".into(),
        app: String::new(),
        engine: String::new(),
        size,
        at: now,
    })
}

// ---------------------------------------------------------------------------------------------
// application data

fn host_of(spec: &AppSpec) -> String {
    if spec.service.is_empty() {
        spec.name.clone()
    } else {
        spec.service.clone()
    }
}

fn docker_msg(e: DockerError) -> String {
    e.to_string()
}

fn live_deploy(state: &State, row: &AppRow) -> Result<DeployRow, String> {
    let id = row
        .live_deploy
        .as_ref()
        .ok_or_else(|| format!("{} has no live deploy", row.spec.name))?;
    state
        .store
        .get_deploy(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("{}: live deploy record is missing", row.spec.name))
}

/// What to run `pg_dump` / `pg_restore` as, from the backup settings and the service's own env.
struct PgTarget {
    host: String,
    user: String,
    db: String,
    password: String,
}

fn pg_target(spec: &AppSpec, env: &BTreeMap<String, String>) -> PgTarget {
    let b = spec.backup.as_ref();
    let user = b
        .and_then(|b| b.user.clone())
        .or_else(|| env.get("POSTGRES_USER").cloned())
        .unwrap_or_else(|| "postgres".into());
    let db = b
        .and_then(|b| b.database.clone())
        .or_else(|| env.get("POSTGRES_DB").cloned())
        .unwrap_or_else(|| user.clone());
    PgTarget {
        host: host_of(spec),
        user,
        db,
        password: env.get("POSTGRES_PASSWORD").cloned().unwrap_or_default(),
    }
}

fn pg_check(t: &PgTarget) -> Result<(), String> {
    for (what, v) in [("database", &t.db), ("user", &t.user), ("host", &t.host)] {
        let ok = !v.is_empty()
            && v.len() <= 63
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !ok {
            return Err(format!(
                "the {what} name {v:?} is not safe to pass to pg_dump: use letters, digits, - _ . (set it in [backup])"
            ));
        }
    }
    Ok(())
}

fn pg_env(t: &PgTarget) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("PGPASSWORD".to_owned(), t.password.clone()),
        ("CRABPLOY_PGHOST".to_owned(), t.host.clone()),
        ("CRABPLOY_PGUSER".to_owned(), t.user.clone()),
        ("CRABPLOY_PGDB".to_owned(), t.db.clone()),
    ])
}

fn helper_name() -> String {
    format!("crabploy-backup-{}", random_hex(4))
}

/// Run `f` with a helper container and always remove it afterwards.
async fn with_helper<T, F, Fut>(state: &Arc<State>, h: HelperSpec, f: F) -> Result<T, String>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let id = state.docker.create_helper(&h).await.map_err(docker_msg)?;
    let out = f(id.clone()).await;
    let _ = state.docker.remove(&id).await;
    out
}

/// Start the helper, wait for it, and turn a non-zero exit into an error with its log.
async fn run_to_end(state: &Arc<State>, id: &str, what: &str) -> Result<(), String> {
    state.docker.start(id).await.map_err(docker_msg)?;
    let code = tokio::time::timeout(HELPER_TIMEOUT, state.docker.wait_exit(id))
        .await
        .map_err(|_| format!("{what} took too long and was abandoned"))?
        .map_err(docker_msg)?;
    if code == 0 {
        return Ok(());
    }
    let log = state
        .docker
        .logs_tail(id, 12)
        .await
        .unwrap_or_default()
        .join("\n");
    Err(format!("{what} failed (exit {code}): {}", log.trim()))
}

/// Make one service's data backup and return the plaintext tar in `tmp`.
async fn dump_service(
    state: &Arc<State>,
    row: &AppRow,
    dep: &DeployRow,
    tmp: &mut Tmp,
) -> Result<PathBuf, String> {
    let spec = &row.spec;
    let b = spec.backup.as_ref().ok_or("no backup is configured")?;
    let plain = tmp.file(&format!("{}.tar", b.engine));
    match b.engine.as_str() {
        "postgres" => {
            let t = pg_target(spec, &dep.env);
            pg_check(&t)?;
            let h = HelperSpec {
                name: helper_name(),
                image: dep.image.clone(),
                env: pg_env(&t),
                entrypoint: Some(vec![
                    "sh".into(),
                    "-c".into(),
                    format!(
                        "pg_dump -Fc -h \"$CRABPLOY_PGHOST\" -U \"$CRABPLOY_PGUSER\" -d \"$CRABPLOY_PGDB\" -f {DUMP_PATH}"
                    ),
                ]),
                cmd: None,
                binds: vec![],
                network: app_network_name(spec),
            };
            let st = state.clone();
            let dest = plain.clone();
            with_helper(state, h, move |id| async move {
                run_to_end(&st, &id, "pg_dump").await?;
                st.docker
                    .get_archive_to_file(&id, DUMP_PATH, &dest)
                    .await
                    .map_err(docker_msg)?;
                Ok(())
            })
            .await?;
        }
        "volume" => {
            let vol = volume_for(&row.storage_key, spec, b.volume.as_deref())?;
            let h = HelperSpec {
                name: helper_name(),
                image: dep.image.clone(),
                env: BTreeMap::new(),
                entrypoint: None,
                cmd: None,
                binds: vec![format!("{vol}:{VOLUME_MOUNT}:ro")],
                network: "none".into(),
            };
            let st = state.clone();
            let dest = plain.clone();
            // the helper is never started: the Docker API reads straight from the mounted volume
            with_helper(state, h, move |id| async move {
                st.docker
                    .get_archive_to_file(&id, VOLUME_MOUNT, &dest)
                    .await
                    .map_err(docker_msg)?;
                Ok(())
            })
            .await?;
        }
        other => return Err(format!("backup engine {other:?} is not supported")),
    }
    Ok(plain)
}

fn volume_for(storage_key: &str, spec: &AppSpec, wanted: Option<&str>) -> Result<String, String> {
    for v in &spec.volumes {
        let (name, _, _) = parse_volume(v)?;
        if wanted.is_none_or(|w| w == name) {
            return Ok(volume_name(storage_key, &name));
        }
    }
    Err(match wanted {
        Some(w) => format!("{} has no volume named {w}", spec.name),
        None => format!("{} has no volume to back up", spec.name),
    })
}

async fn backup_service(
    state: &Arc<State>,
    cfg: &BackupConfig,
    s3: &S3,
    row: &AppRow,
    tmp: &mut Tmp,
    now: i64,
) -> Result<BackupObject, String> {
    let dep = live_deploy(state, row)?;
    let plain = dump_service(state, row, &dep, tmp).await?;
    let enc = tmp.file("data.age");
    let (p, e, r) = (plain.clone(), enc.clone(), cfg.recipients.clone());
    blocking(move || crypto::encrypt_file(&p, &e, &r)).await?;
    let engine = row
        .spec
        .backup
        .as_ref()
        .map(|b| b.engine.clone())
        .unwrap_or_default();
    let ext = row
        .spec
        .backup
        .as_ref()
        .map(|b| b.extension())
        .unwrap_or("tar");
    let key = data_key(&cfg.norm_prefix(), &row.storage_key, ext, now);
    let size = put_signed(state, s3, &key, &enc).await?;
    Ok(BackupObject {
        key,
        kind: "data".into(),
        app: row.spec.name.clone(),
        engine,
        size,
        at: now,
    })
}

/// The services that have a backup configured and are live (previews are never backed up).
pub fn backup_targets(state: &State, only: Option<&str>) -> Vec<AppRow> {
    state
        .store
        .list_apps()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            r.spec.backup.is_some()
                && r.spec.preview.is_empty()
                && r.live_deploy.is_some()
                && only.is_none_or(|o| o == r.spec.name || o == r.spec.group)
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// listing, retention

pub async fn list_objects(cfg: &BackupConfig, s3: &S3) -> Result<Vec<BackupObject>, String> {
    let prefix = cfg.norm_prefix();
    let mut out: Vec<BackupObject> = s3
        .list(&prefix)
        .await?
        .into_iter()
        .filter_map(|(k, size)| parse_backup_key(&prefix, &k, size))
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.key.cmp(&a.key)));
    Ok(out)
}

async fn prune(cfg: &BackupConfig, s3: &S3, failures: &mut Vec<String>) -> usize {
    let objects = match list_objects(cfg, s3).await {
        Ok(o) => o,
        Err(e) => {
            failures.push(format!("retention: {e}"));
            return 0;
        }
    };
    let mut groups: BTreeMap<String, Vec<BackupObject>> = BTreeMap::new();
    for o in objects {
        groups
            .entry(format!("{}/{}", o.kind, o.app))
            .or_default()
            .push(o);
    }
    let mut deleted = 0;
    for (_, g) in groups {
        for o in retention_deletes(&g, cfg.keep_daily, cfg.keep_weekly) {
            match s3.delete(&o.key).await {
                Ok(()) => {
                    deleted += 1;
                    let _ = s3.delete(&sig_key(&o.key)).await;
                }
                Err(e) => failures.push(format!("retention: {e}")),
            }
        }
    }
    deleted
}

// ---------------------------------------------------------------------------------------------
// a backup run

pub struct Progress(pub Box<dyn Fn(String) + Send + Sync>);

impl Progress {
    fn say(&self, s: impl Into<String>) {
        (self.0)(s.into())
    }
}

/// Run a backup now. `scope` is `all`, `state` or `data`; `only_app` limits the data part.
pub async fn run_backup(
    state: &Arc<State>,
    scope: &str,
    only_app: Option<&str>,
    progress: &Progress,
) -> Result<BackupRunResponse, String> {
    let _guard = state.backup_lock.lock().await;
    let cfg = load_config(&state.store)
        .ok_or("backups are not set up yet: run `crabploy backup init` first")?;
    let s3 = s3_for(&cfg)?;
    let mut tmp = Tmp::new(state)?;
    let now = now_secs();
    let (mut made, mut failures) = (Vec::new(), Vec::new());

    if matches!(scope, "all" | "state" | "") {
        progress.say("backing up the server state");
        match backup_state(state, &cfg, &s3, &mut tmp, now).await {
            Ok(o) => {
                progress.say(format!("state: {} bytes uploaded", o.size));
                made.push(o);
            }
            Err(e) => {
                progress.say(format!("state: failed: {e}"));
                failures.push(format!("state: {e}"));
            }
        }
    }
    if matches!(scope, "all" | "data" | "") {
        for row in backup_targets(state, only_app) {
            let name = row.spec.name.clone();
            progress.say(format!("backing up {name}"));
            match backup_service(state, &cfg, &s3, &row, &mut tmp, now).await {
                Ok(o) => {
                    progress.say(format!("{name}: {} bytes uploaded", o.size));
                    made.push(o);
                }
                Err(e) => {
                    progress.say(format!("{name}: failed: {e}"));
                    failures.push(format!("{name}: {e}"));
                }
            }
        }
    }
    progress.say("applying the retention rule");
    let pruned = prune(&cfg, &s3, &mut failures).await;
    let _ = state.store.meta_set(META_LAST_RUN, &now.to_string());
    if failures.is_empty() {
        let _ = state.store.meta_set(META_LAST_OK, &now.to_string());
        let _ = state.store.meta_set(META_LAST_ERROR, "");
    } else {
        let _ = state.store.meta_set(META_LAST_ERROR, &failures.join("; "));
    }
    Ok(BackupRunResponse {
        ok: failures.is_empty(),
        made,
        failures,
        pruned,
    })
}

/// What `GET /v1/backups` shows.
pub async fn list(state: &State) -> BackupList {
    let cfg = load_config(&state.store);
    let last_run = meta_i64(&state.store, META_LAST_RUN);
    let last_error = state
        .store
        .meta_get(META_LAST_ERROR)
        .ok()
        .flatten()
        .filter(|s| !s.is_empty());
    let Some(cfg) = cfg else {
        return BackupList {
            configured: false,
            config: None,
            objects: vec![],
            last_ok: None,
            last_error: None,
            next_at: None,
            signer: None,
        };
    };
    let (mut objects, listing_error) = match s3_for(&cfg) {
        Ok(s3) => match list_objects(&cfg, &s3).await {
            Ok(o) => (o, None),
            Err(e) => (vec![], Some(e)),
        },
        Err(e) => (vec![], Some(e)),
    };
    // Objects are stored under the app's stable storage key (its first name); show the name
    // it has now.
    for o in &mut objects {
        if o.kind == "data" {
            if let Ok(Some(name)) = state.store.app_name_for_storage_key(&o.app) {
                o.app = name;
            }
        }
    }
    BackupList {
        configured: true,
        config: Some(cfg.redacted()),
        objects,
        last_ok: meta_i64(&state.store, META_LAST_OK),
        last_error: listing_error.or(last_error),
        next_at: Some(next_due(&cfg, last_run, now_secs())),
        signer: Some(signer_public(state)),
    }
}

/// When the next scheduled run is due: an interval after the last one, or soon after the
/// settings were saved if there has been none.
pub fn next_due(cfg: &BackupConfig, last_run: Option<i64>, now: i64) -> i64 {
    match last_run {
        Some(t) => t + cfg.interval_hours as i64 * 3600,
        None => now + 60,
    }
}

/// The daemon's timer. It wakes when the settings change, and otherwise sleeps until the next
/// run is due, so an idle server pays nothing for it.
pub async fn scheduler(state: Arc<State>) {
    loop {
        let Some(cfg) = load_config(&state.store) else {
            state.backup_wake.notified().await;
            continue;
        };
        let last = meta_i64(&state.store, META_LAST_RUN);
        let now = now_secs();
        let due = next_due(&cfg, last, now);
        let wait = Duration::from_secs((due - now).max(0) as u64);
        tokio::select! {
            _ = tokio::time::sleep(wait) => {
                let p = Progress(Box::new(|_| {}));
                match run_backup(&state, "all", None, &p).await {
                    Ok(r) if r.ok => crate::alerts::backup_result(&state, None),
                    Ok(r) => {
                        eprintln!("crabployd: backup run had failures: {}", r.failures.join("; "));
                        crate::alerts::backup_result(&state, Some(&r.failures.join("; ")));
                        retry_sooner(&state, &cfg);
                    }
                    Err(e) => {
                        eprintln!("crabployd: backup run failed: {e}");
                        crate::alerts::backup_result(&state, Some(&e.to_string()));
                        retry_sooner(&state, &cfg);
                    }
                }
            }
            _ = state.backup_wake.notified() => {}
        }
    }
}

/// After a failure, pretend the last run was early enough that the next try is an hour away.
fn retry_sooner(state: &State, cfg: &BackupConfig) {
    let t = now_secs() + RETRY_AFTER_FAILURE - cfg.interval_hours as i64 * 3600;
    let _ = state.store.meta_set(META_LAST_RUN, &t.to_string());
}

/// Check that the storage settings work: list, write, read back and delete a probe object.
pub async fn probe(cfg: &BackupConfig) -> Result<Vec<String>, String> {
    let s3 = s3_for(cfg)?;
    let key = format!("{}probe-{}", cfg.norm_prefix(), random_hex(4));
    s3.list(&cfg.norm_prefix()).await?;
    s3.put_bytes(&key, b"crabploy".to_vec()).await?;
    let back = s3.get_bytes(&key, 1024).await?;
    s3.delete(&key).await?;
    if &back[..] != b"crabploy" {
        return Err("the storage returned different bytes than were written".into());
    }
    let mut notes = Vec::new();
    if let Ok(Some(true)) = s3.keeps_old_versions().await {
        notes.push(KEEPS_VERSIONS_NOTE.to_owned());
    }
    Ok(notes)
}

/// Said when the bucket keeps every old version (Backblaze B2's default).
pub const KEEPS_VERSIONS_NOTE: &str = "this bucket keeps every old version, so backups that retention removes are only hidden and still take space. Make the bucket keep only the last version (Backblaze B2: Lifecycle Settings -> \"Keep only the last version\"; S3 or R2: a rule that expires noncurrent versions after a day).";

// ---------------------------------------------------------------------------------------------
// verify

fn check_state_tar(r: &mut dyn Read) -> Result<String, String> {
    let mut ar = tar::Archive::new(r);
    let (mut db, mut count, mut key) = (false, 0, false);
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        count += 1;
        let path = e
            .path()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        if path == "crabploy.db" {
            let mut head = [0u8; 16];
            e.read_exact(&mut head).map_err(|e| e.to_string())?;
            if &head != b"SQLite format 3\0" {
                return Err("crabploy.db is not an SQLite file".into());
            }
            db = true;
        }
        if path == "master.key" {
            key = true;
        }
        // read the rest so the whole stream is authenticated
        std::io::copy(&mut e, &mut std::io::sink()).map_err(|e| e.to_string())?;
    }
    if !db {
        return Err("the archive has no crabploy.db".into());
    }
    Ok(format!(
        "{count} entries, database present{}",
        if key { ", master key present" } else { "" }
    ))
}

fn check_data_tar(r: &mut dyn Read, engine: &str) -> Result<String, String> {
    let mut ar = tar::Archive::new(r);
    let (mut count, mut bytes, mut magic_ok) = (0u64, 0u64, engine != "postgres");
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        count += 1;
        if engine == "postgres" && !magic_ok {
            let mut head = [0u8; 5];
            e.read_exact(&mut head).map_err(|e| e.to_string())?;
            if &head != b"PGDMP" {
                return Err("the dump does not start with the pg_dump marker".into());
            }
            magic_ok = true;
            bytes += 5;
        }
        bytes += std::io::copy(&mut e, &mut std::io::sink()).map_err(|e| e.to_string())?;
    }
    if count == 0 || !magic_ok {
        return Err("the archive is empty".into());
    }
    Ok(format!("{count} entries, {bytes} bytes"))
}

/// Download one object and check that it decrypts completely and has the right shape.
async fn verify_object(s3: &S3, tmp: &mut Tmp, o: &BackupObject, identity: &str) -> VerifyItem {
    let enc = tmp.file("verify.age");
    let res = async {
        s3.get_to_file(&o.key, &enc, o.size).await?;
        let signed = check_signed(s3, &o.key, &enc, identity).await?;
        let (e, id, kind, engine) = (
            enc.clone(),
            identity.to_owned(),
            o.kind.clone(),
            o.engine.clone(),
        );
        let detail = blocking(move || {
            let mut r = crypto::open_decrypted(&e, &id)?;
            if kind == "state" {
                check_state_tar(&mut r)
            } else {
                check_data_tar(&mut r, &engine)
            }
        })
        .await?;
        Ok::<_, String>(match signed {
            Signed::Checked => format!("{detail}, signed by this server"),
            Signed::NotChecked => format!("{detail} ({SIGNATURE_NOT_CHECKED})"),
        })
    }
    .await;
    let _ = std::fs::remove_file(&enc);
    match res {
        Ok(d) => VerifyItem {
            key: o.key.clone(),
            ok: true,
            detail: d,
        },
        Err(e) => VerifyItem {
            key: o.key.clone(),
            ok: false,
            detail: e,
        },
    }
}

/// Verify the newest backup of the server state and of each service's data.
pub async fn run_verify(
    state: &Arc<State>,
    identity: &str,
    progress: &Progress,
) -> Result<BackupVerifyResponse, String> {
    let cfg = load_config(&state.store).ok_or("backups are not set up yet")?;
    let s3 = s3_for(&cfg)?;
    let mut tmp = Tmp::new(state)?;
    let objects = list_objects(&cfg, &s3).await?;
    let mut newest: BTreeMap<String, BackupObject> = BTreeMap::new();
    for o in objects {
        newest.entry(format!("{}/{}", o.kind, o.app)).or_insert(o);
    }
    if newest.is_empty() {
        return Err("there are no backups yet: run `crabploy backup now`".into());
    }
    let mut items = Vec::new();
    for (_, o) in newest {
        progress.say(format!("checking {}", o.key));
        let it = verify_object(&s3, &mut tmp, &o, identity).await;
        progress.say(format!(
            "{}: {}",
            if it.ok { "ok" } else { "FAILED" },
            it.detail
        ));
        items.push(it);
    }
    Ok(BackupVerifyResponse {
        ok: items.iter().all(|i| i.ok),
        items,
    })
}

// ---------------------------------------------------------------------------------------------
// restore of one service

fn newest_for<'a>(objects: &'a [BackupObject], app: &str) -> Option<&'a BackupObject> {
    objects
        .iter()
        .filter(|o| o.kind == "data" && o.app == app)
        .max_by_key(|o| (o.at, o.key.clone()))
}

async fn download_plain(
    s3: &S3,
    tmp: &mut Tmp,
    key: &str,
    size: u64,
    identity: &str,
) -> Result<PathBuf, String> {
    let enc = tmp.file("restore.age");
    let plain = tmp.file("restore.tar");
    s3.get_to_file(key, &enc, size).await?;
    // nothing is decrypted, let alone restored, unless this server signed it
    check_signed(s3, key, &enc, identity).await?;
    let (e, p, id) = (enc.clone(), plain.clone(), identity.to_owned());
    blocking(move || crypto::decrypt_file(&e, &p, &id).map(|_| ())).await?;
    let _ = std::fs::remove_file(&enc);
    Ok(plain)
}

/// Put one service's data back from `key`.
async fn restore_service(state: &Arc<State>, row: &AppRow, plain: &Path) -> Result<String, String> {
    let spec = &row.spec;
    let b = spec
        .backup
        .as_ref()
        .ok_or("no backup is configured for this service")?;
    let dep = live_deploy(state, row)?;
    match b.engine.as_str() {
        "postgres" => {
            let t = pg_target(spec, &dep.env);
            pg_check(&t)?;
            let h = HelperSpec {
                name: helper_name(),
                image: dep.image.clone(),
                env: pg_env(&t),
                entrypoint: Some(vec![
                    "sh".into(),
                    "-c".into(),
                    // check the dump first, so a bad file never costs the database; then replace
                    // the database: end its sessions, drop it, create it again, load the dump
                    format!(
                        "set -e; pg_restore --list {DUMP_PATH} > /dev/null; \
                         psql -h \"$CRABPLOY_PGHOST\" -U \"$CRABPLOY_PGUSER\" -d postgres -v ON_ERROR_STOP=1 -qAt \
                           -c \"select pg_terminate_backend(pid) from pg_stat_activity where datname = '$CRABPLOY_PGDB' and pid <> pg_backend_pid()\" > /dev/null; \
                         dropdb --if-exists -h \"$CRABPLOY_PGHOST\" -U \"$CRABPLOY_PGUSER\" \"$CRABPLOY_PGDB\"; \
                         createdb -h \"$CRABPLOY_PGHOST\" -U \"$CRABPLOY_PGUSER\" -O \"$CRABPLOY_PGUSER\" \"$CRABPLOY_PGDB\"; \
                         pg_restore --no-owner --no-privileges -h \"$CRABPLOY_PGHOST\" -U \"$CRABPLOY_PGUSER\" -d \"$CRABPLOY_PGDB\" {DUMP_PATH}"
                    ),
                ]),
                cmd: None,
                binds: vec![],
                network: app_network_name(spec),
            };
            let st = state.clone();
            let p = plain.to_path_buf();
            with_helper(state, h, move |id| async move {
                // the archive holds the dump file under its own name; it lands in /tmp
                st.docker
                    .put_archive_file(&id, "/tmp", &p)
                    .await
                    .map_err(docker_msg)?;
                run_to_end(&st, &id, "pg_restore").await
            })
            .await?;
            Ok(format!("restored database {} on {}", t.db, t.host))
        }
        "volume" => {
            let vol = volume_for(&row.storage_key, spec, b.volume.as_deref())?;
            // the service must not write while its files are replaced
            let container = dep.container.clone();
            let was_running = match &container {
                Some(c) => state
                    .docker
                    .inspect(c, &app_network_name(spec))
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|i| i.running),
                None => false,
            };
            if was_running {
                if let Some(c) = &container {
                    let _ = state.docker.stop(c, 20).await;
                }
            }
            let h = HelperSpec {
                name: helper_name(),
                image: dep.image.clone(),
                env: BTreeMap::new(),
                entrypoint: None,
                cmd: None,
                binds: vec![format!("{vol}:{VOLUME_MOUNT}")],
                network: "none".into(),
            };
            let st = state.clone();
            let p = plain.to_path_buf();
            let res = with_helper(state, h, move |id| async move {
                st.docker
                    .put_archive_file(&id, "/", &p)
                    .await
                    .map_err(docker_msg)
            })
            .await;
            if was_running {
                if let Some(c) = &container {
                    let _ = state.docker.start(c).await;
                }
            }
            res?;
            Ok(format!("restored volume {vol}"))
        }
        other => Err(format!("backup engine {other:?} is not supported")),
    }
}

/// Redeploy a service from its stored live definition, unless its container already runs.
async fn bring_up(state: &Arc<State>, row: &AppRow) -> Result<String, String> {
    let dep = live_deploy(state, row)?;
    if let Some(c) = &dep.container {
        if state
            .docker
            .inspect(c, &app_network_name(&row.spec))
            .await
            .ok()
            .flatten()
            .is_some_and(|i| i.running)
        {
            return Ok("already running".into());
        }
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let input = DeployInput {
        spec: dep.spec.clone(),
        image_ref: dep.image.clone(),
        env: dep.env.clone(),
        sent_env: dep.sent_env.clone(),
        runtime_rev: dep.runtime_rev,
        build_rev: dep.build_rev,
        server_build_env: BTreeMap::new(),
        registry: None,
        pull: PullMode::IfMissing,
        build: None,
        cancel: None,
    };
    engine::run_deploy(state, input, &tx)
        .await
        .map(|_| "started".to_owned())
        .map_err(|e| format!("{} ({})", e.message, e.code))
}

#[allow(clippy::too_many_arguments)]
async fn restore_one(
    state: &Arc<State>,
    s3: &S3,
    tmp: &mut Tmp,
    objects: &[BackupObject],
    identity: &str,
    progress: &Progress,
    app: &str,
    key_override: Option<&str>,
) -> Result<(String, String), String> {
    let row = state
        .store
        .get_app(app)
        .map_err(|e| e.to_string())?
        .ok_or(format!("no app named {app}"))?;
    if row.spec.backup.is_none() {
        return Err(format!(
            "{app} has no [backup] section, so there is nothing to restore"
        ));
    }
    let object = match key_override {
        Some(k) => objects.iter().find(|o| o.key == k).ok_or(format!(
            "there is no backup {k} (`crabploy backup ls` lists them)"
        ))?,
        None => newest_for(objects, &row.storage_key)
            .ok_or(format!("there is no backup of {app} yet"))?,
    };
    let key = object.key.clone();
    progress.say(format!(
        "restoring {app} from {key} (made {})",
        crate::util::rfc3339(object.at)
    ));
    let plain = download_plain(s3, tmp, &key, object.size, identity).await?;
    let detail = restore_service(state, &row, &plain).await?;
    let _ = std::fs::remove_file(&plain);
    Ok((key, detail))
}

/// `crabploy restore`: one service, or the whole server (`all`).
pub async fn run_restore(
    state: &Arc<State>,
    req: &crabploy_types::RestoreRequest,
    progress: &Progress,
) -> Result<RestoreResponse, String> {
    let _guard = state.backup_lock.lock().await;
    let cfg = load_config(&state.store).ok_or("backups are not set up yet")?;
    let s3 = s3_for(&cfg)?;
    let mut tmp = Tmp::new(state)?;
    let objects = list_objects(&cfg, &s3).await?;
    let mut items: Vec<RestoreItem> = Vec::new();

    if req.all {
        // 1. every service that has data comes up first (databases), still empty
        let mut rows = state
            .store
            .list_apps()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|r| r.spec.preview.is_empty() && r.live_deploy.is_some())
            .collect::<Vec<_>>();
        rows.sort_by_key(|r| (r.spec.backup.is_none(), r.spec.name.clone()));
        let (with_data, without): (Vec<AppRow>, Vec<AppRow>) =
            rows.into_iter().partition(|r| r.spec.backup.is_some());
        for r in &with_data {
            progress.say(format!("starting {}", r.spec.name));
            if let Err(e) = bring_up(state, r).await {
                items.push(RestoreItem {
                    app: r.spec.name.clone(),
                    key: String::new(),
                    ok: false,
                    detail: format!("could not start: {e}"),
                });
            }
        }
        // 2. their data goes back
        for r in &with_data {
            let name = r.spec.name.clone();
            if items.iter().any(|i| i.app == name && !i.ok) {
                continue;
            }
            match restore_one(
                state,
                &s3,
                &mut tmp,
                &objects,
                &req.identity,
                progress,
                &name,
                None,
            )
            .await
            {
                Ok((key, detail)) => items.push(RestoreItem {
                    app: name,
                    key,
                    ok: true,
                    detail,
                }),
                Err(e) => items.push(RestoreItem {
                    app: name,
                    key: String::new(),
                    ok: false,
                    detail: e,
                }),
            }
        }
        // 3. then everything else: services marked `database` (a cache, a queue) first, then the
        // rest side by side, so one slow app never holds up the others. A service whose
        // dependency was not ready gets one more try.
        let mut retry = Vec::new();
        let (dbs, apps): (Vec<AppRow>, Vec<AppRow>) =
            without.into_iter().partition(|r| r.spec.kind == "database");
        for tier in [dbs, apps] {
            let mut set = tokio::task::JoinSet::new();
            for r in tier {
                progress.say(format!("starting {}", r.spec.name));
                let state = state.clone();
                set.spawn(async move {
                    let res = bring_up(&state, &r).await;
                    (r, res)
                });
            }
            while let Some(joined) = set.join_next().await {
                let (r, res) = joined.map_err(|e| format!("a start task failed: {e}"))?;
                match res {
                    Ok(d) => items.push(RestoreItem {
                        app: r.spec.name.clone(),
                        key: String::new(),
                        ok: true,
                        detail: d,
                    }),
                    Err(_) => retry.push(r),
                }
            }
        }
        for r in retry {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let (ok, detail) = match bring_up(state, &r).await {
                Ok(d) => (true, d),
                Err(e) => (
                    false,
                    format!(
                        "could not start: {e}. Images from a private registry need `crabploy deploy` from your machine, which supplies the registry login."
                    ),
                ),
            };
            items.push(RestoreItem {
                app: r.spec.name.clone(),
                key: String::new(),
                ok,
                detail,
            });
        }
    } else {
        let app = req
            .app
            .clone()
            .ok_or("name the app to restore, or use --all")?;
        match restore_one(
            state,
            &s3,
            &mut tmp,
            &objects,
            &req.identity,
            progress,
            &app,
            req.key.as_deref(),
        )
        .await
        {
            Ok((key, detail)) => items.push(RestoreItem {
                app,
                key,
                ok: true,
                detail,
            }),
            Err(e) => items.push(RestoreItem {
                app,
                key: String::new(),
                ok: false,
                detail: e,
            }),
        }
    }
    Ok(RestoreResponse {
        ok: items.iter().all(|i| i.ok),
        items,
    })
}

// ---------------------------------------------------------------------------------------------
// rebuilding a fresh server (`crabployd restore`, offline)

/// Prefixes under which state backups exist in `keys`, newest first within each.
pub fn state_prefixes(keys: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in keys {
        if let Some(i) = k.rfind("state/") {
            let rest = &k[i + 6..];
            if rest.ends_with(".tar.age") && !rest.contains('/') {
                let p = k[..i].to_owned();
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Unpack a decrypted state archive into `data_dir`. An existing database and certificates are
/// moved aside, not deleted. `server.toml` inside the archive is saved next to the data as
/// `restored-server.toml` for reference: the new server keeps its own config.
pub fn unpack_state(plain_tar: &Path, data_dir: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("{}: {e}", data_dir.display()))?;
    let mut notes = Vec::new();
    let aside = data_dir.join(format!("before-restore-{}", backup_stamp(now_secs())));
    for name in [
        "crabploy.db",
        "crabploy.db-wal",
        "crabploy.db-shm",
        "master.key",
        "certs",
        "acme",
    ] {
        let p = data_dir.join(name);
        if p.exists() {
            std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
            std::fs::rename(&p, aside.join(name)).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    if aside.exists() {
        notes.push(format!(
            "the previous state of this server was moved to {}",
            aside.display()
        ));
    }
    let f = std::fs::File::open(plain_tar).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(f);
    // A backup only ever holds files and folders. Anything else (a symlink, a hard link, a
    // device) is refused: the archive may come from a bucket someone else could write to, and
    // a link would let it reach files outside the data directory (`restore` runs as root).
    ar.set_preserve_permissions(false);
    let mut unpacked = Vec::new();
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        let path = e.path().map_err(|e| e.to_string())?.into_owned();
        let kind = e.header().entry_type();
        // a GNU sparse entry is a file with holes (older backups made them on Linux)
        if !(kind.is_file() || kind.is_gnu_sparse() || kind.is_dir()) {
            return Err(format!(
                "the archive has an entry that is not a file or a folder: {}",
                path.display()
            ));
        }
        if path == Path::new("server.toml") || path == Path::new("server.env") {
            // read it ourselves and write a fresh file: never `unpack` to a path outside the
            // checks of `unpack_in`. Both are kept for reference: the new server keeps its own.
            let mut text = Vec::new();
            e.read_to_end(&mut text).map_err(|e| e.to_string())?;
            let dest = data_dir.join(format!("restored-{}", path.display()));
            let _ = std::fs::remove_file(&dest);
            write_private(&dest, &text)?;
            unpacked.push(dest);
            continue;
        }
        // unpack_in refuses paths that would leave data_dir
        let ok = e.unpack_in(data_dir).map_err(|e| e.to_string())?;
        if !ok {
            return Err(format!(
                "the archive has an unsafe path: {}",
                path.display()
            ));
        }
        unpacked.push(data_dir.join(&path));
    }
    let db = data_dir.join("crabploy.db");
    if !std::fs::symlink_metadata(&db).is_ok_and(|m| m.is_file()) {
        return Err("the archive did not contain a database".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let private = std::fs::Permissions::from_mode(0o600);
        let _ = std::fs::set_permissions(&db, private.clone());
        let key = data_dir.join("master.key");
        if std::fs::symlink_metadata(&key).is_ok_and(|m| m.is_file()) {
            let _ = std::fs::set_permissions(&key, private);
        }
        let _ = std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700));
        // `crabployd restore` runs as root but the daemon runs as the owner of the data
        // directory: hand it what was restored (a no-op when they are the same, and an error
        // that is ignored when we are not root). lchown never follows a link.
        if let Ok(m) = std::fs::metadata(data_dir) {
            for p in &unpacked {
                let _ = std::os::unix::fs::lchown(p, Some(m.uid()), Some(m.gid()));
            }
        }
    }
    // the database must open and pass its own check
    let store =
        Store::open(&db).map_err(|e| format!("the restored database does not open: {e}"))?;
    store
        .integrity_check()
        .map_err(|e| format!("the restored database is damaged: {e}"))?;
    notes.push(format!("restored {}", db.display()));
    Ok(notes)
}

pub struct FreshRestore {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: Option<String>,
    pub access_key: String,
    pub secret_key: String,
    pub path_style: bool,
    pub identity_text: String,
    pub key: Option<String>,
    pub data_dir: PathBuf,
    /// Ask before restoring, showing which backup it is (only when stdin is a terminal).
    pub confirm: bool,
}

/// `crabployd restore`: fetch a state backup, decrypt it and unpack it into the data directory.
pub async fn restore_fresh(r: FreshRestore) -> Result<Vec<String>, String> {
    // credentials and recipients are placeholders here: only reading is needed
    let cfg = BackupConfig {
        endpoint: r.endpoint.clone(),
        region: r.region.clone(),
        bucket: r.bucket.clone(),
        prefix: r.prefix.clone().unwrap_or_default(),
        access_key: r.access_key.clone(),
        secret_key: r.secret_key.clone(),
        recipients: vec![],
        path_style: r.path_style,
        interval_hours: 24,
        keep_daily: 7,
        keep_weekly: 4,
    };
    let s3 = s3_for(&cfg)?;
    let mut notes = Vec::new();
    let all = s3.list("").await?;
    let keys: Vec<String> = all.iter().map(|(k, _)| k.clone()).collect();
    let (prefix, key) =
        match (&r.key, &r.prefix) {
            (Some(k), _) => (String::new(), k.clone()),
            (None, Some(p)) => {
                let p = if p.is_empty() || p.ends_with('/') {
                    p.clone()
                } else {
                    format!("{p}/")
                };
                let best = all
                    .iter()
                    .filter_map(|(k, size)| parse_backup_key(&p, k, *size))
                    .filter(|o| o.kind == "state")
                    .max_by_key(|o| (o.at, o.key.clone()))
                    .ok_or_else(|| format!("no state backup under the prefix {p:?}"))?;
                (p, best.key)
            }
            (None, None) => {
                let prefixes = state_prefixes(&keys);
                match prefixes.as_slice() {
                    [] => return Err("the bucket has no crabploy state backup".into()),
                    [p] => {
                        let best = all
                            .iter()
                            .filter_map(|(k, size)| parse_backup_key(p, k, *size))
                            .filter(|o| o.kind == "state")
                            .max_by_key(|o| (o.at, o.key.clone()))
                            .ok_or("no state backup found")?;
                        (p.clone(), best.key)
                    }
                    many => {
                        return Err(format!(
                        "the bucket holds backups from several servers; pick one with --prefix: {}",
                        many.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>().join(", ")
                    ))
                    }
                }
            }
        };
    let _ = prefix;
    let size = all
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, n)| *n)
        .ok_or_else(|| format!("the bucket has no object {key}"))?;
    // say which backup this is and when it was made: anyone who can write to the bucket and
    // knows the public recipient can make a valid backup, so the person restoring should
    // recognise the one they get
    let made = key
        .rsplit('/')
        .next()
        .and_then(|f| f.strip_suffix(".tar.age"))
        .and_then(crabploy_types::parse_backup_stamp)
        .map(crate::util::rfc3339)
        .unwrap_or_else(|| "at an unknown time".into());
    let what = format!("{key} (made {made}, {size} bytes)");
    if r.confirm && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprint!("Restore {what} into {}? [y/N] ", r.data_dir.display());
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            return Err("cancelled: nothing was changed".into());
        }
    }
    notes.push(format!("using {what}"));
    std::fs::create_dir_all(&r.data_dir).map_err(|e| e.to_string())?;
    let tmp_dir = r.data_dir.join("backup-tmp");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let enc = tmp_dir.join(format!("crabploy-bk-{}-fresh.age", random_hex(4)));
    let plain = tmp_dir.join(format!("crabploy-bk-{}-fresh.tar", random_hex(4)));
    let result = async {
        s3.get_to_file(&key, &enc, size).await?;
        if let Signed::NotChecked = check_signed(&s3, &key, &enc, &r.identity_text).await? {
            notes.push(SIGNATURE_NOT_CHECKED.to_owned());
        }
        let (e, p, id) = (enc.clone(), plain.clone(), r.identity_text.clone());
        blocking(move || crypto::decrypt_file(&e, &p, &id).map(|_| ())).await?;
        let (p, d) = (plain.clone(), r.data_dir.clone());
        blocking(move || unpack_state(&p, &d)).await
    }
    .await;
    let _ = std::fs::remove_file(&enc);
    let _ = std::fs::remove_file(&plain);
    let _ = std::fs::remove_dir(&tmp_dir);
    notes.extend(result?);
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_leftovers_of_a_killed_backup_are_removed_at_startup() {
        let data = std::env::temp_dir().join(format!("crabploy-bktmp-{}", random_hex(4)));
        let tmp = data.join("backup-tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("crabploy-bk-1234-state.db"), "SQLite format 3").unwrap();
        std::fs::write(tmp.join("crabploy-bk-5678-shop.tar"), "PGDMP").unwrap();
        std::fs::write(data.join("crabploy.db"), "the live database").unwrap();
        clean_on_start(&data);
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        assert!(
            data.join("crabploy.db").exists(),
            "only backup-tmp is emptied"
        );
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn prefixes_are_found_from_state_keys() {
        let keys = vec![
            "crabploy/a/state/20261218T030000Z.tar.age".to_owned(),
            "crabploy/a/data/shop/20261218T030000Z.postgres.tar.age".to_owned(),
            "crabploy/b/state/20261218T030000Z.tar.age".to_owned(),
            "crabploy/a/state/20261217T030000Z.tar.age".to_owned(),
            "state/20261218T030000Z.tar.age".to_owned(),
        ];
        assert_eq!(
            state_prefixes(&keys),
            vec!["crabploy/a/", "crabploy/b/", ""]
        );
    }

    #[test]
    fn next_due_is_an_interval_after_the_last_run() {
        let cfg: BackupConfig = serde_json::from_str(
            r#"{"endpoint":"http://x:9000","bucket":"b","access_key":"a","secret_key":"s","recipients":["age1x"]}"#,
        )
        .unwrap();
        assert_eq!(next_due(&cfg, Some(1000), 5000), 1000 + 24 * 3600);
        assert_eq!(next_due(&cfg, None, 5000), 5060);
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("crabploy-bkunit-{tag}-{}", random_hex(4)));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_state_tar_unpacks_back_into_a_working_database_and_moves_the_old_one_aside() {
        let dir = tmpdir("state");
        let data = dir.join("data");
        std::fs::create_dir_all(data.join("certs")).unwrap();
        std::fs::write(data.join("certs/a.example.com.pem"), "CERT").unwrap();
        // a real database with one row
        let store = Store::open(&data.join("crabploy.db")).unwrap();
        store.meta_set("marker", "kept").unwrap();
        // a server env and a deploy environment, sealed with this server's master key
        store
            .env_change(
                "shop",
                &[(
                    "API_URL".into(),
                    "https://api.example.com".into(),
                    crabploy_types::EnvScope::Runtime,
                    crabploy_types::EnvTarget::Preview,
                )],
                &[],
                "carlo",
                1,
            )
            .unwrap();
        let snap = dir.join("snap.db");
        store.snapshot_to(&snap).unwrap();
        let plain = dir.join("state.tar");
        let mut f = std::fs::File::create(&plain).unwrap();
        write_state_tar(
            &mut f,
            &snap,
            &data,
            "host = \"old.example.com\"\n",
            Some("GITHUB_CLIENT_ID=old\nGITHUB_CLIENT_SECRET=s\n"),
            &store.master_key_text(),
        )
        .unwrap();
        drop(f);

        // the target already holds a different state: it is moved aside, not destroyed
        let target = dir.join("fresh");
        std::fs::create_dir_all(&target).unwrap();
        let old = Store::open(&target.join("crabploy.db")).unwrap();
        old.meta_set("marker", "fresh-install").unwrap();
        drop(old);
        let notes = unpack_state(&plain, &target).unwrap();
        assert!(notes.iter().any(|n| n.contains("moved to")), "{notes:?}");
        let restored = Store::open(&target.join("crabploy.db")).unwrap();
        assert_eq!(
            restored.meta_get("marker").unwrap().as_deref(),
            Some("kept")
        );
        // the fresh server had made its own master key; the archive's replaced it, so the
        // restored values still open
        assert_eq!(
            restored
                .env_get("shop", "API_URL", crabploy_types::EnvTarget::Preview)
                .unwrap()
                .map(|(_, v)| v)
                .as_deref(),
            Some("https://api.example.com"),
            "server envs survive a restore on a fresh server"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("certs/a.example.com.pem")).unwrap(),
            "CERT"
        );
        // the archive's server.toml is kept for reference and never replaces the live one
        assert!(std::fs::read_to_string(target.join("restored-server.toml"))
            .unwrap()
            .contains("old.example.com"));
        assert!(!target.join("server.toml").exists());
        // and so is server.env, with the sign-in clients: a reference, never live
        assert!(std::fs::read_to_string(target.join("restored-server.env"))
            .unwrap()
            .contains("GITHUB_CLIENT_ID=old"));
        assert!(!target.join("server.env").exists());
        let aside: Vec<_> = std::fs::read_dir(&target)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("before-restore-")
            })
            .collect();
        assert_eq!(aside.len(), 1);
        let moved = Store::open(&aside[0].path().join("crabploy.db")).unwrap();
        assert_eq!(
            moved.meta_get("marker").unwrap().as_deref(),
            Some("fresh-install")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_archive_that_tries_to_leave_the_data_directory_is_refused() {
        let dir = tmpdir("evil");
        let plain = dir.join("evil.tar");
        // a tar entry named ../escape, which the tar writer API refuses to create, so write the
        // header bytes directly
        let mut h = tar::Header::new_gnu();
        let name = b"../escape";
        h.as_old_mut().name[..name.len()].copy_from_slice(name);
        h.set_size(4);
        h.set_mode(0o644);
        h.set_cksum();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(h.as_bytes());
        bytes.extend_from_slice(b"evil");
        bytes.extend_from_slice(&[0u8; 508]);
        bytes.extend_from_slice(&[0u8; 1024]);
        std::fs::write(&plain, bytes).unwrap();
        let target = dir.join("data");
        let err = unpack_state(&plain, &target).unwrap_err();
        assert!(
            err.contains("unsafe path") || err.contains("database"),
            "{err}"
        );
        assert!(!dir.join("escape").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A forged archive from a bucket someone else can write to: links that point outside the
    /// data directory (a hard link named server.toml, a symlink in certs/) are refused, so a
    /// restore run as root never links to, or chmods, a file of the host.
    #[test]
    fn an_archive_with_links_out_of_the_data_directory_is_refused() {
        let dir = tmpdir("links");
        let victim = dir.join("victim");
        std::fs::write(&victim, "host file").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        for (name, kind) in [
            ("server.toml", tar::EntryType::Link),
            ("certs/evil.pem", tar::EntryType::Symlink),
            ("master.key", tar::EntryType::Symlink),
        ] {
            let plain = dir.join("forged.tar");
            let mut b = tar::Builder::new(std::fs::File::create(&plain).unwrap());
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_size(0);
            h.set_mode(0o644);
            b.append_link(&mut h, name, &victim).unwrap();
            b.finish().unwrap();
            drop(b);
            let target = dir.join(format!("data-{}", random_hex(2)));
            let err = unpack_state(&plain, &target).unwrap_err();
            assert!(err.contains("not a file or a folder"), "{name}: {err}");
            for p in [
                target.join("restored-server.toml"),
                target.join("certs/evil.pem"),
                target.join("master.key"),
            ] {
                assert!(
                    std::fs::symlink_metadata(&p).is_err(),
                    "{} was made",
                    p.display()
                );
            }
        }
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "host file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let m = std::fs::metadata(&victim).unwrap();
            assert_eq!(m.permissions().mode() & 0o777, 0o644);
            assert_eq!(m.nlink(), 1, "the host file got a hard link");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postgres_targets_default_from_the_service_env_and_refuse_unsafe_names() {
        let spec: AppSpec = serde_json::from_str(
            r#"{"name":"shop-db","image":"postgres","group":"shop","service":"db",
                "backup":{"engine":"postgres"}}"#,
        )
        .unwrap();
        let env: BTreeMap<String, String> = [
            ("POSTGRES_USER".to_owned(), "app".to_owned()),
            ("POSTGRES_DB".to_owned(), "shop".to_owned()),
            ("POSTGRES_PASSWORD".to_owned(), "pw".to_owned()),
        ]
        .into();
        let t = pg_target(&spec, &env);
        assert_eq!(
            (t.host.as_str(), t.user.as_str(), t.db.as_str()),
            ("db", "app", "shop")
        );
        assert!(pg_check(&t).is_ok());
        // explicit settings win; with nothing at all the user is postgres and the db its name
        let mut s2 = spec.clone();
        s2.backup.as_mut().unwrap().database = Some("other".into());
        assert_eq!(pg_target(&s2, &env).db, "other");
        let t = pg_target(&spec, &BTreeMap::new());
        assert_eq!((t.user.as_str(), t.db.as_str()), ("postgres", "postgres"));
        let bad = PgTarget {
            host: "db".into(),
            user: "a".into(),
            db: "x'; drop".into(),
            password: String::new(),
        };
        assert!(pg_check(&bad).is_err());
    }

    #[test]
    fn the_volume_to_back_up_is_the_named_one_or_the_first() {
        let spec: AppSpec = serde_json::from_str(
            r#"{"name":"files","image":"x","strategy":"recreate",
                "volumes":["uploads:/srv/uploads","cache:/srv/cache:ro"]}"#,
        )
        .unwrap();
        assert_eq!(
            volume_for("files", &spec, None).unwrap(),
            "crabploy_files_uploads"
        );
        assert_eq!(
            volume_for("files", &spec, Some("cache")).unwrap(),
            "crabploy_files_cache"
        );
        assert!(volume_for("files", &spec, Some("nope")).is_err());
        let none: AppSpec = serde_json::from_str(r#"{"name":"f","image":"x"}"#).unwrap();
        assert!(volume_for("f", &none, None).is_err());
    }
}
