//! Embedded SQLite store: apps and deploys (spec 1.6, task S1.1).
//!
//! One connection behind a mutex. Queries are tiny, so we call it straight from async code.
//! The file holds secrets (stored env for rollbacks), so it is created with mode 0600.
//! There is no separate `routes` table: the live route of an app is derived from its live
//! deploy (container + upstream), which keeps one source of truth for "what is running".

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use crabploy_types::{app_row_id, preview_name, root_name, service_app_name, AppSpec, RouteClaim};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::util::now_secs;

/// Deploys kept per app (spec 1.1).
pub const KEEP_DEPLOYS: usize = 5;

#[derive(Debug)]
pub enum StoreError {
    /// Another app already serves this domain.
    DomainTaken {
        domain: String,
        app: String,
    },
    Db(rusqlite::Error),
    Corrupt(String),
    /// Accounts without an email (ADR 0038): the store is not migrated until each has one.
    AccountsWithoutEmail(Vec<String>),
    /// Another app already uses this display name (ADR 0045: a rename hit an existing app).
    NameTaken {
        name: String,
        app: String,
    },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::DomainTaken { domain, app } => {
                write!(f, "domain {domain} is already used by app {app}")
            }
            StoreError::NameTaken { name, app } => {
                write!(f, "app name {name} is already used by {app}")
            }
            StoreError::Db(e) => write!(f, "store error: {e}"),
            StoreError::Corrupt(m) => write!(f, "store error: {m}"),
            StoreError::AccountsWithoutEmail(names) => {
                let first = names.first().map(String::as_str).unwrap_or("<name>");
                write!(
                    f,
                    "every account needs an email now, and {} {} none: {}. Nothing was changed. \
                     Give each one an email, then start crabployd (or upgrade) again: \
                     `crabploy user email {first} you@example.com` from your laptop with the version \
                     you have now, or `sudo crabployd user email {first} you@example.com` on this \
                     server with this one.",
                    names.len(),
                    if names.len() == 1 { "account has" } else { "accounts have" },
                    names.join(", ")
                )
            }
        }
    }
}
impl std::error::Error for StoreError {}
impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Db(e)
    }
}

type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRow {
    pub spec: AppSpec,
    /// The stable id of this app row (service), independent of its display name (ADR 0045).
    pub id: String,
    /// The name its volumes and backups were made under; never changes on a rename.
    pub storage_key: String,
    pub kind: String,
    pub live_deploy: Option<String>,
    pub created_at: i64,
    /// When a preview is deleted (unix seconds). `None` for anything that is not a preview, and
    /// for a preview whose first deploy has not finished recording one.
    pub expires_at: Option<i64>,
}

impl AppRow {
    /// When this is a preview: the moment it expires. A preview with no recorded expiry (its
    /// deploy never got as far as recording one) expires the default lifetime after it was
    /// created, so nothing can be left behind forever.
    pub fn preview_expiry(&self) -> Option<i64> {
        if self.spec.preview.is_empty() {
            return None;
        }
        Some(
            self.expires_at
                .unwrap_or(self.created_at + crabploy_types::PREVIEW_DEFAULT_TTL_SECS as i64),
        )
    }
}

/// The previews that are due at `now`. Only previews can ever be due: an app that is not
/// labeled as a preview is never returned, whatever its row says.
pub fn due_previews(rows: &[AppRow], now: i64) -> Vec<&AppRow> {
    rows.iter()
        .filter(|r| r.preview_expiry().is_some_and(|t| t <= now))
        .collect()
}

/// What [`Store::upsert_app_identified`] did: the stable ids a deploy needs, and whether the
/// app's display name changed from an old one (ADR 0045).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upserted {
    /// Stable id of this app row (service, or the single app).
    pub row_id: String,
    /// Stable root app id (`root_apps.id`).
    pub root_id: String,
    /// The name volumes and backups have always used.
    pub storage_key: String,
    /// The root's previous display name when this deploy renamed it.
    pub renamed_from: Option<String>,
    /// The routes this app row claimed before this deploy, so a changed host (an `auto` domain)
    /// can be withdrawn after the switch.
    pub old_claims: Vec<RouteClaim>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployRow {
    pub id: String,
    pub app: String,
    /// Full image reference with tag, e.g. `ghcr.io/x/myapp:1.4.2`.
    pub image: String,
    pub spec: AppSpec,
    /// The environment the container runs with: the server envs of the runtime scope and what the
    /// deployer sent, the deployer's values winning (ADR 0029).
    pub env: BTreeMap<String, String>,
    /// Only what the deployer sent with this deploy. A restart starts from it, so values that came
    /// from `varlock run -- crabploy deploy` are not lost when only the server envs changed.
    pub sent_env: BTreeMap<String, String>,
    /// The revisions of the app's server envs this deploy was made with (see `env_revs`).
    pub runtime_rev: i64,
    pub build_rev: i64,
    /// The account that made this deploy (empty for deploys from before it was recorded).
    pub created_by: String,
    /// `deploying`, `live`, `superseded`, `failed`, `interrupted`.
    pub status: String,
    pub container: Option<String>,
    /// `ip:port` of the container, where the proxy sends traffic.
    pub upstream: Option<String>,
    pub created_at: i64,
    pub live_since: Option<i64>,
    pub error: Option<String>,
}

pub struct Store {
    conn: Mutex<Connection>,
    /// Seals the environment values kept in this database (ADR 0029).
    cipher: std::sync::Arc<crate::envcrypt::Cipher>,
    /// How accounts are read: a store opened short of the newest schema
    /// ([`Store::open_to_add_emails`]) has no `signin_off` column yet.
    user_cols: &'static str,
}

/// One server env as the store holds it, without its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvRow {
    pub key: String,
    pub scope: crabploy_types::EnvScope,
    pub target: crabploy_types::EnvTarget,
    pub updated_by: String,
    pub updated_at: i64,
}

/// A row to rename or move to another target: its value stays, sealed again for its new place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvRenameRow {
    pub key: String,
    pub to: String,
    pub target: crabploy_types::EnvTarget,
    pub to_target: crabploy_types::EnvTarget,
    /// `None` keeps the scope.
    pub scope: Option<crabploy_types::EnvScope>,
}

/// A row that was renamed or moved: what it was, and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvMoved {
    pub key: String,
    pub target: crabploy_types::EnvTarget,
    pub to: String,
    pub to_target: crabploy_types::EnvTarget,
    pub scope: crabploy_types::EnvScope,
}

/// Why a rename was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameRefused {
    /// There is no row of that name for the target.
    Missing(String, crabploy_types::EnvTarget),
    /// The new name already exists for the target.
    Taken(String, crabploy_types::EnvTarget),
}

/// What a change to an app's server envs did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvChanged {
    /// The rows that were added or given a new value or scope, as `(name, target)`.
    pub set: Vec<(String, crabploy_types::EnvTarget)>,
    pub removed: Vec<(String, crabploy_types::EnvTarget)>,
    /// The rows that got another name, another target or both.
    pub moved: Vec<EnvMoved>,
    /// A rename that could not be made: nothing at all was changed.
    pub refused: Option<RenameRefused>,
    /// Whether the environment a deploy of each target sees changed, per scope:
    /// `(target, runtime_changed, build_changed)` for production and preview.
    pub effective: Vec<(crabploy_types::EnvTarget, bool, bool)>,
}

impl EnvChanged {
    pub fn runtime_changed(&self, t: crabploy_types::EnvTarget) -> bool {
        self.effective.iter().any(|(x, rt, _)| *x == t && *rt)
    }
    pub fn build_changed(&self, t: crabploy_types::EnvTarget) -> bool {
        self.effective.iter().any(|(x, _, bd)| *x == t && *bd)
    }
}

/// The server envs of an app as one deploy sees them, read in one step so the values and the
/// revisions belong together.
#[derive(Debug, Clone, Default)]
pub struct EnvSnapshot {
    pub runtime: BTreeMap<String, String>,
    pub build: BTreeMap<String, String>,
    pub runtime_rev: i64,
    pub build_rev: i64,
}

/// Migrations are append-only; `PRAGMA user_version` records how many have run.
const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE apps (
    name        TEXT PRIMARY KEY,
    kind        TEXT NOT NULL DEFAULT 'app',
    image       TEXT NOT NULL,
    domain      TEXT NOT NULL UNIQUE,
    port        INTEGER NOT NULL,
    health      TEXT NOT NULL,
    protected   INTEGER NOT NULL DEFAULT 0,
    live_deploy TEXT,
    created_at  INTEGER NOT NULL
);
CREATE TABLE deploys (
    id         TEXT PRIMARY KEY,
    app        TEXT NOT NULL REFERENCES apps(name) ON DELETE CASCADE,
    image      TEXT NOT NULL,
    spec_json  TEXT NOT NULL,
    env_json   TEXT NOT NULL,
    status     TEXT NOT NULL,
    container  TEXT,
    upstream   TEXT,
    created_at INTEGER NOT NULL,
    live_since INTEGER,
    error      TEXT
);
CREATE INDEX deploys_app ON deploys(app, created_at);
",
    "
-- The full app definition (command, volumes, strategy, ...) as JSON; the plain columns stay for
-- older rows and for simple queries.
ALTER TABLE apps ADD COLUMN spec_json TEXT NOT NULL DEFAULT '';
",
    "
-- When a preview is deleted. Only rows whose spec carries a preview label ever have one.
ALTER TABLE apps ADD COLUMN expires_at INTEGER;
",
    "
-- Slice 2 (ADR 0010): accounts, one kind of token (session or API key), audit log, small key/value.
CREATE TABLE users (
    username      TEXT PRIMARY KEY,
    role          TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    password_hash TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    last_login    INTEGER
);
CREATE TABLE tokens (
    id         TEXT PRIMARY KEY,
    hash       TEXT NOT NULL UNIQUE,
    kind       TEXT NOT NULL CHECK (kind IN ('session', 'api_key')),
    owner      TEXT NOT NULL,
    label      TEXT NOT NULL DEFAULT '',
    role       TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    created_at INTEGER NOT NULL,
    last_used  INTEGER,
    expires_at INTEGER,
    revoked    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX tokens_owner ON tokens(owner);
CREATE TABLE audit (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    at       INTEGER NOT NULL,
    actor    TEXT NOT NULL,
    token_id TEXT,
    action   TEXT NOT NULL,
    target   TEXT NOT NULL DEFAULT '',
    result   TEXT NOT NULL,
    detail   TEXT NOT NULL DEFAULT '',
    ip       TEXT
);
CREATE INDEX audit_at ON audit(at);
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
",
    "
-- Session and key management (ADR 0010): where a login came from, and the lineage of rerolled keys.
ALTER TABLE tokens ADD COLUMN ip TEXT;
ALTER TABLE tokens ADD COLUMN user_agent TEXT;
ALTER TABLE tokens ADD COLUMN rolled_from TEXT;
ALTER TABLE tokens ADD COLUMN ttl_days INTEGER;
",
    "
-- Roles (ADR 0030): admin and member become owner, admin and developer. SQLite cannot change a
-- CHECK constraint, so both tables are rebuilt. The first account that was made (the one the setup
-- code created) becomes the Owner; every other admin stays an Admin; member becomes developer.
-- API keys keep their power: an admin key stays admin (a key is never an Owner), member becomes
-- developer. Sessions carry no role of their own: the account's current one always applies.
CREATE TABLE users_v2 (
    username      TEXT PRIMARY KEY,
    role          TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'developer')),
    password_hash TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    last_login    INTEGER
);
INSERT INTO users_v2 (username, role, password_hash, created_at, last_login)
    SELECT username, CASE role WHEN 'member' THEN 'developer' ELSE role END,
           password_hash, created_at, last_login FROM users;
UPDATE users_v2 SET role = 'owner'
    WHERE username = (SELECT username FROM users_v2 WHERE role = 'admin'
                      ORDER BY created_at ASC, rowid ASC LIMIT 1)
      AND NOT EXISTS (SELECT 1 FROM users_v2 WHERE role = 'owner');
DROP TABLE users;
ALTER TABLE users_v2 RENAME TO users;

CREATE TABLE tokens_v2 (
    id         TEXT PRIMARY KEY,
    hash       TEXT NOT NULL UNIQUE,
    kind       TEXT NOT NULL CHECK (kind IN ('session', 'api_key')),
    owner      TEXT NOT NULL,
    label      TEXT NOT NULL DEFAULT '',
    role       TEXT NOT NULL CHECK (role IN ('admin', 'developer')),
    created_at INTEGER NOT NULL,
    last_used  INTEGER,
    expires_at INTEGER,
    revoked    INTEGER NOT NULL DEFAULT 0,
    ip         TEXT,
    user_agent TEXT,
    rolled_from TEXT,
    ttl_days   INTEGER
);
INSERT INTO tokens_v2 (id, hash, kind, owner, label, role, created_at, last_used, expires_at,
                       revoked, ip, user_agent, rolled_from, ttl_days)
    SELECT id, hash, kind, owner, label, CASE role WHEN 'admin' THEN 'admin' ELSE 'developer' END,
           created_at, last_used, expires_at, revoked, ip, user_agent, rolled_from, ttl_days
    FROM tokens;
DROP TABLE tokens;
ALTER TABLE tokens_v2 RENAME TO tokens;
CREATE INDEX tokens_owner ON tokens(owner);
",
    "
-- Server envs (ADR 0029): values sealed with the master key (`value_enc` is `enc1:...`), one row
-- per app, name and target (production, preview or all: the two environments, as on Vercel).
-- `env_revs` counts the effective changes per target and scope, so a running version knows whether
-- it is behind: each deploy records the revisions of its own target.
CREATE TABLE server_envs (
    app        TEXT NOT NULL,
    key        TEXT NOT NULL,
    target     TEXT NOT NULL CHECK (target IN ('production', 'preview', 'all')),
    scope      TEXT NOT NULL CHECK (scope IN ('runtime', 'build')),
    value_enc  TEXT NOT NULL,
    updated_by TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (app, key, target)
);
CREATE TABLE env_revs (
    app                 TEXT PRIMARY KEY,
    prod_runtime_rev    INTEGER NOT NULL DEFAULT 0,
    prod_build_rev      INTEGER NOT NULL DEFAULT 0,
    preview_runtime_rev INTEGER NOT NULL DEFAULT 0,
    preview_build_rev   INTEGER NOT NULL DEFAULT 0
);
ALTER TABLE deploys ADD COLUMN env_sent_json TEXT NOT NULL DEFAULT '';
ALTER TABLE deploys ADD COLUMN runtime_rev INTEGER NOT NULL DEFAULT 0;
ALTER TABLE deploys ADD COLUMN build_rev INTEGER NOT NULL DEFAULT 0;
",
    "
-- Who made a deploy, for `crabploy ls` (the username that called deploy, rollback or restart).
ALTER TABLE deploys ADD COLUMN created_by TEXT NOT NULL DEFAULT '';
",
    "
-- Sign in with Google (ADR 0032): the invited email, and the provider's stable subject id once
-- the account has signed in with it. An account may have no password (an empty hash).
ALTER TABLE users ADD COLUMN email TEXT;
ALTER TABLE users ADD COLUMN oidc_sub TEXT;
CREATE UNIQUE INDEX users_email ON users (lower(email)) WHERE email IS NOT NULL;
CREATE UNIQUE INDEX users_oidc_sub ON users (oidc_sub) WHERE oidc_sub IS NOT NULL;
",
    "
-- The app's own last output lines when a deploy failed (JSON list), shown verbatim by the
-- dashboard next to Crabploy's reason (ADR 0035).
ALTER TABLE deploys ADD COLUMN last_logs TEXT NOT NULL DEFAULT '';
",
    "
-- Push to deploy from GitHub (ADR 0037). The GitHub App itself (with its sealed secrets) is in
-- `meta`. An app's link to a repository:
CREATE TABLE github_connections (
    app             TEXT PRIMARY KEY,
    repo            TEXT NOT NULL,
    branch          TEXT NOT NULL,
    path            TEXT NOT NULL,
    allow_forks     INTEGER NOT NULL DEFAULT 0,
    installation_id INTEGER NOT NULL,
    created_by      TEXT NOT NULL,
    created_at      INTEGER NOT NULL
);
CREATE INDEX github_connections_repo ON github_connections (lower(repo));
-- Verified webhook deliveries: their ids refuse a replay, and the newest are shown to people.
CREATE TABLE github_deliveries (
    id          TEXT PRIMARY KEY,
    event       TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    repo        TEXT NOT NULL DEFAULT '',
    outcome     TEXT NOT NULL DEFAULT ''
);
CREATE INDEX github_deliveries_at ON github_deliveries (received_at);
-- The one Crabploy comment on each pull request with a preview.
CREATE TABLE github_pr_comments (
    repo       TEXT NOT NULL,
    pr         INTEGER NOT NULL,
    app        TEXT NOT NULL,
    comment_id INTEGER NOT NULL,
    PRIMARY KEY (repo, pr, app)
);
-- The commit a deploy was built from (JSON CommitInfo), for deploys GitHub started.
ALTER TABLE deploys ADD COLUMN commit_json TEXT NOT NULL DEFAULT '';
",
    "
-- Sign in with an email (ADR 0038): an account's key is its email, in lowercase. Accounts that
-- have one are renamed to it, with every record that names them, so the activity log stays one
-- person. An account without an email keeps its old name, and signs in with it, until it adds one.
UPDATE users SET email = lower(email) WHERE email IS NOT NULL;
CREATE TEMP TABLE account_renames AS
    SELECT username AS old, email AS new FROM users WHERE email IS NOT NULL AND username <> email;
UPDATE tokens SET owner = (SELECT new FROM account_renames WHERE old = owner)
    WHERE owner IN (SELECT old FROM account_renames);
UPDATE audit SET actor = (SELECT new FROM account_renames WHERE old = actor)
    WHERE actor IN (SELECT old FROM account_renames);
UPDATE deploys SET created_by = (SELECT new FROM account_renames WHERE old = created_by)
    WHERE created_by IN (SELECT old FROM account_renames);
UPDATE server_envs SET updated_by = (SELECT new FROM account_renames WHERE old = updated_by)
    WHERE updated_by IN (SELECT old FROM account_renames);
UPDATE github_connections SET created_by = (SELECT new FROM account_renames WHERE old = created_by)
    WHERE created_by IN (SELECT old FROM account_renames);
UPDATE users SET username = email WHERE email IS NOT NULL;
DROP TABLE account_renames;
",
    "
-- Sign in with GitHub (ADR 0039): GitHub's numeric id for the person, once they signed in.
ALTER TABLE users ADD COLUMN github_id TEXT;
CREATE UNIQUE INDEX users_github_id ON users (github_id) WHERE github_id IS NOT NULL;
",
    "
-- Every account has an email (ADR 0038): the column is required, and it is the account's key.
-- An older store with an account without one is refused before this runs (see `migrate`).
CREATE TABLE users_v3 (
    username      TEXT PRIMARY KEY,
    role          TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'developer')),
    password_hash TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    last_login    INTEGER,
    email         TEXT NOT NULL CHECK (email = username),
    oidc_sub      TEXT,
    github_id     TEXT
);
INSERT INTO users_v3 (username, role, password_hash, created_at, last_login, email, oidc_sub, github_id)
    SELECT username, role, password_hash, created_at, last_login, email, oidc_sub, github_id FROM users;
DROP TABLE users;
ALTER TABLE users_v3 RENAME TO users;
CREATE UNIQUE INDEX users_email ON users (lower(email));
CREATE UNIQUE INDEX users_oidc_sub ON users (oidc_sub) WHERE oidc_sub IS NOT NULL;
CREATE UNIQUE INDEX users_github_id ON users (github_id) WHERE github_id IS NOT NULL;
",
    "
-- Your account page (ADR 0040): the sign-in providers this person turned off for their own
-- account, comma separated (`google`, `github`). Turned off, the provider no longer links by
-- email either, until they turn it on again.
ALTER TABLE users ADD COLUMN signin_off TEXT NOT NULL DEFAULT '';
",
    "
-- Email (ADR 0042): whether the account's email is proven to be theirs (a link we mailed, or a
-- Google or GitHub sign-in, which only match a verified address), and whether it gets alerts.
ALTER TABLE users ADD COLUMN email_verified INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN alerts_off INTEGER NOT NULL DEFAULT 0;
UPDATE users SET email_verified = 1 WHERE oidc_sub IS NOT NULL OR github_id IS NOT NULL;
-- One-time links sent by email: verify an address, set a password (an invitation), or reset one.
-- Only the SHA-256 of the token is kept; using one deletes it.
CREATE TABLE mail_tokens (
    hash       TEXT PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('verify', 'invite', 'reset')),
    username   TEXT NOT NULL,
    email      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX mail_tokens_user ON mail_tokens (username);
-- Open problems the server alerts about, one row each until it recovers, so one problem sends
-- one email (and one when it is over), however often it is seen.
CREATE TABLE alerts (
    key         TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    subject     TEXT NOT NULL,
    detail      TEXT NOT NULL,
    opened_at   INTEGER NOT NULL,
    last_seen   INTEGER NOT NULL,
    notified_at INTEGER
);
",
    "
-- Stable app identity (ADR 0045): root_apps is the app a crabploy.toml names; apps.id is the
-- stable id of each service (or the single app) and of its previews, storage_key is the name
-- its volumes and backups keep forever. Existing rows are filled in by `adopt_legacy_identities`.
CREATE TABLE root_apps (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    created_at  INTEGER NOT NULL
);
ALTER TABLE apps ADD COLUMN id TEXT;
ALTER TABLE apps ADD COLUMN root_id TEXT;
ALTER TABLE apps ADD COLUMN storage_key TEXT;
ALTER TABLE apps ADD COLUMN service_key TEXT NOT NULL DEFAULT '';
ALTER TABLE apps ADD COLUMN preview_label TEXT NOT NULL DEFAULT '';
CREATE UNIQUE INDEX apps_identity ON apps (id) WHERE id IS NOT NULL;
CREATE UNIQUE INDEX apps_storage_key ON apps (storage_key) WHERE storage_key IS NOT NULL;
CREATE UNIQUE INDEX apps_root_place ON apps (root_id, service_key, preview_label) WHERE root_id IS NOT NULL;
CREATE INDEX apps_root ON apps (root_id);
",
];

/// The migration that adds email (ADR 0042), counted from zero.
fn mail_step() -> usize {
    MIGRATIONS
        .iter()
        .position(|m| m.contains("ADD COLUMN email_verified"))
        .expect("the email migration")
}

/// The migration that adds `users.signin_off` (ADR 0040), counted from zero.
fn signin_off_step() -> usize {
    MIGRATIONS
        .iter()
        .position(|m| m.contains("ADD COLUMN signin_off"))
        .expect("the signin_off migration")
}

/// The migration that makes an email required: before it runs, every account must have one.
fn email_required_step() -> usize {
    MIGRATIONS
        .iter()
        .position(|m| m.contains("-- Every account has an email"))
        .expect("the email migration")
}

/// The accounts of a store (at any older schema) that have no email.
fn accounts_without_email(conn: &Connection) -> Result<Vec<String>> {
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('users')")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    if cols.is_empty() {
        return Ok(Vec::new()); // a new store: no users table yet
    }
    let sql = if cols.iter().any(|c| c == "email") {
        "SELECT username FROM users WHERE email IS NULL OR email = '' ORDER BY created_at, username"
    } else {
        "SELECT username FROM users ORDER BY created_at, username"
    };
    let names = conn
        .prepare(sql)?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(names)
}

/// The records that name an account by its key (ADR 0038), renamed with it.
const ACCOUNT_REFS: &[(&str, &str)] = &[
    ("tokens", "owner"),
    ("mail_tokens", "username"),
    ("audit", "actor"),
    ("deploys", "created_by"),
    ("server_envs", "updated_by"),
    ("github_connections", "created_by"),
];

/// Internal apps have no domain. The column is UNIQUE and NOT NULL, so they are stored under a
/// name that no valid domain can have (`:` is not allowed in one).
fn encode_domain(spec: &AppSpec) -> String {
    if spec.domain.is_empty() {
        format!("internal:{}", spec.name)
    } else {
        spec.domain.clone()
    }
}

fn decode_domain(stored: String) -> String {
    if stored.starts_with("internal:") {
        String::new()
    } else {
        stored
    }
}

const DEPLOY_COLS: &str =
    "id, app, image, spec_json, env_json, status, container, upstream, created_at, live_since, error, env_sent_json, runtime_rev, build_rev, created_by";

/// Maps a `deploys` row. The environment columns hold sealed text (`enc1:...`); rows from before
/// the server envs existed hold plain JSON until `seal_old_environments` has run.
fn deploy_mapper(
    cipher: &crate::envcrypt::Cipher,
) -> impl Fn(&Row) -> rusqlite::Result<DeployRow> + '_ {
    move |r: &Row| {
        let id: String = r.get(0)?;
        let spec_json: String = r.get(3)?;
        let env_text: String = r.get(4)?;
        let sent_text: String = r.get(11)?;
        let bad = |col: usize, e: String| {
            rusqlite::Error::FromSqlConversionFailure(
                col,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(e)),
            )
        };
        let open_map = |text: &str, col: usize| -> rusqlite::Result<BTreeMap<String, String>> {
            let json = match cipher.open_text(&id, text).map_err(|e| bad(col, e))? {
                Some(plain) => plain,
                None => text.to_owned(),
            };
            serde_json::from_str(&json).map_err(|e| bad(col, e.to_string()))
        };
        let env = open_map(&env_text, 4)?;
        // a deploy from before `sent_env` existed sent everything it ran with
        let sent_env = if sent_text.is_empty() {
            env.clone()
        } else {
            open_map(&sent_text, 11)?
        };
        Ok(DeployRow {
            id: id.clone(),
            app: r.get(1)?,
            image: r.get(2)?,
            spec: serde_json::from_str(&spec_json).map_err(|e| bad(3, e.to_string()))?,
            env,
            sent_env,
            runtime_rev: r.get(12)?,
            build_rev: r.get(13)?,
            created_by: r.get(14)?,
            status: r.get(5)?,
            container: r.get(6)?,
            upstream: r.get(7)?,
            created_at: r.get(8)?,
            live_since: r.get(9)?,
            error: r.get(10)?,
        })
    }
}

fn app_from_row(r: &Row) -> rusqlite::Result<AppRow> {
    let spec_json: String = r.get(9)?;
    let spec = match serde_json::from_str::<AppSpec>(&spec_json) {
        Ok(s) if !spec_json.is_empty() => s,
        _ => AppSpec {
            name: r.get(0)?,
            id: String::new(),
            image: r.get(2)?,
            domain: decode_domain(r.get(3)?),
            port: r.get::<_, i64>(4)? as u16,
            health: r.get(5)?,
            protected: r.get::<_, i64>(6)? != 0,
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
        },
    };
    Ok(AppRow {
        spec,
        id: r.get(11).unwrap_or_default(),
        storage_key: r.get(13).unwrap_or_default(),
        kind: r.get(1)?,
        live_deploy: r.get(7)?,
        created_at: r.get(8)?,
        expires_at: r.get(10)?,
    })
}

const APP_COLS: &str = "name, kind, image, domain, port, health, protected, live_deploy, created_at, spec_json, expires_at, id, root_id, storage_key";

/// Rewrite a stored spec for a root app's new display name (ADR 0045): its name and group follow
/// the new root name; its id, service, preview label, volumes, backups and routes stay.
fn rewrite_spec_for_root(spec: &mut AppSpec, root_id: &str, new_root: &str) {
    spec.id = root_id.to_owned();
    let single = spec.group.is_empty() && spec.service.is_empty();
    let base = if spec.preview.is_empty() {
        new_root.to_owned()
    } else {
        preview_name(new_root, &spec.preview)
    };
    if single {
        spec.name = base;
    } else {
        spec.group = base.clone();
        spec.name = if spec.service.is_empty() {
            base
        } else {
            service_app_name(&base, &spec.service)
        };
    }
}

/// Rename a root app in `tx`: `root_apps.name`, every app row that belongs to it (services and
/// previews), their deploys (and the specs kept in them for rollback), its GitHub connection,
/// preview bypass secret and open alerts. Env tables and backups are keyed by stable ids, so
/// they need no change. Returns `(old display name, new display name)` for each app row.
fn rename_root_in_tx(
    tx: &Connection,
    cipher: &crate::envcrypt::Cipher,
    root_id: &str,
    old_root: &str,
    new_root: &str,
) -> Result<Vec<(String, String)>> {
    let rows: Vec<(String, String, String)> = {
        let mut stmt = tx
            .prepare("SELECT name, spec_json, domain FROM apps WHERE root_id = ?1 ORDER BY name")?;
        let it = stmt.query_map([root_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        it.collect::<rusqlite::Result<_>>()?
    };
    let mut planned: Vec<(String, String, String, String)> = Vec::new(); // old, new, json, final domain
    for (old_name, json, domain) in rows {
        let Ok(mut spec) = serde_json::from_str::<AppSpec>(&json) else {
            // A row with no usable spec (old tests): rename it only when it is the root itself.
            let new_name = if old_name == old_root {
                new_root.to_owned()
            } else {
                old_name.clone()
            };
            let final_domain = if domain.starts_with("internal:") {
                format!("internal:{new_name}")
            } else {
                domain
            };
            planned.push((old_name, new_name, json, final_domain));
            continue;
        };
        rewrite_spec_for_root(&mut spec, root_id, new_root);
        let new_name = spec.name.clone();
        let new_domain = if spec.domain.is_empty() {
            format!("internal:{new_name}")
        } else {
            domain
        };
        let json = serde_json::to_string(&spec).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        planned.push((old_name, new_name, json, new_domain));
    }
    // No new name may already belong to another root's app (same-root names move together).
    let own_old: Vec<&String> = planned.iter().map(|p| &p.0).collect();
    for (_, new_name, _, _) in &planned {
        if own_old.contains(&new_name) {
            continue;
        }
        let taken: Option<String> = tx
            .query_row(
                "SELECT root_id FROM apps WHERE name = ?1",
                [new_name],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(other_root) = taken {
            if other_root != root_id {
                return Err(StoreError::NameTaken {
                    name: new_name.clone(),
                    app: new_name.clone(),
                });
            }
        }
    }
    let tag = crate::util::random_hex(4);
    // Deploys first: their FK points at apps(name), deferred until the transaction commits.
    for (old_name, new_name, _, _) in &planned {
        let deploys: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT id, spec_json FROM deploys WHERE app = ?1")?;
            let it = stmt.query_map([old_name], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            it.collect::<rusqlite::Result<_>>()?
        };
        for (deploy_id, json) in deploys {
            let json = match serde_json::from_str::<AppSpec>(&json) {
                Ok(mut sp) => {
                    rewrite_spec_for_root(&mut sp, root_id, new_root);
                    serde_json::to_string(&sp).map_err(|e| StoreError::Corrupt(e.to_string()))?
                }
                Err(_) => json,
            };
            tx.execute(
                "UPDATE deploys SET app = ?1, spec_json = ?2 WHERE id = ?3",
                params![new_name, json, deploy_id],
            )?;
        }
    }
    // Two passes on `apps`: free the old names/domains, then take the new ones.
    for (i, (old_name, new_name, json, final_domain)) in planned.iter().enumerate() {
        let temp = format!("__rename_{tag}_{i}");
        let old_domain: String =
            tx.query_row("SELECT domain FROM apps WHERE name = ?1", [old_name], |r| {
                r.get(0)
            })?;
        let temp_domain = if old_domain.starts_with("internal:") || *new_name != *old_name {
            if final_domain.starts_with("internal:") {
                format!("internal:{temp}")
            } else {
                old_domain
            }
        } else {
            old_domain
        };
        tx.execute(
            "UPDATE apps SET name = ?1, domain = ?2 WHERE name = ?3",
            params![temp, temp_domain, old_name],
        )?;
        tx.execute(
            "UPDATE apps SET name = ?1, domain = ?2, spec_json = ?3 WHERE name = ?4",
            params![new_name, final_domain, json, temp],
        )?;
    }
    tx.execute(
        "UPDATE root_apps SET name = ?1 WHERE id = ?2",
        params![new_root, root_id],
    )?;
    tx.execute(
        "UPDATE github_connections SET app = ?1 WHERE app = ?2",
        params![new_root, old_root],
    )?;
    tx.execute(
        "UPDATE github_pr_comments SET app = ?1 WHERE app = ?2",
        params![new_root, old_root],
    )?;
    // The preview bypass secret is sealed with its key (which carries the display name).
    let old_key = format!("preview_bypass:{old_root}");
    let new_key = format!("preview_bypass:{new_root}");
    if let Some(sealed) = tx
        .query_row("SELECT value FROM meta WHERE key = ?1", [&old_key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    {
        let plain = match cipher.open_text(&old_key, &sealed) {
            Ok(Some(p)) => p,
            Ok(None) => sealed.clone(),
            Err(e) => return Err(StoreError::Corrupt(format!("{old_key}: {e}"))),
        };
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            params![new_key, cipher.seal_text(&new_key, &plain)],
        )?;
        tx.execute("DELETE FROM meta WHERE key = ?1", [&old_key])?;
    }
    // Open alerts are keyed by the display name of the service.
    for (old_name, new_name, _, _) in &planned {
        for prefix in ["down:", "restarts:", "deploy:"] {
            let from = format!("{prefix}{old_name}");
            let to = format!("{prefix}{new_name}");
            if from != to {
                let _ = tx.execute(
                    "UPDATE OR IGNORE alerts SET key = ?1 WHERE key = ?2",
                    params![to, from],
                );
                let _ = tx.execute("DELETE FROM alerts WHERE key = ?1", [&from]);
            }
        }
    }
    Ok(planned.into_iter().map(|(o, n, _, _)| (o, n)).collect())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let existed = path.exists();
        let conn = Connection::open(path)?;
        if !existed {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
        // The key that seals environment values lives next to the database, owner-only. It is
        // created the first time the daemon starts, and travels inside the encrypted backup.
        let cipher = crate::envcrypt::Cipher::load_or_create(&path.with_file_name("master.key"))
            .map_err(StoreError::Corrupt)?;
        Self::init(conn, true, cipher, MIGRATIONS.len())
    }

    /// The store of an older server that has accounts without an email (ADR 0038), migrated only
    /// up to the step that needs every account to have one, so `crabployd user email` can give
    /// them one. Afterwards [`Store::open`] migrates the rest.
    pub fn open_to_add_emails(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        let cipher = crate::envcrypt::Cipher::load_or_create(&path.with_file_name("master.key"))
            .map_err(StoreError::Corrupt)?;
        Self::init(conn, true, cipher, email_required_step())
    }

    pub fn open_memory() -> Result<Self> {
        Self::init(
            Connection::open_in_memory()?,
            false,
            crate::envcrypt::Cipher::ephemeral(),
            MIGRATIONS.len(),
        )
    }

    /// An in-memory store with a chosen key (tests that move data between stores).
    pub fn open_memory_with(cipher: crate::envcrypt::Cipher) -> Result<Self> {
        Self::init(
            Connection::open_in_memory()?,
            false,
            cipher,
            MIGRATIONS.len(),
        )
    }

    fn init(
        conn: Connection,
        wal: bool,
        cipher: crate::envcrypt::Cipher,
        upto: usize,
    ) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        if wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        let mut store = Self {
            conn: Mutex::new(conn),
            cipher: std::sync::Arc::new(cipher),
            user_cols: USER_COLS,
        };
        store.migrate(upto)?;
        if upto >= MIGRATIONS.len() {
            store.adopt_legacy_identities()?;
        }
        let v = store.schema_version();
        if v <= signin_off_step() {
            store.user_cols = USER_COLS_BEFORE_SIGNIN_OFF;
        } else if v <= mail_step() {
            store.user_cols = USER_COLS_BEFORE_MAIL;
        }
        store.seal_old_environments()?;
        Ok(store)
    }

    /// Run the migrations this store has not had, up to `upto`. A store with accounts that have
    /// no email is refused before anything runs (ADR 0038), so it is never left half-migrated:
    /// the daemon stops with the names, and a safe upgrade puts the previous version back.
    fn migrate(&self, upto: usize) -> Result<()> {
        let mut conn = self.conn.lock().expect("store lock");
        let have = conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize;
        if have > MIGRATIONS.len() {
            return Err(StoreError::Corrupt(format!(
                "database is from a newer crabployd (schema {have}, this build knows {})",
                MIGRATIONS.len()
            )));
        }
        if have <= email_required_step() && upto > email_required_step() {
            let missing = accounts_without_email(&conn)?;
            if !missing.is_empty() {
                return Err(StoreError::AccountsWithoutEmail(missing));
            }
        }
        for (i, sql) in MIGRATIONS
            .iter()
            .enumerate()
            .skip(have)
            .take(upto.saturating_sub(have))
        {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Whether every migration this build has ran (an `open_to_add_emails` store may stop short).
    pub fn fully_migrated(&self) -> bool {
        self.schema_version() == MIGRATIONS.len()
    }

    pub fn schema_version(&self) -> usize {
        let conn = self.conn.lock().expect("store lock");
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }

    /// Fill in stable identities (ADR 0045) for rows made before identities existed: the root id
    /// and row id start as the old names (so volumes, backups and env rows stay attached), and
    /// every spec gets its `id` for env lookups. A fresh store has no rows and this does nothing.
    fn adopt_legacy_identities(&self) -> Result<()> {
        type LegacyRow = (String, String, String, String, i64, String, i64, i64);
        let mut conn = self.conn.lock().expect("store lock");
        let pending: i64 = conn.query_row(
            "SELECT COUNT(*) FROM apps WHERE id IS NULL OR id = ''",
            [],
            |r| r.get(0),
        )?;
        if pending == 0 {
            return Ok(());
        }
        let tx = conn.transaction()?;
        tx.pragma_update(None, "defer_foreign_keys", true)?;
        let rows: Vec<LegacyRow> = {
            let mut stmt = tx.prepare(
                "SELECT name, spec_json, image, domain, port, health, protected, created_at
                 FROM apps WHERE id IS NULL OR id = '' ORDER BY created_at, name",
            )?;
            let it = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })?;
            it.collect::<rusqlite::Result<_>>()?
        };
        for (name, json, image, domain, port, health, protected, created_at) in rows {
            let mut spec = match serde_json::from_str::<AppSpec>(&json) {
                Ok(s) if !json.is_empty() => s,
                _ => AppSpec {
                    name: name.clone(),
                    id: String::new(),
                    image,
                    domain: decode_domain(domain),
                    port: port as u16,
                    health,
                    protected: protected != 0,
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
                },
            };
            let root = root_name(&spec);
            if root.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO root_apps (id, name, created_at) VALUES (?1, ?2, ?3)",
                params![root, root, created_at],
            )?;
            spec.id = root.clone();
            let row_id = app_row_id(&root, &spec.service, &spec.preview);
            let json =
                serde_json::to_string(&spec).map_err(|e| StoreError::Corrupt(e.to_string()))?;
            tx.execute(
                "UPDATE apps SET id = ?1, root_id = ?2, storage_key = ?3, service_key = ?4,
                    preview_label = ?5, spec_json = ?6 WHERE name = ?7",
                params![row_id, root, name, spec.service, spec.preview, json, name],
            )?;
        }
        // Deploy specs carry the root id too, so env lookups and rollback work after an upgrade.
        let deploys: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare("SELECT id, app, spec_json FROM deploys")?;
            let it = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            it.collect::<rusqlite::Result<_>>()?
        };
        for (id, app, json) in deploys {
            let Ok(mut spec) = serde_json::from_str::<AppSpec>(&json) else {
                continue;
            };
            if !spec.id.is_empty() {
                continue;
            }
            let root: Option<String> = tx
                .query_row("SELECT root_id FROM apps WHERE name = ?1", [&app], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(root) = root {
                spec.id = root;
                if let Ok(json) = serde_json::to_string(&spec) {
                    tx.execute(
                        "UPDATE deploys SET spec_json = ?1 WHERE id = ?2",
                        params![json, id],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Create the app, or update its definition. A domain can belong to one app only. Kept for
    /// callers that only need the app recorded; returns the stable identities the deploy uses.
    pub fn upsert_app(&self, spec: &AppSpec) -> Result<()> {
        let mut spec = spec.clone();
        self.upsert_app_identified(&mut spec)?;
        Ok(())
    }

    /// Resolve or create the root app and this service row by their stable ids, renaming the app
    /// when `spec.id` names an existing root whose display name changed (ADR 0045). Sets
    /// `spec.id` to the root id (a first deploy gets one). Everything that is not the display name
    /// stays: volume and backup storage key, env rows (keyed by root id), GitHub connection,
    /// preview bypass and history.
    pub fn upsert_app_identified(&self, spec: &mut AppSpec) -> Result<Upserted> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        tx.pragma_update(None, "defer_foreign_keys", true)?;
        let new_root = root_name(spec);
        let mut renamed_from: Option<String> = None;
        let root_id = if spec.id.is_empty() {
            match tx
                .query_row(
                    "SELECT id FROM root_apps WHERE name = ?1",
                    [&new_root],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                Some(id) => id,
                None => {
                    // The id starts as the name it was created with, so it is readable in
                    // volumes and networks; if that id is already taken (an app renamed away
                    // from it), a short suffix keeps it unique.
                    let mut id = new_root.clone();
                    while tx
                        .query_row("SELECT 1 FROM root_apps WHERE id = ?1", [&id], |_| Ok(()))
                        .optional()?
                        .is_some()
                    {
                        id = format!("{}-{}", new_root, crate::util::random_hex(2));
                    }
                    tx.execute(
                        "INSERT INTO root_apps (id, name, created_at) VALUES (?1, ?2, ?3)",
                        params![id, new_root, now_secs()],
                    )?;
                    id
                }
            }
        } else {
            let id = spec.id.clone();
            match tx
                .query_row("SELECT name FROM root_apps WHERE id = ?1", [&id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
            {
                Some(old_name) => {
                    if old_name != new_root {
                        if tx
                            .query_row(
                                "SELECT 1 FROM root_apps WHERE name = ?1 AND id != ?2",
                                params![new_root, id],
                                |_| Ok(()),
                            )
                            .optional()?
                            .is_some()
                        {
                            return Err(StoreError::NameTaken {
                                name: new_root.clone(),
                                app: new_root,
                            });
                        }
                        rename_root_in_tx(&tx, &self.cipher, &id, &old_name, &new_root)?;
                        renamed_from = Some(old_name);
                    }
                }
                None => {
                    if tx
                        .query_row(
                            "SELECT 1 FROM root_apps WHERE name = ?1",
                            [&new_root],
                            |_| Ok(()),
                        )
                        .optional()?
                        .is_some()
                    {
                        return Err(StoreError::NameTaken {
                            name: new_root.clone(),
                            app: new_root,
                        });
                    }
                    tx.execute(
                        "INSERT INTO root_apps (id, name, created_at) VALUES (?1, ?2, ?3)",
                        params![id, new_root, now_secs()],
                    )?;
                }
            }
            id
        };
        spec.id = root_id.clone();
        let row_id = app_row_id(&root_id, &spec.service, &spec.preview);
        // another app's place (`shop-admin` next to a service `admin` of `shop`) is never adopted
        if let Some(app) = tx
            .query_row(
                "SELECT name FROM apps WHERE id = ?1 AND root_id IS NOT NULL AND root_id <> ?2",
                params![row_id, root_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return Err(StoreError::NameTaken {
                name: spec.name.clone(),
                app,
            });
        }
        let mut old_claims = Vec::new();
        let mut existing_storage: Option<String> = None;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT name, spec_json FROM apps WHERE id = ?1",
                [&row_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((_, json)) = &existing {
            if let Ok(old) = serde_json::from_str::<AppSpec>(json) {
                old_claims = old.claims();
            }
            existing_storage = tx
                .query_row(
                    "SELECT storage_key FROM apps WHERE id = ?1",
                    [&row_id],
                    |r| r.get(0),
                )
                .optional()?;
        }
        // A different app already using this display name is a conflict, never adopted.
        if let Some(other) = tx
            .query_row(
                "SELECT id FROM apps WHERE name = ?1 AND id != ?2",
                params![spec.name, row_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            let _ = other;
            let other_name: String = tx.query_row(
                "SELECT name FROM apps WHERE name = ?1 AND id != ?2",
                params![spec.name, row_id],
                |r| r.get(0),
            )?;
            return Err(StoreError::NameTaken {
                name: spec.name.clone(),
                app: other_name,
            });
        }
        // Domain uniqueness: the primary domain column and every route claim.
        let stored_domain = encode_domain(spec);
        let other: Option<String> = tx
            .query_row(
                "SELECT name FROM apps WHERE domain = ?1 AND id != ?2",
                params![stored_domain, row_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(app) = other {
            return Err(StoreError::DomainTaken {
                domain: spec.domain.clone(),
                app,
            });
        }
        let mine = spec.claims();
        if !mine.is_empty() {
            let mut stmt = tx.prepare("SELECT name, spec_json FROM apps WHERE id != ?1")?;
            let others = stmt.query_map(params![row_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in others {
                let (name, json) = row?;
                let Ok(other) = serde_json::from_str::<AppSpec>(&json) else {
                    continue;
                };
                for theirs in other.claims() {
                    if mine.iter().any(|m| {
                        m.host.eq_ignore_ascii_case(&theirs.host) && m.prefix == theirs.prefix
                    }) {
                        return Err(StoreError::DomainTaken {
                            domain: format!("{}{}", theirs.host, theirs.prefix),
                            app: name,
                        });
                    }
                }
            }
        }
        let storage_key = match existing_storage {
            Some(k) => k,
            None => {
                let mut k = spec.name.clone();
                let mut n = 0u32;
                while tx
                    .query_row(
                        "SELECT 1 FROM apps WHERE storage_key = ?1",
                        [&k],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some()
                {
                    n += 1;
                    k = format!("{}-{}", spec.name, crate::util::random_hex(2));
                    if n > 8 {
                        k = format!("{}-{}", spec.name, crate::util::random_hex(4));
                    }
                }
                k
            }
        };
        let spec_json =
            serde_json::to_string(spec).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        if existing.is_some() {
            tx.execute(
                "UPDATE apps SET name = ?1, kind = ?2, image = ?3, domain = ?4, port = ?5,
                    health = ?6, protected = ?7, spec_json = ?8, root_id = ?9, service_key = ?10,
                    preview_label = ?11 WHERE id = ?12",
                params![
                    spec.name,
                    spec.kind,
                    spec.image,
                    stored_domain,
                    spec.port as i64,
                    spec.health,
                    spec.protected as i64,
                    spec_json,
                    root_id,
                    spec.service,
                    spec.preview,
                    row_id
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO apps (name, kind, image, domain, port, health, protected, created_at,
                    spec_json, id, root_id, storage_key, service_key, preview_label)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    spec.name,
                    spec.kind,
                    spec.image,
                    stored_domain,
                    spec.port as i64,
                    spec.health,
                    spec.protected as i64,
                    now_secs(),
                    spec_json,
                    row_id,
                    root_id,
                    storage_key,
                    spec.service,
                    spec.preview
                ],
            )?;
        }
        tx.commit()?;
        Ok(Upserted {
            row_id,
            root_id,
            storage_key,
            renamed_from,
            old_claims,
        })
    }

    /// Apps that belong to the multi-service app `group`.
    pub fn list_group(&self, group: &str) -> Result<Vec<AppRow>> {
        Ok(self
            .list_apps()?
            .into_iter()
            .filter(|a| a.spec.group == group)
            .collect())
    }

    pub fn get_app(&self, name: &str) -> Result<Option<AppRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {APP_COLS} FROM apps WHERE name = ?1"),
                [name],
                app_from_row,
            )
            .optional()?)
    }

    pub fn list_apps(&self) -> Result<Vec<AppRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut stmt = conn.prepare(&format!("SELECT {APP_COLS} FROM apps ORDER BY name"))?;
        let rows = stmt
            .query_map([], app_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Keep a preview until at least `expires_at`. A later time moves its expiry; an earlier one
    /// changes nothing, so a push to a pull request never cuts short a preview someone extended.
    /// Does nothing (and says so) for an app that is not a preview: only previews have an expiry.
    pub fn set_preview_expiry(&self, name: &str, expires_at: i64) -> Result<bool> {
        let Some(row) = self.get_app(name)? else {
            return Ok(false);
        };
        if row.spec.preview.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE apps SET expires_at = MAX(COALESCE(expires_at, ?1), ?1) WHERE name = ?2",
            params![expires_at, name],
        )? > 0)
    }

    /// Every preview (an app whose spec carries a preview label).
    pub fn list_previews(&self) -> Result<Vec<AppRow>> {
        Ok(self
            .list_apps()?
            .into_iter()
            .filter(|a| !a.spec.preview.is_empty())
            .collect())
    }

    /// Find an app row by its stable id (ADR 0045).
    pub fn get_app_by_id(&self, id: &str) -> Result<Option<AppRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {APP_COLS} FROM apps WHERE id = ?1"),
                [id],
                app_from_row,
            )
            .optional()?)
    }

    /// The stable id of the root app that has this display name (ADR 0045).
    pub fn root_id_of(&self, name: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row("SELECT id FROM root_apps WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// The display name of the root app with this stable id.
    pub fn root_name_of(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row("SELECT name FROM root_apps WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// The server envs kept under `source` for a deploy of the root app `name` with the stable
    /// id `id` (empty when it has none yet). Refused when that place is another app's: the app
    /// `shop-admin` next to a service `admin` of `shop`.
    pub fn envs_for_deploy(
        &self,
        id: &str,
        name: &str,
        source: &str,
        target: crabploy_types::EnvTarget,
    ) -> Result<EnvSnapshot> {
        let known = match id {
            "" => self.root_id_of(name)?,
            id => Some(id.to_owned()),
        };
        // a new app whose name was once another app's gets an id of its own and starts empty
        if known.is_none() && self.root_name_of(name)?.is_some() {
            return Ok(EnvSnapshot::default());
        }
        let root = known.as_deref().unwrap_or(name);
        let taken: Option<String> = self
            .conn
            .lock()
            .expect("store lock")
            .query_row(
                "SELECT name FROM apps WHERE id = ?1 AND root_id IS NOT NULL AND root_id <> ?2",
                params![source, root],
                |r| r.get(0),
            )
            .optional()?;
        match taken {
            Some(app) => Err(StoreError::NameTaken {
                name: source.to_owned(),
                app,
            }),
            None => self.env_snapshot(source, target),
        }
    }

    /// The current display name of the app that uses `storage_key` (for mapping old backups).
    pub fn app_name_for_storage_key(&self, storage_key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                "SELECT name FROM apps WHERE storage_key = ?1",
                [storage_key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Deletes the app and (by cascade) all of its deploys. The root record goes when its last
    /// service (including previews) is gone.
    pub fn delete_app(&self, name: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        let root: Option<String> = conn
            .query_row("SELECT root_id FROM apps WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?;
        let deleted = conn.execute("DELETE FROM apps WHERE name = ?1", [name])? > 0;
        if let Some(root) = root {
            let left: i64 = conn.query_row(
                "SELECT COUNT(*) FROM apps WHERE root_id = ?1",
                [&root],
                |r| r.get(0),
            )?;
            if left == 0 {
                conn.execute("DELETE FROM root_apps WHERE id = ?1", [&root])?;
            }
        }
        Ok(deleted)
    }

    pub fn create_deploy(
        &self,
        id: &str,
        spec: &AppSpec,
        image_ref: &str,
        env: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.create_deploy_with(id, spec, image_ref, env, env, 0, 0)
    }

    /// Record a deploy. `env` is what the container runs with, `sent_env` only what the deployer
    /// sent (a restart starts from it), and the revisions are those of the app's server envs this
    /// deploy was made with. Both environments are sealed before they reach the disk.
    #[allow(clippy::too_many_arguments)]
    pub fn create_deploy_with(
        &self,
        id: &str,
        spec: &AppSpec,
        image_ref: &str,
        env: &BTreeMap<String, String>,
        sent_env: &BTreeMap<String, String>,
        runtime_rev: i64,
        build_rev: i64,
    ) -> Result<()> {
        let corrupt = |e: serde_json::Error| StoreError::Corrupt(e.to_string());
        let sealed_env = self
            .cipher
            .seal_text(id, &serde_json::to_string(env).map_err(corrupt)?);
        let sealed_sent = self
            .cipher
            .seal_text(id, &serde_json::to_string(sent_env).map_err(corrupt)?);
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO deploys (id, app, image, spec_json, env_json, env_sent_json, runtime_rev, build_rev, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'deploying', ?9)",
            params![
                id,
                spec.name,
                image_ref,
                serde_json::to_string(spec).map_err(corrupt)?,
                sealed_env,
                sealed_sent,
                runtime_rev,
                build_rev,
                now_secs()
            ],
        )?;
        Ok(())
    }

    pub fn set_deploy_container(&self, id: &str, container: &str, upstream: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE deploys SET container = ?2, upstream = ?3 WHERE id = ?1",
            params![id, container, upstream],
        )?;
        Ok(())
    }

    /// Update only the upstream address (it can change when Docker restarts a container).
    pub fn set_deploy_upstream(&self, id: &str, upstream: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE deploys SET upstream = ?2 WHERE id = ?1",
            params![id, upstream],
        )?;
        Ok(())
    }

    /// Make `id` the live deploy of its app; the previous live one becomes `superseded`.
    /// Then prune old deploys, keeping the newest [`KEEP_DEPLOYS`] plus the live one.
    pub fn mark_live(&self, id: &str) -> Result<Option<String>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let app: String =
            tx.query_row("SELECT app FROM deploys WHERE id = ?1", [id], |r| r.get(0))?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT live_deploy FROM apps WHERE name = ?1",
                [&app],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(p) = &previous {
            tx.execute(
                "UPDATE deploys SET status = 'superseded' WHERE id = ?1",
                [p],
            )?;
        }
        tx.execute(
            "UPDATE deploys SET status = 'live', live_since = ?2, error = NULL WHERE id = ?1",
            params![id, now_secs()],
        )?;
        tx.execute(
            "UPDATE apps SET live_deploy = ?2 WHERE name = ?1",
            params![app, id],
        )?;
        tx.execute(
            "DELETE FROM deploys WHERE app = ?1 AND id != ?2 AND id NOT IN (
                SELECT id FROM deploys WHERE app = ?1 ORDER BY created_at DESC, id DESC LIMIT ?3)",
            params![app, id, KEEP_DEPLOYS as i64],
        )?;
        tx.commit()?;
        Ok(previous)
    }

    pub fn mark_failed(&self, id: &str, error: &str) -> Result<()> {
        self.set_status(id, "failed", Some(error))
    }

    pub fn mark_interrupted(&self, id: &str) -> Result<()> {
        self.set_status(
            id,
            "interrupted",
            Some("the daemon restarted while this deploy was running"),
        )
    }

    /// Keep the app's last output lines of a failed deploy (at most 20, each at most 500
    /// characters), for the dashboard to quote as the app's own words.
    pub fn set_last_logs(&self, id: &str, lines: &[String]) -> Result<()> {
        let kept: Vec<String> = lines
            .iter()
            .rev()
            .take(20)
            .rev()
            .map(|l| l.chars().take(500).collect())
            .collect();
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE deploys SET last_logs = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&kept).unwrap_or_default()],
        )?;
        Ok(())
    }

    /// The lines [`Store::set_last_logs`] kept, oldest first. Empty when there are none.
    pub fn last_logs(&self, id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().expect("store lock");
        let raw: Option<String> = conn
            .query_row("SELECT last_logs FROM deploys WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(raw
            .and_then(|r| serde_json::from_str(&r).ok())
            .unwrap_or_default())
    }

    fn set_status(&self, id: &str, status: &str, error: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE deploys SET status = ?2, error = ?3 WHERE id = ?1",
            params![id, status, error],
        )?;
        Ok(())
    }

    pub fn get_deploy(&self, id: &str) -> Result<Option<DeployRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {DEPLOY_COLS} FROM deploys WHERE id = ?1"),
                [id],
                deploy_mapper(&self.cipher),
            )
            .optional()?)
    }

    /// Newest first.
    pub fn list_deploys(&self, app: &str) -> Result<Vec<DeployRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut stmt = conn.prepare(&format!(
            "SELECT {DEPLOY_COLS} FROM deploys WHERE app = ?1 ORDER BY created_at DESC, id DESC"
        ))?;
        let rows = stmt
            .query_map([app], deploy_mapper(&self.cipher))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn deploys_with_status(&self, status: &str) -> Result<Vec<DeployRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut stmt = conn.prepare(&format!(
            "SELECT {DEPLOY_COLS} FROM deploys WHERE status = ?1"
        ))?;
        let rows = stmt
            .query_map([status], deploy_mapper(&self.cipher))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The deploy to go back to: the most recently live deploy that is not the live one.
    pub fn previous_deploy(&self, app: &str) -> Result<Option<DeployRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {DEPLOY_COLS} FROM deploys
                     WHERE app = ?1 AND live_since IS NOT NULL AND status != 'live'
                     ORDER BY live_since DESC, created_at DESC LIMIT 1"
                ),
                [app],
                deploy_mapper(&self.cipher),
            )
            .optional()?)
    }
}

// ---------------------------------------------------------------------------------------------
// Accounts, tokens and the audit log (slice 2, ADR 0010)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    pub username: String,
    pub role: crabploy_types::Role,
    pub password_hash: String,
    pub created_at: i64,
    pub last_login: Option<i64>,
    /// The invited email, used once to link a Google sign-in (ADR 0032).
    pub email: Option<String>,
    /// Google's stable subject id, once linked.
    pub oidc_sub: Option<String>,
    /// GitHub's id for the person, once linked (ADR 0039).
    pub github_id: Option<String>,
    /// Providers this person turned off for their account (ADR 0040), comma separated.
    pub signin_off: String,
    /// The email is proven to be theirs (ADR 0042): a link we mailed, or a Google or GitHub
    /// sign-in with it.
    pub email_verified: bool,
    /// They turned email alerts off for themselves (ADR 0042).
    pub alerts_off: bool,
}

/// The column that links an account to a sign-in provider: `google`, `github`.
fn provider_column(provider: &str) -> &'static str {
    match provider {
        "google" => "oidc_sub",
        "github" => "github_id",
        other => panic!("unknown sign-in provider {other}"),
    }
}

impl UserRow {
    /// The provider's id for this person, once linked.
    pub fn provider_id(&self, provider: &str) -> Option<&str> {
        match provider_column(provider) {
            "oidc_sub" => self.oidc_sub.as_deref(),
            _ => self.github_id.as_deref(),
        }
    }

    /// Did this person turn the provider off for their account (ADR 0040)?
    pub fn provider_off(&self, provider: &str) -> bool {
        self.signin_off.split(',').any(|p| p == provider)
    }

    /// An account made for Google sign-in only has an empty password hash.
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }
}

/// An open problem the server alerts about (ADR 0042).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertRow {
    pub key: String,
    pub kind: String,
    pub subject: String,
    pub detail: String,
    pub opened_at: i64,
    pub last_seen: i64,
    pub notified_at: Option<i64>,
}

const ALERT_COLS: &str = "key, kind, subject, detail, opened_at, last_seen, notified_at";

fn alert_row(r: &Row) -> rusqlite::Result<AlertRow> {
    Ok(AlertRow {
        key: r.get(0)?,
        kind: r.get(1)?,
        subject: r.get(2)?,
        detail: r.get(3)?,
        opened_at: r.get(4)?,
        last_seen: r.get(5)?,
        notified_at: r.get(6)?,
    })
}

/// The server's GitHub App (ADR 0037). The client secret, the webhook secret and the private
/// key are sealed with the master key.
#[derive(Clone, PartialEq, Eq)]
pub struct GithubAppRow {
    pub app_id: u64,
    /// The organization it was registered under; empty for a personal account.
    pub org: String,
    pub slug: String,
    pub name: String,
    pub owner: String,
    pub html_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub webhook_secret: String,
    pub pem: String,
    pub created_at: i64,
}

impl std::fmt::Debug for GithubAppRow {
    /// Never the secrets.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubAppRow")
            .field("app_id", &self.app_id)
            .field("slug", &self.slug)
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitConnectionRow {
    pub app: String,
    pub repo: String,
    pub branch: String,
    pub path: String,
    pub allow_forks: bool,
    pub installation_id: u64,
    pub created_by: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubDeliveryRow {
    pub id: String,
    pub event: String,
    pub received_at: i64,
    pub repo: String,
    pub outcome: String,
}

/// What `crabployd auth google set` stores. The client secret is sealed with the master key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcSettings {
    pub provider: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRow {
    pub id: String,
    /// `session` or `api_key`.
    pub kind: String,
    pub owner: String,
    pub label: String,
    pub role: crabploy_types::Role,
    pub created_at: i64,
    pub last_used: Option<i64>,
    pub expires_at: Option<i64>,
    pub revoked: bool,
    /// Source address of the login (sessions) or of the request that made the key.
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    /// For a rerolled API key: the id of the key it replaced.
    pub rolled_from: Option<String>,
    /// The lifetime in days an API key was created with, so a roll can keep the same policy.
    pub ttl_days: Option<i64>,
}

/// What `create_token` needs. Only the hash of the secret is stored, never the secret.
pub struct NewToken<'a> {
    pub id: &'a str,
    pub hash: &'a str,
    pub kind: &'a str,
    pub owner: &'a str,
    pub label: &'a str,
    pub role: crabploy_types::Role,
    pub expires_at: Option<i64>,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub rolled_from: Option<&'a str>,
    pub ttl_days: Option<i64>,
    /// The time to record as created (the daemon's clock, which tests may move).
    pub now: i64,
}

/// Which audit entries to list, newest first.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    /// Only entries at or after this time (unix seconds).
    pub since: Option<i64>,
    /// Only entries older than this id: the next page after the last one seen.
    pub before: Option<i64>,
    /// Only what this account did.
    pub actor: Option<String>,
    /// Only what happened to this app or its previews.
    pub app: Option<String>,
    pub kind: AuditKind,
    pub limit: usize,
}

/// The activity feed's filters: everything, what happened to apps, or who got in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuditKind {
    #[default]
    All,
    /// Deploys, rollbacks, restarts, redeploys, destroys, cleanups and env changes.
    Apps,
    /// Sign-ins and sign-outs, accounts, keys, sessions and the Owner role.
    Access,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRow {
    pub id: i64,
    pub at: i64,
    pub actor: String,
    pub token_id: Option<String>,
    pub action: String,
    pub target: String,
    pub result: String,
    pub detail: String,
    pub ip: Option<String>,
}

fn role_of(s: &str) -> crabploy_types::Role {
    // an unreadable role gets the least power, never more
    crabploy_types::Role::parse(s).unwrap_or(crabploy_types::Role::Developer)
}

fn user_row(r: &Row) -> rusqlite::Result<UserRow> {
    Ok(UserRow {
        username: r.get(0)?,
        role: role_of(&r.get::<_, String>(1)?),
        password_hash: r.get(2)?,
        created_at: r.get(3)?,
        last_login: r.get(4)?,
        email: r.get(5)?,
        oidc_sub: r.get(6)?,
        github_id: r.get(7)?,
        signin_off: r.get(8)?,
        email_verified: r.get::<_, i64>(9)? != 0,
        alerts_off: r.get::<_, i64>(10)? != 0,
    })
}

const USER_COLS: &str =
    "username, role, password_hash, created_at, last_login, email, oidc_sub, github_id, signin_off, email_verified, alerts_off";
const USER_COLS_BEFORE_MAIL: &str =
    "username, role, password_hash, created_at, last_login, email, oidc_sub, github_id, signin_off, 0 AS email_verified, 0 AS alerts_off";
const USER_COLS_BEFORE_SIGNIN_OFF: &str =
    "username, role, password_hash, created_at, last_login, email, oidc_sub, github_id, '' AS signin_off, 0 AS email_verified, 0 AS alerts_off";

const TOKEN_COLS: &str = "id, kind, owner, label, role, created_at, last_used, expires_at, revoked, ip, user_agent, rolled_from, ttl_days";

fn token_row(r: &Row) -> rusqlite::Result<TokenRow> {
    Ok(TokenRow {
        id: r.get(0)?,
        kind: r.get(1)?,
        owner: r.get(2)?,
        label: r.get(3)?,
        role: role_of(&r.get::<_, String>(4)?),
        created_at: r.get(5)?,
        last_used: r.get(6)?,
        expires_at: r.get(7)?,
        revoked: r.get::<_, i64>(8)? != 0,
        ip: r.get(9)?,
        user_agent: r.get(10)?,
        rolled_from: r.get(11)?,
        ttl_days: r.get(12)?,
    })
}

/// A username that already exists.
#[derive(Debug, PartialEq, Eq)]
pub struct Exists;

impl Store {
    pub fn count_users(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?)
    }

    /// Accounts that can manage the server: Owners and Admins. While there are none, the slice 1
    /// bootstrap key still works.
    pub fn count_admins(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM users WHERE role IN ('owner', 'admin')",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn count_owners(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store lock");
        Ok(
            conn.query_row("SELECT COUNT(*) FROM users WHERE role = 'owner'", [], |r| {
                r.get(0)
            })?,
        )
    }

    /// The name of the Owner (the oldest one, should there ever be several).
    pub fn owner_name(&self) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                "SELECT username FROM users WHERE role = 'owner' ORDER BY created_at, rowid LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Hand the Owner role from `from` to `to` in one step: there is never a moment with no
    /// Owner, or with the role on neither account. `from` becomes an Admin. False when either
    /// account is missing or `from` is not an Owner.
    pub fn transfer_owner(&self, from: &str, to: &str) -> Result<bool> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let is_owner: i64 = tx.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1 AND role = 'owner'",
            [from],
            |r| r.get(0),
        )?;
        let target_exists: i64 = tx.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            [to],
            |r| r.get(0),
        )?;
        if is_owner == 0 || target_exists == 0 || from == to {
            return Ok(false);
        }
        tx.execute("UPDATE users SET role = 'owner' WHERE username = ?1", [to])?;
        tx.execute(
            "UPDATE users SET role = 'admin' WHERE username = ?1",
            [from],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// A new account named by its email (ADR 0038), which is stored in lowercase as its key.
    /// `Ok(Err(Exists))` when an account has that email.
    pub fn create_user(
        &self,
        email: &str,
        role: crabploy_types::Role,
        password_hash: &str,
    ) -> Result<std::result::Result<(), Exists>> {
        let email = email.trim().to_lowercase();
        let conn = self.conn.lock().expect("store lock");
        match conn.execute(
            "INSERT INTO users (username, role, password_hash, created_at, email) VALUES (?1, ?2, ?3, ?4, ?1)",
            params![email, role.as_str(), password_hash, now_secs()],
        ) {
            Ok(_) => Ok(Ok(())),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Ok(Err(Exists))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn get_user(&self, username: &str) -> Result<Option<UserRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {} FROM users WHERE username = ?1", self.user_cols),
                [username],
                user_row,
            )
            .optional()?)
    }

    pub fn list_users(&self) -> Result<Vec<UserRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(&format!(
            "SELECT {} FROM users ORDER BY username",
            self.user_cols
        ))?;
        let rows = st
            .query_map([], user_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Removes the account and its sessions. API keys it created keep working (CI should not
    /// break because a person left); an admin can revoke them. False when there was no such user.
    pub fn delete_user(&self, username: &str) -> Result<bool> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM tokens WHERE owner = ?1 AND kind = 'session'",
            [username],
        )?;
        tx.execute("DELETE FROM mail_tokens WHERE username = ?1", [username])?;
        let n = tx.execute("DELETE FROM users WHERE username = ?1", [username])?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Revoke the live API keys that `owner` created. Returns how many.
    pub fn revoke_keys_of(&self, owner: &str) -> Result<usize> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE tokens SET revoked = 1 WHERE kind = 'api_key' AND owner = ?1 AND revoked = 0",
            [owner],
        )?)
    }

    /// Sets a new password and revokes the account's sessions (API keys it created keep working).
    pub fn set_password(&self, username: &str, password_hash: &str) -> Result<bool> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let n = tx.execute(
            "UPDATE users SET password_hash = ?2 WHERE username = ?1",
            params![username, password_hash],
        )?;
        tx.execute(
            "UPDATE tokens SET revoked = 1 WHERE owner = ?1 AND kind = 'session'",
            [username],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Sets a new password and revokes the account's other sessions: `keep` (the session that
    /// asked) stays signed in. API keys keep working.
    pub fn set_password_keeping(
        &self,
        username: &str,
        password_hash: &str,
        keep: &str,
    ) -> Result<bool> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let n = tx.execute(
            "UPDATE users SET password_hash = ?2 WHERE username = ?1",
            params![username, password_hash],
        )?;
        tx.execute(
            "UPDATE tokens SET revoked = 1 WHERE owner = ?1 AND kind = 'session' AND id <> ?2",
            params![username, keep],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    pub fn set_role(&self, username: &str, role: crabploy_types::Role) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE users SET role = ?2 WHERE username = ?1",
            params![username, role.as_str()],
        )? > 0)
    }

    /// Make `username` the only Owner (`crabployd reset-admin`, on the server itself): any other
    /// Owner becomes an Admin. False when the account does not exist.
    pub fn make_owner(&self, username: &str) -> Result<bool> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let n = tx.execute(
            "UPDATE users SET role = 'owner' WHERE username = ?1",
            [username],
        )?;
        if n > 0 {
            tx.execute(
                "UPDATE users SET role = 'admin' WHERE role = 'owner' AND username <> ?1",
                [username],
            )?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// A key never has more power than the account that made it. When `owner` is demoted, its
    /// keys that now exceed their role are lowered to it. Returns how many were lowered.
    pub fn cap_keys_of(&self, owner: &str, role: crabploy_types::Role) -> Result<usize> {
        let conn = self.conn.lock().expect("store lock");
        if role >= crabploy_types::Role::Admin {
            return Ok(0);
        }
        Ok(conn.execute(
            "UPDATE tokens SET role = 'developer'
             WHERE kind = 'api_key' AND owner = ?1 AND role = 'admin' AND revoked = 0",
            [owner],
        )?)
    }

    /// The account invited with (or set to) this email, compared without case.
    pub fn get_user_by_email(&self, email: &str) -> Result<Option<UserRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {} FROM users WHERE lower(email) = lower(?1)",
                    self.user_cols
                ),
                [email],
                user_row,
            )
            .optional()?)
    }

    /// The account linked to this id at a sign-in provider (`google`, `github`).
    pub fn get_user_by_provider(&self, provider: &str, id: &str) -> Result<Option<UserRow>> {
        let col = provider_column(provider);
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {} FROM users WHERE {col} = ?1", self.user_cols),
                [id],
                user_row,
            )
            .optional()?)
    }

    /// Give an account a new email (ADR 0038): the account is renamed to it, in lowercase, with
    /// its sessions, keys and every record that names it, in one transaction. Google and GitHub
    /// identities linked to another address are unlinked, so the new one links on its next
    /// sign-in there.
    /// `Ok(Ok(None))` when there is no such account, `Ok(Err(Exists))` when another has the email.
    pub fn set_email(
        &self,
        key: &str,
        email: &str,
    ) -> Result<std::result::Result<Option<String>, Exists>> {
        let new = email.trim().to_lowercase();
        // a store opened short of the email migration (`open_to_add_emails`) has no
        // `email_verified` column and no `mail_tokens` table yet
        let has_mail = self.schema_version() > mail_step();
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let found: Option<Option<String>> = tx
            .query_row("SELECT email FROM users WHERE username = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(old_email) = found else {
            return Ok(Ok(None));
        };
        let taken: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE username <> ?1 AND (username = ?2 OR lower(email) = ?2))",
            params![key, new],
            |r| r.get(0),
        )?;
        if taken {
            return Ok(Err(Exists));
        }
        let keep_links =
            old_email.as_deref().map(str::to_lowercase).as_deref() == Some(new.as_str());
        tx.execute(
            "UPDATE users SET username = ?2, email = ?2,
                    oidc_sub = CASE WHEN ?3 THEN oidc_sub ELSE NULL END,
                    github_id = CASE WHEN ?3 THEN github_id ELSE NULL END
             WHERE username = ?1",
            params![key, new, keep_links],
        )?;
        if has_mail && !keep_links {
            // a new address is not verified, and links mailed to the old one prove nothing
            tx.execute(
                "UPDATE users SET email_verified = 0 WHERE username = ?1",
                [&new],
            )?;
            tx.execute("DELETE FROM mail_tokens WHERE username = ?1", [key])?;
        }
        if key != new {
            for (table, column) in ACCOUNT_REFS {
                if *table == "mail_tokens" && !has_mail {
                    continue;
                }
                tx.execute(
                    &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                    params![key, new],
                )?;
            }
        }
        tx.commit()?;
        Ok(Ok(Some(new)))
    }

    /// Link a provider's id for the person to an account that has none there yet. False when the
    /// account is missing or already linked (to anyone).
    pub fn link_provider(&self, provider: &str, username: &str, id: &str) -> Result<bool> {
        let col = provider_column(provider);
        let conn = self.conn.lock().expect("store lock");
        match conn.execute(
            &format!("UPDATE users SET {col} = ?2 WHERE username = ?1 AND {col} IS NULL"),
            params![username, id],
        ) {
            Ok(n) => Ok(n > 0),
            // the id is linked to another account already
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Google's link ([`Store::link_provider`] for `google`).
    pub fn link_sub(&self, username: &str, sub: &str) -> Result<bool> {
        self.link_provider("google", username, sub)
    }

    /// Turn a sign-in provider off or on for one account (ADR 0040). Off also unlinks it, so it
    /// neither signs this person in nor links again by email until turned on. False when the
    /// account is missing.
    pub fn set_provider_off(&self, provider: &str, username: &str, off: bool) -> Result<bool> {
        let col = provider_column(provider);
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let found: Option<String> = tx
            .query_row(
                "SELECT signin_off FROM users WHERE username = ?1",
                [username],
                |r| r.get(0),
            )
            .optional()?;
        let Some(list) = found else {
            return Ok(false);
        };
        let mut set: Vec<&str> = list
            .split(',')
            .filter(|p| !p.is_empty() && *p != provider)
            .collect();
        if off {
            set.push(provider);
            set.sort_unstable();
            tx.execute(
                &format!("UPDATE users SET {col} = NULL WHERE username = ?1"),
                [username],
            )?;
        }
        tx.execute(
            "UPDATE users SET signin_off = ?2 WHERE username = ?1",
            params![username, set.join(",")],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Unlink every sign-in provider from an account (recovery after a break-in): each links
    /// again, by email, on the next sign-in there. True when something was linked.
    pub fn unlink_providers(&self, username: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE users SET oidc_sub = NULL, github_id = NULL
             WHERE username = ?1 AND (oidc_sub IS NOT NULL OR github_id IS NOT NULL)",
            [username],
        )? > 0)
    }

    // ---- email (ADR 0042) ----------------------------------------------------------------

    /// Mark the account's email as proven to be theirs.
    pub fn set_email_verified(&self, username: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE users SET email_verified = 1 WHERE username = ?1",
            [username],
        )? > 0)
    }

    /// Turn email alerts off (or on again) for one person.
    pub fn set_alerts_off(&self, username: &str, off: bool) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE users SET alerts_off = ?2 WHERE username = ?1",
            params![username, off as i64],
        )? > 0)
    }

    /// Keep a one-time link's hash. A new link of the same kind for the account replaces the
    /// older ones, so only the latest email works. Expired links of everyone go at the same time.
    pub fn mail_token_create(
        &self,
        hash: &str,
        kind: &str,
        username: &str,
        email: &str,
        now: i64,
        expires_at: i64,
    ) -> Result<()> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM mail_tokens WHERE expires_at <= ?1", [now])?;
        tx.execute(
            "DELETE FROM mail_tokens WHERE username = ?1 AND kind = ?2",
            params![username, kind],
        )?;
        tx.execute(
            "INSERT INTO mail_tokens (hash, kind, username, email, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![hash, kind, username, email, now, expires_at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Use a one-time link: `(account, email)` when it is one of `kinds`, not expired, and the
    /// account still has that email. It is deleted either way (used or useless).
    pub fn mail_token_take(
        &self,
        hash: &str,
        kinds: &[&str],
        now: i64,
    ) -> Result<Option<(String, String, String)>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let row: Option<(String, String, String, i64)> = tx
            .query_row(
                "SELECT kind, username, email, expires_at FROM mail_tokens WHERE hash = ?1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((kind, username, email, expires_at)) = row else {
            return Ok(None);
        };
        if !kinds.contains(&kind.as_str()) {
            // a verify link is no password link: leave it for its own page
            return Ok(None);
        }
        tx.execute("DELETE FROM mail_tokens WHERE hash = ?1", [hash])?;
        let current: Option<String> = tx
            .query_row(
                "SELECT email FROM users WHERE username = ?1",
                [&username],
                |r| r.get(0),
            )
            .optional()?;
        tx.commit()?;
        if expires_at <= now || current.as_deref() != Some(email.as_str()) {
            return Ok(None);
        }
        Ok(Some((kind, username, email)))
    }

    /// Open a problem, or see it again. True when it is new (nobody was told yet).
    pub fn alert_open(
        &self,
        key: &str,
        kind: &str,
        subject: &str,
        detail: &str,
        now: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        let n = conn.execute(
            "INSERT INTO alerts (key, kind, subject, detail, opened_at, last_seen) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (key) DO NOTHING",
            params![key, kind, subject, detail, now],
        )?;
        if n == 0 {
            conn.execute(
                "UPDATE alerts SET last_seen = ?2, detail = ?3 WHERE key = ?1",
                params![key, now, detail],
            )?;
        }
        Ok(n > 0)
    }

    /// Record that the people were told about a problem.
    pub fn alert_notified(&self, key: &str, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE alerts SET notified_at = ?2 WHERE key = ?1",
            params![key, now],
        )?;
        Ok(())
    }

    /// Close a problem: the open one, if there was one.
    pub fn alert_close(&self, key: &str) -> Result<Option<AlertRow>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let row = tx
            .query_row(
                &format!("SELECT {ALERT_COLS} FROM alerts WHERE key = ?1"),
                [key],
                alert_row,
            )
            .optional()?;
        tx.execute("DELETE FROM alerts WHERE key = ?1", [key])?;
        tx.commit()?;
        Ok(row)
    }

    /// The open problems, oldest first.
    pub fn alerts_open(&self) -> Result<Vec<AlertRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(&format!(
            "SELECT {ALERT_COLS} FROM alerts ORDER BY opened_at, key"
        ))?;
        let rows = st
            .query_map([], alert_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Owners that have a password (so they can sign in without Google).
    pub fn owners_with_password(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM users WHERE role = 'owner' AND password_hash <> ''",
            [],
            |r| r.get(0),
        )?)
    }

    const OIDC_KEY: &'static str = "oidc_google";

    /// The Google sign-in settings, with the client secret unsealed.
    pub fn oidc_get(&self) -> Result<Option<OidcSettings>> {
        let Some(text) = self.meta_get(Self::OIDC_KEY)? else {
            return Ok(None);
        };
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| StoreError::Corrupt(format!("oidc settings: {e}")))?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
        let secret = self
            .cipher
            .open_text(Self::OIDC_KEY, &s("client_secret"))
            .map_err(|e| StoreError::Corrupt(format!("oidc settings: {e}")))?
            .unwrap_or_default();
        Ok(Some(OidcSettings {
            provider: s("provider"),
            issuer: s("issuer"),
            client_id: s("client_id"),
            client_secret: secret,
            updated_at: v.get("updated_at").and_then(|x| x.as_i64()).unwrap_or(0),
        }))
    }

    pub fn oidc_set(&self, o: &OidcSettings) -> Result<()> {
        let v = serde_json::json!({
            "provider": o.provider,
            "issuer": o.issuer,
            "client_id": o.client_id,
            "client_secret": self.cipher.seal_text(Self::OIDC_KEY, &o.client_secret),
            "updated_at": o.updated_at,
        });
        self.meta_set(Self::OIDC_KEY, &v.to_string())
    }

    const GITHUB_TOKEN_KEY: &'static str = "github_token";

    /// The GitHub token the server uses to find and download releases while the repository is
    /// private (ADR 0036), unsealed. Sealed at rest like server envs.
    pub fn github_token_get(&self) -> Result<Option<String>> {
        let Some(sealed) = self.meta_get(Self::GITHUB_TOKEN_KEY)? else {
            return Ok(None);
        };
        self.cipher
            .open_text(Self::GITHUB_TOKEN_KEY, &sealed)
            .map_err(|e| StoreError::Corrupt(format!("github token: {e}")))
            .map(|t| t.filter(|t| !t.is_empty()))
    }

    /// Store (sealed) or, with None, remove the GitHub token.
    pub fn github_token_set(&self, token: Option<&str>) -> Result<()> {
        match token {
            Some(t) => self.meta_set(
                Self::GITHUB_TOKEN_KEY,
                &self.cipher.seal_text(Self::GITHUB_TOKEN_KEY, t),
            ),
            None => {
                let conn = self.conn.lock().expect("store lock");
                conn.execute("DELETE FROM meta WHERE key = ?1", [Self::GITHUB_TOKEN_KEY])?;
                Ok(())
            }
        }
    }

    /// A consistent copy of the database at `db` (what is still in its write-ahead log included)
    /// into the new file `dest`, owner-only. Safe while the daemon runs. Used before an upgrade.
    pub fn copy_to(db: &Path, dest: &Path) -> Result<()> {
        if dest.exists() {
            return Err(StoreError::Corrupt(format!(
                "{} already exists",
                dest.display()
            )));
        }
        let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// The schema version of the database at `path`, without changing it.
    pub fn schema_of(path: &Path) -> Result<usize> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize)
    }

    /// How many migrations this build knows.
    pub fn latest_schema() -> usize {
        MIGRATIONS.len()
    }

    pub fn oidc_remove(&self) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute("DELETE FROM meta WHERE key = ?1", [Self::OIDC_KEY])? > 0)
    }

    pub fn touch_login(&self, username: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE users SET last_login = ?2 WHERE username = ?1",
            params![username, now_secs()],
        )?;
        Ok(())
    }

    /// Store a token by the hash of its secret; the secret itself is never stored.
    #[allow(clippy::too_many_arguments)]
    pub fn create_token(&self, t: &NewToken<'_>) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO tokens (id, hash, kind, owner, label, role, created_at, expires_at,
                                 ip, user_agent, rolled_from, ttl_days)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                t.id,
                t.hash,
                t.kind,
                t.owner,
                t.label,
                t.role.as_str(),
                t.now,
                t.expires_at,
                t.ip,
                t.user_agent,
                t.rolled_from,
                t.ttl_days
            ],
        )?;
        Ok(())
    }

    pub fn token_by_hash(&self, hash: &str) -> Result<Option<TokenRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {TOKEN_COLS} FROM tokens WHERE hash = ?1"),
                [hash],
                token_row,
            )
            .optional()?)
    }

    pub fn get_token(&self, id: &str) -> Result<Option<TokenRow>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                &format!("SELECT {TOKEN_COLS} FROM tokens WHERE id = ?1"),
                [id],
                token_row,
            )
            .optional()?)
    }

    /// Record use at `now`, and slide the expiry forward when one is given.
    pub fn touch_token(&self, id: &str, new_expiry: Option<i64>, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        match new_expiry {
            Some(e) => conn.execute(
                "UPDATE tokens SET last_used = ?2, expires_at = ?3 WHERE id = ?1",
                params![id, now, e],
            )?,
            None => conn.execute(
                "UPDATE tokens SET last_used = ?2 WHERE id = ?1",
                params![id, now],
            )?,
        };
        Ok(())
    }

    /// False when there is no such token. Revoking twice is fine.
    pub fn revoke_token(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute("UPDATE tokens SET revoked = 1 WHERE id = ?1", [id])? > 0)
    }

    /// Revokes every token, session or key, that is not already revoked. Returns how many.
    pub fn revoke_all_tokens(&self) -> Result<usize> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute("UPDATE tokens SET revoked = 1 WHERE revoked = 0", [])?)
    }

    /// Sessions, newest first. `owner` limits them to one account. Unless `include_inactive`,
    /// revoked and expired sessions are left out.
    pub fn list_sessions(
        &self,
        owner: Option<&str>,
        include_inactive: bool,
        now: i64,
    ) -> Result<Vec<TokenRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut sql = format!("SELECT {TOKEN_COLS} FROM tokens WHERE kind = 'session'");
        if owner.is_some() {
            sql.push_str(" AND owner = ?1");
        }
        if !include_inactive {
            sql.push_str(&format!(
                " AND revoked = 0 AND (expires_at IS NULL OR expires_at > {now})"
            ));
        }
        sql.push_str(" ORDER BY created_at DESC, id");
        let mut st = conn.prepare(&sql)?;
        let rows = match owner {
            Some(o) => st.query_map([o], token_row)?,
            None => st.query_map([], token_row)?,
        }
        .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Revoke every live session of `owner`, except `keep` when given. Returns how many.
    pub fn revoke_sessions_of(&self, owner: &str, keep: Option<&str>) -> Result<usize> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE tokens SET revoked = 1
             WHERE kind = 'session' AND owner = ?1 AND revoked = 0 AND id <> ?2",
            params![owner, keep.unwrap_or("")],
        )?)
    }

    /// Revoke live API keys by owner and/or label (at least one is required by the caller).
    /// Returns the ids that were revoked.
    pub fn revoke_keys_where(
        &self,
        owner: Option<&str>,
        label: Option<&str>,
        may: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let ids: Vec<String> = {
            let mut st = tx.prepare(
                "SELECT id, owner FROM tokens
                 WHERE kind = 'api_key' AND revoked = 0
                   AND (?1 IS NULL OR owner = ?1) AND (?2 IS NULL OR label = ?2)
                 ORDER BY created_at, id",
            )?;
            let rows = st
                .query_map(params![owner, label], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<Vec<(String, String)>, _>>()?;
            rows.into_iter()
                .filter(|(_, o)| may(o))
                .map(|(id, _)| id)
                .collect()
        };
        for id in &ids {
            tx.execute("UPDATE tokens SET revoked = 1 WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Set a new expiry on a token (used to end a rolled key after its grace period).
    pub fn set_token_expiry(&self, id: &str, expires_at: i64) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE tokens SET expires_at = ?2 WHERE id = ?1",
            params![id, expires_at],
        )? > 0)
    }

    pub fn list_tokens(&self, include_sessions: bool) -> Result<Vec<TokenRow>> {
        let conn = self.conn.lock().expect("store lock");
        let sql = if include_sessions {
            format!("SELECT {TOKEN_COLS} FROM tokens ORDER BY created_at DESC, id")
        } else {
            format!("SELECT {TOKEN_COLS} FROM tokens WHERE kind = 'api_key' ORDER BY created_at DESC, id")
        };
        let mut st = conn.prepare(&sql)?;
        let rows = st
            .query_map([], token_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_audit(
        &self,
        actor: &str,
        token_id: Option<&str>,
        action: &str,
        target: &str,
        result: &str,
        detail: &str,
        ip: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO audit (at, actor, token_id, action, target, result, detail, ip)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                now_secs(),
                actor,
                token_id,
                action,
                target,
                result,
                detail,
                ip
            ],
        )?;
        // keep the log bounded: every 1000th record, drop everything but the newest 200 000
        let id = conn.last_insert_rowid();
        if id % 1000 == 0 {
            conn.execute("DELETE FROM audit WHERE id <= ?1", [id - 200_000])?;
        }
        Ok(())
    }

    /// Newest first. `since` is a unix time; `limit` caps the rows.
    pub fn list_audit(&self, f: &AuditFilter) -> Result<Vec<AuditRow>> {
        let conn = self.conn.lock().expect("store lock");
        // An app's entries are its own and its previews' (`shop--pr-4`). `_` and `%` are LIKE
        // wildcards, so the prefix is escaped.
        let app_prefix = f.app.as_ref().map(|a| {
            format!(
                "{}--%",
                a.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        });
        let kind = match f.kind {
            AuditKind::All => "1",
            AuditKind::Apps => {
                "(action IN ('deploy','rollback','restart','redeploy','destroy','cleanup','extend') \
                  OR action LIKE 'env.%')"
            }
            AuditKind::Access => {
                "(action LIKE 'login%' OR action = 'logout' OR action LIKE 'user.%' \
                  OR action LIKE 'key.%' OR action LIKE 'session.%' OR action LIKE 'owner.%')"
            }
        };
        let sql = format!(
            "SELECT id, at, actor, token_id, action, target, result, detail, ip FROM audit
             WHERE at >= ?1 AND id < ?2
               AND (?3 IS NULL OR actor = ?3)
               AND (?4 IS NULL OR target = ?4 OR target LIKE ?5 ESCAPE '\\')
               AND {kind}
             ORDER BY id DESC LIMIT ?6"
        );
        let mut st = conn.prepare(&sql)?;
        let rows = st
            .query_map(
                params![
                    f.since.unwrap_or(0),
                    f.before.unwrap_or(i64::MAX),
                    f.actor,
                    f.app,
                    app_prefix,
                    f.limit as i64
                ],
                |r| {
                    Ok(AuditRow {
                        id: r.get(0)?,
                        at: r.get(1)?,
                        actor: r.get(2)?,
                        token_id: r.get(3)?,
                        action: r.get(4)?,
                        target: r.get(5)?,
                        result: r.get(6)?,
                        detail: r.get(7)?,
                        ip: r.get(8)?,
                    })
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // ---- server envs (ADR 0029) ---------------------------------------------------------------

    /// Record who made a deploy (after it went live).
    pub fn set_deploy_by(&self, id: &str, by: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE deploys SET created_by = ?2 WHERE id = ?1",
            params![id, by],
        )?;
        Ok(())
    }

    /// The newest deploy of an app, whatever happened to it: `(status, created_at)`.
    pub fn newest_deploy_of(&self, app: &str) -> Result<Option<(String, i64)>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                "SELECT status, created_at FROM deploys WHERE app = ?1 ORDER BY created_at DESC, id DESC LIMIT 1",
                [app],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Seal the environments of deploys made before the server envs existed. Runs at every start
    /// and does nothing once every row is sealed.
    fn seal_old_environments(&self) -> Result<()> {
        let mut conn = self.conn.lock().expect("store lock");
        let rows: Vec<(String, String)> = {
            let mut st =
                conn.prepare("SELECT id, env_json FROM deploys WHERE env_json NOT LIKE 'enc1:%'")?;
            let r = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            r
        };
        if rows.is_empty() {
            return Ok(());
        }
        let tx = conn.transaction()?;
        for (id, plain) in rows {
            tx.execute(
                "UPDATE deploys SET env_json = ?2 WHERE id = ?1",
                params![id, self.cipher.seal_text(&id, &plain)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn env_aad(app: &str, key: &str, target: crabploy_types::EnvTarget) -> String {
        format!("env\0{app}\0{key}\0{}", target.as_str())
    }

    /// The names of an app's server envs with scope and target, never the values.
    pub fn env_list(&self, app: &str) -> Result<Vec<EnvRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(
            "SELECT key, scope, target, updated_by, updated_at FROM server_envs WHERE app = ?1 ORDER BY key, target",
        )?;
        let rows = st
            .query_map([app], |r| {
                Ok(EnvRow {
                    key: r.get(0)?,
                    scope: crabploy_types::EnvScope::parse(&r.get::<_, String>(1)?)
                        .unwrap_or_default(),
                    target: crabploy_types::EnvTarget::parse(&r.get::<_, String>(2)?)
                        .unwrap_or_default(),
                    updated_by: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn open_env_value(
        &self,
        app: &str,
        key: &str,
        target: crabploy_types::EnvTarget,
        text: &str,
    ) -> Result<String> {
        self.cipher
            .open_text(&Self::env_aad(app, key, target), text)
            .map_err(StoreError::Corrupt)?
            .ok_or_else(|| StoreError::Corrupt("a stored value is not sealed".into()))
    }

    /// Every row of one name, opened: `(target, scope, value)`.
    pub fn env_rows_of(
        &self,
        app: &str,
        key: &str,
    ) -> Result<Vec<(crabploy_types::EnvTarget, crabploy_types::EnvScope, String)>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(
            "SELECT target, scope, value_enc FROM server_envs WHERE app = ?1 AND key = ?2 ORDER BY target",
        )?;
        let rows = st
            .query_map(params![app, key], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for (t, sc, enc) in rows {
            let target = crabploy_types::EnvTarget::parse(&t).unwrap_or_default();
            out.push((
                target,
                crabploy_types::EnvScope::parse(&sc).unwrap_or_default(),
                self.open_env_value(app, key, target, &enc)?,
            ));
        }
        Ok(out)
    }

    /// The value of one row of one target, with its scope.
    pub fn env_get(
        &self,
        app: &str,
        key: &str,
        target: crabploy_types::EnvTarget,
    ) -> Result<Option<(crabploy_types::EnvScope, String)>> {
        Ok(self
            .env_rows_of(app, key)?
            .into_iter()
            .find(|(t, ..)| *t == target)
            .map(|(_, sc, v)| (sc, v)))
    }

    /// What a deploy for `deploy` (`Production` or `Preview`) sees: the rows for `all` with the
    /// rows for that target over them, split by scope.
    fn effective_in(
        &self,
        conn: &Connection,
        app: &str,
        deploy: crabploy_types::EnvTarget,
    ) -> Result<BTreeMap<String, (crabploy_types::EnvScope, String)>> {
        let mut st = conn.prepare(
            "SELECT key, target, scope, value_enc FROM server_envs
             WHERE app = ?1 AND target IN ('all', ?2)
             ORDER BY CASE target WHEN 'all' THEN 0 ELSE 1 END",
        )?;
        let rows = st
            .query_map(params![app, deploy.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = BTreeMap::new();
        for (key, t, sc, enc) in rows {
            let target = crabploy_types::EnvTarget::parse(&t).unwrap_or_default();
            let value = self.open_env_value(app, &key, target, &enc)?;
            // the target-specific row comes later in the order and replaces the one for `all`
            out.insert(
                key,
                (
                    crabploy_types::EnvScope::parse(&sc).unwrap_or_default(),
                    value,
                ),
            );
        }
        Ok(out)
    }

    /// The environment of an app as a deploy for `deploy` sees it, read in one step together with
    /// the revisions of that target.
    pub fn env_snapshot(
        &self,
        app: &str,
        deploy: crabploy_types::EnvTarget,
    ) -> Result<EnvSnapshot> {
        let conn = self.conn.lock().expect("store lock");
        let mut snap = EnvSnapshot::default();
        for (key, (scope, value)) in self.effective_in(&conn, app, deploy)? {
            match scope {
                crabploy_types::EnvScope::Build => snap.build.insert(key, value),
                crabploy_types::EnvScope::Runtime => snap.runtime.insert(key, value),
            };
        }
        (snap.runtime_rev, snap.build_rev) = Self::revs_in(&conn, app, deploy)?;
        Ok(snap)
    }

    fn revs_in(
        conn: &Connection,
        app: &str,
        deploy: crabploy_types::EnvTarget,
    ) -> Result<(i64, i64)> {
        let (a, b) = if deploy == crabploy_types::EnvTarget::Preview {
            ("preview_runtime_rev", "preview_build_rev")
        } else {
            ("prod_runtime_rev", "prod_build_rev")
        };
        Ok(conn
            .query_row(
                &format!("SELECT {a}, {b} FROM env_revs WHERE app = ?1"),
                [app],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, 0)))
    }

    /// The revisions of an app's server envs for deploys of this target, now.
    pub fn env_revs(&self, app: &str, deploy: crabploy_types::EnvTarget) -> Result<(i64, i64)> {
        let conn = self.conn.lock().expect("store lock");
        Self::revs_in(&conn, app, deploy)
    }

    /// Apply a set of changes in one transaction. Whether production or preview deploys are
    /// behind is decided by comparing what each of them would SEE before and after: a value set to
    /// its current text, or a value for `all` that a preview-only row shadows, moves nothing.
    #[allow(clippy::type_complexity)]
    pub fn env_change(
        &self,
        app: &str,
        sets: &[(
            String,
            String,
            crabploy_types::EnvScope,
            crabploy_types::EnvTarget,
        )],
        removes: &[(String, crabploy_types::EnvTarget)],
        by: &str,
        now: i64,
    ) -> Result<EnvChanged> {
        self.env_change_renaming(app, &[], sets, removes, by, now)
    }

    /// [`Self::env_change`] with renames first, all in one transaction: a row is never gone, never
    /// there under both names, and a refused rename leaves everything as it was.
    pub fn env_change_renaming(
        &self,
        app: &str,
        renames: &[EnvRenameRow],
        sets: &[(
            String,
            String,
            crabploy_types::EnvScope,
            crabploy_types::EnvTarget,
        )],
        removes: &[(String, crabploy_types::EnvTarget)],
        by: &str,
        now: i64,
    ) -> Result<EnvChanged> {
        use crabploy_types::{EnvScope, EnvTarget};
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let before: Vec<_> = EnvTarget::EACH
            .iter()
            .map(|t| self.effective_in(&tx, app, *t))
            .collect::<Result<_>>()?;
        let mut out = EnvChanged::default();
        for r in renames {
            let row = |key: &str, target: EnvTarget| -> Result<Option<(String, String)>> {
                Ok(tx
                    .query_row(
                        "SELECT scope, value_enc FROM server_envs WHERE app = ?1 AND key = ?2 AND target = ?3",
                        params![app, key, target.as_str()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?)
            };
            // returning without a commit rolls back what was done so far
            let refuse = |why| EnvChanged {
                refused: Some(why),
                ..EnvChanged::default()
            };
            let Some((old_scope, enc)) = row(&r.key, r.target)? else {
                return Ok(refuse(RenameRefused::Missing(r.key.clone(), r.target)));
            };
            let stays = r.to == r.key && r.to_target == r.target;
            if !stays && row(&r.to, r.to_target)?.is_some() {
                return Ok(refuse(RenameRefused::Taken(r.to.clone(), r.to_target)));
            }
            let scope = r.scope.unwrap_or(if old_scope == EnvScope::Build.as_str() {
                EnvScope::Build
            } else {
                EnvScope::Runtime
            });
            if stays && scope.as_str() == old_scope {
                continue;
            }
            // the seal is bound to the name and the target, so the value is sealed again for them
            let value = self.open_env_value(app, &r.key, r.target, &enc)?;
            tx.execute(
                "UPDATE server_envs SET key = ?4, scope = ?5, value_enc = ?6, updated_by = ?7, updated_at = ?8, target = ?9
                 WHERE app = ?1 AND key = ?2 AND target = ?3",
                params![
                    app,
                    r.key,
                    r.target.as_str(),
                    r.to,
                    scope.as_str(),
                    self.cipher
                        .seal_text(&Self::env_aad(app, &r.to, r.to_target), &value),
                    by,
                    now,
                    r.to_target.as_str()
                ],
            )?;
            if stays {
                out.set.push((r.key.clone(), r.target));
            } else {
                out.moved.push(EnvMoved {
                    key: r.key.clone(),
                    target: r.target,
                    to: r.to.clone(),
                    to_target: r.to_target,
                    scope,
                });
            }
        }
        for (key, value, scope, target) in sets {
            let old: Option<(String, String)> = tx
                .query_row(
                    "SELECT scope, value_enc FROM server_envs WHERE app = ?1 AND key = ?2 AND target = ?3",
                    params![app, key, target.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let same = match &old {
                Some((old_scope, enc)) => {
                    old_scope == scope.as_str()
                        && self
                            .open_env_value(app, key, *target, enc)
                            .is_ok_and(|v| &v == value)
                }
                None => false,
            };
            if same {
                continue;
            }
            tx.execute(
                "INSERT INTO server_envs (app, key, target, scope, value_enc, updated_by, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(app, key, target) DO UPDATE SET scope = excluded.scope,
                     value_enc = excluded.value_enc, updated_by = excluded.updated_by,
                     updated_at = excluded.updated_at",
                params![
                    app,
                    key,
                    target.as_str(),
                    scope.as_str(),
                    self.cipher
                        .seal_text(&Self::env_aad(app, key, *target), value),
                    by,
                    now
                ],
            )?;
            if !out.set.contains(&(key.clone(), *target)) {
                out.set.push((key.clone(), *target));
            }
        }
        for (key, target) in removes {
            let n = tx.execute(
                "DELETE FROM server_envs WHERE app = ?1 AND key = ?2 AND target = ?3",
                params![app, key, target.as_str()],
            )?;
            if n > 0 {
                out.removed.push((key.clone(), *target));
            }
        }
        for (i, t) in EnvTarget::EACH.iter().enumerate() {
            let after = self.effective_in(&tx, app, *t)?;
            let split = |m: &BTreeMap<String, (crabploy_types::EnvScope, String)>,
                         sc: crabploy_types::EnvScope| {
                m.iter()
                    .filter(|(_, (s, _))| *s == sc)
                    .map(|(k, (_, v))| (k.clone(), v.clone()))
                    .collect::<BTreeMap<_, _>>()
            };
            use crabploy_types::EnvScope::{Build, Runtime};
            let rt = split(&before[i], Runtime) != split(&after, Runtime);
            let bd = split(&before[i], Build) != split(&after, Build);
            out.effective.push((*t, rt, bd));
            if rt || bd {
                let (a, b) = if *t == EnvTarget::Preview {
                    ("preview_runtime_rev", "preview_build_rev")
                } else {
                    ("prod_runtime_rev", "prod_build_rev")
                };
                tx.execute("INSERT OR IGNORE INTO env_revs (app) VALUES (?1)", [app])?;
                tx.execute(
                    &format!("UPDATE env_revs SET {a} = {a} + ?2, {b} = {b} + ?3 WHERE app = ?1"),
                    params![app, i64::from(rt), i64::from(bd)],
                )?;
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Remove every server env of an app (when the app is destroyed).
    pub fn env_delete_app(&self, app: &str) -> Result<usize> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute("DELETE FROM env_revs WHERE app = ?1", [app])?;
        Ok(conn.execute("DELETE FROM server_envs WHERE app = ?1", [app])?)
    }

    /// A consistent copy of the whole database in a new file (`VACUUM INTO`), safe while the
    /// daemon keeps writing. `dest` must not exist.
    pub fn snapshot_to(&self, dest: &Path) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
        Ok(())
    }

    /// The text of the master key file, to carry it inside the encrypted backup (ADR 0029).
    pub fn master_key_text(&self) -> String {
        self.cipher.to_file_text()
    }

    /// `PRAGMA integrity_check`: Ok when SQLite reports no problem.
    pub fn integrity_check(&self) -> std::result::Result<(), String> {
        let conn = self.conn.lock().expect("store lock");
        let r: String = conn
            .pragma_query_value(None, "integrity_check", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if r == "ok" {
            Ok(())
        } else {
            Err(r)
        }
    }

    // ---- GitHub (ADR 0037) ---------------------------------------------------------------------

    const GITHUB_KEY: &'static str = "github_app";

    /// The server's GitHub App, with its secrets unsealed.
    pub fn github_app_get(&self) -> Result<Option<GithubAppRow>> {
        let Some(text) = self.meta_get(Self::GITHUB_KEY)? else {
            return Ok(None);
        };
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| StoreError::Corrupt(format!("github app: {e}")))?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
        let open = |k: &str| -> Result<String> {
            Ok(self
                .cipher
                .open_text(&format!("{}:{k}", Self::GITHUB_KEY), &s(k))
                .map_err(|e| StoreError::Corrupt(format!("github app: {e}")))?
                .unwrap_or_default())
        };
        Ok(Some(GithubAppRow {
            app_id: v.get("app_id").and_then(|x| x.as_u64()).unwrap_or(0),
            org: s("org"),
            slug: s("slug"),
            name: s("name"),
            owner: s("owner"),
            html_url: s("html_url"),
            client_id: s("client_id"),
            client_secret: open("client_secret")?,
            webhook_secret: open("webhook_secret")?,
            pem: open("pem")?,
            created_at: v.get("created_at").and_then(|x| x.as_i64()).unwrap_or(0),
        }))
    }

    pub fn github_app_set(&self, a: &GithubAppRow) -> Result<()> {
        let seal = |k: &str, plain: &str| {
            self.cipher
                .seal_text(&format!("{}:{k}", Self::GITHUB_KEY), plain)
        };
        let v = serde_json::json!({
            "app_id": a.app_id,
            "org": a.org,
            "slug": a.slug,
            "name": a.name,
            "owner": a.owner,
            "html_url": a.html_url,
            "client_id": a.client_id,
            "client_secret": seal("client_secret", &a.client_secret),
            "webhook_secret": seal("webhook_secret", &a.webhook_secret),
            "pem": seal("pem", &a.pem),
            "created_at": a.created_at,
        });
        self.meta_set(Self::GITHUB_KEY, &v.to_string())
    }

    /// Forget the GitHub App (its secrets with it). Connections stay, inert, until it is set up
    /// again or they are removed.
    pub fn github_app_remove(&self) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute("DELETE FROM meta WHERE key = ?1", [Self::GITHUB_KEY])? > 0)
    }

    pub fn git_connect(&self, c: &GitConnectionRow) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO github_connections (app, repo, branch, path, allow_forks, installation_id, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(app) DO UPDATE SET repo = excluded.repo, branch = excluded.branch,
               path = excluded.path, allow_forks = excluded.allow_forks,
               installation_id = excluded.installation_id, created_by = excluded.created_by,
               created_at = excluded.created_at",
            params![
                c.app,
                c.repo,
                c.branch,
                c.path,
                c.allow_forks as i64,
                c.installation_id as i64,
                c.created_by,
                c.created_at
            ],
        )?;
        Ok(())
    }

    pub fn git_disconnect(&self, app: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute("DELETE FROM github_connections WHERE app = ?1", [app])? > 0)
    }

    pub fn git_connection(&self, app: &str) -> Result<Option<GitConnectionRow>> {
        Ok(self
            .git_connections_where("app = ?1", app)?
            .into_iter()
            .next())
    }

    /// The apps connected to a repository (`owner/name`, any case).
    pub fn git_connections_for(&self, repo: &str) -> Result<Vec<GitConnectionRow>> {
        self.git_connections_where("lower(repo) = lower(?1)", repo)
    }

    pub fn git_connections(&self) -> Result<Vec<GitConnectionRow>> {
        self.git_connections_where("?1 = ?1", "")
    }

    fn git_connections_where(&self, cond: &str, arg: &str) -> Result<Vec<GitConnectionRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(&format!(
            "SELECT app, repo, branch, path, allow_forks, installation_id, created_by, created_at
             FROM github_connections WHERE {cond} ORDER BY app"
        ))?;
        let rows = st
            .query_map([arg], |r| {
                Ok(GitConnectionRow {
                    app: r.get(0)?,
                    repo: r.get(1)?,
                    branch: r.get(2)?,
                    path: r.get(3)?,
                    allow_forks: r.get::<_, i64>(4)? != 0,
                    installation_id: r.get::<_, i64>(5)? as u64,
                    created_by: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Record a verified delivery. `false`: its id was seen before (a replay), nothing written.
    /// Keeps the newest 1000.
    pub fn github_delivery_new(&self, id: &str, event: &str, repo: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        let n = conn.execute(
            "INSERT OR IGNORE INTO github_deliveries (id, event, received_at, repo) VALUES (?1, ?2, ?3, ?4)",
            params![id, event, now_secs(), repo],
        )?;
        conn.execute(
            "DELETE FROM github_deliveries WHERE id NOT IN
               (SELECT id FROM github_deliveries ORDER BY received_at DESC LIMIT 1000)",
            [],
        )?;
        Ok(n == 1)
    }

    pub fn github_delivery_outcome(&self, id: &str, outcome: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE github_deliveries SET outcome = ?2 WHERE id = ?1",
            params![id, outcome],
        )?;
        Ok(())
    }

    /// The newest deliveries for a repository (any repository with an empty `repo`).
    pub fn github_deliveries(&self, repo: &str, limit: usize) -> Result<Vec<GithubDeliveryRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(
            "SELECT id, event, received_at, repo, outcome FROM github_deliveries
             WHERE ?1 = '' OR lower(repo) = lower(?1)
             ORDER BY received_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = st
            .query_map(params![repo, limit as i64], |r| {
                Ok(GithubDeliveryRow {
                    id: r.get(0)?,
                    event: r.get(1)?,
                    received_at: r.get(2)?,
                    repo: r.get(3)?,
                    outcome: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn github_pr_comment(&self, repo: &str, pr: u64, app: &str) -> Result<Option<u64>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row(
                "SELECT comment_id FROM github_pr_comments WHERE repo = ?1 AND pr = ?2 AND app = ?3",
                params![repo, pr as i64, app],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|v| v as u64))
    }

    pub fn github_pr_comment_set(&self, repo: &str, pr: u64, app: &str, id: u64) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO github_pr_comments (repo, pr, app, comment_id) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(repo, pr, app) DO UPDATE SET comment_id = excluded.comment_id",
            params![repo, pr as i64, app, id as i64],
        )?;
        Ok(())
    }

    /// Record the commit a deploy was built from.
    pub fn set_deploy_commit(&self, id: &str, c: &crabploy_types::CommitInfo) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE deploys SET commit_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(c).unwrap_or_default()],
        )?;
        Ok(())
    }

    pub fn deploy_commit(&self, id: &str) -> Result<Option<crabploy_types::CommitInfo>> {
        let conn = self.conn.lock().expect("store lock");
        let text: Option<String> = conn
            .query_row("SELECT commit_json FROM deploys WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(text
            .filter(|t| !t.is_empty())
            .and_then(|t| serde_json::from_str(&t).ok()))
    }

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Seal a secret that lives inside a meta value (the S3 secret key of the backup settings)
    /// with the master key; `aad` ties it to its place.
    pub fn seal_secret(&self, aad: &str, plain: &str) -> String {
        self.cipher.seal_text(aad, plain)
    }

    /// Open what `seal_secret` made. Text from before secrets were sealed comes back as it is,
    /// so older settings keep working until they are saved again.
    pub fn open_secret(&self, aad: &str, text: &str) -> Result<String> {
        match self.cipher.open_text(aad, text) {
            Ok(Some(plain)) => Ok(plain),
            Ok(None) => Ok(text.to_owned()),
            Err(e) => Err(StoreError::Corrupt(format!("{aad}: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, domain: &str) -> AppSpec {
        AppSpec {
            name: name.into(),
            id: String::new(),
            image: format!("ghcr.io/x/{name}"),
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

    fn deploy(s: &Store, id: &str, sp: &AppSpec, env: &[(&str, &str)]) {
        let env = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        s.create_deploy(id, sp, &format!("{}:{id}", sp.image), &env)
            .unwrap();
        // created_at has second resolution; keep ordering deterministic via id
    }

    /// A database as an earlier crabployd left it (schema 5: admin and member), opened by this one.
    fn old_database(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "crabploy-roles-{tag}-{}",
            crate::util::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        let conn = Connection::open(&path).unwrap();
        for sql in &MIGRATIONS[..5] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 5).unwrap();
        (dir, path)
    }

    #[test]
    fn old_admins_and_members_become_owner_admin_and_developer() {
        use crabploy_types::Role;
        let (dir, path) = old_database("migrate");
        {
            let c = Connection::open(&path).unwrap();
            // alice was created first (the setup code), bob later; carol is a member
            for (name, role, at) in [
                ("bob", "admin", 200),
                ("alice", "admin", 100),
                ("carol", "member", 300),
            ] {
                c.execute(
                    "INSERT INTO users (username, role, password_hash, created_at) VALUES (?1, ?2, 'h', ?3)",
                    params![name, role, at],
                )
                .unwrap();
            }
            for (id, kind, owner, role) in [
                ("s1", "session", "alice", "admin"),
                ("k1", "api_key", "alice", "admin"),
                ("k2", "api_key", "bob", "member"),
            ] {
                c.execute(
                    "INSERT INTO tokens (id, hash, kind, owner, label, role, created_at, ip, ttl_days)
                     VALUES (?1, ?2, ?3, ?4, 'ci', ?5, 1, '1.2.3.4', 90)",
                    params![id, format!("hash-{id}"), kind, owner, role],
                )
                .unwrap();
            }
        }
        // its accounts predate emails: the role steps run; the email step waits for them
        let s = Store::open_to_add_emails(&path).unwrap();
        assert_eq!(s.schema_version(), email_required_step());
        let role = |n: &str| s.get_user(n).unwrap().unwrap().role;
        assert_eq!(
            role("alice"),
            Role::Owner,
            "the first account made becomes the Owner"
        );
        assert_eq!(role("bob"), Role::Admin);
        assert_eq!(role("carol"), Role::Developer, "member becomes developer");
        assert_eq!(s.count_owners().unwrap(), 1);
        assert_eq!(s.owner_name().unwrap().as_deref(), Some("alice"));
        let key = |id: &str| s.get_token(id).unwrap().unwrap();
        assert_eq!(
            key("k1").role,
            Role::Admin,
            "an admin key stays admin and is never an Owner"
        );
        assert_eq!(key("k2").role, Role::Developer);
        assert_eq!(
            key("k2").ip.as_deref(),
            Some("1.2.3.4"),
            "other columns survive the rebuild"
        );
        assert_eq!(key("k2").ttl_days, Some(90));
        // the lookup by hash still works, and nothing else changed
        assert!(s.token_by_hash("hash-k1").unwrap().is_some());
        // a new database cannot hold the old names any more
        let c = Connection::open(&path).unwrap();
        assert!(c
            .execute(
                "UPDATE users SET role = 'member' WHERE username = 'carol'",
                []
            )
            .is_err());
        drop(c);
        drop(s);
        // opening it again changes nothing (the migration ran once)
        let s = Store::open_to_add_emails(&path).unwrap();
        assert_eq!(s.get_user("alice").unwrap().unwrap().role, Role::Owner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_server_with_no_admin_yet_gets_no_owner_and_members_are_developers() {
        use crabploy_types::Role;
        let (dir, path) = old_database("noadmin");
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO users (username, role, password_hash, created_at) VALUES ('m', 'member', 'h', 1)",
                [],
            )
            .unwrap();
        let s = Store::open_to_add_emails(&path).unwrap();
        assert_eq!(s.count_owners().unwrap(), 0);
        assert_eq!(
            s.count_admins().unwrap(),
            0,
            "so the bootstrap key still works"
        );
        assert_eq!(s.get_user("m").unwrap().unwrap().role, Role::Developer);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn transferring_ownership_is_one_step_and_never_leaves_none() {
        use crabploy_types::Role;
        let s = Store::open_memory().unwrap();
        for (n, r) in [
            ("o", Role::Owner),
            ("a", Role::Admin),
            ("d", Role::Developer),
        ] {
            s.create_user(n, r, "h").unwrap().unwrap();
        }
        assert!(
            !s.transfer_owner("a", "d").unwrap(),
            "only an Owner can hand it over"
        );
        assert!(!s.transfer_owner("o", "nobody").unwrap());
        assert!(!s.transfer_owner("o", "o").unwrap());
        assert_eq!(s.count_owners().unwrap(), 1);
        assert!(s.transfer_owner("o", "d").unwrap());
        assert_eq!(s.get_user("d").unwrap().unwrap().role, Role::Owner);
        assert_eq!(s.get_user("o").unwrap().unwrap().role, Role::Admin);
        assert_eq!(
            s.count_owners().unwrap(),
            1,
            "exactly one Owner after the hand-over"
        );
    }

    #[test]
    fn moving_a_variable_moves_the_revisions_of_the_targets_it_changes_and_no_other() {
        use crabploy_types::EnvScope::Runtime;
        use crabploy_types::EnvTarget::{self, All, Preview, Production};
        let s = Store::open_memory().unwrap();
        let row = |k: &str, v: &str, t| (k.to_owned(), v.to_owned(), Runtime, t);
        s.env_change("shop", &[row("K", "v", Production)], &[], "ada", 1)
            .unwrap();
        let mv = |from: EnvTarget, to: EnvTarget| {
            let rename = EnvRenameRow {
                key: "K".into(),
                to: "K".into(),
                target: from,
                to_target: to,
                scope: None,
            };
            let c = s
                .env_change_renaming("shop", &[rename], &[], &[], "ada", 2)
                .unwrap();
            assert_eq!(c.refused, None);
            (c.runtime_changed(Production), c.runtime_changed(Preview))
        };
        // previews gain it, and production notices nothing
        assert_eq!(mv(Production, All), (false, true));
        // production loses it
        assert_eq!(mv(All, Preview), (true, false));
        assert_eq!(mv(Preview, Production), (true, true));
        // previews have a value of their own: a value for both changes nothing for them
        s.env_change("shop", &[row("K", "own", Preview)], &[], "ada", 3)
            .unwrap();
        assert_eq!(mv(Production, All), (false, false));
    }

    #[test]
    fn server_envs_are_sealed_on_disk_and_changes_move_the_revisions_per_target() {
        use crabploy_types::EnvScope::{Build, Runtime};
        use crabploy_types::EnvTarget::{All, Preview, Production};
        let dir =
            std::env::temp_dir().join(format!("crabploy-envs-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("c.db");
        let s = Store::open(&path).unwrap();
        assert!(
            dir.join("master.key").exists(),
            "the key file is made at first start"
        );
        let set = |k: &str, v: &str, sc, t| (k.to_owned(), v.to_owned(), sc, t);
        let rm = |k: &str, t| (k.to_owned(), t);
        // two names for all deployments, one in each scope
        let c = s
            .env_change(
                "shop",
                &[
                    set("DATABASE_URL", "postgres://u:hunter2-pw@db/x", Runtime, All),
                    set("NEXT_PUBLIC_API", "https://api", Build, All),
                ],
                &[],
                "carlo",
                10,
            )
            .unwrap();
        assert!(c.runtime_changed(Production) && c.build_changed(Production));
        assert!(c.runtime_changed(Preview) && c.build_changed(Preview));
        assert_eq!(s.env_revs("shop", Production).unwrap(), (1, 1));
        assert_eq!(s.env_revs("shop", Preview).unwrap(), (1, 1));
        // the same value again is not a change
        let c = s
            .env_change(
                "shop",
                &[set(
                    "DATABASE_URL",
                    "postgres://u:hunter2-pw@db/x",
                    Runtime,
                    All,
                )],
                &[],
                "carlo",
                11,
            )
            .unwrap();
        assert!(c.set.is_empty() && !c.runtime_changed(Production) && !c.runtime_changed(Preview));
        // a preview-only value moves only the preview revision
        let c = s
            .env_change(
                "shop",
                &[set("DATABASE_URL", "postgres://preview", Runtime, Preview)],
                &[],
                "ada",
                12,
            )
            .unwrap();
        assert_eq!(c.set, [("DATABASE_URL".to_owned(), Preview)]);
        assert!(!c.runtime_changed(Production) && c.runtime_changed(Preview));
        assert_eq!(
            s.env_revs("shop", Production).unwrap(),
            (1, 1),
            "production is not behind"
        );
        assert_eq!(s.env_revs("shop", Preview).unwrap(), (2, 1));
        // a production-only value moves only production
        s.env_change(
            "shop",
            &[set("DATABASE_URL", "postgres://prod", Runtime, Production)],
            &[],
            "ada",
            13,
        )
        .unwrap();
        assert_eq!(s.env_revs("shop", Production).unwrap(), (2, 1));
        assert_eq!(s.env_revs("shop", Preview).unwrap(), (2, 1));
        // a new value for `all` that a target row shadows changes nothing for that target
        let c = s
            .env_change(
                "shop",
                &[set("DATABASE_URL", "postgres://all-v2", Runtime, All)],
                &[],
                "ada",
                14,
            )
            .unwrap();
        assert!(
            !c.runtime_changed(Production) && !c.runtime_changed(Preview),
            "both targets have their own row: {c:?}"
        );
        assert_eq!(c.set.len(), 1, "the row itself changed");
        assert_eq!(s.env_revs("shop", Production).unwrap(), (2, 1));
        // the same name, three rows: each deploy sees its own
        let prod = s.env_snapshot("shop", Production).unwrap();
        let prev = s.env_snapshot("shop", Preview).unwrap();
        assert_eq!(prod.runtime["DATABASE_URL"], "postgres://prod");
        assert_eq!(prev.runtime["DATABASE_URL"], "postgres://preview");
        assert_eq!(prod.build["NEXT_PUBLIC_API"], "https://api");
        assert_eq!(s.env_rows_of("shop", "DATABASE_URL").unwrap().len(), 3);
        assert_eq!(
            s.env_get("shop", "DATABASE_URL", All).unwrap().unwrap().1,
            "postgres://all-v2"
        );
        // removing the production row makes production fall back to `all`
        let c = s
            .env_change("shop", &[], &[rm("DATABASE_URL", Production)], "ada", 15)
            .unwrap();
        assert_eq!(c.removed, [("DATABASE_URL".to_owned(), Production)]);
        assert!(c.runtime_changed(Production) && !c.runtime_changed(Preview));
        assert_eq!(
            s.env_snapshot("shop", Production).unwrap().runtime["DATABASE_URL"],
            "postgres://all-v2"
        );
        // build scope is independent of target: a preview-only build value rebuilds only previews
        let c = s
            .env_change(
                "shop",
                &[set(
                    "NEXT_PUBLIC_API",
                    "https://api-preview",
                    Build,
                    Preview,
                )],
                &[],
                "ada",
                16,
            )
            .unwrap();
        assert!(c.build_changed(Preview) && !c.build_changed(Production));
        let (_, build_prod) = s.env_revs("shop", Production).unwrap();
        let (_, build_prev) = s.env_revs("shop", Preview).unwrap();
        assert_eq!((build_prod, build_prev), (1, 2));
        // moving a name between scopes for one target moves that scope's revisions for that target
        let before = s.env_revs("shop", Production).unwrap();
        s.env_change(
            "shop",
            &[set("NEXT_PUBLIC_API", "https://api", Runtime, All)],
            &[],
            "ada",
            17,
        )
        .unwrap();
        let after = s.env_revs("shop", Production).unwrap();
        assert_eq!(
            (after.0, after.1),
            (before.0 + 1, before.1 + 1),
            "it left build and joined runtime"
        );
        // removing a row that is not there changes nothing
        let c = s
            .env_change("shop", &[], &[rm("NOPE", All)], "ada", 18)
            .unwrap();
        assert!(c.removed.is_empty());
        // names and scope without values
        let names = s.env_list("shop").unwrap();
        assert!(names
            .iter()
            .any(|r| r.key == "DATABASE_URL" && r.target == Preview));
        // a deploy's environment is sealed too
        let sp = spec("shop", "shop.test");
        s.upsert_app(&sp).unwrap();
        let env: BTreeMap<String, String> =
            [("TOKEN".to_owned(), "deploy-secret-123".to_owned())].into();
        s.create_deploy_with("d1", &sp, "img:1", &env, &env, 2, 1)
            .unwrap();
        let d = s.get_deploy("d1").unwrap().unwrap();
        assert_eq!(
            (d.env["TOKEN"].as_str(), d.runtime_rev, d.build_rev),
            ("deploy-secret-123", 2, 1)
        );
        drop(s);
        // nothing secret is in the database file, its write-ahead log, or anywhere in the folder
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if e.file_name() == "master.key" {
                continue;
            }
            let raw = String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned();
            for needle in [
                "hunter2-pw",
                "postgres://preview",
                "postgres://prod",
                "deploy-secret-123",
                "https://api",
            ] {
                assert!(!raw.contains(needle), "{needle} is in {:?}", e.file_name());
            }
        }
        // reopening with the same key file reads it all back
        let s = Store::open(&path).unwrap();
        assert_eq!(
            s.env_get("shop", "DATABASE_URL", Preview)
                .unwrap()
                .unwrap()
                .1,
            "postgres://preview"
        );
        assert_eq!(
            s.get_deploy("d1").unwrap().unwrap().env["TOKEN"],
            "deploy-secret-123"
        );
        drop(s);
        // a different master key cannot read any of it
        std::fs::remove_file(dir.join("master.key")).unwrap();
        let s = Store::open(&path).unwrap();
        let err = s
            .env_get("shop", "DATABASE_URL", Preview)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("master key") && !err.contains("postgres"),
            "{err}"
        );
        assert!(s.env_snapshot("shop", Production).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_value_sealed_for_one_target_does_not_open_as_another() {
        use crabploy_types::EnvScope::Runtime;
        use crabploy_types::EnvTarget::{Preview, Production};
        let s = Store::open_memory().unwrap();
        s.env_change(
            "a",
            &[("K".into(), "v".into(), Runtime, Production)],
            &[],
            "x",
            1,
        )
        .unwrap();
        // move the sealed text to another target's row by hand: it must not open
        {
            let conn = s.conn.lock().unwrap();
            conn.execute(
                "UPDATE server_envs SET target = 'preview' WHERE app = 'a'",
                [],
            )
            .unwrap();
        }
        assert!(
            s.env_get("a", "K", Preview).is_err(),
            "the target is part of what the value is bound to"
        );
        let _ = Production;
    }

    #[test]
    fn deploys_from_before_sealing_are_sealed_at_the_next_start_and_still_read() {
        let dir =
            std::env::temp_dir().join(format!("crabploy-seal-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        {
            let c = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..6] {
                c.execute_batch(sql).unwrap();
            }
            c.pragma_update(None, "user_version", 6).unwrap();
            c.execute(
                "INSERT INTO apps (name, image, domain, port, health, created_at, spec_json) VALUES ('a','i','a.test',3000,'/up',1,'')",
                [],
            )
            .unwrap();
            c.execute(
                "INSERT INTO deploys (id, app, image, spec_json, env_json, status, created_at)
                 VALUES ('d0', 'a', 'i:1', ?1, '{\"OLD_SECRET\":\"plain-old-value\"}', 'live', 1)",
                [serde_json::to_string(&spec("a", "a.test")).unwrap()],
            )
            .unwrap();
        }
        let s = Store::open(&path).unwrap();
        let d = s.get_deploy("d0").unwrap().unwrap();
        assert_eq!(d.env["OLD_SECRET"], "plain-old-value");
        assert_eq!(
            d.sent_env, d.env,
            "an old deploy sent everything it ran with"
        );
        drop(s);
        let raw = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        assert!(
            !raw.contains("plain-old-value"),
            "the old environment is sealed now"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migrates_from_empty_and_is_idempotent() {
        let dir =
            std::env::temp_dir().join(format!("crabploy-store-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("c.db");
        let s = Store::open(&path).unwrap();
        assert_eq!(s.schema_version(), MIGRATIONS.len());
        s.upsert_app(&spec("a", "a.test")).unwrap();
        drop(s);
        let s = Store::open(&path).unwrap(); // second open runs no migration and keeps data
        assert_eq!(s.schema_version(), MIGRATIONS.len());
        assert!(s.get_app("a").unwrap().is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_a_newer_schema() {
        let s = Store::open_memory().unwrap();
        s.conn
            .lock()
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            s.migrate(MIGRATIONS.len()),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn create_read_update_app_and_domain_is_unique() {
        let s = Store::open_memory().unwrap();
        s.upsert_app(&spec("a", "a.test")).unwrap();
        let mut a2 = spec("a", "a2.test");
        a2.protected = true;
        s.upsert_app(&a2).unwrap();
        let row = s.get_app("a").unwrap().unwrap();
        assert_eq!(row.spec.domain, "a2.test");
        assert!(row.spec.protected);
        assert!(matches!(
            s.upsert_app(&spec("b", "a2.test")),
            Err(StoreError::DomainTaken { app, .. }) if app == "a"
        ));
        assert_eq!(s.list_apps().unwrap().len(), 1);
        assert!(s.get_app("nope").unwrap().is_none());
    }

    #[test]
    fn deploy_roundtrip_keeps_env_and_spec() {
        let s = Store::open_memory().unwrap();
        let sp = spec("a", "a.test");
        s.upsert_app(&sp).unwrap();
        deploy(&s, "d_1", &sp, &[("SECRET", "x y"), ("A", "1")]);
        s.set_deploy_container("d_1", "a-d_1", "172.18.0.2:3000")
            .unwrap();
        let d = s.get_deploy("d_1").unwrap().unwrap();
        assert_eq!(
            (d.status.as_str(), d.container.as_deref()),
            ("deploying", Some("a-d_1"))
        );
        assert_eq!(d.env.get("SECRET").map(String::as_str), Some("x y"));
        assert_eq!(d.spec, sp);
    }

    #[test]
    fn going_live_supersedes_the_previous_one_and_prunes_to_five() {
        let s = Store::open_memory().unwrap();
        let sp = spec("a", "a.test");
        s.upsert_app(&sp).unwrap();
        let mut prev = None;
        for i in 1..=8 {
            let id = format!("d_{i:02}");
            deploy(&s, &id, &sp, &[]);
            assert_eq!(
                s.mark_live(&id).unwrap(),
                prev,
                "mark_live returns the previous live id"
            );
            prev = Some(id);
        }
        let all = s.list_deploys("a").unwrap();
        assert_eq!(
            all.len(),
            KEEP_DEPLOYS,
            "only the newest {KEEP_DEPLOYS} are kept"
        );
        assert_eq!(all[0].id, "d_08");
        assert_eq!(all[0].status, "live");
        assert!(all[1..].iter().all(|d| d.status == "superseded"));
        assert_eq!(
            s.get_app("a").unwrap().unwrap().live_deploy.as_deref(),
            Some("d_08")
        );
    }

    #[test]
    fn prune_never_removes_the_live_deploy() {
        let s = Store::open_memory().unwrap();
        let sp = spec("a", "a.test");
        s.upsert_app(&sp).unwrap();
        deploy(&s, "d_00", &sp, &[]);
        // make d_00 clearly the oldest row
        s.conn
            .lock()
            .unwrap()
            .execute("UPDATE deploys SET created_at = 1 WHERE id = 'd_00'", [])
            .unwrap();
        s.mark_live("d_00").unwrap();
        for i in 1..=7 {
            let id = format!("d_{i:02}");
            deploy(&s, &id, &sp, &[]);
            s.mark_failed(&id, "boom").unwrap();
        }
        // going live again with the oldest row triggers pruning; the live row must survive it
        s.mark_live("d_00").unwrap();
        let ids: Vec<String> = s
            .list_deploys("a")
            .unwrap()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(
            ids.contains(&"d_00".to_string()),
            "live deploy was pruned: {ids:?}"
        );
        assert_eq!(
            ids.len(),
            KEEP_DEPLOYS + 1,
            "newest {KEEP_DEPLOYS} plus the live one"
        );
    }

    #[test]
    fn previous_deploy_is_the_last_one_that_was_live() {
        let s = Store::open_memory().unwrap();
        let sp = spec("a", "a.test");
        s.upsert_app(&sp).unwrap();
        assert!(s.previous_deploy("a").unwrap().is_none());
        deploy(&s, "d_1", &sp, &[]);
        s.mark_live("d_1").unwrap();
        assert!(
            s.previous_deploy("a").unwrap().is_none(),
            "nothing to go back to yet"
        );
        deploy(&s, "d_2", &sp, &[]);
        s.mark_failed("d_2", "never healthy").unwrap();
        assert!(
            s.previous_deploy("a").unwrap().is_none(),
            "a failed deploy is not a rollback target"
        );
        deploy(&s, "d_3", &sp, &[]);
        s.mark_live("d_3").unwrap();
        assert_eq!(s.previous_deploy("a").unwrap().unwrap().id, "d_1");
    }

    #[test]
    fn a_failed_deploy_keeps_its_last_twenty_output_lines() {
        let s = Store::open_memory().unwrap();
        let sp = spec("a", "a.test");
        s.upsert_app(&sp).unwrap();
        deploy(&s, "d_1", &sp, &[]);
        assert!(s.last_logs("d_1").unwrap().is_empty());
        let lines: Vec<String> = (1..=25).map(|i| format!("line {i}")).collect();
        s.mark_failed("d_1", "never healthy").unwrap();
        s.set_last_logs("d_1", &lines).unwrap();
        let kept = s.last_logs("d_1").unwrap();
        assert_eq!(kept.len(), 20);
        assert_eq!(kept.first().unwrap(), "line 6");
        assert_eq!(kept.last().unwrap(), "line 25");
    }

    #[test]
    fn interrupted_deploys_are_found_by_status_and_delete_cascades() {
        let s = Store::open_memory().unwrap();
        let sp = spec("a", "a.test");
        s.upsert_app(&sp).unwrap();
        deploy(&s, "d_1", &sp, &[]);
        assert_eq!(s.deploys_with_status("deploying").unwrap().len(), 1);
        s.mark_interrupted("d_1").unwrap();
        assert!(s.deploys_with_status("deploying").unwrap().is_empty());
        assert_eq!(s.get_deploy("d_1").unwrap().unwrap().status, "interrupted");
        assert!(s.delete_app("a").unwrap());
        assert!(
            s.get_deploy("d_1").unwrap().is_none(),
            "deploys go with their app"
        );
        assert!(!s.delete_app("a").unwrap());
    }

    #[test]
    fn only_previews_have_an_expiry_and_only_they_are_ever_due() {
        let s = Store::open_memory().unwrap();
        s.upsert_app(&spec("prod", "prod.example.com")).unwrap();
        let mut p = spec("prod--pr-1", "pr-1.prod.example.com");
        p.preview = "pr-1".into();
        s.upsert_app(&p).unwrap();

        assert!(!s.set_preview_expiry("prod", 100).unwrap(), "not a preview");
        assert!(s.set_preview_expiry("prod--pr-1", 100).unwrap());
        assert!(!s.set_preview_expiry("nope", 100).unwrap());

        let rows = s.list_apps().unwrap();
        // far in the future relative to the expiry: the preview is due, production never is
        let due = due_previews(&rows, 1_000_000_000_000);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].spec.name, "prod--pr-1");
        // before the expiry nothing is due
        assert!(due_previews(&rows, 99).is_empty());
        assert_eq!(
            due_previews(&rows, 100).len(),
            1,
            "due at the expiry second"
        );
    }

    #[test]
    fn a_new_deploy_moves_the_expiry_and_a_preview_without_one_still_expires() {
        let s = Store::open_memory().unwrap();
        let mut p = spec("a--pr-2", "pr-2.a.example.com");
        p.preview = "pr-2".into();
        s.upsert_app(&p).unwrap();
        // no expiry recorded yet: falls back to created_at + the default lifetime
        let row = s.get_app("a--pr-2").unwrap().unwrap();
        assert_eq!(
            row.preview_expiry(),
            Some(row.created_at + crabploy_types::PREVIEW_DEFAULT_TTL_SECS as i64)
        );
        s.set_preview_expiry("a--pr-2", 500).unwrap();
        // upserting the same app again (a new push) must not erase the recorded expiry
        s.upsert_app(&p).unwrap();
        assert_eq!(s.get_app("a--pr-2").unwrap().unwrap().expires_at, Some(500));
        s.set_preview_expiry("a--pr-2", 900).unwrap();
        assert_eq!(s.get_app("a--pr-2").unwrap().unwrap().expires_at, Some(900));
        // an earlier time never shortens it: a push after an extension keeps the extension
        assert!(s.set_preview_expiry("a--pr-2", 700).unwrap());
        assert_eq!(s.get_app("a--pr-2").unwrap().unwrap().expires_at, Some(900));
        assert_eq!(s.list_previews().unwrap().len(), 1);
    }

    /// The records that name a person, by table: (owner of token t1, actor of the audit row,
    /// who made deploy d1, who last set the env, who connected the repository).
    fn names_in_records(s: &Store) -> (String, String, String, String, String) {
        let c = s.conn.lock().unwrap();
        let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
        (
            one("SELECT owner FROM tokens WHERE id = 't1'"),
            one("SELECT actor FROM audit ORDER BY id LIMIT 1"),
            one("SELECT created_by FROM deploys WHERE id = 'd1'"),
            one("SELECT updated_by FROM server_envs"),
            one("SELECT created_by FROM github_connections"),
        )
    }

    /// One record of each kind, all made by `who`.
    fn records_by(c: &Connection, who: &str) {
        c.execute(
            "INSERT INTO tokens (id, hash, kind, owner, label, role, created_at) VALUES ('t1', 'h1', 'session', ?1, '', 'admin', 1)",
            [who],
        )
        .unwrap();
        c.execute(
            "INSERT INTO audit (at, actor, action, target, result) VALUES (1, ?1, 'deploy', 'shop', 'ok')",
            [who],
        )
        .unwrap();
        c.execute(
            "INSERT INTO apps (name, image, domain, port, health, created_at) VALUES ('shop', 'img', 'shop.example.com', 80, '/', 1)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO deploys (id, app, image, spec_json, env_json, status, created_at, created_by) VALUES ('d1', 'shop', 'img', '{}', '{}', 'live', 1, ?1)",
            [who],
        )
        .unwrap();
        c.execute(
            "INSERT INTO server_envs (app, key, target, scope, value_enc, updated_by, updated_at) VALUES ('shop', 'K', 'all', 'runtime', 'enc1:x', ?1, 1)",
            [who],
        )
        .unwrap();
        c.execute(
            "INSERT INTO github_connections (app, repo, branch, path, installation_id, created_by, created_at) VALUES ('shop', 'o/r', 'main', '.', 1, ?1, 1)",
            [who],
        )
        .unwrap();
    }

    #[test]
    fn an_older_store_moves_to_emails_once_every_account_has_one() {
        let dir =
            std::env::temp_dir().join(format!("crabploy-emails-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        // a database as the build before ADR 0038 left it: ana has an email, carlo has none
        let before = MIGRATIONS
            .iter()
            .position(|m| m.contains("ADR 0038"))
            .unwrap();
        {
            let c = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..before] {
                c.execute_batch(sql).unwrap();
            }
            c.pragma_update(None, "user_version", before as i64)
                .unwrap();
            c.execute_batch(
                "INSERT INTO users (username, role, password_hash, created_at, email) VALUES
                    ('ana', 'admin', 'h', 1, 'Ana@Example.com'),
                    ('carlo', 'owner', 'h', 2, NULL);",
            )
            .unwrap();
            records_by(&c, "ana");
        }
        // refused, naming carlo, with nothing changed
        match Store::open(&path) {
            Err(StoreError::AccountsWithoutEmail(names)) => assert_eq!(names, ["carlo"]),
            other => panic!("expected a refusal, got {:?}", other.map(|_| "a store")),
        }
        assert_eq!(Store::schema_of(&path).unwrap(), before);
        // `crabployd user email carlo ...` on the server
        {
            let fix = Store::open_to_add_emails(&path).unwrap();
            assert!(!fix.fully_migrated());
            assert_eq!(
                fix.set_email("carlo", "Carlo@Example.com")
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("carlo@example.com")
            );
        }
        // now it migrates all the way: every account is named by its email
        let s = Store::open(&path).unwrap();
        assert!(s.fully_migrated());
        let ana = s
            .get_user("ana@example.com")
            .unwrap()
            .expect("ana is named by her email");
        assert_eq!(ana.email.as_deref(), Some("ana@example.com"));
        assert!(s.get_user("ana").unwrap().is_none());
        let all = "ana@example.com".to_string();
        assert_eq!(
            names_in_records(&s),
            (all.clone(), all.clone(), all.clone(), all.clone(), all)
        );
        let carlo = s.get_user("carlo@example.com").unwrap().unwrap();
        assert_eq!(carlo.role, crabploy_types::Role::Owner);
        // and an account can no longer be stored without one
        assert!(s
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO users (username, role, password_hash, created_at) VALUES ('x', 'developer', 'h', 1)",
                [],
            )
            .is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_email_renames_the_account_and_everything_that_names_it() {
        let s = Store::open_memory().unwrap();
        {
            let c = s.conn.lock().unwrap();
            c.execute(
                "INSERT INTO users (username, role, password_hash, created_at, email, oidc_sub, github_id) VALUES ('carlo@example.com', 'owner', 'h', 1, 'carlo@example.com', 'google-sub', '42')",
                [],
            )
            .unwrap();
            records_by(&c, "carlo@example.com");
        }
        s.create_user("ana@example.com", crabploy_types::Role::Admin, "h")
            .unwrap()
            .unwrap();
        assert!(
            s.set_email("carlo@example.com", "ana@example.com")
                .unwrap()
                .is_err(),
            "another account has it"
        );
        assert!(
            s.set_email("carlo@example.com", "ANA@example.com")
                .unwrap()
                .is_err(),
            "whatever its case"
        );
        assert_eq!(
            s.set_email("nobody", "x@example.com").unwrap().unwrap(),
            None
        );

        let new = s
            .set_email("carlo@example.com", "Carlo.T@Example.com")
            .unwrap()
            .unwrap();
        assert_eq!(new.as_deref(), Some("carlo.t@example.com"));
        assert!(s.get_user("carlo@example.com").unwrap().is_none());
        let u = s.get_user("carlo.t@example.com").unwrap().unwrap();
        assert_eq!(u.role, crabploy_types::Role::Owner);
        assert_eq!(
            (u.oidc_sub, u.github_id),
            (None, None),
            "Google and GitHub identities linked before are unlinked"
        );
        let all = "carlo.t@example.com".to_string();
        assert_eq!(
            names_in_records(&s),
            (all.clone(), all.clone(), all.clone(), all.clone(), all)
        );
        // and again: an account that has an email moves to the next one the same way
        s.link_sub("carlo.t@example.com", "google-sub").unwrap();
        s.set_email("carlo.t@example.com", "CARLO.T@example.com")
            .unwrap()
            .unwrap();
        assert_eq!(
            s.get_user("carlo.t@example.com")
                .unwrap()
                .unwrap()
                .oidc_sub
                .as_deref(),
            Some("google-sub"),
            "the same address in another case keeps its Google link"
        );
    }
    #[test]
    fn renaming_an_app_keeps_its_id_storage_envs_history_and_bindings() {
        let s = Store::open_memory().unwrap();
        let mut sp = spec("shop", "shop.example.com");
        sp.volumes = vec!["data:/data".into()];
        sp.domain = "shop.example.com".into();
        let first = s.upsert_app_identified(&mut sp).unwrap();
        assert_eq!(
            (
                first.root_id.as_str(),
                first.row_id.as_str(),
                first.storage_key.as_str()
            ),
            ("shop", "shop", "shop")
        );
        assert!(first.renamed_from.is_none());
        let env_key = crabploy_types::env_source_name(&sp);
        assert_eq!(env_key, "shop");
        s.env_change(
            &env_key,
            &[(
                "SECRET".into(),
                "one".into(),
                crabploy_types::EnvScope::Runtime,
                crabploy_types::EnvTarget::All,
            )],
            &[],
            "me",
            1,
        )
        .unwrap();
        deploy(&s, "d1", &sp, &[("SECRET", "one")]);
        s.git_connect(&GitConnectionRow {
            app: "shop".into(),
            repo: "o/r".into(),
            branch: "main".into(),
            path: ".".into(),
            allow_forks: false,
            installation_id: 1,
            created_by: "me".into(),
            created_at: 1,
        })
        .unwrap();
        let key = "preview_bypass:shop";
        let sealed = s.seal_secret(key, "cpb_secret");
        s.meta_set(key, &sealed).unwrap();
        s.alert_open("down:shop", "down", "s", "d", 1).unwrap();

        let mut renamed = sp.clone();
        renamed.name = "store".into();
        renamed.domain = "store.example.com".into();
        let second = s.upsert_app_identified(&mut renamed).unwrap();
        assert_eq!(second.root_id, "shop");
        assert_eq!(second.row_id, "shop");
        assert_eq!(second.storage_key, "shop", "volumes keep their first name");
        assert_eq!(second.renamed_from.as_deref(), Some("shop"));

        let row = s.get_app("store").unwrap().unwrap();
        assert!(s.get_app("shop").unwrap().is_none());
        assert_eq!(
            (row.id.as_str(), row.storage_key.as_str()),
            ("shop", "shop")
        );
        assert_eq!(row.spec.id, "shop");
        let deploys = s.list_deploys("store").unwrap();
        assert_eq!(deploys.len(), 1);
        assert_eq!(deploys[0].spec.name, "store");
        assert_eq!(deploys[0].spec.id, "shop");
        assert!(s.list_deploys("shop").unwrap().is_empty());
        // envs stay under the same stable key, and still open
        let rows = s.env_rows_of(&env_key, "SECRET").unwrap();
        assert_eq!(rows[0].2, "one");
        // GitHub connection follows the new display name
        assert!(s.git_connection("shop").unwrap().is_none());
        assert_eq!(s.git_connection("store").unwrap().unwrap().repo, "o/r");
        // preview bypass is re-sealed under the new name and still opens
        assert!(s.meta_get("preview_bypass:shop").unwrap().is_none());
        let moved = s.meta_get("preview_bypass:store").unwrap().unwrap();
        assert_eq!(
            s.open_secret("preview_bypass:store", &moved).unwrap(),
            "cpb_secret"
        );
        // open alerts follow the app
        assert!(s.alert_close("down:store").unwrap().is_some());
    }

    #[test]
    fn renaming_a_group_renames_its_services_and_previews_but_not_their_volumes() {
        let s = Store::open_memory().unwrap();
        let mut web = spec("shop-web", "shop.example.com");
        web.id = "shop".into();
        web.group = "shop".into();
        web.service = "web".into();
        web.volumes = vec!["uploads:/data".into()];
        let mut db = spec("shop-db", "");
        db.id = "shop".into();
        db.group = "shop".into();
        db.service = "db".into();
        db.kind = "database".into();
        db.protected = true;
        let mut pv = spec("shop--pr-4-web", "pr-4.shop.example.com");
        pv.id = "shop".into();
        pv.group = "shop--pr-4".into();
        pv.service = "web".into();
        pv.preview = "pr-4".into();
        s.upsert_app_identified(&mut web).unwrap();
        s.upsert_app_identified(&mut db).unwrap();
        s.upsert_app_identified(&mut pv).unwrap();
        assert_eq!(crabploy_types::env_source_name(&web), "shop-web");
        assert_eq!(crabploy_types::env_source_name(&pv), "shop-web");

        let mut new_web = web.clone();
        new_web.name = "store-web".into();
        new_web.group = "store".into();
        let out = s.upsert_app_identified(&mut new_web).unwrap();
        assert_eq!(out.renamed_from.as_deref(), Some("shop"));

        let names: Vec<String> = s
            .list_apps()
            .unwrap()
            .into_iter()
            .map(|r| r.spec.name)
            .collect();
        assert_eq!(names.len(), 3);
        assert!(names.contains(&"store-web".to_string()));
        assert!(names.contains(&"store-db".to_string()));
        assert!(names.contains(&"store--pr-4-web".to_string()));
        let moved = s.get_app("store-web").unwrap().unwrap();
        assert_eq!(moved.storage_key, "shop-web");
        let moved_db = s.get_app("store-db").unwrap().unwrap();
        assert_eq!(
            (moved_db.id.as_str(), moved_db.storage_key.as_str()),
            ("shop-db", "shop-db")
        );
        let moved_pv = s.get_app("store--pr-4-web").unwrap().unwrap();
        assert_eq!(moved_pv.spec.group, "store--pr-4");
        assert_eq!(moved_pv.spec.preview, "pr-4");
        assert_eq!(crabploy_types::env_source_name(&moved_pv.spec), "shop-web");
        // the preview's host is unchanged by a rename (its explicit domain)
        assert_eq!(moved_pv.spec.domain, "pr-4.shop.example.com");
        // networks stay keyed by the stable root id
        assert_eq!(
            crabploy_types::app_network_name(&moved.spec),
            "crabploy_shop"
        );
        assert_eq!(
            crabploy_types::app_network_name(&moved_pv.spec),
            "crabploy_shop--pr-4"
        );
    }

    #[test]
    fn a_rename_that_collides_with_another_app_changes_nothing() {
        let s = Store::open_memory().unwrap();
        let mut a = spec("alpha", "alpha.example.com");
        let mut b = spec("beta", "beta.example.com");
        s.upsert_app_identified(&mut a).unwrap();
        s.upsert_app_identified(&mut b).unwrap();
        let mut clash = a.clone();
        clash.name = "beta".into();
        match s.upsert_app_identified(&mut clash) {
            Err(StoreError::NameTaken { name, .. }) => assert_eq!(name, "beta"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(s.get_app("alpha").unwrap().unwrap().id, "alpha");
        assert!(s.get_app("beta").unwrap().unwrap().id == "beta");
    }

    #[test]
    fn a_first_deploy_without_an_id_gets_one_named_after_the_app() {
        let s = Store::open_memory().unwrap();
        let mut sp = spec("myapp", "myapp.example.com");
        sp.id = String::new();
        let out = s.upsert_app_identified(&mut sp).unwrap();
        assert_eq!(sp.id, "myapp");
        assert_eq!(out.root_id, "myapp");
        // renaming away from a name, then a new app with that name, gets a free id
        let mut renamed = sp.clone();
        renamed.name = "renamed".into();
        renamed.domain = "renamed.example.com".into();
        s.upsert_app_identified(&mut renamed).unwrap();
        let mut again = spec("myapp", "again.example.com");
        again.id = String::new();
        let out2 = s.upsert_app_identified(&mut again).unwrap();
        assert_ne!(out2.root_id, "myapp");
        assert!(out2.root_id.starts_with("myapp-"));
    }
}
