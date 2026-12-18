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
cargo test --workspace --lib --bins "$@"
cargo test -p crabploy -p crabploy-types -p crabploy-proxy -p crabploy-appfile --tests "$@"
cargo test -p crabployd \
  --test accounts \
  --test api_skeleton \
  --test backups_api \
  --test dashboard \
  --test e2e_accounts \
  --test envs_api \
  --test github_api \
  --test lifecycle \
  --test oidc \
  --test oidc_cli \
  --test preview_extend \
  --test roles \
  --test roles_cli \
  --test secrets_never_stored \
  --test sessions_e2e \
  --test sessions_keys \
  --test upgrade_api \
  --test upgrade_store \
  "$@"
