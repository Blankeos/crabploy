#!/bin/sh
# "Continue with Google" and "Continue with GitHub" on the dashboard (ADR 0035, 0039) and from
# `crabploy login`, in Chromium and WebKit, against the real daemon and CLI built in this worktree and a fake provider that
# plays both (ui/e2e/fake-oidc.mjs). Runs on this machine: sign-in needs no containers, so no
# Docker lock.
#   scripts/dashboard-google-e2e.sh
set -eu
cd "$(dirname "$0")/.."
cargo build -q --locked -p crabployd -p crabploy
BIN="$PWD/target/debug/crabployd"
CLI="$PWD/target/debug/crabploy"
D=$(mktemp -d "${TMPDIR:-/tmp}/crabploy-google-e2e.XXXXXX")
PIDS=""
cleanup() {
  for p in $PIDS; do kill "$p" 2>/dev/null || true; done
  rm -rf "$D"
}
trap cleanup EXIT INT TERM

free_port() { node -e 'const s=require("net").createServer();s.listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
HTTP_PORT=$(free_port)
API_PORT=$(free_port)

node ui/e2e/fake-oidc.mjs > "$D/issuer" &
PIDS="$PIDS $!"
until [ -s "$D/issuer" ]; do sleep 0.1; done
ISSUER=$(head -1 "$D/issuer")

DOCKER_SOCK="$HOME/.orbstack/run/docker.sock"
[ -S "$DOCKER_SOCK" ] || DOCKER_SOCK=/var/run/docker.sock
KEY_HASH="sha256:$(printf 'dash-google-key' | shasum -a 256 | cut -d' ' -f1)"
cat > "$D/server.toml" <<T
host = "127.0.0.1"
bootstrap_key_hash = "$KEY_HASH"
server_id = "dash-google-e2e"
tls = false
http_listen = "127.0.0.1:$HTTP_PORT"
api_listen = "127.0.0.1:$API_PORT"
data_dir = "$D"
docker_socket = "$DOCKER_SOCK"
google_issuer = "$ISSUER"
github_url = "$ISSUER"
github_api_url = "$ISSUER"
T
PASSWORD="a long enough password"
printf '%s\n' "$PASSWORD" | "$BIN" create-owner --email carlo@example.com --config "$D/server.toml" >/dev/null
"$BIN" auth set GOOGLE_CLIENT_ID=dash-e2e.apps.example GOOGLE_CLIENT_SECRET=GOCSPX-dash-e2e-not-a-secret \
  GITHUB_CLIENT_ID=Ov23li-dash-e2e GITHUB_CLIENT_SECRET=gh-dash-e2e-not-a-secret --config "$D/server.toml" >/dev/null 2>&1
"$BIN" run --config "$D/server.toml" > "$D/daemon.log" 2>&1 &
PIDS="$PIDS $!"
BASE="http://127.0.0.1:$HTTP_PORT"
i=0
until curl -s -m 1 "$BASE/v1/health" >/dev/null 2>&1; do
  i=$((i + 1)); [ "$i" -lt 300 ] || { cat "$D/daemon.log" >&2; exit 1; }
  sleep 0.1
done
TOKEN=$(curl -s "$BASE/v1/login" -H 'content-type: application/json' \
  -d "{\"email\":\"carlo@example.com\",\"password\":\"$PASSWORD\"}" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
curl -s -o /dev/null "$BASE/v1/users" -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"email":"mia@example.com","role":"developer"}'
curl -s -o /dev/null "$BASE/v1/users" -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"email":"gus@example.com","role":"developer"}'

cd ui
CRABPLOY_E2E_BASE="$BASE" CRABPLOY_E2E_ISSUER="$ISSUER" \
  CRABPLOY_E2E_CLI="$CLI" CRABPLOY_E2E_CLI_CONFIG="$D/cli" ${CRABPLOY_E2E_NODE:-node} e2e/google.e2e.mjs
