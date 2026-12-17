//! Client config: contexts (named servers) and tokens (spec 1.5).
//!
//! `~/.config/crabploy/config.toml` holds `current` and the contexts. Tokens never go in that
//! file: they go to the macOS keychain when there is one, otherwise to `tokens.toml` next to it
//! with `0600` permissions (ADR 0010), and the CLI says which. `CRABPLOY_SERVER` and
//! `CRABPLOY_TOKEN` override everything, for CI.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default)]
    pub contexts: BTreeMap<String, Context>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Context {
    pub server: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Tokens {
    #[serde(default)]
    tokens: BTreeMap<String, String>,
}

/// Where the config lives: `$CRABPLOY_CONFIG_DIR`, else `$XDG_CONFIG_HOME/crabploy`,
/// else `~/.config/crabploy` (the same path on macOS and Linux).
pub fn config_dir() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("CRABPLOY_CONFIG_DIR") {
        return Ok(d.into());
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(x).join("crabploy"));
    }
    let home = std::env::var_os("HOME")
        .ok_or("cannot find your home directory (set HOME or CRABPLOY_CONFIG_DIR)")?;
    Ok(PathBuf::from(home).join(".config").join("crabploy"))
}

fn read_toml<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> Result<T, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn write_private(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub struct Store {
    dir: PathBuf,
    /// May this store use the OS keychain? Only the real, default config directory may.
    allow_keychain: bool,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            allow_keychain: false,
        }
    }

    pub fn from_env() -> Result<Self, String> {
        let mut s = Self::new(config_dir()?);
        s.allow_keychain = std::env::var_os("CRABPLOY_CONFIG_DIR").is_none();
        Ok(s)
    }

    fn config_path(&self) -> PathBuf {
        self.dir.join("config.toml")
    }
    fn tokens_path(&self) -> PathBuf {
        self.dir.join("tokens.toml")
    }

    pub fn load(&self) -> Result<Config, String> {
        read_toml(&self.config_path())
    }

    pub fn save(&self, cfg: &Config) -> Result<(), String> {
        write_private(
            &self.config_path(),
            &toml::to_string_pretty(cfg).map_err(|e| e.to_string())?,
        )
    }

    /// Should tokens go to the OS keychain? Only on macOS, and not when the config directory was
    /// overridden (tests, CI and containers want an isolated, file-only setup).
    /// `CRABPLOY_TOKEN_STORE=file|keychain` forces the choice.
    fn keychain_wanted(&self) -> bool {
        match std::env::var("CRABPLOY_TOKEN_STORE").ok().as_deref() {
            Some("file") => false,
            Some("keychain") => cfg!(target_os = "macos") && self.allow_keychain,
            _ => cfg!(target_os = "macos") && self.allow_keychain,
        }
    }

    pub fn token(&self, context: &str) -> Result<Option<String>, String> {
        if self.keychain_wanted() {
            if let Some(t) = keychain::get(context)? {
                return Ok(Some(t));
            }
        }
        let t: Tokens = read_toml(&self.tokens_path())?;
        Ok(t.tokens.get(context).cloned())
    }

    /// Save a token and say where it went. The keychain is preferred where there is one; if it
    /// refuses (locked, no GUI session), the owner-only file is used instead.
    pub fn set_token(&self, context: &str, token: &str) -> Result<TokenWhere, String> {
        if self.keychain_wanted() && keychain::set(context, token).is_ok() {
            // do not leave an older copy in the file
            let _ = self.remove_file_token(context);
            return Ok(TokenWhere::Keychain);
        }
        let mut t: Tokens = read_toml(&self.tokens_path())?;
        t.tokens.insert(context.to_owned(), token.to_owned());
        write_private(
            &self.tokens_path(),
            &toml::to_string_pretty(&t).map_err(|e| e.to_string())?,
        )?;
        Ok(TokenWhere::File)
    }

    fn remove_file_token(&self, context: &str) -> Result<bool, String> {
        let mut t: Tokens = read_toml(&self.tokens_path())?;
        let had = t.tokens.remove(context).is_some();
        if had {
            write_private(
                &self.tokens_path(),
                &toml::to_string_pretty(&t).map_err(|e| e.to_string())?,
            )?;
        }
        Ok(had)
    }

    /// Forget the saved token for a context, wherever it is. True when there was one.
    pub fn clear_token(&self, context: &str) -> Result<bool, String> {
        let mut had = self.remove_file_token(context)?;
        if self.keychain_wanted() {
            had |= keychain::delete(context)?;
        }
        Ok(had)
    }
}

/// Where a saved token lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenWhere {
    Keychain,
    File,
}

impl TokenWhere {
    pub fn describe(self) -> &'static str {
        match self {
            TokenWhere::Keychain => "the macOS keychain",
            TokenWhere::File => "a private file (owner-only permissions)",
        }
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    const SERVICE: &str = "crabploy";

    pub fn get(context: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(SERVICE, context).map_err(|e| e.to_string())?;
        match entry.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn set(context: &str, token: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, context)
            .and_then(|e| e.set_password(token))
            .map_err(|e| e.to_string())
    }

    pub fn delete(context: &str) -> Result<bool, String> {
        let entry = keyring::Entry::new(SERVICE, context).map_err(|e| e.to_string())?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Linux and other systems have no dependable keychain on a server or in CI, so tokens stay in
/// the owner-only file there (ADR 0010).
#[cfg(not(target_os = "macos"))]
mod keychain {
    pub fn get(_: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    pub fn set(_: &str, _: &str) -> Result<(), String> {
        Err("no keychain on this system".into())
    }
    pub fn delete(_: &str) -> Result<bool, String> {
        Ok(false)
    }
}

/// What a command needs to reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Context name for output (`prod`), or `env` when the environment overrides everything.
    pub name: String,
    pub server: String,
    pub token: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// No server is configured at all.
    NoServer,
    /// A context was asked for that does not exist.
    UnknownContext(String),
    /// A server is known but there is no token for it.
    NoToken(String),
    Other(String),
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::NoServer => write!(f, "not logged in to any server. Run `crabploy login <server-url> --token <key>`"),
            ResolveError::UnknownContext(c) => write!(f, "no context named {c:?}. `crabploy context ls` lists them"),
            ResolveError::NoToken(c) => write!(f, "no token saved for {c:?}. Run `crabploy login <server-url> --name {c} --token <key>`"),
            ResolveError::Other(m) => write!(f, "{m}"),
        }
    }
}

/// Pick the server and token. Order: `CRABPLOY_SERVER`/`CRABPLOY_TOKEN` (CI), then the
/// context named by `--context`, then `current`.
pub fn resolve(
    store: &Store,
    context_flag: Option<&str>,
    env_server: Option<&str>,
    env_token: Option<&str>,
) -> Result<Target, ResolveError> {
    let cfg = store.load().map_err(ResolveError::Other)?;
    if let Some(server) = env_server.filter(|s| !s.is_empty()) {
        let token = match env_token.filter(|t| !t.is_empty()) {
            Some(t) => t.to_owned(),
            None => {
                // CRABPLOY_SERVER alone: use the saved token of the matching context, if any.
                let ctx = cfg
                    .contexts
                    .iter()
                    .find(|(_, c)| trim_url(&c.server) == trim_url(server));
                match ctx.and_then(|(n, _)| store.token(n).ok().flatten()) {
                    Some(t) => t,
                    None => return Err(ResolveError::NoToken("CRABPLOY_SERVER".into())),
                }
            }
        };
        return Ok(Target {
            name: "env".into(),
            server: trim_url(server),
            token,
        });
    }
    let name = match context_flag {
        Some(n) => n.to_owned(),
        None => cfg.current.clone().ok_or(ResolveError::NoServer)?,
    };
    let ctx = cfg
        .contexts
        .get(&name)
        .ok_or_else(|| ResolveError::UnknownContext(name.clone()))?;
    let token = match env_token.filter(|t| !t.is_empty()) {
        Some(t) => t.to_owned(),
        None => store
            .token(&name)
            .map_err(ResolveError::Other)?
            .ok_or_else(|| ResolveError::NoToken(name.clone()))?,
    };
    Ok(Target {
        name,
        server: trim_url(&ctx.server),
        token,
    })
}

pub fn trim_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_owned()
}

/// `deploy.example.com` -> `https://deploy.example.com`. A scheme the user typed is kept.
pub fn normalize_server(input: &str) -> Result<String, String> {
    let u = trim_url(input);
    if u.is_empty() {
        return Err("the server URL is empty".into());
    }
    let with_scheme = if u.contains("://") {
        u
    } else {
        format!("https://{u}")
    };
    if !(with_scheme.starts_with("https://") || with_scheme.starts_with("http://")) {
        return Err(format!("{input:?} is not an http(s) URL"));
    }
    Ok(with_scheme)
}

/// A short default context name from a URL: the host without the port.
pub fn default_context_name(server: &str) -> String {
    let host = server.split("://").nth(1).unwrap_or(server);
    host.split('/')
        .next()
        .unwrap_or(host)
        .split(':')
        .next()
        .unwrap_or(host)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> Store {
        let dir =
            std::env::temp_dir().join(format!("crabploy-cfg-{}-{}", std::process::id(), nanos()));
        Store::new(dir)
    }
    fn nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }

    #[test]
    fn urls_are_normalized() {
        assert_eq!(
            normalize_server("deploy.example.com").unwrap(),
            "https://deploy.example.com"
        );
        assert_eq!(
            normalize_server("https://deploy.example.com/").unwrap(),
            "https://deploy.example.com"
        );
        assert_eq!(
            normalize_server("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(normalize_server("ftp://x").is_err());
        assert!(normalize_server("  ").is_err());
        assert_eq!(
            default_context_name("https://deploy.example.com"),
            "deploy.example.com"
        );
        assert_eq!(default_context_name("http://127.0.0.1:8080"), "127.0.0.1");
    }

    #[test]
    fn contexts_roundtrip_and_tokens_stay_out_of_config_toml() {
        let s = tmp();
        let mut cfg = Config::default();
        cfg.contexts.insert(
            "prod".into(),
            Context {
                server: "https://deploy.example.com".into(),
            },
        );
        cfg.current = Some("prod".into());
        s.save(&cfg).unwrap();
        s.set_token("prod", "cb_secret_value").unwrap();
        assert_eq!(s.load().unwrap(), cfg);
        assert_eq!(s.token("prod").unwrap().as_deref(), Some("cb_secret_value"));
        assert_eq!(s.token("other").unwrap(), None);
        let config_text = std::fs::read_to_string(s.dir.join("config.toml")).unwrap();
        assert!(
            !config_text.contains("cb_secret_value"),
            "token leaked into config.toml"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(s.dir.join("tokens.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn resolve_order_flag_then_current_and_env_wins() {
        let s = tmp();
        let mut cfg = Config::default();
        cfg.contexts.insert(
            "prod".into(),
            Context {
                server: "https://prod.example.com/".into(),
            },
        );
        cfg.contexts.insert(
            "stage".into(),
            Context {
                server: "https://stage.example.com".into(),
            },
        );
        cfg.current = Some("prod".into());
        s.save(&cfg).unwrap();
        s.set_token("prod", "tp").unwrap();
        s.set_token("stage", "ts").unwrap();

        let t = resolve(&s, None, None, None).unwrap();
        assert_eq!(
            (t.name.as_str(), t.server.as_str(), t.token.as_str()),
            ("prod", "https://prod.example.com", "tp")
        );
        let t = resolve(&s, Some("stage"), None, None).unwrap();
        assert_eq!((t.name.as_str(), t.token.as_str()), ("stage", "ts"));
        // CI: env overrides everything
        let t = resolve(
            &s,
            Some("stage"),
            Some("https://ci.example.com"),
            Some("tci"),
        )
        .unwrap();
        assert_eq!(
            (t.name.as_str(), t.server.as_str(), t.token.as_str()),
            ("env", "https://ci.example.com", "tci")
        );
        // env token with a saved server
        let t = resolve(&s, None, None, Some("tenv")).unwrap();
        assert_eq!((t.name.as_str(), t.token.as_str()), ("prod", "tenv"));
        assert_eq!(
            resolve(&s, Some("nope"), None, None),
            Err(ResolveError::UnknownContext("nope".into()))
        );
    }

    #[test]
    fn nothing_configured_says_so() {
        let s = tmp();
        assert_eq!(resolve(&s, None, None, None), Err(ResolveError::NoServer));
        let mut cfg = Config::default();
        cfg.contexts.insert(
            "prod".into(),
            Context {
                server: "https://p".into(),
            },
        );
        cfg.current = Some("prod".into());
        s.save(&cfg).unwrap();
        assert_eq!(
            resolve(&s, None, None, None),
            Err(ResolveError::NoToken("prod".into()))
        );
    }
}
