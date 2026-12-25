#!/bin/sh
# The dashboard in real browsers against a real daemon (ADR 0035).
#
# A crabployd runs in the Linux test container (host network, the Docker socket, like a VPS)
# with a few real apps deployed through its API; Playwright then drives the dashboard it serves,
# in Chromium (desktop) and WebKit with iPhone emulation and touch.
#   scripts/dashboard-e2e.sh                       run every check, both browsers at once
#   scripts/dashboard-e2e.sh --only 'logs|Server'  only the checks whose name matches (a regex)
#   scripts/dashboard-e2e.sh --browser webkit      one browser (webkit or chromium)
#   CRABPLOY_E2E_ON_HOST=1 scripts/dashboard-e2e.sh  on a Linux machine with Rust (GitHub's runners):
#                                                  the daemon runs on it directly, no test container
#   DASH_E2E_KEEP=1 scripts/dashboard-e2e.sh       leave the daemon running afterwards (port 18991)
#
# Fast by design: the Linux build of crabployd is cached per source (a hash of crates/, which
# holds the embedded dashboard in crabployd/ui-dist, plus Cargo.toml and Cargo.lock), so a run
# on unchanged source starts the cached binary at once. A dashboard-only change rebuilds just
# the daemon crate (its build script embeds ui-dist), about 10 s with the shared build volume warm.
set -eu
ONLY=""
BROWSER=""
while [ $# -gt 0 ]; do
  case "$1" in
    --only) ONLY="$2"; shift 2 ;;
    --browser) BROWSER="$2"; shift 2 ;;
    *) echo "unknown option $1 (see the top of $0)" >&2; exit 2 ;;
  esac
done
cd "$(dirname "$0")/.."
API_PORT=18991
PROXY_PORT=18990
BASE="http://127.0.0.1:$API_PORT"
NAME=crabploy-dash-e2e
T0=$(date +%s)
ROOT=$PWD
say() { echo "[$(( $(date +%s) - T0 ))s] $*" >&2; }
PASSWORD="a long enough password"
ON_HOST=${CRABPLOY_E2E_ON_HOST:-}
DAEMON="" # its process id, when it runs on this machine
LOG=/tmp/crabploy-dash-e2e.log

# One real-Docker run at a time (the same lock as scripts/test-in-linux.sh).
LOCK=/tmp/crabploy-test-docker.lock
while ! mkdir "$LOCK" 2>/dev/null; do
  owner=$(cat "$LOCK/pid" 2>/dev/null || true)
  if [ -n "$owner" ] && ! kill -0 "$owner" 2>/dev/null; then rm -rf "$LOCK"; continue; fi
  echo "waiting for another real-Docker test run ($(cat "$LOCK/what" 2>/dev/null || echo "pid $owner"))" >&2
  sleep 10
done
echo $$ > "$LOCK/pid"
echo "dashboard-e2e" > "$LOCK/what"
cleanup() {
  # the daemon, and the apps it made (they carry its server id), their networks and volumes
  if [ -z "${DASH_E2E_KEEP:-}" ]; then
    if [ -n "$DAEMON" ]; then kill "$DAEMON" 2>/dev/null || true; fi
    docker rm -f "$NAME" >/dev/null 2>&1 || true
    "$ROOT/scripts/sweep-test-docker.sh"
  fi
  rm -rf "$LOCK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
# holding the lock, no other test run is live: remove what earlier runs left behind
"$ROOT/scripts/sweep-test-docker.sh"

if [ -z "$ON_HOST" ]; then
  docker build -q -t crabploy-linux-test -f scripts/linux-test.Dockerfile scripts >/dev/null
fi
docker rm -f "$NAME" >/dev/null 2>&1 || true

# The test apps (busybox web servers in a local registry) are made by the Rust test helpers.
if ! curl -s -m 3 http://127.0.0.1:5055/v2/crabploy-test/app/tags/list | grep -q '"rev-2"'; then
  say "building the test images"
  make_images='out=$(cargo test -q -p crabployd --test fast dashboard::logs_stream 2>&1) || { echo "$out" >&2; exit 1; }'
  if [ -n "$ON_HOST" ]; then
    sh -c "$make_images"
  else
    docker run --rm --network host -v "$PWD":/work -v /var/run/docker.sock:/var/run/docker.sock \
      -v crabploy-cargo-registry:/usr/local/cargo/registry -v crabploy-linux-target:/target \
      -e CARGO_TARGET_DIR=/target crabploy-linux-test sh -c "$make_images"
  fi
fi

# The daemon's source, dashboard files included: the cached Linux binary for this exact source
# is reused, from any worktree.
SRC=$(git ls-files -z -co --exclude-standard -- crates Cargo.toml Cargo.lock .cargo \
  | xargs -0 shasum -a 256 2>/dev/null | shasum -a 256 | cut -c1-16)
KEY_HASH="sha256:$(printf 'dash-e2e-bootstrap-key' | shasum -a 256 | cut -d' ' -f1)"
# Its settings, the Owner, then the daemon itself ($BIN)
START="
    D=/tmp/dash-e2e; rm -rf \$D; mkdir -p \$D
    cat > \$D/server.toml <<EOF
host = \"deploy.test\"
bootstrap_key_hash = \"$KEY_HASH\"
server_id = \"dash-e2e\"
tls = false
http_listen = \"127.0.0.1:$PROXY_PORT\"
api_listen = \"127.0.0.1:$API_PORT\"
data_dir = \"\$D\"
drain_secs = 2
health_deadline_secs = 15
# a probe every 50 ms instead of every 2 s: each deploy goes live in well under a second
health_interval_ms = 50
# samples every 5 s (points stay one a minute) so the Server screen has data quickly
metrics_interval_secs = 5
EOF
    printf '$PASSWORD\n' | \$BIN create-owner --email carlo@example.com --config \$D/server.toml
    exec \$BIN run --config \$D/server.toml
"
if [ -n "$ON_HOST" ]; then
  say "building crabployd"
  cargo build -q --locked -p crabployd
  # not a child of this shell, whose `wait` below is for the deploys only
  DAEMON=$(BIN="$PWD/target/debug/crabployd" sh -ec "$START" > "$LOG" 2>&1 & echo $!)
else
  docker run -d --name "$NAME" --network host -v "$PWD":/work -v /var/run/docker.sock:/var/run/docker.sock \
    -v crabploy-cargo-registry:/usr/local/cargo/registry -v crabploy-linux-target:/target \
    -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL=0 -e CRABPLOY_WORKTREE="$PWD" \
    crabploy-linux-test sh -c "
      set -e
      BIN=/target/bin-cache/crabployd-$SRC
      if [ ! -x \$BIN ]; then
        echo 'building crabployd (source changed)' >&2
        # The build volume is shared by every worktree (all mounted at /work), and Cargo cannot
        # tell their crates apart (it goes by file times), so another worktree's build of our
        # crates could pass for this one's. Before building, clean this repository's own crates;
        # third-party crates stay built. Only on a cache miss, so it costs a few seconds rarely.
        for m in crates/*/Cargo.toml; do cargo clean -q -p \"\$(sed -n 's/^name *= *\"\\(.*\\)\"/\\1/p' \$m | head -n 1)\"; done
        # and say so, for scripts/test-in-linux.sh, which cleans them when another worktree built last
        printf '%s' \"\$CRABPLOY_WORKTREE\" > /target/.crabploy-worktree
        cargo build -q --workspace --bins
        mkdir -p /target/bin-cache
        cp /target/debug/crabployd \$BIN.tmp && mv \$BIN.tmp \$BIN
        # keep the newest three
        ls -t /target/bin-cache/crabployd-* | tail -n +4 | xargs -r rm -f
      fi
      $START
    " >/dev/null
fi
daemon_log() { if [ -n "$DAEMON" ]; then tail -40 "$LOG" >&2; else docker logs --tail 40 "$NAME" >&2; fi; }
daemon_runs() { if [ -n "$DAEMON" ]; then kill -0 "$DAEMON" 2>/dev/null; else [ -n "$(docker ps -q --filter name=$NAME)" ]; fi; }

say "starting the daemon"
i=0
until curl -s -m 2 "$BASE/v1/health" >/dev/null 2>&1; do
  i=$((i + 1))
  if [ "$i" -gt 3000 ]; then daemon_log; echo "the daemon never answered" >&2; exit 1; fi
  if ! daemon_runs; then daemon_log; exit 1; fi
  sleep 0.2
done

TOKEN=$(curl -s "$BASE/v1/login" -H 'content-type: application/json' \
  -d "{\"email\":\"carlo@example.com\",\"password\":\"$PASSWORD\"}" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
[ -n "$TOKEN" ] || { echo "could not log in as the Owner" >&2; exit 1; }
api() { curl -s -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' "$@"; }
api "$BASE/v1/users" -d "{\"email\":\"dev@example.com\",\"password\":\"$PASSWORD\",\"role\":\"developer\"}" >/dev/null

deploy() { # app tag [shell command] [more of the app definition]
  cmd=${3:-"echo hello-from-$1; exec httpd -f -vv -p 3000 -h /www"}
  api "$BASE/v1/apps/$1/deploys" -d "{\"app\":{${4:-}\"name\":\"$1\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"$1.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"$cmd\"]},\"tag\":\"$2\",\"env\":{}}" | tail -1
}
say "daemon up; deploying the test apps"
# One set per browser, so neither sees what the other changed. The sets, and the apps within a
# set that don't depend on each other, deploy at the same time.
apps_for() {
  b=$1
  # shop: v1, v2, a v3 that never goes live, then its server envs and a preview that uses them
  (
    deploy shop-$b v1 >/dev/null
    deploy shop-$b v2 >/dev/null
    # a version that never goes live, with its own last words on stderr
    deploy shop-$b v3 "echo starting checkout; echo Error: missing STRIPE_KEY >&2; exit 1" >/dev/null || true
    # v2: server envs (a secret per browser, one build value, one for previews only), then a
    # preview that picks them up
    api -X PUT "$BASE/v1/apps/shop-$b/envs" -d "{\"set\":[{\"key\":\"STRIPE_KEY\",\"value\":\"sk_test_${b}_1\",\"target\":\"production\"},{\"key\":\"NEXT_PUBLIC_API_URL\",\"value\":\"https://shop.test/api\",\"scope\":\"build\",\"target\":\"all\"},{\"key\":\"DATABASE_URL\",\"value\":\"postgres://preview-db-$b\",\"target\":\"preview\"}]}" >/dev/null
    api "$BASE/v1/apps/shop-$b--pr-7/deploys" -d "{\"app\":{\"required_env\":[\"DATABASE_URL\",\"SENTRY_DSN\"],\"name\":\"shop-$b--pr-7\",\"preview\":\"pr-7\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"pr-7.shop-$b.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v2\",\"env\":{}}" | tail -1 >/dev/null
  ) &
  (
    # the names its .env.schema requires, as `crabploy deploy` sends them: MAILER_KEY has no value
    deploy scratch-$b v1 "" '"required_env":["MAILER_KEY"],' >/dev/null
  ) &
  (
    # a multi-service app, the way `crabploy deploy` sends one: `blog-$b` with a web service and a
    # database service, each its own entry with the group's name (the dashboard shows one app)
    api "$BASE/v1/apps/blog-$b-db/deploys" -d "{\"app\":{\"name\":\"blog-$b-db\",\"group\":\"blog-$b\",\"service\":\"db\",\"kind\":\"database\",\"image\":\"localhost:5055/crabploy-test/app\",\"port\":3000,\"health\":\"tcp\",\"command\":[\"sh\",\"-c\",\"echo db-ready-$b; exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v1\",\"env\":{}}" | tail -1 >/dev/null
    api "$BASE/v1/apps/blog-$b-web/deploys" -d "{\"app\":{\"name\":\"blog-$b-web\",\"group\":\"blog-$b\",\"service\":\"web\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"blog-$b.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"echo web-ready-$b; exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v1\",\"env\":{}}" | tail -1 >/dev/null
  ) &
  wait
}
apps_for ios &
apps_for desk &
# an app of its own with a preview that stays, for the sign-in hop (ADR 0043): previews need a
# sign-in by default. Its own name, so no other check that looks for shop-<b> finds it.
(
  deploy hop v1 >/dev/null
  api "$BASE/v1/apps/hop--pr-9/deploys" -d "{\"app\":{\"name\":\"hop--pr-9\",\"preview\":\"pr-9\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"pr-9.hop.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"echo hello-from-pr-9; exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v2\",\"env\":{}}" | tail -1 >/dev/null
) &
wait
say "apps deployed; starting the browsers"

if [ -n "$ON_HOST" ]; then CONTAINER=""; else CONTAINER=$NAME; fi
cd ui
CRABPLOY_E2E_CONTAINER="$CONTAINER" CRABPLOY_E2E_ONLY="$ONLY" CRABPLOY_E2E_BROWSER="$BROWSER" CRABPLOY_E2E_BASE="$BASE" CRABPLOY_E2E_PROXY="http://127.0.0.1:$PROXY_PORT" CRABPLOY_E2E_PASSWORD="$PASSWORD" \
  ${CRABPLOY_E2E_NODE:-node} e2e/dashboard.e2e.mjs || rc=$?
say "done"
exit "${rc:-0}"
