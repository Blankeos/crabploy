//! The daemon's tests against a real Docker engine (the full tier, `scripts/test-in-linux.sh`).
//! One test binary for all of them (CONTRIBUTING.md, "Disk and build time"). Pick a suite with a
//! filter: `just test-linux -p crabployd --test docker engine::`.
//! `wrong_app.rs` is a binary of its own: it needs a container to take over a freed address,
//! which other tests starting containers at the same time would take first.

mod common;
mod oidc_support;

mod address_refresh;
mod backups_e2e;
mod backups_s3;
mod build;
mod docker_client;
mod e2e;
mod engine;
mod envs_e2e;
mod examples_postgres;
mod github_e2e;
mod local_build;
mod ls_e2e;
mod ports;
mod previews;
mod previews_cli;
mod profiles_e2e;
mod rename;
mod restart;
mod templates_smoke;
mod tls_pebble;
mod upgrade_e2e;
