//! `GET /v1/server/setup`: the server setup checklist (ADR 0043). What is set up on this server
//! and what is recommended, each read live from where the setting really lives (server.toml,
//! server.env, the store), so the checklist never keeps a copy of its own.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ServerSetup {
    pub ok: bool,
    pub items: Vec<SetupItem>,
}

impl ServerSetup {
    /// How many items are done, for "3 of 5 set up".
    pub fn done(&self) -> usize {
        self.items.iter().filter(|i| i.done).count()
    }
}

/// One row of the checklist. Nothing on it is required.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SetupItem {
    /// Stable id: `domain`, `google`, `github`, `backups`, `push`.
    pub id: String,
    pub title: String,
    /// One line: why someone would want it.
    pub why: String,
    pub done: bool,
    /// Marked "recommended" in the list.
    #[serde(default)]
    pub recommended: bool,
    /// The current state in a few words ("deploy.example.com, HTTPS until 18 Mar").
    #[serde(default)]
    pub status: String,
    /// What to run to set it up, and where (`on the server`, `on your computer`). Empty when done
    /// or when there is nothing to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<SetupCommand>,
    /// A page that does the next step (GitHub's page to install the app), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<SetupLink>,
    /// The docs page that explains it, as a full URL.
    pub docs: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SetupLink {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SetupCommand {
    /// `server` (needs a shell on the server, usually sudo) or `computer` (the crabploy CLI).
    pub r#where: String,
    pub text: String,
}
