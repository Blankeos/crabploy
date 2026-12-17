#!/bin/sh
# Run the workspace tests inside a Linux container that shares the Docker host's network and
# socket, so the deploy tests see container IPs the way they do on a real VPS.
#   scripts/test-in-linux.sh [cargo test args...]      e.g.  -p crabployd --test engine
set -eu
cd "$(dirname "$0")/.."
docker build -q -t crabploy-linux-test -f scripts/linux-test.Dockerfile scripts >/dev/null
# Optional: mount a templates folder (one folder per template) for the templates smoke test:
#   CRABPLOY_TEMPLATES_HOST=$HOME/Desktop/projects/crabploy-templates/templates \
#   CRABPLOY_TEST_TEMPLATES=adminer,nginx scripts/test-in-linux.sh -p crabployd --test templates_smoke -- --nocapture
TPL_ARGS=""
if [ -n "${CRABPLOY_TEMPLATES_HOST:-}" ]; then
  TPL_ARGS="-v $CRABPLOY_TEMPLATES_HOST:/templates:ro -e CRABPLOY_TEST_TEMPLATES_DIR=/templates"
fi
exec docker run --rm --network host \
  -v "$PWD":/work \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v crabploy-cargo-registry:/usr/local/cargo/registry \
  -v "${CRABPLOY_LINUX_TARGET_VOLUME:-crabploy-linux-target}":/target \
  -e CARGO_TARGET_DIR=/target \
  -e CRABPLOY_REQUIRE_DOCKER=1 \
  -e CRABPLOY_TEST_REAL_IMAGES \
  -e CRABPLOY_TEST_TEMPLATES \
  -e CRABPLOY_TEST_TEMPLATES_REQUIRE \
  $TPL_ARGS \
  crabploy-linux-test sh -c 'cargo build --workspace --bins -q && cargo test "$@"' sh "${@:---workspace}"
