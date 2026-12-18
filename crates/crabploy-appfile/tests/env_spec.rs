//! Our `.env.schema` reader against varlock's own: each fixture in `tests/env-spec/<case>/` must
//! give the names, app keys and missing-candidate names that varlock decided for it.
//! `tests/env-spec/varlock.json` is written by varlock itself (`just env-spec-check` runs it with
//! the version pinned in scripts/env-spec-check/package.json); this test only reads it, so the
//! fast tier needs no Node.

use crabploy_appfile::appfile::{names_from_schema, schema_keys, schema_required};
use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn the_schema_reader_agrees_with_varlock_on_every_fixture() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/env-spec");
    let golden: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("varlock.json")).unwrap()).unwrap();
    let fixtures = golden["fixtures"].as_object().unwrap();

    let on_disk: BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join(".env.schema").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let in_golden: BTreeSet<String> = fixtures.keys().cloned().collect();
    assert_eq!(
        on_disk, in_golden,
        "a fixture was added or removed without asking varlock: run `just env-spec-check`"
    );

    let list = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    };
    let mut wrong = Vec::new();
    for (case, want) in fixtures {
        let text = std::fs::read_to_string(dir.join(case).join(".env.schema")).unwrap();
        for (what, ours) in [
            ("names", names_from_schema(&text)),
            ("keys", schema_keys(&text)),
            ("required", schema_required(&text)),
        ] {
            let theirs = list(&want[what]);
            if ours != theirs {
                wrong.push(format!(
                    "{case} {what}:\n  varlock: {theirs:?}\n  ours:    {ours:?}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "our reader disagrees with varlock {}:\n{}",
        golden["varlock"],
        wrong.join("\n")
    );
}
