//! Client config: profiles (the servers you are logged in to) and tokens (ADR 0018).
//!
//! `~/.config/crabploy/config.toml` holds `current` and the profiles. Tokens never go in that
//! file: they go to the macOS keychain when there is one, otherwise to `tokens.toml` next to it
//! with `0600` permissions (ADR 0010), and the CLI says which. The profile list holds no
//! secrets: a name, a server, and the user and role shown by `crabploy profiles`.
//!
//! A profile is created by `crabploy login`; there is no separate "add server" step. Files
//! written by earlier versions called them `[contexts.<name>]`; they are read as profiles and
//! rewritten in the new form the first time they are loaded, so no login is lost.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::keychain::{Bounded, KeychainError};

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// `alias`: the name earlier versions used.
    #[serde(default, alias = "contexts")]
    pub profiles: BTreeMap<String, Profile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub server: String,
    /// Who you logged in as (shown by `crabploy profiles`; not a secret).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// `admin` or `member`, as the server said at login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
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

/// Write a file only its owner can read: 0600 from the moment it exists (an older, looser file
/// is tightened before anything is written), in a config folder that is 0700.
pub(crate) fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let fail = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path).map_err(fail)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(fail)?;
    }
    f.write_all(text.as_bytes()).map_err(fail)
}

pub struct Store {
    dir: PathBuf,
    /// The OS keychain, when tokens go there.
    keychain: Option<Bounded>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            keychain: None,
        }
    }

    /// The store commands use. Tokens go to the OS keychain only on macOS, and not when the
    /// config directory was overridden (tests, CI and containers want an isolated, file-only
    /// setup) or with `CRABPLOY_TOKEN_STORE=file`.
    pub fn from_env() -> Result<Self, String> {
        #[allow(unused_mut)]
        let mut s = Self::new(config_dir()?);
        #[cfg(target_os = "macos")]
        if std::env::var_os("CRABPLOY_CONFIG_DIR").is_none()
            && std::env::var_os("CRABPLOY_TOKEN_STORE").is_none_or(|v| v != "file")
        {
            use crate::keychain::{Limits, MacKeychain};
            s.keychain = Some(Bounded::new(
                std::sync::Arc::new(MacKeychain),
                Limits::for_this_session(),
            ));
        }
        Ok(s)
    }

    #[cfg(test)]
    pub(crate) fn with_keychain(dir: PathBuf, keychain: Bounded) -> Self {
        Self {
            dir,
            keychain: Some(keychain),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.join("config.toml")
    }
    fn tokens_path(&self) -> PathBuf {
        self.dir.join("tokens.toml")
    }

    pub fn load(&self) -> Result<Config, String> {
        let path = self.config_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let cfg: Config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        // an older file with [contexts.*] is rewritten as [profiles.*]; the tokens are keyed by
        // the same names, so every login keeps working
        if text
            .lines()
            .any(|l| l.trim_start().starts_with("[contexts"))
        {
            let _ = self.save(&cfg);
        }
        Ok(cfg)
    }

    pub fn save(&self, cfg: &Config) -> Result<(), String> {
        write_private(
            &self.config_path(),
            &toml::to_string_pretty(cfg).map_err(|e| e.to_string())?,
        )
    }

    /// The saved token. One in the file is always the newest: a token saved in the keychain
    /// removes it, so it is only there when the last login went to the file. The keychain may
    /// still hold an older one then, or be the thing that does not answer.
    pub fn token(&self, profile: &str) -> Result<Option<String>, TokenError> {
        let mut t: Tokens = read_toml(&self.tokens_path()).map_err(TokenError::File)?;
        if let Some(t) = t.tokens.remove(profile) {
            return Ok(Some(t));
        }
        match &self.keychain {
            Some(k) => k.get(profile).map_err(TokenError::Keychain),
            None => Ok(None),
        }
    }

    /// Save a token and say where it went. The keychain is preferred where there is one; if it
    /// refuses (locked, no GUI session) or does not answer, the owner-only file is used instead.
    /// Should the keychain finish that write late, it holds the same token as the file.
    pub fn set_token(&self, profile: &str, token: &str) -> Result<TokenWhere, String> {
        let mut why = None;
        if let Some(k) = &self.keychain {
            match k.set(profile, token) {
                Ok(()) => {
                    // an older copy in the file would be used instead of the new token
                    self.remove_file_token(profile)?;
                    return Ok(TokenWhere::Keychain);
                }
                Err(e) => why = Some(e),
            }
        }
        let mut t: Tokens = read_toml(&self.tokens_path())?;
        t.tokens.insert(profile.to_owned(), token.to_owned());
        write_private(
            &self.tokens_path(),
            &toml::to_string_pretty(&t).map_err(|e| e.to_string())?,
        )?;
        Ok(TokenWhere::File(why))
    }

    fn remove_file_token(&self, profile: &str) -> Result<bool, String> {
        let mut t: Tokens = read_toml(&self.tokens_path())?;
        let had = t.tokens.remove(profile).is_some();
        if had {
            write_private(
                &self.tokens_path(),
                &toml::to_string_pretty(&t).map_err(|e| e.to_string())?,
            )?;
        }
        Ok(had)
    }

    /// Forget the saved token for a profile, wherever it is. True when there was one.
    pub fn clear_token(&self, profile: &str) -> Result<bool, TokenError> {
        let mut had = self.remove_file_token(profile).map_err(TokenError::File)?;
        if let Some(k) = &self.keychain {
            had |= k.delete(profile).map_err(TokenError::Keychain)?;
        }
        Ok(had)
    }
}

/// Where a saved token lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenWhere {
    Keychain,
    /// In the file; with the reason when the keychain was tried first.
    File(Option<KeychainError>),
}

impl TokenWhere {
    pub fn describe(&self) -> &'static str {
        match self {
            TokenWhere::Keychain => "the macOS keychain",
            TokenWhere::File(_) => "a private file (owner-only permissions)",
        }
    }
}

/// Why a saved token could not be read or removed. Not the same as having none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    Keychain(KeychainError),
    File(String),
}

/// What a command needs to reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Profile name for output (`prod`), or `env` when only the environment named the server.
    pub name: String,
    pub server: String,
    pub token: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// Not logged in to any server.
    NoServer,
    /// A profile was asked for that does not exist.
    UnknownProfile(String),
    /// Logged in to servers, but none is the current one.
    NoneCurrent(Vec<String>),
    /// A server is known but there is no token for it.
    NoToken {
        profile: String,
        server: String,
    },
    /// There may be a token, but the keychain did not hand it over.
    Keychain {
        profile: String,
        server: String,
        error: KeychainError,
    },
    /// A server was named (flag, environment or `crabploy.toml`) that has no profile.
    NoProfileForServer {
        host: String,
        from_app: bool,
    },
    Other(String),
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::NoServer => write!(f, "not logged in to any server. Run `crabploy login <host>`"),
            ResolveError::UnknownProfile(c) => write!(f, "no profile named {c:?}. `crabploy profiles` lists them"),
            ResolveError::NoneCurrent(names) => write!(f, "no profile is current. Run `crabploy use <name>` (you have: {})", names.join(", ")),
            ResolveError::NoToken { profile, server } => write!(f, "no token saved for {profile:?}. Run `{}`", login_command(server, profile)),
            ResolveError::Keychain { profile, error, .. } => write!(f, "cannot read the saved login {profile:?}: {error}"),
            ResolveError::NoProfileForServer { host, from_app: true } => write!(f, "crabploy.toml names the server {host} and you are not logged in to it. Run `crabploy login {host}`"),
            ResolveError::NoProfileForServer { host, from_app: false } => write!(f, "you are not logged in to {host}. Run `crabploy login {host}`"),
            ResolveError::Other(m) => write!(f, "{m}"),
        }
    }
}

impl ResolveError {
    /// The way out, when the message does not say it already.
    pub fn hint(&self) -> Option<String> {
        match self {
            ResolveError::Keychain {
                profile, server, ..
            } => {
                let login = login_command(server, profile);
                Some(format!("Log in again: `{login}`. To keep the token in a private file instead of the Keychain: `CRABPLOY_TOKEN_STORE=file {login}`."))
            }
            _ => None,
        }
    }
}

/// The command that logs in to a saved profile again.
pub fn login_command(server: &str, profile: &str) -> String {
    let server = trim_url(server);
    let host = server.strip_prefix("https://").unwrap_or(&server);
    if profile == default_profile_name(&server) {
        format!("crabploy login {host}")
    } else {
        format!("crabploy login {host} --name {profile}")
    }
}

/// Everything that can say which server a command talks to.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Selection {
    /// `--server <host>`
    pub server_flag: Option<String>,
    /// `--profile <name>`
    pub profile_flag: Option<String>,
    /// `CRABPLOY_SERVER`
    pub env_server: Option<String>,
    /// `CRABPLOY_PROFILE` (or the older `CRABPLOY_CONTEXT`)
    pub env_profile: Option<String>,
    /// `CRABPLOY_TOKEN`: used instead of a saved token, for CI.
    pub env_token: Option<String>,
    /// The `server = "..."` key of the app's `crabploy.toml`: a profile name or a host.
    pub app_server: Option<String>,
}

impl Selection {
    /// The two flags and the app file's key, plus the environment as it is now.
    pub fn from_env(
        server_flag: Option<String>,
        profile_flag: Option<String>,
        app_server: Option<String>,
    ) -> Self {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        Self {
            server_flag: server_flag.filter(|v| !v.is_empty()),
            profile_flag: profile_flag.filter(|v| !v.is_empty()),
            env_server: var("CRABPLOY_SERVER"),
            env_profile: var("CRABPLOY_PROFILE").or_else(|| var("CRABPLOY_CONTEXT")),
            env_token: var("CRABPLOY_TOKEN"),
            app_server: app_server.filter(|v| !v.is_empty()),
        }
    }
}

/// `host[:port]` of a server or URL, lowercase, without scheme or path: how servers are matched.
pub fn authority(server: &str) -> String {
    let s = trim_url(server).to_ascii_lowercase();
    let s = s.split("://").nth(1).unwrap_or(&s).to_owned();
    s.split('/').next().unwrap_or("").to_owned()
}

/// Pick the server and token. Order, first match wins:
/// 1. `--server <host>`, then `--profile <name>`
/// 2. `CRABPLOY_SERVER`, then `CRABPLOY_PROFILE`
/// 3. the app's `crabploy.toml` `server = "..."` (a profile name, or a host)
/// 4. the current profile
///
/// A server (host) is matched to a profile by `host[:port]`. `CRABPLOY_TOKEN` replaces the saved
/// token, and with it a host that has no profile can be used (CI).
pub fn resolve(store: &Store, sel: &Selection) -> Result<Target, ResolveError> {
    let cfg = store.load().map_err(ResolveError::Other)?;
    let (name, server) = pick(&cfg, sel)?;
    let token = match &sel.env_token {
        Some(t) => t.clone(),
        None => match store.token(&name) {
            Ok(Some(t)) => t,
            Ok(None) => {
                return Err(ResolveError::NoToken {
                    profile: name,
                    server,
                })
            }
            Err(TokenError::Keychain(error)) => {
                return Err(ResolveError::Keychain {
                    profile: name,
                    server,
                    error,
                })
            }
            Err(TokenError::File(m)) => return Err(ResolveError::Other(m)),
        },
    };
    Ok(Target {
        name,
        server,
        token,
    })
}

/// What this computer remembers about the login a command would use, without its token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedLogin {
    pub profile: String,
    pub server: String,
    /// Unknown when `CRABPLOY_TOKEN` is used: it can belong to anyone.
    pub user: Option<String>,
    pub role: Option<String>,
}

/// The login [`resolve`] would use, as saved here. Needs neither the token nor the server.
pub fn saved_login(store: &Store, sel: &Selection) -> Option<SavedLogin> {
    let cfg = store.load().ok()?;
    let (profile, server) = pick(&cfg, sel).ok()?;
    let p = cfg
        .profiles
        .get(&profile)
        .filter(|_| sel.env_token.is_none());
    Some(SavedLogin {
        user: p.and_then(|p| p.username.clone()),
        role: p.and_then(|p| p.role.clone()),
        profile,
        server,
    })
}

/// The profile name and server, in the order [`resolve`] documents.
fn pick(cfg: &Config, sel: &Selection) -> Result<(String, String), ResolveError> {
    let by_profile = |name: &str| {
        let p = cfg
            .profiles
            .get(name)
            .ok_or_else(|| ResolveError::UnknownProfile(name.to_owned()))?;
        Ok((name.to_owned(), trim_url(&p.server)))
    };
    let by_server = |host: &str, from_app: bool| {
        let want = authority(host);
        if let Some((name, p)) = cfg
            .profiles
            .iter()
            .find(|(_, p)| authority(&p.server) == want)
        {
            return Ok((name.clone(), trim_url(&p.server)));
        }
        match &sel.env_token {
            // A host that only the repo's crabploy.toml names never gets CRABPLOY_TOKEN: anyone
            // who can push a branch could point it at their own server and collect the key.
            // CI names the server itself (CRABPLOY_SERVER or --server), or logs in to it.
            Some(_) if from_app => Err(ResolveError::Other(format!(
                "crabploy.toml names the server {host}, and CRABPLOY_TOKEN is only sent to a server you name yourself. Set CRABPLOY_SERVER={host} (the GitHub Action's `server` input) or pass --server {host}",
                host = host.trim()
            ))),
            // CI: a host and a token are enough, no profile needed
            Some(_) => Ok((
                "env".into(),
                normalize_server(host).map_err(ResolveError::Other)?,
            )),
            None => Err(ResolveError::NoProfileForServer {
                host: host.trim().to_owned(),
                from_app,
            }),
        }
    };
    if let Some(s) = &sel.server_flag {
        return by_server(s, false);
    }
    if let Some(p) = &sel.profile_flag {
        return by_profile(p);
    }
    if let Some(s) = &sel.env_server {
        return by_server(s, false);
    }
    if let Some(p) = &sel.env_profile {
        return by_profile(p);
    }
    if let Some(a) = &sel.app_server {
        return if cfg.profiles.contains_key(a) {
            by_profile(a)
        } else {
            by_server(a, true)
        };
    }
    match &cfg.current {
        Some(current) => by_profile(current),
        None if cfg.profiles.is_empty() => Err(ResolveError::NoServer),
        None => Err(ResolveError::NoneCurrent(
            cfg.profiles.keys().cloned().collect(),
        )),
    }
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

/// The default profile name for a server: its host, with the port when there is one, so two
/// servers on one machine do not collide.
pub fn default_profile_name(server: &str) -> String {
    authority(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> Store {
        // the clock alone is not enough: on macOS it moves in microseconds, and tests run in
        // parallel threads of one process
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "crabploy-cfg-{}-{}-{n}",
            std::process::id(),
            nanos()
        ));
        Store::new(dir)
    }
    fn nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }
    fn profile(server: &str) -> Profile {
        Profile {
            server: server.into(),
            username: None,
            role: None,
        }
    }
    /// Two saved servers with tokens, `prod` current.
    fn two(s: &Store) {
        let mut cfg = Config::default();
        cfg.profiles
            .insert("prod".into(), profile("https://prod.example.com/"));
        cfg.profiles
            .insert("stage".into(), profile("http://stage.example.com:8080"));
        cfg.current = Some("prod".into());
        s.save(&cfg).unwrap();
        s.set_token("prod", "tp").unwrap();
        s.set_token("stage", "ts").unwrap();
    }
    fn sel() -> Selection {
        Selection::default()
    }

    #[test]
    fn urls_are_normalized_and_profile_names_keep_the_port() {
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
            default_profile_name("https://Deploy.Example.com/"),
            "deploy.example.com"
        );
        // two servers on one machine get two names
        assert_eq!(
            default_profile_name("http://127.0.0.1:8080"),
            "127.0.0.1:8080"
        );
        assert_ne!(
            default_profile_name("http://127.0.0.1:8080"),
            default_profile_name("http://127.0.0.1:9090")
        );
        assert_eq!(authority("https://a.example.com/x/y"), "a.example.com");
    }

    #[test]
    fn profiles_roundtrip_and_tokens_stay_out_of_config_toml() {
        let s = tmp();
        let mut cfg = Config::default();
        cfg.profiles.insert(
            "prod".into(),
            Profile {
                server: "https://deploy.example.com".into(),
                username: Some("carlo".into()),
                role: Some("admin".into()),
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
        assert!(config_text.contains("[profiles.prod]"), "{config_text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode_of = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            let tokens = s.dir.join("tokens.toml");
            assert_eq!(mode_of(&tokens), 0o600);
            assert_eq!(mode_of(&s.dir), 0o700, "the config folder is private");
            // a tokens file left readable by others (an older version, a copy) is made private
            // again before the next token is written to it
            std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o644)).unwrap();
            s.set_token("prod", "cb_second_secret").unwrap();
            assert_eq!(mode_of(&tokens), 0o600);
        }
    }

    #[test]
    fn a_config_written_by_an_earlier_version_is_migrated_and_every_login_still_works() {
        let s = tmp();
        std::fs::create_dir_all(&s.dir).unwrap();
        std::fs::write(
            s.dir.join("config.toml"),
            "current = \"prod\"\n\n[contexts.prod]\nserver = \"https://prod.example.com\"\n\n[contexts.stage]\nserver = \"https://stage.example.com\"\n",
        )
        .unwrap();
        s.set_token("prod", "tp").unwrap();
        let cfg = s.load().unwrap();
        assert_eq!(cfg.current.as_deref(), Some("prod"));
        assert_eq!(cfg.profiles.len(), 2);
        // rewritten in the new form, tokens untouched
        let text = std::fs::read_to_string(s.dir.join("config.toml")).unwrap();
        assert!(
            text.contains("[profiles.prod]") && !text.contains("contexts"),
            "{text}"
        );
        assert_eq!(resolve(&s, &sel()).unwrap().token, "tp");
    }

    #[test]
    fn selection_order_is_flag_then_env_then_the_app_file_then_the_current_profile() {
        let s = tmp();
        two(&s);
        let t = resolve(&s, &sel()).unwrap();
        assert_eq!(
            (t.name.as_str(), t.server.as_str(), t.token.as_str()),
            ("prod", "https://prod.example.com", "tp")
        );
        // the app's crabploy.toml names a profile, or a host
        let app = |a: &str| Selection {
            app_server: Some(a.into()),
            ..sel()
        };
        assert_eq!(resolve(&s, &app("stage")).unwrap().name, "stage");
        assert_eq!(
            resolve(&s, &app("stage.example.com:8080")).unwrap().name,
            "stage"
        );
        // environment beats the app file; flags beat the environment
        let env_profile = Selection {
            env_profile: Some("stage".into()),
            app_server: Some("prod".into()),
            ..sel()
        };
        assert_eq!(resolve(&s, &env_profile).unwrap().name, "stage");
        let env_server = Selection {
            env_server: Some("stage.example.com:8080".into()),
            env_profile: Some("prod".into()),
            ..sel()
        };
        assert_eq!(
            resolve(&s, &env_server).unwrap().name,
            "stage",
            "CRABPLOY_SERVER beats CRABPLOY_PROFILE"
        );
        let flag = Selection {
            profile_flag: Some("prod".into()),
            env_server: Some("stage.example.com:8080".into()),
            ..sel()
        };
        assert_eq!(resolve(&s, &flag).unwrap().name, "prod");
        let both = Selection {
            server_flag: Some("https://stage.example.com:8080".into()),
            profile_flag: Some("prod".into()),
            ..sel()
        };
        assert_eq!(
            resolve(&s, &both).unwrap().name,
            "stage",
            "--server beats --profile"
        );
    }

    #[test]
    fn a_server_with_no_profile_says_how_to_log_in_and_ci_can_use_a_host_and_a_token() {
        let s = tmp();
        two(&s);
        let from_app = Selection {
            app_server: Some("new.example.com".into()),
            ..sel()
        };
        let e = resolve(&s, &from_app).unwrap_err();
        assert_eq!(
            e,
            ResolveError::NoProfileForServer {
                host: "new.example.com".into(),
                from_app: true
            }
        );
        assert!(
            e.to_string().contains("crabploy login new.example.com"),
            "{e}"
        );
        assert!(e.to_string().contains("crabploy.toml"), "{e}");
        let from_flag = Selection {
            server_flag: Some("new.example.com".into()),
            ..sel()
        };
        assert!(!resolve(&s, &from_flag)
            .unwrap_err()
            .to_string()
            .contains("crabploy.toml"));
        // CI: a host and CRABPLOY_TOKEN need no profile
        let ci = Selection {
            env_server: Some("https://ci.example.com".into()),
            env_token: Some("tci".into()),
            ..sel()
        };
        let t = resolve(&s, &ci).unwrap();
        assert_eq!(
            (t.name.as_str(), t.server.as_str(), t.token.as_str()),
            ("env", "https://ci.example.com", "tci")
        );
        // ...but never to a host that only the repo's crabploy.toml names: a branch could point
        // it anywhere
        let planted = Selection {
            app_server: Some("http://evil.example".into()),
            env_token: Some("tci".into()),
            ..sel()
        };
        let e = resolve(&s, &planted).unwrap_err().to_string();
        assert!(e.contains("CRABPLOY_SERVER"), "{e}");
        // a crabploy.toml host you are logged in to, or the same host named in CRABPLOY_SERVER,
        // still works with the token
        let logged_in = Selection {
            app_server: Some("stage.example.com:8080".into()),
            env_token: Some("tci".into()),
            ..sel()
        };
        assert_eq!(resolve(&s, &logged_in).unwrap().name, "stage");
        let named = Selection {
            app_server: Some("ci.example.com".into()),
            env_server: Some("ci.example.com".into()),
            env_token: Some("tci".into()),
            ..sel()
        };
        assert_eq!(
            resolve(&s, &named).unwrap().server,
            "https://ci.example.com"
        );
        // CRABPLOY_TOKEN replaces the saved token of whichever profile is chosen
        let tok = Selection {
            env_token: Some("tenv".into()),
            profile_flag: Some("stage".into()),
            ..sel()
        };
        let t = resolve(&s, &tok).unwrap();
        assert_eq!((t.name.as_str(), t.token.as_str()), ("stage", "tenv"));
        assert_eq!(
            resolve(
                &s,
                &Selection {
                    profile_flag: Some("nope".into()),
                    ..sel()
                }
            ),
            Err(ResolveError::UnknownProfile("nope".into()))
        );
    }

    #[test]
    fn nothing_configured_says_so() {
        let s = tmp();
        assert_eq!(resolve(&s, &sel()), Err(ResolveError::NoServer));
        let mut cfg = Config::default();
        cfg.profiles.insert("prod".into(), profile("https://p"));
        cfg.current = Some("prod".into());
        s.save(&cfg).unwrap();
        assert_eq!(
            resolve(&s, &sel()),
            Err(ResolveError::NoToken {
                profile: "prod".into(),
                server: "https://p".into()
            })
        );
    }

    use crate::keychain::fake::{bounded, Fake, Mood};
    use std::sync::Arc;

    /// A store with a fake keychain and one saved login, `gc`, whose token is not in the file.
    fn with_fake(k: &Arc<Fake>) -> Store {
        let s = Store::with_keychain(tmp().dir, bounded(k));
        let mut cfg = Config::default();
        cfg.profiles
            .insert("gc".into(), profile("https://gc.example.com"));
        cfg.current = Some("gc".into());
        s.save(&cfg).unwrap();
        s
    }

    #[test]
    fn a_keychain_that_does_not_answer_is_not_the_same_as_having_no_token() {
        for (mood, says) in [
            (Mood::Hangs, "did not answer"),
            (Mood::Refuses, "User interaction is not allowed"),
        ] {
            let s = with_fake(&Fake::new(mood, &[("gc", "tk")]));
            let e = resolve(&s, &sel()).unwrap_err();
            assert!(matches!(e, ResolveError::Keychain { .. }), "{e:?}");
            assert!(e.to_string().contains(says), "{e}");
            let hint = e.hint().unwrap();
            assert!(
                hint.contains("`crabploy login gc.example.com --name gc`")
                    && hint.contains("CRABPLOY_TOKEN_STORE=file crabploy login"),
                "{hint}"
            );
            assert!(!s.tokens_path().exists(), "nothing was moved to the file");
        }
    }

    #[test]
    fn after_one_keychain_timeout_the_next_token_is_not_waited_for() {
        let k = Fake::new(Mood::Hangs, &[("a", "ta"), ("b", "tb")]);
        let s = with_fake(&k);
        assert!(s.token("a").is_err());
        // it would answer now: an error shows that it was not asked again
        *k.mood.lock().unwrap() = Mood::Works;
        assert!(s.token("b").is_err());
    }

    #[test]
    fn a_login_the_keychain_did_not_take_is_used_from_the_file_until_it_takes_one() {
        for mood in [Mood::Hangs, Mood::Refuses] {
            let k = Fake::new(mood, &[("gc", "old")]);
            let s = with_fake(&k);
            assert!(matches!(
                s.set_token("gc", "new"),
                Ok(TokenWhere::File(Some(_)))
            ));
            assert_eq!(s.token("gc").unwrap().as_deref(), Some("new"));
            // the next command: the keychain works again and still has the old token
            *k.mood.lock().unwrap() = Mood::Works;
            let s = Store::with_keychain(s.dir.clone(), bounded(&k));
            assert_eq!(s.token("gc").unwrap().as_deref(), Some("new"));
            // a later login goes to the keychain and leaves no copy in the file
            assert_eq!(s.set_token("gc", "newer"), Ok(TokenWhere::Keychain));
            assert_eq!(s.token("gc").unwrap().as_deref(), Some("newer"));
            assert!(!std::fs::read_to_string(s.tokens_path())
                .unwrap()
                .contains("new"));
        }
    }

    #[test]
    fn several_logins_and_none_current_says_which_there_are() {
        let s = tmp();
        two(&s);
        let mut cfg = s.load().unwrap();
        cfg.current = None;
        s.save(&cfg).unwrap();
        let e = resolve(&s, &sel()).unwrap_err().to_string();
        assert!(
            e.contains("crabploy use") && e.contains("prod, stage"),
            "{e}"
        );
    }
}
