//! The proxy's tests, one module per file, in one test binary (CONTRIBUTING.md, "Disk and build
//! time"). Pick a suite with a filter: `cargo test -p crabploy-proxy --test proxy tls::`.

mod acme_renewal;
mod behavior;
mod common;
mod conformance;
mod gate;
mod hardening;
mod http2;
mod routes;
mod tls;

/// The test binaries of this crate (their root files in tests/).
const ROOTS: &[&str] = &["proxy"];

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
