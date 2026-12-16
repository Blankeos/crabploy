//! Types shared by `crabploy` (client) and `crabployd` (daemon).
//!
//! Rule (ADR 0018, 0020): this crate is serde only. No I/O, no async, no Docker, no TLS.
//! Wire shapes follow `docs/spec/milestone-1.md` sections 1.3 and 1.8.

use std::collections::BTreeMap;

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

    /// Codes that mean "your deploy was rejected, the old version still serves" (exit 4).
    pub fn is_deploy_rejection(c: &str) -> bool {
        matches!(c, PULL_FAILED | HEALTH_CHECK_FAILED | START_FAILED)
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

/// The app definition (`crabploy.toml` without the client-only keys), sent with every deploy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSpec {
    pub name: String,
    /// Image name without a tag, e.g. `ghcr.io/blankeos/myapp`.
    pub image: String,
    pub domain: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_health")]
    pub health: String,
    #[serde(default)]
    pub protected: bool,
}

pub fn default_port() -> u16 {
    3000
}
pub fn default_health() -> String {
    "/up".into()
}

impl AppSpec {
    pub fn validate(&self) -> Result<(), String> {
        validate_app_name(&self.name)?;
        validate_domain(&self.domain)?;
        if self.image.trim().is_empty() || self.image.contains(char::is_whitespace) {
            return Err("image must be a non-empty image name".into());
        }
        if self.port == 0 {
            return Err("port must be 1 to 65535".into());
        }
        if !self.health.starts_with('/') {
            return Err("health must be a path starting with /".into());
        }
        Ok(())
    }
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
    pub deploy_id: String,
    pub image: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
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
    /// RFC 3339 UTC, when the current deploy went live.
    pub since: String,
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
