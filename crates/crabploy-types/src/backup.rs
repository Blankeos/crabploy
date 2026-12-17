//! Backup types shared by the CLI and the daemon (ADR 0026): the per-service `backup` setting,
//! the storage settings, the object naming, and the API request and response shapes.

use serde::{Deserialize, Serialize};

/// What a service's `backup` table can name.
pub const BACKUP_ENGINES: [&str; 2] = ["postgres", "volume"];

/// `[services.<name>.backup]`: how one service's data is backed up.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BackupSpec {
    /// `postgres` (a `pg_dump`) or `volume` (a tar of one named volume; crash-consistent only).
    pub engine: String,
    /// Postgres: the database to dump. Default: the service's `POSTGRES_DB`, else its user name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// Postgres: the role to connect as. Default: the service's `POSTGRES_USER`, else `postgres`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Volume: which declared volume (the name before the colon). Default: the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<String>,
}

fn simple_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl BackupSpec {
    pub fn validate(&self) -> Result<(), String> {
        if !BACKUP_ENGINES.contains(&self.engine.as_str()) {
            return Err(format!(
                "backup engine {:?} is not supported: use one of {}",
                self.engine,
                BACKUP_ENGINES.join(", ")
            ));
        }
        for (what, v) in [
            ("database", &self.database),
            ("user", &self.user),
            ("volume", &self.volume),
        ] {
            if let Some(v) = v {
                if !simple_ident(v) {
                    return Err(format!(
                        "backup {what} {v:?}: use letters, digits, - _ . (at most 63)"
                    ));
                }
            }
        }
        if self.engine == "volume" && (self.database.is_some() || self.user.is_some()) {
            return Err(
                "backup engine \"volume\" takes only `volume`, not database or user".into(),
            );
        }
        if self.engine == "postgres" && self.volume.is_some() {
            return Err(
                "backup engine \"postgres\" takes `database` and `user`, not volume".into(),
            );
        }
        Ok(())
    }

    /// Extension of the backup object for this engine, before `.age`.
    pub fn extension(&self) -> &'static str {
        match self.engine.as_str() {
            "postgres" => "postgres.tar",
            _ => "volume.tar",
        }
    }
}

pub const DEFAULT_KEEP_DAILY: u32 = 7;
pub const DEFAULT_KEEP_WEEKLY: u32 = 4;
pub const DEFAULT_INTERVAL_HOURS: u64 = 24;

fn d_region() -> String {
    "auto".into()
}
fn d_true() -> bool {
    true
}
fn d_interval() -> u64 {
    DEFAULT_INTERVAL_HOURS
}
fn d_daily() -> u32 {
    DEFAULT_KEEP_DAILY
}
fn d_weekly() -> u32 {
    DEFAULT_KEEP_WEEKLY
}

/// Where backups go and when. Set once with `crabploy backup init`; kept by the daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BackupConfig {
    /// S3 endpoint, `https://<account>.r2.cloudflarestorage.com` for R2 or `http://host:9000`.
    pub endpoint: String,
    #[serde(default = "d_region")]
    pub region: String,
    pub bucket: String,
    /// Key prefix, without a leading slash; a trailing slash is added. Empty is allowed.
    #[serde(default)]
    pub prefix: String,
    pub access_key: String,
    pub secret_key: String,
    /// age recipients (`age1...`). The server can encrypt with these and cannot decrypt.
    pub recipients: Vec<String>,
    /// Path-style addressing (`endpoint/bucket/key`), which R2 and MinIO accept.
    #[serde(default = "d_true")]
    pub path_style: bool,
    /// A backup run starts this many hours after the previous one finished (default 24).
    #[serde(default = "d_interval")]
    pub interval_hours: u64,
    #[serde(default = "d_daily")]
    pub keep_daily: u32,
    #[serde(default = "d_weekly")]
    pub keep_weekly: u32,
}

impl BackupConfig {
    pub fn validate(&self) -> Result<(), String> {
        let ep = self.endpoint.trim();
        if !(ep.starts_with("https://") || ep.starts_with("http://")) || ep.len() < 10 {
            return Err("endpoint must be a URL starting with https:// (or http:// for a local test server)".into());
        }
        if self.bucket.is_empty()
            || self.bucket.len() > 63
            || !self
                .bucket
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.'))
        {
            return Err("bucket: use 1 to 63 lowercase letters, digits, - or .".into());
        }
        if self.access_key.is_empty() || self.secret_key.is_empty() {
            return Err("access_key and secret_key are required".into());
        }
        if self.recipients.is_empty() {
            return Err("at least one age recipient is required (`crabploy backup init` creates the key pair on your machine)".into());
        }
        for r in &self.recipients {
            if !r.starts_with("age1") || r.len() < 20 || r.contains(char::is_whitespace) {
                return Err(format!(
                    "{r:?} is not an age recipient (it starts with age1)"
                ));
            }
        }
        if self.interval_hours == 0 || self.interval_hours > 24 * 31 {
            return Err("interval_hours must be 1 to 744".into());
        }
        if self.keep_daily == 0 {
            return Err("keep_daily must be at least 1".into());
        }
        if self.prefix.starts_with('/') || self.prefix.contains("..") || self.prefix.contains("//")
        {
            return Err("prefix must be a relative path like crabploy/main".into());
        }
        Ok(())
    }

    /// The prefix with exactly one trailing slash, or empty.
    pub fn norm_prefix(&self) -> String {
        let p = self.prefix.trim_matches('/');
        if p.is_empty() {
            String::new()
        } else {
            format!("{p}/")
        }
    }

    /// The same settings without the secret, for showing.
    pub fn redacted(&self) -> BackupConfig {
        let mut c = self.clone();
        let k = &self.secret_key;
        c.secret_key = if k.len() > 4 {
            format!("{}…", &k[..2])
        } else {
            "…".into()
        };
        c
    }
}

/// One stored backup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupObject {
    /// The full object key.
    pub key: String,
    /// `state` or `data`.
    pub kind: String,
    /// The app (`data` only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app: String,
    /// The engine (`data` only): `postgres` or `volume`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub engine: String,
    pub size: u64,
    /// Unix seconds, from the timestamp in the key.
    pub at: i64,
}

/// What `GET /v1/backups` answers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupList {
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<BackupConfig>,
    pub objects: Vec<BackupObject>,
    /// Unix seconds of the last run that finished without a failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<i64>,
    /// What went wrong in the last run, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Unix seconds when the next scheduled run is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_at: Option<i64>,
    /// The public key that signs this server's backups (`cbsig1...`). It belongs in the
    /// identity file, on a `# crabploy backup signer:` line, so restores accept only backups
    /// this server made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
}

/// `POST /v1/backups/run`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct BackupRunRequest {
    /// `all` (default), `state` or `data`.
    #[serde(default)]
    pub scope: String,
    /// Only this app's data (a service app name or a group).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupRunResponse {
    pub ok: bool,
    pub made: Vec<BackupObject>,
    /// One line per thing that failed.
    pub failures: Vec<String>,
    /// How many old objects retention deleted.
    pub pruned: usize,
}

/// `POST /v1/backups/verify`: the identity is held in memory for this request only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupVerifyRequest {
    pub identity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyItem {
    pub key: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupVerifyResponse {
    pub ok: bool,
    pub items: Vec<VerifyItem>,
}

/// `POST /v1/restore`: restore data from backups. The identity is held in memory for the length
/// of the job only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreRequest {
    pub identity: String,
    /// One service's app name, or empty with `all` for every service that has a backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Rebuild a fresh server: start every service from its stored definition (databases first),
    /// restore each one's data, then start the rest.
    #[serde(default)]
    pub all: bool,
    /// A specific object key (as listed by `crabploy backup ls`); default the newest. Only with `app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreItem {
    pub app: String,
    /// The backup that was used, or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreResponse {
    pub ok: bool,
    pub items: Vec<RestoreItem>,
}

/// Long operations (a backup run, a verify, a restore) run as a job: the request returns at once
/// and the client polls `GET /v1/jobs/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobStarted {
    pub job: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobStatus {
    pub id: String,
    /// `backup`, `verify` or `restore`.
    pub kind: String,
    pub running: bool,
    /// Progress lines so far.
    pub progress: Vec<String>,
    /// Set when the job has finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupRunResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<BackupVerifyResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<RestoreResponse>,
}

/// `YYYYMMDDTHHMMSSZ`, sortable and free of characters that need escaping in an object key.
pub fn backup_stamp(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}{mo:02}{d:02}T{h:02}{m:02}{s:02}Z")
}

/// The inverse of [`backup_stamp`].
pub fn parse_backup_stamp(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 16 || b[8] != b'T' || b[15] != b'Z' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(4..6)?, n(6..8)?);
    let (h, mi, se) = (n(9..11)?, n(11..13)?, n(13..15)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    (if mo <= 2 { y + 1 } else { y }, mo, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `<prefix>state/<stamp>.tar.age`.
pub fn state_key(prefix: &str, at: i64) -> String {
    format!("{prefix}state/{}.tar.age", backup_stamp(at))
}

/// `<prefix>data/<app>/<stamp>.<ext>.age`, where `ext` comes from the engine.
pub fn data_key(prefix: &str, app: &str, ext: &str, at: i64) -> String {
    format!("{prefix}data/{app}/{}.{ext}.age", backup_stamp(at))
}

/// Read a backup object back out of its key (relative to `prefix`). `size` is passed through.
pub fn parse_backup_key(prefix: &str, key: &str, size: u64) -> Option<BackupObject> {
    let rest = key.strip_prefix(prefix)?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["state", file] => {
            let stamp = file.strip_suffix(".tar.age")?;
            Some(BackupObject {
                key: key.to_owned(),
                kind: "state".into(),
                app: String::new(),
                engine: String::new(),
                size,
                at: parse_backup_stamp(stamp)?,
            })
        }
        ["data", app, file] => {
            let base = file.strip_suffix(".age")?;
            let (stamp, ext) = base.split_once('.')?;
            let engine = match ext {
                "postgres.tar" => "postgres",
                "volume.tar" => "volume",
                _ => return None,
            };
            Some(BackupObject {
                key: key.to_owned(),
                kind: "data".into(),
                app: (*app).to_owned(),
                engine: engine.into(),
                size,
                at: parse_backup_stamp(stamp)?,
            })
        }
        _ => None,
    }
}

/// Which of `objects` (all of one kind and one app) retention deletes: it keeps the newest
/// `keep_daily` days (the newest object of each UTC day) and the newest `keep_weekly` weeks (the
/// newest object of each ISO week) and deletes the rest. The newest object is never deleted.
pub fn retention_deletes(
    objects: &[BackupObject],
    keep_daily: u32,
    keep_weekly: u32,
) -> Vec<BackupObject> {
    let mut sorted: Vec<&BackupObject> = objects.iter().collect();
    sorted.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.key.cmp(&a.key)));
    let mut keep = std::collections::BTreeSet::new();
    let (mut days, mut weeks) = (Vec::<i64>::new(), Vec::<i64>::new());
    for o in &sorted {
        let day = o.at.div_euclid(86_400);
        // 1970-01-01 was a Thursday, so shifting by 3 days makes the week start on Monday
        let week = (day + 3).div_euclid(7);
        if !days.contains(&day) && (days.len() as u32) < keep_daily {
            days.push(day);
            keep.insert(&o.key);
        }
        if !weeks.contains(&week) && (weeks.len() as u32) < keep_weekly {
            weeks.push(week);
            keep.insert(&o.key);
        }
    }
    if let Some(first) = sorted.first() {
        keep.insert(&first.key);
    }
    sorted
        .into_iter()
        .filter(|o| !keep.contains(&o.key))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(at: i64) -> BackupObject {
        BackupObject {
            key: format!("p/state/{}.tar.age", backup_stamp(at)),
            kind: "state".into(),
            app: String::new(),
            engine: String::new(),
            size: 1,
            at,
        }
    }

    #[test]
    fn stamps_roundtrip_and_sort() {
        for t in [0, 951_782_400, 1_798_000_000, 1_798_000_001] {
            assert_eq!(parse_backup_stamp(&backup_stamp(t)), Some(t));
        }
        assert_eq!(backup_stamp(1_798_000_000), "20261223T042640Z");
        assert!(backup_stamp(1_000) < backup_stamp(2_000_000_000));
        for bad in [
            "",
            "20261223",
            "20261223T042640",
            "2026-12-23T04:26:40Z",
            "20261323T042640Z",
        ] {
            assert_eq!(parse_backup_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn keys_roundtrip() {
        let k = state_key("crabploy/main/", 1_798_000_000);
        assert_eq!(k, "crabploy/main/state/20261223T042640Z.tar.age");
        let o = parse_backup_key("crabploy/main/", &k, 9).unwrap();
        assert_eq!((o.kind.as_str(), o.at, o.size), ("state", 1_798_000_000, 9));
        let k = data_key("", "shop-db", "postgres.tar", 1_798_000_000);
        let o = parse_backup_key("", &k, 1).unwrap();
        assert_eq!((o.app.as_str(), o.engine.as_str()), ("shop-db", "postgres"));
        assert!(parse_backup_key("", "data/x/readme.txt", 1).is_none());
        assert!(parse_backup_key("other/", &k, 1).is_none());
    }

    #[test]
    fn retention_keeps_recent_days_and_weeks_and_never_the_newest() {
        let day = 86_400;
        // 40 daily backups, two per day for the newest ten days
        let mut all = Vec::new();
        for i in 0..40 {
            all.push(obj(1_798_000_000 - i * day));
        }
        for i in 0..10 {
            all.push(obj(1_798_000_000 - i * day - 3600));
        }
        let del = retention_deletes(&all, 7, 4);
        let kept: Vec<_> = all
            .iter()
            .filter(|o| !del.iter().any(|d| d.key == o.key))
            .collect();
        // 7 daily + up to 4 weekly (the newest of each of the last 4 weeks overlaps the daily ones)
        assert!(kept.len() >= 7 && kept.len() <= 11, "{}", kept.len());
        assert!(kept.iter().any(|o| o.at == 1_798_000_000), "newest kept");
        // within a kept day only the newest of that day survives
        let newest_day = 1_798_000_000i64.div_euclid(day);
        assert_eq!(
            kept.iter()
                .filter(|o| o.at.div_euclid(day) == newest_day)
                .count(),
            1
        );
        // fewer backups than the limits: nothing is deleted
        assert!(retention_deletes(&all[..3], 7, 4).is_empty());
        assert!(retention_deletes(&[], 7, 4).is_empty());
        // keep_daily = 1, keep_weekly = 0 still keeps the newest
        let del = retention_deletes(&all, 1, 0);
        assert_eq!(all.len() - del.len(), 1);
    }

    #[test]
    fn spec_and_config_validation() {
        let pg = BackupSpec {
            engine: "postgres".into(),
            database: Some("app".into()),
            user: None,
            volume: None,
        };
        assert!(pg.validate().is_ok());
        assert_eq!(pg.extension(), "postgres.tar");
        let mut bad = pg.clone();
        bad.engine = "mysql".into();
        assert!(bad.validate().unwrap_err().contains("not supported"));
        bad = pg.clone();
        bad.volume = Some("data".into());
        assert!(bad.validate().is_err());
        bad = pg.clone();
        bad.database = Some("a;drop".into());
        assert!(bad.validate().is_err());

        let cfg = BackupConfig {
            endpoint: "https://x.r2.cloudflarestorage.com".into(),
            region: "auto".into(),
            bucket: "my-backups".into(),
            prefix: "crabploy/main".into(),
            access_key: "AK".into(),
            secret_key: "SECRETSECRET".into(),
            recipients: vec![
                "age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq".into(),
            ],
            path_style: true,
            interval_hours: 24,
            keep_daily: 7,
            keep_weekly: 4,
        };
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.norm_prefix(), "crabploy/main/");
        assert!(!cfg.redacted().secret_key.contains("SECRETSECRET"));
        let mut c = cfg.clone();
        c.recipients.clear();
        assert!(c.validate().is_err());
        c = cfg.clone();
        c.endpoint = "ftp://x".into();
        assert!(c.validate().is_err());
        c = cfg.clone();
        c.prefix = "../x".into();
        assert!(c.validate().is_err());
    }
}
