#!/bin/sh
# Run the workspace tests inside a Linux container that shares the Docker host's network and
# socket, so the deploy tests see container IPs the way they do on a real VPS.
#   scripts/test-in-linux.sh [cargo test args...]      e.g.  -p crabployd --test engine
set -eu
cd "$(dirname "$0")/.."
docker build -q -t crabploy-linux-test -f scripts/linux-test.Dockerfile scripts >/dev/null
exec docker run --rm --network host \
  -v "$PWD":/work \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v crabploy-cargo-registry:/usr/local/cargo/registry \
  -v crabploy-linux-target:/target \
  -e CARGO_TARGET_DIR=/target \
  -e CRABPLOY_REQUIRE_DOCKER=1 \
  -e CRABPLOY_TEST_REAL_IMAGES \
  crabploy-linux-test sh -c 'cargo build --workspace --bins -q && cargo test "$@"' sh "${@:---workspace}"
