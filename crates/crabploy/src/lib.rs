//! The `crabploy` client CLI. The binary is a thin wrapper around [`run`].
//!
//! Rule (ADR 0018, 0020): no Docker, proxy, ACME or store code in here. The client only talks
//! to the daemon's API.

pub mod account;
pub use crabploy_appfile::appfile;
pub mod backup_cmd;
pub mod cfg;
pub mod clean_cmd;
pub mod cli;
pub use crabploy_appfile::context;
pub mod envs;
pub mod git;
pub mod history;
pub mod http;
pub mod init;
pub mod input;
pub mod keychain;
pub mod localbuild;
pub mod ls;
pub mod output;
pub mod template;
pub mod upgrade_cmd;
pub mod wait;
