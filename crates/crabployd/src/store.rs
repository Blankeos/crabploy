//! Embedded SQLite store: apps and deploys (spec 1.6, task S1.1).
//!
//! One connection behind a mutex. Queries are tiny, so we call it straight from async code.
//! The file holds secrets (stored env for rollbacks), so it is created with mode 0600.
//! There is no separate `routes` table: the live route of an app is derived from its live
//! deploy (container + upstream), which keeps one source of truth for "what is running".

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use crabploy_types::AppSpec;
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
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::DomainTaken { domain, app } => {
                write!(f, "domain {domain} is already used by app {app}")
            }
            StoreError::Db(e) => write!(f, "store error: {e}"),
            StoreError::Corrupt(m) => write!(f, "store error: {m}"),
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployRow {
    pub id: String,
    pub app: String,
    /// Full image reference with tag, e.g. `ghcr.io/x/myapp:1.4.2`.
    pub image: String,
    pub spec: AppSpec,
    pub env: BTreeMap<String, String>,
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
    "id, app, image, spec_json, env_json, status, container, upstream, created_at, live_since, error";

fn deploy_from_row(r: &Row) -> rusqlite::Result<DeployRow> {
    let spec_json: String = r.get(3)?;
    let env_json: String = r.get(4)?;
    let bad = |e: serde_json::Error| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    };
    Ok(DeployRow {
        id: r.get(0)?,
        app: r.get(1)?,
        image: r.get(2)?,
        spec: serde_json::from_str(&spec_json).map_err(bad)?,
        env: serde_json::from_str(&env_json).map_err(bad)?,
        status: r.get(5)?,
        container: r.get(6)?,
        upstream: r.get(7)?,
        created_at: r.get(8)?,
        live_since: r.get(9)?,
        error: r.get(10)?,
    })
}

fn app_from_row(r: &Row) -> rusqlite::Result<AppRow> {
    let spec_json: String = r.get(9)?;
    let spec = match serde_json::from_str::<AppSpec>(&spec_json) {
        Ok(s) if !spec_json.is_empty() => s,
        _ => AppSpec {
            name: r.get(0)?,
            image: r.get(2)?,
            domain: decode_domain(r.get(3)?),
            port: r.get::<_, i64>(4)? as u16,
            health: r.get(5)?,
            protected: r.get::<_, i64>(6)? != 0,
            command: None,
            entrypoint: None,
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
            build: None,
        },
    };
    Ok(AppRow {
        spec,
        kind: r.get(1)?,
        live_deploy: r.get(7)?,
        created_at: r.get(8)?,
        expires_at: r.get(10)?,
    })
}

const APP_COLS: &str =
    "name, kind, image, domain, port, health, protected, live_deploy, created_at, spec_json, expires_at";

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
        Self::init(conn, true)
    }

    pub fn open_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, false)
    }

    fn init(conn: Connection, wal: bool) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        if wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let mut conn = self.conn.lock().expect("store lock");
        let have = conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize;
        if have > MIGRATIONS.len() {
            return Err(StoreError::Corrupt(format!(
                "database is from a newer crabployd (schema {have}, this build knows {})",
                MIGRATIONS.len()
            )));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(have) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> usize {
        let conn = self.conn.lock().expect("store lock");
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }

    /// Create the app, or update its definition. A domain can belong to one app only.
    pub fn upsert_app(&self, spec: &AppSpec) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        let stored_domain = encode_domain(spec);
        let other: Option<String> = conn
            .query_row(
                "SELECT name FROM apps WHERE domain = ?1 AND name != ?2",
                params![stored_domain, spec.name],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(app) = other {
            return Err(StoreError::DomainTaken {
                domain: spec.domain.clone(),
                app,
            });
        }
        // Services may share a host on different paths; the same host and path can belong to
        // one service only.
        let mine = spec.claims();
        if !mine.is_empty() {
            let mut stmt = conn.prepare("SELECT name, spec_json FROM apps WHERE name != ?1")?;
            let others = stmt.query_map(params![spec.name], |r| {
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
        let spec_json =
            serde_json::to_string(spec).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        conn.execute(
            "INSERT INTO apps (name, kind, image, domain, port, health, protected, created_at, spec_json)
             VALUES (?1, ?9, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(name) DO UPDATE SET kind=excluded.kind, image=excluded.image,
               domain=excluded.domain, port=excluded.port, health=excluded.health,
               protected=excluded.protected, spec_json=excluded.spec_json",
            params![
                spec.name,
                spec.image,
                stored_domain,
                spec.port as i64,
                spec.health,
                spec.protected as i64,
                now_secs(),
                spec_json,
                spec.kind
            ],
        )?;
        Ok(())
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

    /// Record when a preview expires. Does nothing (and says so) for an app that is not a
    /// preview: only previews have an expiry.
    pub fn set_preview_expiry(&self, name: &str, expires_at: i64) -> Result<bool> {
        let Some(row) = self.get_app(name)? else {
            return Ok(false);
        };
        if row.spec.preview.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute(
            "UPDATE apps SET expires_at = ?1 WHERE name = ?2",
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

    /// Deletes the app and (by cascade) all of its deploys.
    pub fn delete_app(&self, name: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store lock");
        Ok(conn.execute("DELETE FROM apps WHERE name = ?1", [name])? > 0)
    }

    pub fn create_deploy(
        &self,
        id: &str,
        spec: &AppSpec,
        image_ref: &str,
        env: &BTreeMap<String, String>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT INTO deploys (id, app, image, spec_json, env_json, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'deploying', ?6)",
            params![
                id,
                spec.name,
                image_ref,
                serde_json::to_string(spec).map_err(|e| StoreError::Corrupt(e.to_string()))?,
                serde_json::to_string(env).map_err(|e| StoreError::Corrupt(e.to_string()))?,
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
                deploy_from_row,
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
            .query_map([app], deploy_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn deploys_with_status(&self, status: &str) -> Result<Vec<DeployRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut stmt = conn.prepare(&format!(
            "SELECT {DEPLOY_COLS} FROM deploys WHERE status = ?1"
        ))?;
        let rows = stmt
            .query_map([status], deploy_from_row)?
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
                deploy_from_row,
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
    })
}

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

    /// `Ok(Err(Exists))` when the username is taken.
    pub fn create_user(
        &self,
        username: &str,
        role: crabploy_types::Role,
        password_hash: &str,
    ) -> Result<std::result::Result<(), Exists>> {
        let conn = self.conn.lock().expect("store lock");
        match conn.execute(
            "INSERT INTO users (username, role, password_hash, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![username, role.as_str(), password_hash, now_secs()],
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
                "SELECT username, role, password_hash, created_at, last_login FROM users WHERE username = ?1",
                [username],
                user_row,
            )
            .optional()?)
    }

    pub fn list_users(&self) -> Result<Vec<UserRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(
            "SELECT username, role, password_hash, created_at, last_login FROM users ORDER BY username",
        )?;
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
    ) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction()?;
        let ids: Vec<String> = {
            let mut st = tx.prepare(
                "SELECT id FROM tokens
                 WHERE kind = 'api_key' AND revoked = 0
                   AND (?1 IS NULL OR owner = ?1) AND (?2 IS NULL OR label = ?2)
                 ORDER BY created_at, id",
            )?;
            let rows = st
                .query_map(params![owner, label], |r| r.get(0))?
                .collect::<std::result::Result<Vec<String>, _>>()?;
            rows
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
    pub fn list_audit(&self, since: Option<i64>, limit: usize) -> Result<Vec<AuditRow>> {
        let conn = self.conn.lock().expect("store lock");
        let mut st = conn.prepare(
            "SELECT id, at, actor, token_id, action, target, result, detail, ip FROM audit
             WHERE at >= ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = st
            .query_map(params![since.unwrap_or(0), limit as i64], |r| {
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
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// A consistent copy of the whole database in a new file (`VACUUM INTO`), safe while the
    /// daemon keeps writing. `dest` must not exist.
    pub fn snapshot_to(&self, dest: &Path) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
        Ok(())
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, domain: &str) -> AppSpec {
        AppSpec {
            name: name.into(),
            image: format!("ghcr.io/x/{name}"),
            domain: domain.into(),
            port: 3000,
            health: "/up".into(),
            protected: false,
            command: None,
            entrypoint: None,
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
            build: None,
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
        let s = Store::open(&path).unwrap();
        assert_eq!(s.schema_version(), MIGRATIONS.len());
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
        let s = Store::open(&path).unwrap();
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
        let s = Store::open(&path).unwrap();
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
        assert!(matches!(s.migrate(), Err(StoreError::Corrupt(_))));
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
        assert_eq!(s.list_previews().unwrap().len(), 1);
    }
}
