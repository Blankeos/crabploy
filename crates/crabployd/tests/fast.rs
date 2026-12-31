//! The daemon's tests that need no Docker: the API in process, the CLI against it, the store.
//! One test binary for all of them (CONTRIBUTING.md, "Disk and build time"): a binary per file
//! linked every dependency again, dozens of times. `scripts/test-fast.sh` runs this one.
//! Pick a suite with a filter: `cargo test -p crabployd --test fast accounts::`.

mod common;
mod oidc_support;

mod accounts;
mod api_skeleton;
mod backups_api;
mod clean;
mod dashboard;
mod e2e_accounts;
mod email;
mod envs_api;
mod github_api;
mod github_signin;
mod lifecycle;
mod oidc;
mod oidc_cli;
mod preview_access;
mod preview_extend;
mod roles;
mod roles_cli;
mod secrets_never_stored;
mod server_pages;
mod sessions_e2e;
mod sessions_keys;
mod upgrade_api;
mod upgrade_store;

/// The test binaries of this crate (their root files in tests/).
const ROOTS: &[&str] = &["fast", "docker", "wrong_app"];

/// Each file in tests/ is a module of a test binary listed in Cargo.toml (`autotests = false`):
/// a new file that no binary declares would never run, so this fails until it is added.
#[test]
fn every_test_file_belongs_to_a_test_binary() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let roots: Vec<String> = ROOTS
        .iter()
        .map(|r| std::fs::read_to_string(dir.join(format!("{r}.rs"))).unwrap())
        .collect();
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|e| e == "rs")
            && !ROOTS.contains(&name)
            && !roots
                .iter()
                .any(|r| r.lines().any(|l| l == format!("mod {name};")))
        {
            missing.push(name.to_owned());
        }
    }
    assert!(
        missing.is_empty(),
        "add `mod <name>;` to one of {ROOTS:?}: {missing:?}"
    );
}
