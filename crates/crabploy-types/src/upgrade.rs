//! Server upgrades (ADR 0036): what the API says about the server's version and an upgrade.
//! The dashboard's "update available" banner and button use the same endpoints as the CLI:
//!
//! - `GET  /v1/server/version` (any signed-in account; `?refresh=1` checks GitHub now):
//!   [`ServerVersionResponse`].
//! - `POST /v1/server/upgrade` (Owner, audited): [`UpgradeRequest`] -> 202 [`UpgradeAccepted`].
//! - `GET  /v1/server/upgrade` (Owner): [`UpgradeStatus`] of the last or current upgrade.
//! - `PUT  /v1/server/github-token` (Owner, audited): [`GithubTokenRequest`]; `DELETE` removes it.

use serde::{Deserialize, Serialize};

/// Where an upgrade is. `requested` (asked through the API, not picked up yet), `running`, then
/// one of `succeeded`, `up_to_date`, `rolled_back` (the new version failed and the previous one
/// is back) or `failed` (the previous one could not be brought back by itself either: see
/// `message`). `idle` when there never was one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpgradeStatus {
    #[serde(default)]
    pub id: String,
    pub state: String,
    /// The version before, and the one asked for.
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    /// Who asked: an account (its email), or `root` for `crabployd upgrade` on the server.
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub started_at: i64,
    #[serde(default)]
    pub finished_at: i64,
    /// One line per step, in order.
    #[serde(default)]
    pub steps: Vec<String>,
    /// The outcome in words.
    #[serde(default)]
    pub message: String,
    /// Where the copy of the store, the master key and the previous binary are kept.
    #[serde(default)]
    pub backup_dir: String,
    /// The daemon wrote the outcome into the audit log.
    #[serde(default)]
    pub audited: bool,
}

impl UpgradeStatus {
    pub const IDLE: &'static str = "idle";
    pub const REQUESTED: &'static str = "requested";
    pub const RUNNING: &'static str = "running";
    pub const SUCCEEDED: &'static str = "succeeded";
    pub const UP_TO_DATE: &'static str = "up_to_date";
    pub const ROLLED_BACK: &'static str = "rolled_back";
    pub const FAILED: &'static str = "failed";

    /// The upgrade has an outcome.
    pub fn finished(&self) -> bool {
        matches!(
            self.state.as_str(),
            Self::SUCCEEDED | Self::UP_TO_DATE | Self::ROLLED_BACK | Self::FAILED
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerVersionResponse {
    pub ok: bool,
    /// What the server runs (`0.3.1`), and its full `--version` text.
    pub version: String,
    #[serde(default)]
    pub version_text: String,
    /// The store's schema (how many migrations have run).
    pub schema: usize,
    /// The newest release, when the server could find out.
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub latest_url: Option<String>,
    pub update_available: bool,
    /// When GitHub was last asked (Unix seconds), and what went wrong if it could not be.
    #[serde(default)]
    pub checked_at: Option<i64>,
    #[serde(default)]
    pub check_error: Option<String>,
    /// A GitHub token is stored on the server (needed while the repository is private).
    pub github_token: bool,
    /// The upgrade service is installed, so `POST /v1/server/upgrade` can run (installed by the
    /// server installer, or by the first `sudo crabployd upgrade`).
    pub upgrade_service: bool,
    /// The last or current upgrade, when there was one.
    #[serde(default)]
    pub upgrade: Option<UpgradeStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpgradeRequest {
    /// A release tag (`v0.4.0`); the newest release when empty.
    #[serde(default)]
    pub version: Option<String>,
    /// Install it even when it is not newer (to repair, or to go back to an older release).
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpgradeAccepted {
    pub ok: bool,
    pub id: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubTokenRequest {
    pub token: String,
}
