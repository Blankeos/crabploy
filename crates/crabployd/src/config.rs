//! `server.toml` (spec 1.6). The installer writes it through `crabployd init`; nobody should
//! need to edit it by hand.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Hostname that serves the API over HTTPS (for example `deploy.example.com`).
    pub host: String,
    /// Contact address for Let's Encrypt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acme_email: Option<String>,
    #[serde(default = "d_http")]
    pub http_listen: SocketAddr,
    #[serde(default = "d_https")]
    pub https_listen: SocketAddr,
    /// `false` serves plain HTTP only, with no certificates: for local development and tests.
    #[serde(default = "d_true")]
    pub tls: bool,
    /// Where the API listens. Loopback only: the proxy forwards `host` to it.
    #[serde(default = "d_api")]
    pub api_listen: SocketAddr,
    #[serde(default = "d_data")]
    pub data_dir: PathBuf,
    #[serde(default = "d_sock")]
    pub docker_socket: PathBuf,
    /// Seconds an old version keeps finishing requests after a swap.
    #[serde(default = "d_drain")]
    pub drain_secs: u64,
    /// Seconds a new version gets to become healthy.
    #[serde(default = "d_health_deadline")]
    pub health_deadline_secs: u64,
    /// Milliseconds between health probes of a new version (spec 1.1: every 2 s).
    #[serde(default = "d_health_interval")]
    pub health_interval_ms: u64,
    #[serde(default = "d_acme_dir")]
    pub acme_directory: String,
    /// Extra trusted root for the ACME server (only for a test CA such as Pebble).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acme_root: Option<PathBuf>,
    /// The server's public IPv4 address. Needed only for generated domains (`domain = "auto"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_ip: Option<std::net::IpAddr>,
    /// This daemon's id, put on every app container it makes (label `crabploy.server`). At start
    /// the daemon removes leftover app containers that no live deploy owns; with an id it only
    /// touches containers carrying its own, so two daemons on one Docker host (or two test runs)
    /// never remove each other's. `crabployd init` writes one. Empty (servers set up before it
    /// existed): the sweep covers every Crabploy app container on the host, as before.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_id: String,
    /// The most a build context may weigh once compressed, in megabytes (ADR 0028).
    #[serde(default = "d_build_max_mb")]
    pub build_max_context_mb: u64,
    /// The most an image built elsewhere (`crabploy deploy --build local`) may weigh once
    /// compressed, in megabytes (ADR 0031).
    #[serde(default = "d_build_max_image_mb")]
    pub build_max_image_mb: u64,
    /// Seconds a build may run before it is stopped.
    #[serde(default = "d_build_timeout")]
    pub build_timeout_secs: u64,
    /// How many built images of each app are kept for rollbacks; older ones are removed.
    #[serde(default = "d_build_keep")]
    pub build_keep_images: usize,
    /// Serve the web dashboard on `host` (ADR 0035). `false` removes its routes: the API host
    /// then answers only `/v1/`, exactly as before the dashboard existed.
    #[serde(default = "d_true")]
    pub ui: bool,
    /// Sample the machine's and each app's CPU and memory once a minute, for the dashboard's
    /// Server screen and sparklines (ADR 0035): 24 hours kept in memory, nothing on disk. Off
    /// with `metrics = false`, and whenever `ui = false`.
    #[serde(default = "d_true")]
    pub metrics: bool,
    /// Seconds between two samples (60). Tests make it shorter; points stay one per minute.
    #[serde(default = "d_metrics_secs")]
    pub metrics_interval_secs: u64,
    /// `sha256:<hex>` of the bootstrap admin key (slice 1 auth; replaced by logins in slice 2).
    pub bootstrap_key_hash: String,
    /// `sha256:<hex>` of the one-time setup code that creates the first admin. Absent once the
    /// server has no code to give out (for example after `crabployd reset-admin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_code_hash: Option<String>,
    /// GitHub's REST API (ADR 0037). Only tests change it, to point at a fake GitHub.
    #[serde(
        default = "d_github_api",
        skip_serializing_if = "is_default_github_api"
    )]
    pub github_api_url: String,
    /// GitHub's web address: the app registration form, and the base of clone URLs
    /// (`<github_url>/<owner>/<name>.git`). Only tests change it (a local git server).
    #[serde(default = "d_github", skip_serializing_if = "is_default_github")]
    pub github_url: String,
    /// The OpenID Connect issuer for Google sign-in (ADR 0032). Only tests change it, to point at
    /// a stand-in provider.
    #[serde(
        default = "d_google_issuer",
        skip_serializing_if = "is_default_google_issuer"
    )]
    pub google_issuer: String,
    /// Only accounts whose email is verified may sign in (ADR 0042): a link we emailed, or a
    /// Google or GitHub sign-in. Off by default. It needs a way to verify: email (`SMTP_*` in
    /// `server.env`) or Google or GitHub sign-in; without any, the daemon says so and leaves it
    /// off. Owners are never locked out by it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub verified_emails_only: bool,
    /// `server.env` next to this file (ADR 0039): the sign-in providers' credentials. Set when
    /// the config is loaded from a file; `None` means no providers (tests).
    #[serde(skip)]
    pub env_path: Option<PathBuf>,
    /// `[previews]`: who can open a preview (ADR 0043).
    #[serde(default, skip_serializing_if = "Previews::is_default")]
    pub previews: Previews,
}

/// `[previews]` in server.toml.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Previews {
    /// Only people signed in to this server (any role) can open a preview in a browser;
    /// automation sends the app's bypass secret. `false` makes previews public (ADR 0043).
    #[serde(default = "d_true")]
    pub protect: bool,
}

impl Default for Previews {
    fn default() -> Self {
        Self { protect: true }
    }
}

impl Previews {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn d_google_issuer() -> String {
    crate::oidc::GOOGLE_ISSUER.into()
}
fn is_default_google_issuer(s: &str) -> bool {
    s == crate::oidc::GOOGLE_ISSUER
}

fn d_github_api() -> String {
    "https://api.github.com".into()
}
fn is_default_github_api(s: &str) -> bool {
    s == d_github_api()
}
fn d_github() -> String {
    "https://github.com".into()
}
fn is_default_github(s: &str) -> bool {
    s == d_github()
}

fn d_http() -> SocketAddr {
    "0.0.0.0:80".parse().unwrap()
}
fn d_https() -> SocketAddr {
    "0.0.0.0:443".parse().unwrap()
}
fn d_metrics_secs() -> u64 {
    60
}

fn d_true() -> bool {
    true
}
fn is_false(b: &bool) -> bool {
    !*b
}
fn d_api() -> SocketAddr {
    "127.0.0.1:8787".parse().unwrap()
}
fn d_data() -> PathBuf {
    "/var/lib/crabploy".into()
}
fn d_sock() -> PathBuf {
    "/var/run/docker.sock".into()
}
fn d_drain() -> u64 {
    30
}
fn d_health_deadline() -> u64 {
    60
}
fn d_health_interval() -> u64 {
    2000
}
fn d_build_max_mb() -> u64 {
    crabploy_types::CONTEXT_MAX_MB_DEFAULT
}
fn d_build_max_image_mb() -> u64 {
    crabploy_types::IMAGE_MAX_MB_DEFAULT
}
fn d_build_timeout() -> u64 {
    15 * 60
}
fn d_build_keep() -> usize {
    3
}
fn d_acme_dir() -> String {
    "https://acme-v02.api.letsencrypt.org/directory".into()
}

pub const DEFAULT_CONFIG_PATH: &str = "/etc/crabploy/server.toml";

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut cfg: Config =
            toml::from_str(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
        cfg.validate()?;
        cfg.env_path = Some(crate::server_env::path_for(path));
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        crabploy_types::validate_domain(&self.host).map_err(|e| format!("host: {e}"))?;
        if !self.bootstrap_key_hash.starts_with("sha256:")
            || self.bootstrap_key_hash.len() != 7 + 64
        {
            return Err("bootstrap_key_hash must be `sha256:` followed by 64 hex digits".into());
        }
        if let Some(h) = &self.setup_code_hash {
            if !h.starts_with("sha256:") || h.len() != 7 + 64 {
                return Err("setup_code_hash must be `sha256:` followed by 64 hex digits".into());
            }
        }
        if let Some(ip) = self.public_ip {
            crate::wildcard_dns::check_public_ip(ip).map_err(|e| format!("public_ip: {e}"))?;
        }
        if self.build_max_context_mb == 0
            || self.build_max_image_mb == 0
            || self.build_keep_images == 0
        {
            return Err(
                "build_max_context_mb, build_max_image_mb and build_keep_images must be at least 1"
                    .into(),
            );
        }
        if !self.api_listen.ip().is_loopback() {
            return Err("api_listen must be a loopback address: the API is only reachable through the proxy".into());
        }
        Ok(())
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("crabploy.db")
    }

    /// Where uploaded build contexts, their working copies and the build logs live.
    pub fn builds_dir(&self) -> PathBuf {
        self.data_dir.join("builds")
    }

    pub fn certs_dir(&self) -> PathBuf {
        self.data_dir.join("certs")
    }

    /// The text written to `server.toml`, with a short header.
    pub fn to_file_text(&self) -> String {
        format!(
            "# Written by `crabployd init`. You should never need to edit this.\n{}",
            toml::to_string_pretty(self).expect("config serializes")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

    fn parse(extra: &str) -> Result<Config, String> {
        let cfg: Config = toml::from_str(&format!(
            "host = \"deploy.example.com\"\nbootstrap_key_hash = \"{HASH}\"\n{extra}"
        ))
        .map_err(|e| e.to_string())?;
        cfg.validate()?;
        Ok(cfg)
    }

    #[test]
    fn minimal_config_gets_defaults() {
        let c = parse("").unwrap();
        assert_eq!((c.http_listen.port(), c.https_listen.port()), (80, 443));
        assert!(c.tls);
        assert_eq!((c.drain_secs, c.health_deadline_secs), (30, 60));
        assert_eq!(c.db_path(), PathBuf::from("/var/lib/crabploy/crabploy.db"));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(
            parse("typo_key = 1").is_err(),
            "unknown keys are errors, not silently ignored"
        );
        assert!(
            parse("api_listen = \"0.0.0.0:8787\"").is_err(),
            "API must stay on loopback"
        );
        let bad_hash: Result<Config, _> =
            toml::from_str("host = \"a.b\"\nbootstrap_key_hash = \"plain\"");
        assert!(bad_hash.unwrap().validate().is_err());
    }

    #[test]
    fn public_ip_must_be_a_public_ipv4_address() {
        assert!(parse("public_ip = \"203.0.113.10\"").is_ok());
        for bad in ["10.1.2.3", "127.0.0.1", "192.168.0.9", "2001:db8::1"] {
            assert!(parse(&format!("public_ip = \"{bad}\"")).is_err(), "{bad}");
        }
    }

    /// Every key has its own section on the docs page `server.toml` (docs-site/docs/server-toml.mdx).
    /// The literal below lists every field, so a new field does not compile until it is added
    /// here, and then this fails until the page documents it.
    #[test]
    fn every_key_is_documented() {
        let page = include_str!("../../../docs-site/docs/server-toml.mdx");
        let every = Config {
            host: "deploy.example.com".into(),
            acme_email: Some("you@example.com".into()),
            http_listen: d_http(),
            https_listen: d_https(),
            tls: true,
            api_listen: d_api(),
            data_dir: d_data(),
            docker_socket: d_sock(),
            drain_secs: 1,
            health_deadline_secs: 1,
            health_interval_ms: 1,
            acme_directory: d_acme_dir(),
            acme_root: Some("/root.pem".into()),
            public_ip: Some("203.0.113.10".parse().unwrap()),
            server_id: "id".into(),
            build_max_context_mb: 1,
            build_max_image_mb: 1,
            build_timeout_secs: 1,
            build_keep_images: 1,
            ui: true,
            metrics: true,
            metrics_interval_secs: 1,
            bootstrap_key_hash: HASH.into(),
            setup_code_hash: Some(HASH.into()),
            github_api_url: "http://127.0.0.1:1".into(),
            github_url: "http://127.0.0.1:2".into(),
            google_issuer: "http://127.0.0.1:3".into(),
            verified_emails_only: true,
            // not a key of the file: where server.env is (ADR 0039), documented in its own section
            env_path: None,
            previews: Previews { protect: false },
        };
        assert!(page.contains("## 🗝️ server.env"));
        let table: toml::Table = toml::from_str(&toml::to_string(&every).unwrap()).unwrap();
        assert_eq!(table.len(), 29, "every field serialized: {table:?}");
        for key in table.keys() {
            assert!(
                page.contains(&format!("#### `{key}`")),
                "server.toml key `{key}` has no section in docs-site/docs/server-toml.mdx"
            );
        }
    }

    #[test]
    fn roundtrips_through_the_file_text() {
        let c = parse("tls = false").unwrap();
        let back: Config = toml::from_str(&c.to_file_text()).unwrap();
        assert_eq!(back, c);
    }
}
