#!/bin/sh
# Run the workspace tests inside a Linux container that shares the Docker host's network and
# socket, so the deploy tests see container IPs the way they do on a real VPS.
#   scripts/test-in-linux.sh [cargo test args...]      e.g.  -p crabployd --test docker engine::
#
# The Cargo target folder is one Docker volume shared by every worktree, so third-party crates
# build once. Cargo cannot tell this repository's own crates apart between worktrees (it records
# their source files relative to the crate, and decides by file times), so a worktree whose files
# are older than another worktree's last build would reuse that build and test code that is not
# in the worktree. The volume therefore remembers which worktree built last; when another worktree
# runs, this repository's own crates are cleaned first and rebuilt from this worktree.
set -eu
cd "$(dirname "$0")/.."

# One real-Docker test run at a time on this Docker host: two runs share the engine, start and
# stop containers next to each other and make each other fail. A run takes the lock (a folder
# holding the owner's process id) and waits while another run holds it; a lock whose owner is
# gone is taken over. CRABPLOY_TEST_LOCK_WAIT (minutes, default 60) bounds the wait.
LOCK=/tmp/crabploy-test-docker.lock  # fixed path: every shell on the machine sees the same lock
wait_min="${CRABPLOY_TEST_LOCK_WAIT:-60}"
start=$(date +%s)
said=""
while ! mkdir "$LOCK" 2>/dev/null; do
  owner=$(cat "$LOCK/pid" 2>/dev/null || true)
  if [ -n "$owner" ] && ! kill -0 "$owner" 2>/dev/null; then
    rm -rf "$LOCK"
    continue
  fi
  if [ -z "$said" ]; then
    echo "waiting for another real-Docker test run to finish ($(cat "$LOCK/what" 2>/dev/null || echo "pid $owner"))" >&2
    said=1
  fi
  if [ $(( $(date +%s) - start )) -ge $(( wait_min * 60 )) ]; then
    echo "gave up after $wait_min minutes: another test run still holds $LOCK" >&2
    exit 1
  fi
  sleep 5
done
echo $$ > "$LOCK/pid"
echo "$PWD $*" > "$LOCK/what"
# Holding the lock, no other test run is live: remove what earlier runs left behind, and what
# this one leaves, whether it passes, fails or is stopped with Ctrl-C.
scripts/sweep-test-docker.sh
trap 'scripts/sweep-test-docker.sh; rm -rf "$LOCK"' EXIT
trap 'exit 130' INT TERM

docker build -q -t crabploy-linux-test -f scripts/linux-test.Dockerfile scripts >/dev/null
# Optional: mount a templates folder (one folder per template) for the templates smoke test:
#   CRABPLOY_TEMPLATES_HOST=$HOME/Desktop/projects/crabploy-templates/templates \
#   CRABPLOY_TEST_TEMPLATES=adminer,nginx scripts/test-in-linux.sh -p crabployd --test docker templates_smoke:: -- --nocapture
TPL_ARGS=""
if [ -n "${CRABPLOY_TEMPLATES_HOST:-}" ]; then
  TPL_ARGS="-v $CRABPLOY_TEMPLATES_HOST:/templates:ro -e CRABPLOY_TEST_TEMPLATES_DIR=/templates"
fi
docker run --rm --network host \
  -v "$PWD":/work \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v crabploy-cargo-registry:/usr/local/cargo/registry \
  -v "${CRABPLOY_LINUX_TARGET_VOLUME:-crabploy-linux-target}":/target \
  -e CARGO_TARGET_DIR=/target \
  -e CARGO_INCREMENTAL=0 \
  -e CRABPLOY_WORKTREE="$PWD" \
  -e CRABPLOY_REQUIRE_DOCKER=1 \
  -e CRABPLOY_TEST_REAL_IMAGES \
  -e CRABPLOY_TEST_TEMPLATES \
  -e CRABPLOY_TEST_TEMPLATES_REQUIRE \
  $TPL_ARGS \
  crabploy-linux-test sh -c '
    last=/target/.crabploy-worktree
    if [ "$(cat "$last" 2>/dev/null)" != "$CRABPLOY_WORKTREE" ]; then
      for manifest in crates/*/Cargo.toml; do
        cargo clean -q -p "$(sed -n "s/^name *= *\"\(.*\)\"/\1/p" "$manifest" | head -n 1)"
      done
    fi
    printf "%s" "$CRABPLOY_WORKTREE" > "$last"
    cargo build --workspace --bins -q && cargo test "$@"' sh "${@:---workspace}"
