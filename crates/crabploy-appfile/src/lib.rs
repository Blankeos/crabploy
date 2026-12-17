//! `crabploy.toml` and the build context, shared by the client and the daemon.
//!
//! The client plans a deploy from the file next to it; the daemon plans one from the file in a
//! connected GitHub repository at the pushed commit (ADR 0037). Both pack a build context the
//! same way.

pub mod appfile;
pub mod context;
#[cfg(test)]
mod expansion_tests;
