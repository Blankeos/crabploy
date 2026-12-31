//! Freeing disk space on the server (ADR 0047): what can go, what was removed, and the daily run.

use serde::{Deserialize, Serialize};

/// One thing that can go.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanItem {
    /// Docker's id: what `CleanRequest` names.
    pub id: String,
    /// `ghcr.io/x/shop:1.4.1`, a container's name, or `untagged`.
    pub name: String,
    /// What helps to recognise it: an image's age, a container's `Exited (0) 3 weeks ago`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Only what is its own: layers shared with other images are not counted.
    pub bytes: u64,
}

/// What can go, in the four groups people choose from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanPlan {
    /// Old versions of this server's apps and untagged leftovers. The daily run removes these.
    pub app_images: Vec<CleanItem>,
    /// Bytes of build cache nothing uses.
    pub build_cache: u64,
    /// The part of `build_cache` that has not been used for a week: the daily run removes it.
    pub build_cache_old: u64,
    /// Images nothing uses that no app here ever had. Only removed when someone asks.
    pub other_images: Vec<CleanItem>,
    /// Stopped containers Crabploy did not make. Only removed when someone asks.
    pub containers: Vec<CleanItem>,
}

/// `GET /v1/server/clean`: the daily run and the last run (cheap, for polling).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanStatus {
    /// Is the daily run on? Off until someone turns it on.
    pub auto: bool,
    /// When the next daily run is due (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_at: Option<i64>,
    pub running: bool,
    /// Where the run is; a server before 0.1.6 does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<CleanProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<CleanRun>,
}

/// How far a run is. Kept in memory only, so a restarted server never claims to be at it still.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanProgress {
    /// `checking`, then `containers`, `images` and `build_cache`.
    pub step: String,
    /// Which container or image of this step it is at, from 1.
    pub at: usize,
    /// How many containers and images this run goes through, and whether build cache too.
    /// Known once `checking` is over.
    pub containers: usize,
    pub images: usize,
    pub build_cache: bool,
    /// How long this step has taken. Docker says nothing while it clears the build cache.
    pub secs: u64,
}

/// `GET /v1/server/clean/plan`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanPlanResponse {
    pub plan: CleanPlan,
    pub status: CleanStatus,
}

/// `POST /v1/server/clean`: remove exactly these, as shown in the plan. The server checks each
/// one again and leaves alone what is in use by then.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanRequest {
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub containers: Vec<String>,
    #[serde(default)]
    pub build_cache: bool,
}

/// `PUT /v1/server/clean`: the daily run on or off.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanAutoRequest {
    pub auto: bool,
}

/// What one run did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanRun {
    pub at: i64,
    /// Who asked; empty for the daily run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    pub images: usize,
    pub containers: usize,
    /// Bytes Docker gave back, build cache included.
    pub freed: u64,
    /// The part of `freed` that was build cache.
    pub build_cache: u64,
    /// The names of what went, at most 50.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// How many were left alone because something uses them by now.
    #[serde(default)]
    pub kept: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}
