#!/bin/sh
# The dashboard in real browsers against a real daemon (ADR 0035).
#
# A crabployd runs in the Linux test container (host network, the Docker socket, like a VPS)
# with a few real apps deployed through its API; Playwright then drives the dashboard it serves,
# in Chromium (desktop) and WebKit with iPhone emulation and touch.
#   scripts/dashboard-e2e.sh               run the browser test
#   DASH_E2E_KEEP=1 scripts/dashboard-e2e.sh   leave the daemon running afterwards (port 18991)
set -eu
cd "$(dirname "$0")/.."
API_PORT=18991
PROXY_PORT=18990
BASE="http://127.0.0.1:$API_PORT"
NAME=crabploy-dash-e2e
PASSWORD="a long enough password"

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
  [ -n "${DASH_E2E_KEEP:-}" ] || docker rm -f "$NAME" >/dev/null 2>&1 || true
  # the apps this daemon made carry its server id
  [ -n "${DASH_E2E_KEEP:-}" ] || docker ps -aq --filter label=crabploy.server=dash-e2e | xargs -r docker rm -f >/dev/null 2>&1 || true
  rm -rf "$LOCK"
}
trap cleanup EXIT INT TERM

docker build -q -t crabploy-linux-test -f scripts/linux-test.Dockerfile scripts >/dev/null
docker rm -f "$NAME" >/dev/null 2>&1 || true

# The test apps (busybox web servers in a local registry) are made by the Rust test helpers.
if ! curl -s -m 3 http://127.0.0.1:5055/v2/crabploy-test/app/tags/list | grep -q '"crash"'; then
  echo "building the test images" >&2
  docker run --rm --network host -v "$PWD":/work -v /var/run/docker.sock:/var/run/docker.sock \
    -v crabploy-cargo-registry:/usr/local/cargo/registry -v crabploy-linux-target:/target \
    -e CARGO_TARGET_DIR=/target crabploy-linux-test \
    sh -c 'cargo test -q -p crabployd --test fast dashboard::logs_stream >/dev/null'
fi

KEY_HASH="sha256:$(printf 'dash-e2e-bootstrap-key' | shasum -a 256 | cut -d' ' -f1)"
docker run -d --name "$NAME" --network host -v "$PWD":/work -v /var/run/docker.sock:/var/run/docker.sock \
  -v crabploy-cargo-registry:/usr/local/cargo/registry -v crabploy-linux-target:/target \
  -e CARGO_TARGET_DIR=/target crabploy-linux-test sh -c "
    set -e
    # The build volume is shared by every worktree (all mounted at /work): make Cargo rebuild
    # this worktree's crates instead of trusting another worktree's build of the same paths.
    find crates -name '*.rs' -exec touch {} +
    cargo build -q -p crabployd --bin crabployd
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
# samples every 5 s (points stay one a minute) so the Server screen has data quickly
metrics_interval_secs = 5
EOF
    printf '$PASSWORD\n' | /target/debug/crabployd create-owner --email carlo@example.com --config \$D/server.toml
    exec /target/debug/crabployd run --config \$D/server.toml
  " >/dev/null

echo "starting the daemon (builds it first)" >&2
i=0
until curl -s -m 2 "$BASE/v1/health" >/dev/null 2>&1; do
  i=$((i + 1))
  if [ "$i" -gt 600 ]; then docker logs --tail 40 "$NAME" >&2; echo "the daemon never answered" >&2; exit 1; fi
  if [ -z "$(docker ps -q --filter name=$NAME)" ]; then docker logs --tail 40 "$NAME" >&2; exit 1; fi
  sleep 1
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
echo "deploying the test apps" >&2
# one set per browser, so neither sees what the other changed
for b in ios desk; do
  deploy shop-$b v1 >/dev/null
  deploy shop-$b v2 >/dev/null
  # a version that never goes live, with its own last words on stderr
  deploy shop-$b v3 "echo starting checkout; echo Error: missing STRIPE_KEY >&2; exit 1" >/dev/null || true
  # the names its .env.schema requires, as `crabploy deploy` sends them: MAILER_KEY has no value
  deploy scratch-$b v1 "" '"required_env":["MAILER_KEY"],' >/dev/null
  # v2: server envs (a secret per browser, one build value, one for previews only), then a
  # preview that picks them up
  api -X PUT "$BASE/v1/apps/shop-$b/envs" -d "{\"set\":[{\"key\":\"STRIPE_KEY\",\"value\":\"sk_test_${b}_1\",\"target\":\"production\"},{\"key\":\"NEXT_PUBLIC_API_URL\",\"value\":\"https://shop.test/api\",\"scope\":\"build\",\"target\":\"all\"},{\"key\":\"DATABASE_URL\",\"value\":\"postgres://preview-db-$b\",\"target\":\"preview\"}]}" >/dev/null
  # a multi-service app, the way `crabploy deploy` sends one: `blog-$b` with a web service and a
  # database service, each its own entry with the group's name (the dashboard shows one app)
  api "$BASE/v1/apps/blog-$b-db/deploys" -d "{\"app\":{\"name\":\"blog-$b-db\",\"group\":\"blog-$b\",\"service\":\"db\",\"kind\":\"database\",\"image\":\"localhost:5055/crabploy-test/app\",\"port\":3000,\"health\":\"tcp\",\"command\":[\"sh\",\"-c\",\"echo db-ready-$b; exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v1\",\"env\":{}}" | tail -1 >/dev/null
  api "$BASE/v1/apps/blog-$b-web/deploys" -d "{\"app\":{\"name\":\"blog-$b-web\",\"group\":\"blog-$b\",\"service\":\"web\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"blog-$b.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"echo web-ready-$b; exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v1\",\"env\":{}}" | tail -1 >/dev/null
  api "$BASE/v1/apps/shop-$b--pr-7/deploys" -d "{\"app\":{\"required_env\":[\"DATABASE_URL\",\"SENTRY_DSN\"],\"name\":\"shop-$b--pr-7\",\"preview\":\"pr-7\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"pr-7.shop-$b.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v2\",\"env\":{}}" | tail -1 >/dev/null
done
# an app of its own with a preview that stays, for the sign-in hop (ADR 0043): previews need a
# sign-in by default. Its own name, so no other check that looks for shop-<b> finds it.
deploy hop v1 >/dev/null
api "$BASE/v1/apps/hop--pr-9/deploys" -d "{\"app\":{\"name\":\"hop--pr-9\",\"preview\":\"pr-9\",\"image\":\"localhost:5055/crabploy-test/app\",\"domain\":\"pr-9.hop.test\",\"port\":3000,\"health\":\"/up\",\"command\":[\"sh\",\"-c\",\"echo hello-from-pr-9; exec httpd -f -vv -p 3000 -h /www\"]},\"tag\":\"v2\",\"env\":{}}" | tail -1 >/dev/null

cd ui
CRABPLOY_E2E_CONTAINER="$NAME" CRABPLOY_E2E_BASE="$BASE" CRABPLOY_E2E_PROXY="http://127.0.0.1:$PROXY_PORT" CRABPLOY_E2E_PASSWORD="$PASSWORD" \
  node e2e/dashboard.e2e.mjs
