#!/bin/sh
# The fast tier: unit tests, the CLI against a stand-in server, the API in-process and the proxy
# with stand-in apps. No Docker, a few seconds of tests (plus the build). Run it on every change.
# The full tier (real Docker, about 15 minutes) is `just test-full`.
#   scripts/test-fast.sh [extra cargo test args]
set -eu
cd "$(dirname "$0")/.."
# Point the daemon's Docker client at nothing, so a test that needs Docker fails here loudly
# instead of quietly becoming slow: such a test belongs in the full tier.
export CRABPLOY_DOCKER_SOCKET=/nonexistent/docker.sock
# no unexplained fixed pauses in tests (a second, so it runs first)
scripts/check-test-sleeps.sh
cargo test --workspace --lib --bins "$@"
cargo test -p crabploy -p crabploy-types -p crabploy-proxy -p crabploy-appfile --tests "$@"
# the daemon's in-process suites: one test binary, `fast` (crates/crabployd/tests/fast.rs lists them)
cargo test -p crabployd --test fast "$@"
