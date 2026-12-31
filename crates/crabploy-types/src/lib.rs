//! Types shared by `crabploy` (client) and `crabployd` (daemon).
//!
//! Rule (ADR 0018, 0020): this crate is serde only. No I/O, no async, no Docker, no TLS.
//! Wire shapes follow `docs/spec/milestone-1.md` sections 1.3 and 1.8.

use std::collections::BTreeMap;

mod backup;
pub use backup::*;
mod ports;
pub use ports::*;
mod roles;
pub use roles::*;
mod envs;
pub use envs::*;
mod upgrade;
pub use upgrade::*;
mod setup;
pub use setup::*;
mod clean;
pub use clean::*;

use serde::{Deserialize, Serialize};

/// Exit codes of the `crabploy` CLI (spec 1.3). Agents rely on these.
pub mod exit {
    pub const OK: i32 = 0;
    pub const UNEXPECTED: i32 = 1;
    pub const USAGE: i32 = 2;
    pub const NOT_ALLOWED: i32 = 3;
    /// A deploy was rejected and the previous version is still serving.
    pub const DEPLOY_REJECTED: i32 = 4;
    pub const UNREACHABLE: i32 = 5;
}

/// Stable machine-readable error codes (the `error.code` field).
pub mod code {
    pub const UNAUTHORIZED: &str = "unauthorized";
    pub const FORBIDDEN: &str = "forbidden";
    pub const NOT_FOUND: &str = "not_found";
    pub const BAD_REQUEST: &str = "bad_request";
    pub const CONFLICT: &str = "deploy_in_progress";
    pub const PROTECTED: &str = "protected";
    pub const PULL_FAILED: &str = "pull_failed";
    pub const HEALTH_CHECK_FAILED: &str = "health_check_failed";
    pub const START_FAILED: &str = "start_failed";
    pub const DOCKER_UNAVAILABLE: &str = "docker_unavailable";
    pub const NO_PREVIOUS: &str = "no_previous_deploy";
    pub const INTERNAL: &str = "internal";
    /// Too many failed logins; try again later (HTTP 429, CLI exit 3).
    pub const RATE_LIMITED: &str = "rate_limited";
    /// The email is taken, the setup code was already spent, etc. (HTTP 409).
    pub const ALREADY_EXISTS: &str = "already_exists";
    /// The request is fine but not possible in the current state, e.g. removing the last admin (409).
    pub const STATE_CONFLICT: &str = "conflict";
    /// The build on the server failed (a Dockerfile step failed, it timed out, or it was
    /// cancelled). The previous version is still serving (HTTP 422, CLI exit 4).
    pub const BUILD_FAILED: &str = "build_failed";
    /// An uploaded build context is bigger than the server allows (HTTP 413).
    pub const TOO_LARGE: &str = "too_large";
    /// The server is being upgraded: deploys wait until it is back (HTTP 503).
    pub const UPGRADING: &str = "upgrading";
    /// The server only lets verified emails sign in, and this one is not yet (HTTP 403, ADR
    /// 0042). The message says whether a link was sent.
    pub const EMAIL_UNVERIFIED: &str = "email_unverified";
    /// GitHub (or another service the server calls) refused or failed (HTTP 502).
    pub const UPSTREAM: &str = "upstream";

    /// Codes that mean "your deploy was rejected, the old version still serves" (exit 4).
    pub fn is_deploy_rejection(c: &str) -> bool {
        matches!(
            c,
            PULL_FAILED | HEALTH_CHECK_FAILED | START_FAILED | BUILD_FAILED
        )
    }
}

/// `{"code","message","hint","last_logs"}` as in the spec.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_logs: Vec<String>,
}

impl ErrorBody {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: None,
            last_logs: Vec::new(),
        }
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    pub fn logs(mut self, logs: Vec<String>) -> Self {
        self.last_logs = logs;
        self
    }
}

/// What an error response from the daemon looks like on the wire: `{"ok":false,"error":{...}}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ErrorResponse {
    pub ok: bool,
    pub error: ErrorBody,
}

impl ErrorResponse {
    pub fn new(error: ErrorBody) -> Self {
        Self { ok: false, error }
    }
}

/// App names: lowercase letters, digits and dashes, 1 to 40 chars, not starting or ending with `-`.
pub fn validate_app_name(name: &str) -> Result<(), String> {
    let ok_chars = name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if name.is_empty()
        || name.len() > 40
        || !ok_chars
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return Err(format!(
            "invalid app name {name:?}: use 1 to 40 lowercase letters, digits or dashes (not at the start or end)"
        ));
    }
    Ok(())
}

/// A stable app id: what a rename keeps. Lowercase letters, digits and dashes, 1 to 64
/// characters, not starting or ending with a dash. Chosen by the server (or adopted from an
/// older server where it is the app's first name), kept in `crabploy.toml` as `id`.
pub fn validate_app_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "invalid app id {id:?}: use 1 to 64 lowercase letters, digits or dashes (not at the start or end)"
        ))
    }
}

/// A hostname, loosely: lowercase labels of letters, digits and dashes, joined by dots.
pub fn validate_domain(domain: &str) -> Result<(), String> {
    let ok = !domain.is_empty()
        && domain.len() <= 253
        && domain.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "invalid domain {domain:?}: use lowercase letters, digits, dashes and dots"
        ))
    }
}

/// The value of `domain` that asks the server for a generated hostname (wildcard DNS).
pub const AUTO_DOMAIN: &str = "auto";

/// How a new version replaces the old one.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    /// Start the new version next to the old one, switch traffic when it is healthy, then
    /// remove the old one. The default, and what gives zero downtime.
    #[default]
    BlueGreen,
    /// Stop the old version first, then start the new one. For anything that owns a volume (a
    /// database): two copies cannot share one volume. There is a short gap by nature.
    Recreate,
}

/// The app definition (`crabploy.toml` without the client-only keys), sent with every deploy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSpec {
    pub name: String,
    /// The app's stable id: the `id` of its `crabploy.toml`. A rename changes `name` but never
    /// this, so volumes, backups, envs and history stay attached (ADR 0045). Empty from a client
    /// that has never deployed the app; the server starts one and answers with it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Image name without a tag, e.g. `ghcr.io/blankeos/myapp`.
    pub image: String,
    /// Public hostname. `auto` asks the server for a generated one (wildcard DNS, needs the
    /// server's public IP). Empty means an internal app: no route, no certificate; other apps
    /// on the server reach it by its name (`<name>:<port>`).
    #[serde(default)]
    pub domain: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// A path that must answer 2xx (default `/up`), `tcp`: the port accepts connections, or
    /// `running`: the container stays up for a few seconds (for a service that only speaks UDP).
    #[serde(default = "default_health")]
    pub health: String,
    /// How long a new version may take to become healthy, in seconds, when that is longer than
    /// the server's default (60s). For apps with a slow first start (database migrations).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_timeout: Option<u64>,
    #[serde(default)]
    pub protected: bool,
    /// Replace the image's command (argv, no shell).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Replace the image's entrypoint (argv, no shell).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<Vec<String>>,
    /// Run the container as this user (`uid`, `uid:gid` or a name the image knows), like
    /// `docker run --user`. Unset: the image's own user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Named volumes: `name:/path/in/container[:ro]`. The volume is created on first use and kept
    /// across deploys; only `destroy` removes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<String>,
    #[serde(default)]
    pub strategy: Strategy,
    /// The app this service belongs to, for a multi-service app. Empty for a single-service app.
    /// Services of one group share a private network and reach each other by `service` name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// The service's name inside its group: the hostname the other services use for it. Empty
    /// for a single-service app (its `name` is the hostname).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub service: String,
    /// `app` (default) or `database`. A database is protected by default and is left alone by a
    /// deploy when nothing about it changed.
    #[serde(default = "default_kind", skip_serializing_if = "is_default_kind")]
    pub kind: String,
    /// Files placed in the container before it starts (config files shipped with the app).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileMount>,
    /// The preview label (`pr-42`) when this is a preview copy of an app, else empty. Only
    /// previews can expire, and a preview can never be protected.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preview: String,
    /// How long a preview lives after its last deploy, in seconds. 0 means the default.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub preview_ttl_secs: u64,
    /// More public routes for this service: another host, a path prefix on a host shared with
    /// other services, or another port. Together with `domain` these are the service's public
    /// routes (`claims`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<AppRoute>,
    /// How this service's data is backed up (`[services.<name>.backup]`), if at all (0026).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupSpec>,
    /// Raw TCP and UDP ports this service opens on the server (ADR 0027): `"8890"`,
    /// `"8809/udp"`, `"49152-51200/udp"`. The proxy is not involved; the service needs
    /// `strategy = "recreate"` because one host port has one owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    /// `host`: the container uses the server's own network instead of a private one (ADR 0048).
    /// Docker then publishes nothing and starts no helper per port; `ports` says which ports the
    /// app itself listens on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    /// Build the image on the server from the app's Dockerfile instead of pulling `image`
    /// (ADR 0028). A service has `image` or `build`, never both; with `build` the `image` is
    /// empty and the server names the image it builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildSpec>,
    /// Names the app's varlock `.env.schema` marks as required and gives no default value (names
    /// only, never values). The server compares them with what a deploy sent and its server envs,
    /// to say which have no value: the only source of a "Missing X" notice (ADR 0035).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_env: Vec<String>,
    /// Set by the server, never by a client: a preview served on a generated address because its
    /// own host (`pr-3.myapp.example.com`, kept here) has no DNS record pointing at the server yet
    /// (ADR 0041). Empty when the preview has its own host, and for anything that is not a preview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wanted_host: String,
}

/// The network of a service, when it is not the app's private one (`network` in crabploy.toml).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    /// The server's own network, with nothing in between (ADR 0048).
    Host,
}

/// Where the docs live, for links in messages that reach people outside a terminal (a pull
/// request comment).
pub const DOCS_URL: &str = "https://crabploy.carloantonioct.workers.dev";

/// How to give a preview its own address (ADR 0041): one DNS record, added once per app, and
/// every preview of the app moves to `pr-<n>.<app domain>` on its next deploy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsHint {
    /// The address the preview would have: `pr-3.myapp.example.com`.
    pub host: String,
    /// The record's name: `*.myapp.example.com`.
    pub record: String,
    /// The record's type, `A`.
    pub kind: String,
    /// The record's value: the server's public IPv4 address.
    pub value: String,
}

impl DnsHint {
    /// The app's own name, which keeps its record: `*.myapp.example.com` -> `myapp.example.com`.
    /// A wildcard does not cover the bare name, so the wildcard is a second record, never a
    /// replacement.
    pub fn keep(&self) -> &str {
        self.record.strip_prefix("*.").unwrap_or(&self.record)
    }

    /// The one-line hint, the same everywhere it is shown.
    pub fn line(&self) -> String {
        format!(
            "Want {}? Keep your {} record and add a second one next to it: {} {} {} (DNS only, not proxied)",
            self.host,
            self.keep(),
            self.record,
            self.kind,
            self.value
        )
    }
}

/// `GET /v1/apps/{app}/preview-dns`: where the app's previews are served, read live from DNS
/// each time (nothing stored), for the dashboard's Previews tab (ADR 0041).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewDnsResponse {
    /// `own`: `*.<domain>` points at this server, previews get `pr-<n>.<domain>`.
    /// `generated`: it does not, previews get a generated address until it does.
    /// `none`: nothing to say (an internal or generated domain, or no `public_ip` to check with).
    pub state: String,
    /// The app's own domain (`myapp.example.com`), empty for `none`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub domain: String,
    /// The shape of a preview's own address: `pr-<n>.myapp.example.com`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub own: String,
    /// The shape of a generated preview address: `pr-<n>-myapp-example.203-0-113-10.sslip.io`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub generated: String,
    /// For `generated`: the record to add, next to the app's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<DnsHint>,
    /// Who can open a preview in a browser, as server.toml says now (ADR 0043): `sign-in` or
    /// `public`. Empty from an older server.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access: String,
}

/// What the server needs to know about a build; the context itself is uploaded separately
/// and the build arguments travel in the deploy request, never in the stored definition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuildSpec {
    /// The Dockerfile inside the build context. Default `Dockerfile`.
    #[serde(default = "default_dockerfile")]
    pub dockerfile: String,
}

pub fn default_dockerfile() -> String {
    "Dockerfile".into()
}

/// The build part of a deploy request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuildRequest {
    /// The id of the uploaded build context (`PUT /v1/apps/{name}/context/{id}`).
    pub context: String,
    /// `--build-arg` values. Used for the build only: never stored, never in the audit log, and
    /// removed from the build log.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, String>,
    /// Build without the layer cache.
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_cache: bool,
    /// Set when the image was built on the deployer's machine or in CI (`crabploy deploy --build
    /// local`, ADR 0031): the upload is then a gzipped `docker save` archive that the server
    /// loads instead of building.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<UploadedImage>,
}

/// An image built elsewhere and uploaded as a gzipped `docker save` archive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UploadedImage {
    /// The tag the archive holds (`crabploy.local/<app>:<id>`).
    pub tag: String,
    /// Size of the uncompressed archive in bytes: the server wants twice that free on disk.
    pub bytes: u64,
    /// SHA-256 of the gzipped archive as uploaded, lowercase hex.
    pub sha256: String,
}

/// The repository a locally built image is tagged with before it is uploaded.
pub const LOCAL_IMAGE_REPO: &str = "crabploy.local";

/// The tag `crabploy deploy --build local` gives the image it builds and uploads.
pub fn local_image_ref(app: &str, id: &str) -> String {
    format!("{LOCAL_IMAGE_REPO}/{app}:{id}")
}

impl UploadedImage {
    /// The checks the server makes before it touches Docker.
    pub fn validate(&self, app: &str) -> Result<(), String> {
        let prefix = format!("{LOCAL_IMAGE_REPO}/{app}:");
        let id_ok = self
            .tag
            .strip_prefix(&prefix)
            .is_some_and(|id| validate_context_id(id).is_ok());
        if !id_ok {
            return Err(format!("an uploaded image must be tagged {prefix}<id>"));
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .chars()
                .all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        {
            return Err("the image checksum must be 64 lowercase hex digits".into());
        }
        if self.bytes == 0 {
            return Err("the image size is missing".into());
        }
        Ok(())
    }
}

/// `GET /v1/build/platform`: the OS and CPU of the server's Docker, so a local build makes an
/// image the server can run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlatformResponse {
    /// For example `linux/amd64` or `linux/arm64`.
    pub platform: String,
}

/// The server's default limit for an uploaded image, compressed, in megabytes.
pub const IMAGE_MAX_MB_DEFAULT: u64 = 2048;

fn is_false(b: &bool) -> bool {
    !*b
}

/// Names a build argument may not have: they would change how the Docker CLI itself runs.
const BUILD_ARG_DENIED_PREFIXES: [&str; 7] = [
    "DOCKER_",
    "BUILDKIT_",
    "BUILDX_",
    "LD_",
    "DYLD_",
    "OTEL_",
    "SSL_CERT_",
];
const BUILD_ARG_DENIED: [&str; 16] = [
    "PATH",
    "HOME",
    "USER",
    "SHELL",
    "TMPDIR",
    "PWD",
    "LANG",
    "XDG_CONFIG_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "GODEBUG",
    "GOTRACEBACK",
    "GOMAXPROCS",
    "GOMEMLIMIT",
];

/// A build argument name: letters, digits and `_`, not starting with a digit, and not one that
/// changes how the Docker CLI runs (the daemon hands the values to it through its environment,
/// so they never appear on a command line).
pub fn validate_build_arg_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ok = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 128;
    if !ok {
        return Err(format!(
            "build argument {name:?}: use letters, digits and _, not starting with a digit"
        ));
    }
    let up = name.to_ascii_uppercase();
    if BUILD_ARG_DENIED.contains(&up.as_str())
        || BUILD_ARG_DENIED_PREFIXES.iter().any(|p| up.starts_with(p))
    {
        return Err(format!(
            "build argument {name:?} is not allowed: it would change how the build tool runs. Pick another name"
        ));
    }
    Ok(())
}

/// A build context id: 16 to 64 lowercase hex digits, chosen by the client.
pub fn validate_context_id(id: &str) -> Result<(), String> {
    if (16..=64).contains(&id.len()) && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        Ok(())
    } else {
        Err("a build context id is 16 to 64 lowercase hex digits".into())
    }
}

/// The path of a Dockerfile inside the build context: relative, no `..`.
pub fn validate_dockerfile_path(p: &str) -> Result<(), String> {
    let bad = p.is_empty()
        || p.len() > 200
        || p.starts_with('/')
        || p.contains('\0')
        || p.split('/').any(|c| c == "..");
    if bad {
        return Err(format!(
            "dockerfile {p:?} must be a path inside the build context (no leading /, no ..)"
        ));
    }
    Ok(())
}

/// The image name the server gives a build of `app`, tagged with the deploy id.
pub fn build_image_ref(app: &str, deploy_id: &str) -> String {
    format!("{BUILD_IMAGE_REPO}/{app}:{deploy_id}")
}

/// Every image the server builds lives under this name, so it is easy to list and prune.
pub const BUILD_IMAGE_REPO: &str = "crabploy-build";

/// One piece of a build context upload is at most this big (the proxy answers a request that
/// takes longer than a minute with a 504, and a part is one request).
pub const CONTEXT_PART_MAX: usize = 8 * 1024 * 1024;

/// The server's default limit for a whole build context, compressed, in megabytes.
pub const CONTEXT_MAX_MB_DEFAULT: u64 = 256;

/// One extra public route of a service, as written under `[[services.<name>.routes]]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppRoute {
    /// Public hostname (`auto` asks for the generated one).
    pub host: String,
    /// Path prefix, matched on segment boundaries. Empty means `/`.
    #[serde(default)]
    pub path: String,
    /// Port inside the container. 0 means the service's `port`.
    #[serde(default)]
    pub port: u16,
    /// Remove the prefix from the path before it reaches the app (`/api/x` becomes `/x`).
    #[serde(default)]
    pub strip_prefix: bool,
}

/// A public route after defaults are applied: what the proxy needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteClaim {
    pub host: String,
    pub prefix: String,
    pub port: u16,
    pub strip_prefix: bool,
}

/// Check a route path prefix: absolute, a plain path, no dot segments. Returns it with any
/// trailing slash removed (`/api/` is `/api`; `/` stays `/`).
pub fn clean_route_path(path: &str) -> Result<String, String> {
    let p = if path.is_empty() { "/" } else { path };
    if !p.starts_with('/') {
        return Err(format!("route path {p:?} must start with '/'"));
    }
    if p.contains(['?', '#']) || p.contains("//") || p.contains(char::is_whitespace) {
        return Err(format!("route path {p:?} must be a plain path"));
    }
    if p.split('/').any(|seg| seg == "." || seg == "..") {
        return Err(format!(
            "route path {p:?} must not contain . or .. segments"
        ));
    }
    let t = p.trim_end_matches('/');
    Ok(if t.is_empty() {
        "/".into()
    } else {
        t.to_owned()
    })
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// A preview lives 7 days after its last deploy unless asked otherwise. Neither a deploy nor
/// `crabploy preview extend` ever moves an expiry earlier; `destroy` removes one now.
pub const PREVIEW_DEFAULT_TTL_SECS: u64 = 7 * 24 * 3600;
/// The longest a service may ask for to become healthy: a day.
pub const MAX_HEALTH_TIMEOUT_SECS: u64 = 24 * 3600;

/// The longest a preview may live after one deploy.
pub const PREVIEW_MAX_TTL_SECS: u64 = 30 * 24 * 3600;
/// The shortest, so a typo cannot create something that vanishes before it can be looked at.
pub const PREVIEW_MIN_TTL_SECS: u64 = 5;

/// A preview label: lowercase letters, digits and dashes, 1 to 30 characters, not starting or
/// ending with a dash.
pub fn validate_preview_label(label: &str) -> Result<(), String> {
    let ok = !label.is_empty()
        && label.len() <= 30
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "invalid preview label {label:?}: use lowercase letters, digits and dashes, 1 to 30 characters, not starting or ending with a dash"
        ))
    }
}

/// The name of the preview copy of an app (or of a service group): `myapp--pr-42`.
pub fn preview_name(app: &str, label: &str) -> String {
    format!("{app}--{label}")
}

/// The host of a preview: the label as a subdomain, `pr-42.myapp.example.com`. Internal apps
/// (no domain) and generated domains (`auto`) are left as they are: a generated host already
/// contains the preview's own app name.
pub fn preview_domain(domain: &str, label: &str) -> String {
    if domain.is_empty() || domain == AUTO_DOMAIN {
        domain.to_owned()
    } else {
        format!("{label}.{domain}")
    }
}

/// Parse a preview lifetime such as `90s`, `30m`, `12h` or `7d`.
pub fn parse_ttl(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let (num, unit) = t.split_at(t.len().saturating_sub(1));
    let n: u64 = num.parse().map_err(|_| {
        format!("invalid duration {text:?}: use a number and s, m, h or d, like 7d")
    })?;
    let secs = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86400,
        _ => {
            return Err(format!(
                "invalid duration {text:?}: use a number and s, m, h or d, like 7d"
            ))
        }
    };
    if !(PREVIEW_MIN_TTL_SECS..=PREVIEW_MAX_TTL_SECS).contains(&secs) {
        return Err(format!(
            "a preview lifetime must be between {PREVIEW_MIN_TTL_SECS} seconds and 30 days"
        ));
    }
    Ok(secs)
}

/// One file to place inside the container: its path, its content and its mode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileMount {
    /// Absolute path inside the container.
    pub target: String,
    /// Base64 of the file content.
    pub content: String,
    #[serde(default = "default_file_mode")]
    pub mode: u32,
}

pub fn default_file_mode() -> u32 {
    0o644
}
pub fn default_kind() -> String {
    "app".into()
}
fn is_default_kind(k: &String) -> bool {
    k == "app"
}

/// Most bytes of files one service may ship (decoded). Config files are small; this keeps a
/// deploy request, which also lives in the store, small.
pub const MAX_FILES_BYTES: usize = 2 * 1024 * 1024;

/// The Docker network a group's services share. A single-service app uses the common one.
pub fn network_name(group: &str) -> String {
    if group.is_empty() {
        "crabploy".to_owned()
    } else {
        format!("crabploy_{group}")
    }
}

/// The name of a service's app: `<group>-<service>` with anything but letters and digits in the
/// service name turned into a dash. A name longer than 40 characters (the app-name limit) is cut
/// and ends in a dash and 8 hex digits derived from the full name, so it stays unique and stable.
pub fn service_app_name(group: &str, service: &str) -> String {
    let clean: String = service
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let full = format!("{group}-{}", clean.trim_matches('-'));
    if full.len() <= 40 {
        return full;
    }
    // FNV-1a, 32 bit: small, stable across releases and platforms
    let mut h: u32 = 0x811c_9dc5;
    for b in full.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    let mut cut = 31;
    while !full.is_char_boundary(cut) {
        cut -= 1;
    }
    let head = full[..cut].trim_end_matches('-');
    format!("{head}-{h:08x}")
}

/// The root app name a spec's config carries: its `name` for a single-service app, its `group`
/// for a service in a multi-service app, with a preview's `--<label>` removed.
pub fn root_name(spec: &AppSpec) -> String {
    let base = if spec.group.is_empty() {
        &spec.name
    } else {
        &spec.group
    };
    if spec.preview.is_empty() {
        base.to_owned()
    } else {
        base.strip_suffix(&format!("--{}", spec.preview))
            .unwrap_or(base)
            .to_owned()
    }
}

/// A service's stable row id, derived from the root id and its place in the app: the root id for
/// a single-service app, `<root>-<service>` for a service, and the preview's names for a preview.
/// Deterministic, so a deploy finds the row again after a rename, and independent of the display
/// name.
pub fn app_row_id(root_id: &str, service: &str, preview: &str) -> String {
    let base = if preview.is_empty() {
        root_id.to_owned()
    } else {
        preview_name(root_id, preview)
    };
    if service.is_empty() {
        base
    } else {
        service_app_name(&base, service)
    }
}

/// The Docker network for a spec: the common one for single-service apps; for a multi-service app
/// its own, keyed by the root id (and preview label) rather than the display name, so a rename
/// keeps the network. Falls back to the old group-based name for a spec with no id.
pub fn app_network_name(spec: &AppSpec) -> String {
    if spec.group.is_empty() {
        return "crabploy".to_owned();
    }
    if spec.id.is_empty() {
        return network_name(&spec.group);
    }
    if spec.preview.is_empty() {
        format!("crabploy_{}", spec.id)
    } else {
        format!("crabploy_{}--{}", spec.id, spec.preview)
    }
}

/// Minimal base64 (standard alphabet, padded). Only what shipping files needs.
pub mod b64 {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16
                | (*c.get(1).unwrap_or(&0) as u32) << 8
                | *c.get(2).unwrap_or(&0) as u32;
            out.push(T[(n >> 18) as usize & 63] as char);
            out.push(T[(n >> 12) as usize & 63] as char);
            out.push(if c.len() > 1 {
                T[(n >> 6) as usize & 63] as char
            } else {
                '='
            });
            out.push(if c.len() > 2 {
                T[n as usize & 63] as char
            } else {
                '='
            });
        }
        out
    }

    pub fn decode(text: &str) -> Result<Vec<u8>, String> {
        let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        if !bytes.len().is_multiple_of(4) {
            return Err("base64: length is not a multiple of 4".into());
        }
        let val = |b: u8| -> Result<u32, String> {
            match b {
                b'A'..=b'Z' => Ok((b - b'A') as u32),
                b'a'..=b'z' => Ok((b - b'a') as u32 + 26),
                b'0'..=b'9' => Ok((b - b'0') as u32 + 52),
                b'+' => Ok(62),
                b'/' => Ok(63),
                _ => Err(format!("base64: bad character {:?}", b as char)),
            }
        };
        let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
        for (i, c) in bytes.chunks(4).enumerate() {
            let last = i == bytes.len() / 4 - 1;
            let pad = c.iter().rev().take_while(|b| **b == b'=').count();
            if pad > 2 || (pad > 0 && !last) {
                return Err("base64: bad padding".into());
            }
            let mut n = 0u32;
            for (j, b) in c.iter().enumerate() {
                n = n << 6 | if j >= 4 - pad { 0 } else { val(*b)? };
            }
            out.push((n >> 16) as u8);
            if pad < 2 {
                out.push((n >> 8) as u8);
            }
            if pad < 1 {
                out.push(n as u8);
            }
        }
        Ok(out)
    }
}

pub fn default_port() -> u16 {
    3000
}
pub fn default_health() -> String {
    "/up".into()
}

impl AppSpec {
    /// An internal app has no public route: only the other apps on the server reach it.
    pub fn is_internal(&self) -> bool {
        self.domain.is_empty() && self.routes.is_empty()
    }

    /// Every public (host, path) this service answers, defaults applied: its `domain` as `/`,
    /// then each extra route. Paths are cleaned; invalid ones are skipped (`validate` reports
    /// them).
    pub fn claims(&self) -> Vec<RouteClaim> {
        let mut out = Vec::new();
        if !self.domain.is_empty() {
            out.push(RouteClaim {
                host: self.domain.clone(),
                prefix: "/".into(),
                port: self.port,
                strip_prefix: false,
            });
        }
        for r in &self.routes {
            if let Ok(prefix) = clean_route_path(&r.path) {
                out.push(RouteClaim {
                    host: r.host.clone(),
                    strip_prefix: r.strip_prefix && prefix != "/",
                    prefix,
                    port: if r.port == 0 { self.port } else { r.port },
                });
            }
        }
        out
    }

    /// The ports of the server this service holds. Published ones, or on the host network every
    /// port it listens on: `ports`, and the ones Crabploy itself talks to (`port`, and each
    /// route's), which are open on the server too.
    pub fn host_ports(&self) -> Vec<PortSpec> {
        let mut held: Vec<PortSpec> = self
            .ports
            .iter()
            .filter_map(|p| PortSpec::parse(p).ok())
            .collect();
        if self.network.is_some() {
            let mut talks_to: Vec<u16> = self.claims().iter().map(|c| c.port).collect();
            if self.health != "running" {
                talks_to.push(self.port);
            }
            for port in talks_to {
                let p = PortSpec {
                    ip: None,
                    host: port,
                    container: port,
                    count: 1,
                    proto: Proto::Tcp,
                };
                if !held.iter().any(|h| h.overlaps(&p)) {
                    held.push(p);
                }
            }
        }
        held
    }

    /// Does this service hold ports of the server, so that two copies cannot run at once?
    pub fn holds_host_ports(&self) -> bool {
        !self.ports.is_empty() || self.network.is_some()
    }

    /// The host to show for this service: its domain, else the host of its first route.
    pub fn public_host(&self) -> Option<String> {
        self.claims().into_iter().next().map(|c| c.host)
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_app_name(&self.name)?;
        if !self.id.is_empty() {
            validate_app_id(&self.id)?;
        }
        if self
            .health_timeout
            .is_some_and(|t| t > MAX_HEALTH_TIMEOUT_SECS)
        {
            return Err(format!(
                "health_timeout: at most {MAX_HEALTH_TIMEOUT_SECS} seconds"
            ));
        }
        if self.required_env.len() > envs::MAX_ENV_KEYS {
            return Err(format!(
                "required_env: at most {} names",
                envs::MAX_ENV_KEYS
            ));
        }
        for k in &self.required_env {
            envs::validate_env_key(k).map_err(|m| format!("required_env: {m}"))?;
        }
        if !self.domain.is_empty() && self.domain != AUTO_DOMAIN {
            validate_domain(&self.domain)?;
        }
        let mut seen: Vec<(String, String)> = Vec::new();
        if !self.domain.is_empty() {
            seen.push((self.domain.to_ascii_lowercase(), "/".into()));
        }
        for r in &self.routes {
            if r.host != AUTO_DOMAIN {
                validate_domain(&r.host).map_err(|m| format!("route host: {m}"))?;
            }
            let prefix = clean_route_path(&r.path)?;
            let key = (r.host.to_ascii_lowercase(), prefix);
            if seen.contains(&key) {
                return Err(format!(
                    "two routes answer {} {}: each host and path can belong to one route",
                    key.0, key.1
                ));
            }
            seen.push(key);
        }
        match &self.build {
            Some(b) => {
                if !self.image.is_empty() {
                    return Err(
                        "a service has `image` or `build`, not both: with `build` the server builds the image from your Dockerfile"
                            .into(),
                    );
                }
                validate_dockerfile_path(&b.dockerfile)?;
            }
            None => {
                if self.image.trim().is_empty() || self.image.contains(char::is_whitespace) {
                    return Err("image must be a non-empty image name".into());
                }
            }
        }
        if self.port == 0 {
            return Err("port must be 1 to 65535".into());
        }
        if self.health != "tcp" && self.health != "running" && !self.health.starts_with('/') {
            return Err(
                "health must be a path starting with /, the word tcp, or the word running".into(),
            );
        }
        if !self.ports.is_empty() {
            validate_ports(&self.ports)?;
            if self.strategy == Strategy::BlueGreen {
                return Err("a service with ports must use strategy = \"recreate\": a host port has one owner, so the old version has to stop before the new one starts".into());
            }
            if !self.preview.is_empty() {
                return Err("a preview deployment cannot publish ports: the host ports belong to one copy. Leave `ports` out of previews".into());
            }
        }
        if self.network.is_some() {
            self.validate_host_network()?;
        }
        for v in &self.volumes {
            parse_volume(v)?;
        }
        if !self.volumes.is_empty() && self.strategy == Strategy::BlueGreen {
            return Err("an app with volumes must use strategy = \"recreate\": two copies cannot share one volume, so the old one has to stop first".into());
        }
        if !self.group.is_empty() {
            validate_app_name(&self.group)?;
        }
        if !self.service.is_empty() {
            let ok = self.service.len() <= 63
                && self
                    .service
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
                && self
                    .service
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
            if !ok {
                return Err(format!(
                    "invalid service name {:?}: use letters, digits, - _ . (at most 63)",
                    self.service
                ));
            }
        }
        if let Some(b) = &self.backup {
            b.validate()?;
        }
        if self.kind != "app" && self.kind != "database" {
            return Err(format!(
                "kind must be \"app\" or \"database\", not {:?}",
                self.kind
            ));
        }
        if !self.preview.is_empty() {
            validate_preview_label(&self.preview)?;
            if self.protected {
                return Err("a preview cannot be protected: previews expire".into());
            }
            if self.preview_ttl_secs != 0
                && !(PREVIEW_MIN_TTL_SECS..=PREVIEW_MAX_TTL_SECS).contains(&self.preview_ttl_secs)
            {
                return Err("a preview lifetime must be between 5 seconds and 30 days".into());
            }
        } else if self.preview_ttl_secs != 0 {
            return Err("preview_ttl_secs is only for previews".into());
        }
        let mut total = 0usize;
        for f in &self.files {
            if !f.target.starts_with('/')
                || f.target.len() < 2
                || f.target.split('/').any(|p| p == "..")
                || f.target.contains('\0')
            {
                return Err(format!(
                    "file target {:?} must be an absolute path inside the container",
                    f.target
                ));
            }
            if f.mode > 0o7777 {
                return Err(format!("file {:?}: bad mode", f.target));
            }
            total += b64::decode(&f.content)
                .map_err(|e| format!("file {:?}: {e}", f.target))?
                .len();
        }
        if total > MAX_FILES_BYTES {
            return Err(format!(
                "the files of {} add up to {total} bytes; the limit is {MAX_FILES_BYTES}",
                self.name
            ));
        }
        for (what, argv) in [("command", &self.command), ("entrypoint", &self.entrypoint)] {
            if let Some(a) = argv {
                // an empty string is a valid argument (`redis-server --save ""`); an empty list is not
                if a.is_empty() {
                    return Err(format!("{what} must be a non-empty list of strings"));
                }
            }
        }
        Ok(())
    }
}

impl AppSpec {
    /// The rules of `network = "host"` (ADR 0048).
    fn validate_host_network(&self) -> Result<(), String> {
        for e in &self.ports {
            let p = PortSpec::parse(e)?;
            if p.ip.is_some() || p.host != p.container {
                return Err(format!(
                    "ports entry {e:?}: with network = \"host\" the app itself opens its ports, so nothing can be mapped. Write the ports it listens on, like \"8890\", and change them in the app"
                ));
            }
        }
        let held: Vec<String> = self.host_ports().iter().map(PortSpec::to_string).collect();
        validate_ports(&held).map_err(|m| format!("network = \"host\": {m}"))?;
        if self.strategy == Strategy::BlueGreen {
            return Err("a service with network = \"host\" must use strategy = \"recreate\": two copies cannot listen on the same ports, so the old version has to stop before the new one starts".into());
        }
        if !self.preview.is_empty() {
            return Err("a preview deployment cannot use the server's network: its ports belong to the real app. Leave `network` out of previews".into());
        }
        if self.kind == "database" || self.backup.as_ref().is_some_and(|b| b.engine == "postgres") {
            return Err("a database cannot use network = \"host\": it would be open to the internet, and the app's other services could not find it by name".into());
        }
        Ok(())
    }
}

/// `name:/path[:ro]` -> (name, path, read_only). Only named volumes: a host path as the source
/// (`/srv/x:/data` or `./x:/data`) is refused, because it gives an app access to the server's
/// files; that policy can be loosened later on purpose.
pub fn parse_volume(v: &str) -> Result<(String, String, bool), String> {
    let parts: Vec<&str> = v.split(':').collect();
    let (name, path, mode) = match parts.as_slice() {
        [n, p] => (*n, *p, ""),
        [n, p, m] => (*n, *p, *m),
        _ => return Err(format!("volume {v:?}: use name:/path/in/container[:ro]")),
    };
    let name_ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !name_ok {
        return Err(format!(
            "volume {v:?}: the source must be a volume name (letters, digits, - _ .), not a host path"
        ));
    }
    if !path.starts_with('/') || path.len() < 2 {
        return Err(format!(
            "volume {v:?}: the container path must be absolute and not /"
        ));
    }
    match mode {
        "" | "rw" => Ok((name.into(), path.into(), false)),
        "ro" => Ok((name.into(), path.into(), true)),
        other => Err(format!(
            "volume {v:?}: unknown mode {other:?} (use ro or rw)"
        )),
    }
}

/// The Docker volume name for an app's volume. Namespaced, so two apps can use the same name.
pub fn volume_name(app: &str, volume: &str) -> String {
    format!("crabploy_{app}_{volume}")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistryAuth {
    pub username: String,
    pub password: String,
}

/// `POST /v1/apps/{name}/deploys`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeployRequest {
    pub app: AppSpec,
    #[serde(default = "default_tag")]
    pub tag: String,
    /// Environment for the container. Stored with the deploy so a rollback can reuse it.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Used for the pull only. Never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<RegistryAuth>,
    /// Present when the app has `build`: the uploaded context and the build arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildRequest>,
}

pub fn default_tag() -> String {
    "latest".into()
}

/// `POST /v1/apps/{name}/rollback`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollbackRequest {
    /// A deploy id to go back to. Default: the previous successful deploy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Only needed when the old image is no longer on the server and the registry is private.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<RegistryAuth>,
}

/// One progress line of a deploy or rollback stream: `{"event":"pull","status":"ok"}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Event {
    pub event: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Event {
    pub fn new(event: &str, status: &str) -> Self {
        Self {
            event: event.into(),
            status: status.into(),
            attempt: None,
            message: None,
        }
    }
    pub fn attempt(mut self, n: u32) -> Self {
        self.attempt = Some(n);
        self
    }
    pub fn message(mut self, m: impl Into<String>) -> Self {
        self.message = Some(m.into());
        self
    }
}

/// The last line of a successful deploy or rollback.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeployOk {
    pub ok: bool,
    pub app: String,
    /// The app's stable id (root id), so a first deploy can write `id` into crabploy.toml.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_id: String,
    pub deploy_id: String,
    pub image: String,
    /// Where the app is served. Absent for internal apps (no domain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// The raw TCP/UDP ports the service publishes on the server (ADR 0027), if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    /// `host` when it runs on the server's own network (ADR 0048).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    /// A preview on a generated address: the DNS record that would give it its own (ADR 0041).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_hint: Option<DnsHint>,
}

/// One line of the stream. `untagged` order matters: results carry `ok`, events carry `event`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum StreamLine {
    Ok(DeployOk),
    Err(ErrorResponse),
    Event(Event),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Healthy,
    Unhealthy,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppStatus {
    pub name: String,
    pub kind: String,
    pub protected: bool,
    pub domain: String,
    pub deploy_id: String,
    pub image: String,
    pub health: Health,
    /// The multi-service app this belongs to (empty for a single-service app).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub service: String,
    /// RFC 3339 UTC, when the current deploy went live.
    pub since: String,
    /// The preview label, empty for anything that is not a preview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preview: String,
    /// RFC 3339 UTC, when a preview will be deleted. Empty for anything that is not a preview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expires_at: String,
    /// Raw TCP/UDP ports the service publishes on the server (`8809/udp`). Empty for web apps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    /// `host` when it runs on the server's own network (ADR 0048).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    /// `building` or `queued` while the server builds this service's image (ADR 0028).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub build: String,
    /// `restart` or `rebuild`: its server envs changed since this version started (ADR 0029).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub needs: String,
    /// Every public host of the service (`domain` is the first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// The status of the newest deploy of this service (`live`, `failed`, `deploying`, ...). It
    /// differs from what is running when the latest deploy was rejected.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub latest: String,
    /// RFC 3339, when that newest deploy was made.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub latest_at: String,
    /// Who made the deploy that is running now (an account's email, or the label of an API key's owner).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub deployed_by: String,
    /// The commit the running version was built from, for a deploy made by a GitHub push or
    /// pull request (ADR 0037).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitInfo>,
    /// For a preview deployment: the app whose server envs it runs with (a change goes there).
    /// Empty for anything else, which uses its own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub env_from: String,
    /// A preview on a generated address: the DNS record that would give it its own (ADR 0041).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_hint: Option<DnsHint>,
    /// For a preview: `sign-in` (only people signed in to this server can open it) or `public`
    /// (ADR 0043). Empty for anything that is not a preview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access: String,
}

/// One preview that `cleanup` removed, or would remove with `--dry-run`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupItem {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    pub preview: String,
    /// RFC 3339 UTC.
    pub expired_at: String,
}

/// `POST /v1/cleanup`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupResponse {
    pub dry_run: bool,
    /// What was removed, or what would be removed.
    pub previews: Vec<CleanupItem>,
}

/// `POST /v1/apps/{preview}/extend`: keep a preview until this many seconds from now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtendRequest {
    /// Between [`PREVIEW_MIN_TTL_SECS`] and [`PREVIEW_MAX_TTL_SECS`].
    pub secs: u64,
}

/// The answer to [`ExtendRequest`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtendResponse {
    pub app: String,
    pub preview: String,
    /// When it expires now (RFC 3339).
    pub expires_at: String,
    /// False when it already lived at least that long: extending never shortens a preview.
    pub extended: bool,
}

/// `POST /v1/apps/{app}/preview-bypass`: what automation sends to open the app's previews
/// (ADR 0043).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewBypassResponse {
    pub app: String,
    /// The header to send it in.
    pub header: String,
    pub secret: String,
    /// True when this call made it (the first time, or with `roll`).
    pub created: bool,
    /// Whether previews need a sign-in on this server (`[previews] protect`).
    pub protect: bool,
}

/// `GET /v1/status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StatusResponse {
    pub apps: Vec<AppStatus>,
}

/// `GET /v1/apps/{name}/deploys`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeployInfo {
    pub deploy_id: String,
    pub image: String,
    /// `live`, `superseded`, `failed`, `interrupted` or `deploying`.
    pub status: String,
    pub created_at: String,
    /// Who made it (an account's email). Empty for deploys from before it was recorded.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub created_by: String,
    /// RFC 3339, when it started taking traffic. Empty if it never did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub live_since: String,
    /// Why it never got traffic (failed deploys only), in Crabploy's words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// The app's own last output lines when it failed, verbatim (failed deploys only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_logs: Vec<String>,
    /// The commit this deploy was built from, when GitHub started it (ADR 0037).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeploysResponse {
    pub deploys: Vec<DeployInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub ok: bool,
    pub version: String,
}

// ---------------------------------------------------------------------------------------------
// Slice 2: accounts, tokens, audit (ADR 0010)
// ---------------------------------------------------------------------------------------------

/// The store key of an account: its email in lowercase (emails are one account whatever their
/// case, ADR 0038).
pub fn account_key(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Passwords must be at least this long. Length is the only rule (no composition rules).
pub const MIN_PASSWORD_LEN: usize = 10;
/// Passwords longer than this are rejected before hashing (keeps hashing cost bounded).
pub const MAX_PASSWORD_LEN: usize = 256;

pub fn valid_password(pw: &str) -> Result<(), String> {
    let n = pw.chars().count();
    if n < MIN_PASSWORD_LEN {
        return Err(format!(
            "a password needs at least {MIN_PASSWORD_LEN} characters"
        ));
    }
    if pw.len() > MAX_PASSWORD_LEN {
        return Err(format!("a password has at most {MAX_PASSWORD_LEN} bytes"));
    }
    Ok(())
}

/// `POST /v1/login`. Either `email` + `password` for an existing account, or `code` + `email` +
/// `password` to create the first Owner with the one-time setup code.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// A label for this session in `whoami` and the audit log (for example the machine name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoginResponse {
    pub ok: bool,
    pub token: String,
    /// The account: its email (ADR 0038).
    pub user: String,
    pub role: Role,
    /// RFC 3339; the session slides forward each time it is used.
    pub expires_at: String,
    /// True when this login created the first admin from the setup code.
    #[serde(default)]
    pub first_admin: bool,
}

/// `GET /v1/whoami`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WhoAmI {
    pub ok: bool,
    /// The account: its email, or `bootstrap` for the slice 1 bootstrap key.
    pub user: String,
    pub role: Role,
    /// `session`, `api_key` or `bootstrap`.
    pub kind: String,
    pub token_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

/// `POST /v1/users`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewUser {
    /// The new account's email: it signs in with it (ADR 0038).
    pub email: String,
    /// Empty for an account that signs in with Google only (ADR 0032).
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_role")]
    pub role: Role,
}

/// `PUT /v1/users/{account}/email`: give an account a new email (ADR 0038). It is renamed, and
/// signs in with the new one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetEmail {
    pub email: String,
}

/// The answer to `PUT /v1/users/{account}/email`: the account under its new name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmailSet {
    pub ok: bool,
    pub user: String,
}

/// The answer to `POST /v1/users`: the account that was made.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserCreated {
    pub ok: bool,
    /// Its email, in lowercase.
    pub user: String,
    /// False for a Google-only account.
    pub password: bool,
    /// The server emailed them an invitation (only when email is set up, ADR 0042).
    #[serde(default)]
    pub emailed: bool,
}

/// `GET /v1/auth/methods` (no token): how people can sign in to this server, so the dashboard's
/// sign-in screen offers only what works (ADR 0035).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthMethods {
    pub ok: bool,
    pub password: bool,
    /// Google sign-in is set up (`GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` in server.env).
    pub google: bool,
    /// GitHub sign-in is set up (`GITHUB_CLIENT_ID` and `GITHUB_CLIENT_SECRET`, ADR 0039).
    #[serde(default)]
    pub github: bool,
    /// Email is set up (ADR 0042): "Forgot password?" works.
    #[serde(default)]
    pub email: bool,
}

/// `POST /v1/login/device`: start a Google sign-in for the CLI (ADR 0032).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DeviceStart {
    /// The machine asking, shown on the approval page (for example its hostname).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `google` or `github`: offer only that one. Without it the approval page offers every
    /// provider the server has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceStarted {
    pub ok: bool,
    /// The providers the approval page offers, comma-separated: `google`, `github`,
    /// `google,github`.
    pub provider: String,
    /// The secret the CLI polls with. Never shown to the person.
    pub device_code: String,
    /// The short code shown in the terminal and on the approval page.
    pub user_code: String,
    /// Where the person signs in (it already carries the code).
    pub verification_url: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
}

/// `POST /v1/login/device/poll`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevicePoll {
    pub device_code: String,
}

/// The answer while the person has not finished in the browser: `{"ok":true,"status":"pending"}`.
/// When approved, the answer is a [`LoginResponse`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevicePending {
    pub ok: bool,
    pub status: String,
}

/// The role of a new account or key when none is named.
pub fn default_role() -> Role {
    Role::Developer
}

/// `PUT /v1/users/{name}/role`: change an account's role (Owner only). The Owner role is moved
/// with [`TransferOwner`], not set here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetRole {
    pub role: Role,
}

/// `POST /v1/owner/transfer`: make `to` the Owner and the caller an Admin. Needs the caller's
/// password, even with a valid session: a stolen session must not be able to hand the server away.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferOwner {
    pub to: String,
    pub password: String,
}

/// `PUT /v1/users/{name}/password`: an admin sets any password; a member may only change their own.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetPassword {
    pub password: String,
    /// Required when changing your own password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserInfo {
    /// The account: its email (ADR 0038).
    pub user: String,
    pub role: Role,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_login: Option<String>,
    /// Signed in with Google at least once (the account is linked to a Google identity).
    #[serde(default)]
    pub google: bool,
    /// Signed in with GitHub at least once (ADR 0039).
    #[serde(default)]
    pub github: bool,
    /// Has a password (false for a Google-only account).
    #[serde(default = "yes")]
    pub password: bool,
}

fn yes() -> bool {
    true
}

/// A plausible email address (it is only compared with what Google says, never mailed).
pub fn valid_email(email: &str) -> Result<(), String> {
    let ok = email.len() <= 254
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        && matches!(email.split_once('@'), Some((local, domain))
            if !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !domain.contains('@'));
    if ok {
        Ok(())
    } else {
        Err(format!("{email:?} is not an email address"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsersResponse {
    pub ok: bool,
    pub users: Vec<UserInfo>,
}

/// `POST /v1/keys`: create an API key. `expires_in_days` is optional (no expiry by default).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewKey {
    pub label: String,
    #[serde(default = "default_role")]
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_days: Option<u32>,
}

/// The key is shown once, in the response to its creation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewKeyResponse {
    pub ok: bool,
    pub id: String,
    pub key: String,
    pub label: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyInfo {
    pub id: String,
    pub label: String,
    pub role: Role,
    /// `api_key` or `session`.
    pub kind: String,
    pub owner: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub revoked: bool,
    /// For a rerolled key: the id of the key it replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_from: Option<String>,
}

/// `POST /v1/keys/{id}/roll`: a new secret for the same key. The old secret stops working at
/// once, or after `grace_secs` so CI can be updated without a gap.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollKey {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_secs: Option<u64>,
    /// A new lifetime in days; default: the same policy as the key being replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_days: Option<u32>,
}

/// The longest a rolled key's old secret may keep working.
pub const MAX_ROLL_GRACE_SECS: u64 = 30 * 86_400;

/// The new secret is shown once, here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollKeyResponse {
    pub ok: bool,
    /// The new key's id.
    pub id: String,
    pub key: String,
    pub label: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The id of the key that was replaced.
    pub rolled_from: String,
    /// True when the old secret was revoked at once.
    pub old_revoked: bool,
    /// When the old secret stops working, if there was a grace period.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_valid_until: Option<String>,
}

/// `POST /v1/keys/revoke`: revoke every live API key of a user and/or with a label.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokeKeys {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// What `DELETE /v1/users/{name}` answers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserRemoved {
    pub ok: bool,
    /// Sessions that ended with the account.
    pub sessions_ended: usize,
    /// API keys the user had created that were revoked (only with `revoke_keys`).
    pub keys_revoked: usize,
    /// API keys the user had created that are still valid. They belong to CI, not to a login.
    pub keys_left: usize,
}

/// What a bulk revoke of sessions or keys answers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokedResponse {
    pub ok: bool,
    pub revoked: usize,
    /// Ids of the keys that were revoked (empty for sessions).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
}

/// One login session. The secret is never shown: it exists only on the client that logged in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub user: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The host name the client sent at login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// The address the login came from, as the server saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    /// True for the session that made this request.
    pub current: bool,
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionsResponse {
    pub ok: bool,
    pub sessions: Vec<SessionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeysResponse {
    pub ok: bool,
    pub keys: Vec<KeyInfo>,
}

/// One audit record: who did what, when, with what result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: i64,
    pub at: String,
    /// The account name, or `-` for an unauthenticated attempt.
    pub actor: String,
    /// The token id used, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
    /// For example `deploy`, `rollback`, `destroy`, `login`, `user.add`, `key.revoke`.
    pub action: String,
    /// The app, user or key the action was about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// `ok`, `denied` or `failed`.
    pub result: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditResponse {
    pub ok: bool,
    pub entries: Vec<AuditEntry>,
}

/// `GET /v1/account`: your own account and how you sign in to it (ADR 0040).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountInfo {
    pub ok: bool,
    /// The account: its email.
    pub user: String,
    pub role: Role,
    /// The account has a password.
    pub password: bool,
    /// The providers this server signs in with (set up in server.env), in a fixed order.
    pub providers: Vec<AccountProvider>,
    /// The email is proven to be theirs (a link we emailed, or Google or GitHub, ADR 0042).
    #[serde(default)]
    pub email_verified: bool,
    /// Email is set up on this server, so links and alerts can be sent.
    #[serde(default)]
    pub email: bool,
    /// For an Owner or Admin: they get failure alerts by email. `None` for a Developer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerts: Option<bool>,
}

/// `POST /v1/password/forgot`: email a link to reset the password (ADR 0042).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForgotPassword {
    pub email: String,
}

/// `POST /v1/password/reset`: a new password with the token from a reset or invitation link.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResetPassword {
    pub token: String,
    pub password: String,
}

/// `POST /v1/email/verify`: the token from a "verify your email" link.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyEmail {
    pub token: String,
}

/// The answer to a reset or a verify link: the account it was for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkUsed {
    pub ok: bool,
    pub user: String,
}

/// `PUT /v1/account/alerts`: turn your own email alerts on or off.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetAlerts {
    pub on: bool,
}

/// One sign-in provider on your account page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountProvider {
    /// `google` or `github`.
    pub provider: String,
    /// `Google` or `GitHub`.
    pub label: String,
    /// Signed in with it at least once, so it is tied to this account.
    pub linked: bool,
    /// Turned off for this account: it does not sign you in, nor link by email.
    pub off: bool,
}

/// The answer to `PUT /v1/users/{name}/password`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PasswordChanged {
    pub ok: bool,
    /// The session that asked is still signed in (your own change from a session); every other
    /// session of the account was signed out.
    #[serde(default)]
    pub kept_session: bool,
}

/// A bare `{"ok":true}` for actions with nothing else to say (logout, remove, revoke).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Done {
    pub ok: bool,
}

/// The answer to saving backup settings: what the server noticed about the bucket.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct BackupConfigSaved {
    pub ok: bool,
    /// Things to fix on the bucket side, e.g. a bucket that keeps every old version.
    #[serde(default)]
    pub notes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names() {
        for good in ["a", "my-app", "app2", "x-1-y"] {
            assert!(validate_app_name(good).is_ok(), "{good}");
        }
        for bad in ["", "-a", "a-", "My", "a_b", "a b", &"a".repeat(41)] {
            assert!(validate_app_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn domains() {
        assert!(validate_domain("myapp.example.com").is_ok());
        assert!(validate_domain("localhost").is_ok());
        for bad in ["", "a..b", "-a.com", "a.com-", "A.com", "a b.com", "a/b"] {
            assert!(validate_domain(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn spec_defaults_and_validation() {
        let s: AppSpec = serde_json::from_str(
            r#"{"name":"myapp","image":"ghcr.io/x/myapp","domain":"myapp.example.com"}"#,
        )
        .unwrap();
        assert_eq!(
            (s.port, s.health.as_str(), s.protected),
            (3000, "/up", false)
        );
        assert!(s.validate().is_ok());
        let mut bad = s.clone();
        bad.health = "up".into();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn health_timeout_has_a_ceiling() {
        let mut s: AppSpec =
            serde_json::from_str(r#"{"name":"web","image":"x","domain":"a.example.com"}"#).unwrap();
        s.health_timeout = Some(MAX_HEALTH_TIMEOUT_SECS);
        assert!(s.validate().is_ok());
        for too_long in [MAX_HEALTH_TIMEOUT_SECS + 1, u64::MAX] {
            s.health_timeout = Some(too_long);
            assert!(s.validate().unwrap_err().contains("health_timeout"));
        }
    }

    #[test]
    fn volumes_are_named_not_host_paths() {
        assert_eq!(
            parse_volume("pgdata:/var/lib/postgresql/data").unwrap(),
            ("pgdata".into(), "/var/lib/postgresql/data".into(), false)
        );
        assert!(parse_volume("cfg:/etc/app:ro").unwrap().2);
        for bad in [
            "/srv/data:/data",
            "./data:/data",
            "../x:/data",
            "data",
            "data:relative",
            "data:/",
            "data:/x:wat",
            "a b:/x",
            ":/x",
        ] {
            assert!(parse_volume(bad).is_err(), "{bad}");
        }
        assert_eq!(volume_name("db", "pgdata"), "crabploy_db_pgdata");
    }

    #[test]
    fn internal_apps_and_health_modes() {
        let mut s: AppSpec = serde_json::from_str(
            r#"{"name":"db","image":"postgres:17","port":5432,"health":"tcp"}"#,
        )
        .unwrap();
        assert!(s.is_internal() && s.validate().is_ok());
        assert_eq!(s.strategy, Strategy::BlueGreen);
        s.health = "nonsense".into();
        assert!(s.validate().is_err());
        s.health = "tcp".into();
        s.command = Some(vec![]);
        assert!(s.validate().is_err());
        s.command = Some(vec![
            "postgres".into(),
            "-c".into(),
            "wal_level=logical".into(),
        ]);
        s.volumes = vec!["pgdata:/var/lib/postgresql/data".into()];
        assert!(s.validate().is_err(), "volumes need the recreate strategy");
        s.strategy = Strategy::Recreate;
        assert!(s.validate().is_ok());
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"strategy\":\"recreate\""));
        assert_eq!(serde_json::from_str::<AppSpec>(&json).unwrap(), s);
    }

    #[test]
    fn base64_roundtrips_and_rejects_garbage() {
        for data in [
            &b""[..],
            b"a",
            b"ab",
            b"abc",
            b"abcd",
            &[0u8, 255, 128, 7, 7, 7, 200],
        ] {
            assert_eq!(b64::decode(&b64::encode(data)).unwrap(), data);
        }
        assert_eq!(b64::encode(b"hello"), "aGVsbG8=");
        assert_eq!(
            b64::decode("aGVs\nbG8=").unwrap(),
            b"hello",
            "whitespace is ignored"
        );
        for bad in ["abc", "a===", "ab=c", "ab!d", "=aaa"] {
            assert!(b64::decode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn groups_services_kinds_and_files_are_validated() {
        let mut s: AppSpec = serde_json::from_str(
            r#"{"name":"cms-web","image":"i","group":"cms","service":"web_1","kind":"database"}"#,
        )
        .unwrap();
        assert!(s.validate().is_ok());
        assert_eq!(network_name("cms"), "crabploy_cms");
        assert_eq!(network_name(""), "crabploy");
        assert_eq!(service_app_name("cms", "Events_DB"), "cms-events-db");
        s.kind = "cache".into();
        assert!(s.validate().is_err());
        s.kind = "app".into();
        s.service = "bad name".into();
        assert!(s.validate().is_err());
        s.service = "ok".into();
        s.group = "Bad".into();
        assert!(s.validate().is_err());
        s.group = "cms".into();
        let file = |target: &str, content: &str| FileMount {
            target: target.into(),
            content: content.into(),
            mode: 0o644,
        };
        for bad in ["relative/x", "/", "/a/../b", "/a\0b"] {
            s.files = vec![file(bad, "")];
            assert!(s.validate().is_err(), "{bad:?}");
        }
        s.files = vec![file("/etc/x", "not base64!")];
        assert!(s.validate().is_err());
        s.files = vec![file(
            "/etc/x",
            &b64::encode(&vec![0u8; MAX_FILES_BYTES + 1]),
        )];
        assert!(s.validate().unwrap_err().contains("limit"));
        s.files = vec![file("/etc/x", &b64::encode(b"ok"))];
        assert!(s.validate().is_ok());
        // an app without any of the new fields serializes exactly as before
        let plain: AppSpec = serde_json::from_str(r#"{"name":"a","image":"i"}"#).unwrap();
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("group") && !json.contains("files") && !json.contains("kind"));
    }

    #[test]
    fn stream_lines_parse_as_the_right_variant() {
        let ev: StreamLine =
            serde_json::from_str(r#"{"event":"health","status":"waiting","attempt":3}"#).unwrap();
        assert!(matches!(ev, StreamLine::Event(e) if e.attempt == Some(3)));
        let ok: StreamLine = serde_json::from_str(
            r#"{"ok":true,"app":"a","deploy_id":"d_1","image":"i:1","url":"https://a.x","previous":"d_0"}"#,
        )
        .unwrap();
        assert!(matches!(ok, StreamLine::Ok(_)));
        let err: StreamLine = serde_json::from_str(
            r#"{"ok":false,"error":{"code":"health_check_failed","message":"m"}}"#,
        )
        .unwrap();
        assert!(matches!(err, StreamLine::Err(e) if code::is_deploy_rejection(&e.error.code)));
    }

    #[test]
    fn error_body_omits_empty_optional_fields() {
        let j = serde_json::to_string(&ErrorResponse::new(ErrorBody::new(
            code::NOT_FOUND,
            "no such app",
        )))
        .unwrap();
        assert_eq!(
            j,
            r#"{"ok":false,"error":{"code":"not_found","message":"no such app"}}"#
        );
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn labels_follow_the_rule() {
        for ok in ["pr-42", "a", "feature-x", &"a".repeat(30)] {
            assert!(validate_preview_label(ok).is_ok(), "{ok}");
        }
        for bad in ["", "PR-1", "-a", "a-", "a b", "a.b", "a_b", &"a".repeat(31)] {
            assert!(validate_preview_label(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_and_hosts_for_a_preview() {
        assert_eq!(preview_name("myapp", "pr-42"), "myapp--pr-42");
        assert_eq!(
            preview_domain("myapp.example.com", "pr-42"),
            "pr-42.myapp.example.com"
        );
        // internal apps stay internal, generated hosts already carry the preview's own name
        assert_eq!(preview_domain("", "pr-42"), "");
        assert_eq!(preview_domain(AUTO_DOMAIN, "pr-42"), AUTO_DOMAIN);
    }

    #[test]
    fn lifetimes_parse_and_are_bounded() {
        assert_eq!(parse_ttl("90s").unwrap(), 90);
        assert_eq!(parse_ttl("30m").unwrap(), 1800);
        assert_eq!(parse_ttl("12h").unwrap(), 43200);
        assert_eq!(parse_ttl("7d").unwrap(), PREVIEW_DEFAULT_TTL_SECS);
        for bad in ["", "7", "d", "1w", "-3d", "4s", "31d", "x1d"] {
            assert!(parse_ttl(bad).is_err(), "{bad}");
        }
    }

    fn spec() -> AppSpec {
        serde_json::from_str(r#"{"name":"myapp--pr-1","image":"x","domain":"pr-1.a.example.com"}"#)
            .unwrap()
    }

    #[test]
    fn a_preview_can_never_be_protected_and_only_previews_have_a_lifetime() {
        let mut s = spec();
        s.preview = "pr-1".into();
        assert!(s.validate().is_ok());
        s.protected = true;
        assert!(s.validate().unwrap_err().contains("cannot be protected"));
        s.protected = false;
        s.preview_ttl_secs = 2;
        assert!(s.validate().is_err());
        s.preview_ttl_secs = 3600;
        assert!(s.validate().is_ok());
        s.preview.clear();
        assert!(s.validate().unwrap_err().contains("only for previews"));
        // none of it appears in the JSON of an ordinary app
        let json = serde_json::to_string(&spec()).unwrap();
        assert!(!json.contains("preview"), "{json}");
    }

    #[test]
    fn ports_need_recreate_cannot_be_in_a_preview_and_health_may_be_running() {
        let mut s = spec();
        s.ports = vec!["8890".into(), "8809/udp".into()];
        assert!(s
            .validate()
            .unwrap_err()
            .contains("strategy = \"recreate\""));
        s.strategy = Strategy::Recreate;
        assert!(s.validate().is_ok());
        s.ports = vec!["8890".into(), "8890:9000".into()];
        assert!(s.validate().unwrap_err().contains("both want host port"));
        s.ports = vec!["443".into()];
        assert!(s.validate().unwrap_err().contains("HTTP proxy"));
        s.ports = vec!["8809/udp".into()];
        s.preview = "pr-1".into();
        assert!(s
            .validate()
            .unwrap_err()
            .contains("preview deployment cannot publish ports"));
        s.preview.clear();
        s.health = "running".into();
        assert!(s.validate().is_ok());
        s.health = "nonsense".into();
        assert!(s.validate().is_err());
        // an ordinary app's JSON does not carry the key, and an old record without it still loads
        assert!(!serde_json::to_string(&spec()).unwrap().contains("ports"));
    }

    #[test]
    fn host_network_rules() {
        let mut s = spec();
        s.network = Some(Network::Host);
        s.ports = vec![format!("{}", s.port), "49152-49351/udp".into()];
        assert!(s.validate().unwrap_err().contains("recreate"));
        s.strategy = Strategy::Recreate;
        assert_eq!(s.validate(), Ok(()));
        // the ports it answers on count as held even when `publish` leaves them out
        s.ports = vec!["8809/udp".into()];
        let held: Vec<String> = s.host_ports().iter().map(PortSpec::to_string).collect();
        assert_eq!(held, ["8809/udp".to_owned(), s.port.to_string()]);
        for (ports, why) in [("8890:9000", "mapped"), ("127.0.0.1:8890:8890", "mapped")] {
            s.ports = vec![ports.into()];
            assert!(s.validate().unwrap_err().contains(why));
        }
        s.ports.clear();
        let refused = |change: fn(&mut AppSpec), why: &str| {
            let mut s = s.clone();
            change(&mut s);
            let e = s.validate().unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        refused(|s| s.port = 443, "HTTP proxy");
        refused(|s| s.preview = "pr-1".into(), "preview");
        refused(|s| s.kind = "database".into(), "database");
        // every other app's JSON stays as it was
        assert!(!serde_json::to_string(&spec()).unwrap().contains("network"));
    }

    #[test]
    fn a_service_has_an_image_or_a_build_never_both() {
        let mut s = spec();
        assert!(s.build.is_none());
        s.build = Some(BuildSpec {
            dockerfile: "Dockerfile".into(),
        });
        assert!(s.validate().unwrap_err().contains("`image` or `build`"));
        s.image.clear();
        assert!(s.validate().is_ok(), "{:?}", s.validate());
        s.build = Some(BuildSpec {
            dockerfile: "../escape".into(),
        });
        assert!(s.validate().unwrap_err().contains("dockerfile"));
        s.build = None;
        assert!(s.validate().unwrap_err().contains("image"));
        // an ordinary app's JSON does not carry the key, and an old record still loads
        assert!(!serde_json::to_string(&spec()).unwrap().contains("build"));
    }

    #[test]
    fn build_names_and_ids_are_checked() {
        for ok in ["NPM_TOKEN", "_x", "A1", "api_key"] {
            assert!(validate_build_arg_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "1A",
            "A-B",
            "A B",
            "PATH",
            "path",
            "DOCKER_HOST",
            "BUILDKIT_X",
            "LD_PRELOAD",
            "HOME",
            // the Docker CLI reads these: telemetry to anywhere, Go runtime switches, proxies
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "GODEBUG",
            "https_proxy",
            "SSL_CERT_FILE",
        ] {
            assert!(validate_build_arg_name(bad).is_err(), "{bad}");
        }
        assert!(validate_context_id("0123456789abcdef").is_ok());
        for bad in [
            "short",
            "0123456789ABCDEF",
            "../../etc/passwd0000",
            "0123456789abcdeg",
        ] {
            assert!(validate_context_id(bad).is_err(), "{bad}");
        }
        assert!(validate_dockerfile_path("docker/Dockerfile.prod").is_ok());
        for bad in ["", "/etc/x", "a/../b", "x\0y"] {
            assert!(validate_dockerfile_path(bad).is_err(), "{bad:?}");
        }
        assert_eq!(build_image_ref("shop", "d1"), "crabploy-build/shop:d1");
        assert!(code::is_deploy_rejection(code::BUILD_FAILED));
    }
}

// ---------------------------------------------------------------------------------------------
// Push to deploy from GitHub (ADR 0037)
// ---------------------------------------------------------------------------------------------

/// The commit a deploy was built from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CommitInfo {
    /// The full SHA.
    pub sha: String,
    /// `owner/name`.
    pub repo: String,
    /// The first line of the commit message.
    #[serde(default)]
    pub message: String,
    /// The GitHub login of whoever pushed, or opened the pull request.
    #[serde(default)]
    pub author: String,
    /// `push` or `pull_request` (with `pr`).
    #[serde(default)]
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
}

impl CommitInfo {
    pub fn short_sha(&self) -> &str {
        &self.sha[..self.sha.len().min(7)]
    }
}

/// `POST /v1/github/setup`: start registering the server's GitHub App.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GithubSetupRequest {
    /// Register the app under this organization instead of the person's own account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    /// Go ahead on an address GitHub may not reach or accept (an IP, a generated name, no HTTPS).
    #[serde(default)]
    pub force: bool,
}

/// The one-time link to open in a browser: it sends the app's manifest to GitHub.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubSetupResponse {
    pub url: String,
    /// Seconds the link stays valid.
    pub expires_in: u64,
}

/// `GET /v1/github`: the server's GitHub App, if one is set up. Never a secret.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GithubInfo {
    pub configured: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub slug: String,
    /// The account or organization that owns the app.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// The app's page on GitHub.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub html_url: String,
    /// Where to install it on more accounts or pick more repositories.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub install_url: String,
    /// The webhook address GitHub sends events to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub webhook_url: String,
}

/// A repository the GitHub App is installed on.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubRepo {
    /// `owner/name`.
    pub full_name: String,
    pub private: bool,
    pub default_branch: String,
    pub installation_id: u64,
    /// The app connected to it on this server, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connected_apps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubReposResponse {
    pub repos: Vec<GithubRepo>,
    pub install_url: String,
}

/// `PUT /v1/apps/{app}/git`: connect an app to a repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GitConnectRequest {
    /// `owner/name`.
    pub repo: String,
    /// The branch whose pushes deploy production. Default: the repository's default branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The folder of crabploy.toml in the repository (a monorepo). Default: the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Also make previews of pull requests from forks (their code runs with your preview envs).
    #[serde(default)]
    pub allow_forks: bool,
}

/// An app's link to a repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitConnection {
    pub app: String,
    pub repo: String,
    pub branch: String,
    /// `.` for the repository root.
    pub path: String,
    pub allow_forks: bool,
    pub installation_id: u64,
    pub created_by: String,
    /// RFC 3339 UTC.
    pub created_at: String,
}

/// One webhook delivery GitHub sent, as the server handled it. Never the payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubDelivery {
    /// GitHub's `X-GitHub-Delivery` id.
    pub id: String,
    /// `push`, `pull_request`, `ping`, `installation`, ...
    pub event: String,
    /// RFC 3339 UTC.
    pub received_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// What the server did: `deploying abc1234 to production`, `ignored: ...`.
    pub outcome: String,
}

/// `GET /v1/apps/{app}/git`: the connection (none when the app is not connected) and the last
/// deliveries that concerned its repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitStatusResponse {
    pub connection: Option<GitConnection>,
    pub deliveries: Vec<GithubDelivery>,
}

/// `PUT /v1/apps/{app}/git` answers with the connection and what it found at the branch head.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitConnectResponse {
    pub connection: GitConnection,
    /// The commit at the head of the branch when it was checked.
    pub head: String,
    /// What a push will do, one line per service (`web: build on the server`).
    pub services: Vec<String>,
    /// Previews would get a generated address until this DNS record exists (ADR 0041).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_hint: Option<DnsHint>,
}
