#!/bin/sh
# Rebuild the store fixture of crates/crabployd/tests/upgrade_store.rs with the build it is named
# after: the source of that commit (exported with `git archive`, no worktree) runs
# tests/fixtures/<dir>/make.rs with its own store code. The build goes to a temporary target that
# `cargo clean` removes at the end. Needs about 3 GB of free disk while it runs.
#   scripts/test-support/make-old-store-fixture.sh [commit]      (default 27eb2d3)
set -eu
cd "$(dirname "$0")/../.."
commit="${1:-27eb2d3}"
fixture="crates/crabployd/tests/fixtures/store-$commit"
[ -f "$fixture/make.rs" ] || { echo "no $fixture/make.rs"; exit 2; }
work="$(mktemp -d "${TMPDIR:-/tmp}/crabploy-old-$commit.XXXXXX")"
mkdir -p "$work/src" "$work/out"
git archive "$commit" | tar -x -C "$work/src"
mkdir -p "$work/src/crates/crabployd/examples"
cp "$fixture/make.rs" "$work/src/crates/crabployd/examples/make_store_fixture.rs"
status=0
( cd "$work/src" && CARGO_TARGET_DIR="$work/target" cargo run -q -p crabployd --example make_store_fixture -- "$work/out" ) || status=$?
# the old build is not kept
( cd "$work/src" && CARGO_TARGET_DIR="$work/target" cargo clean -q ) || true
[ "$status" = 0 ] || { echo "the fixture build failed (exit $status); its sources are in $work/src"; exit "$status"; }
cp "$work/out/crabploy.db" "$work/out/master.key" "$fixture/"
chmod 0644 "$fixture/crabploy.db" "$fixture/master.key"
echo "wrote $fixture/crabploy.db and master.key (made by $commit); the build was removed, $work holds only the sources"
