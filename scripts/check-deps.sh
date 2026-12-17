#!/bin/sh
# ADR 0018 / task F2: the two binaries must not carry each other's code.
#   crabploy  (client) must not pull in Docker/proxy/ACME/store crates.
#   crabployd (daemon) must not pull in keychain or prompt crates.
set -eu
cd "$(dirname "$0")/.."
fail=0
check() { # <package> <forbidden regex> <why>
  tree=$(cargo tree -p "$1" -e normal --prefix none --no-dedupe 2>/dev/null | awk '{print $1}' | sort -u)
  hit=$(printf '%s\n' "$tree" | grep -E "$2" || true)
  if [ -n "$hit" ]; then
    echo "FAIL: $1 depends on: $(echo "$hit" | tr "\n" " ") ($3)"; fail=1
  else
    echo "ok:   $1 has no $3"
  fi
}
# arc-swap is not listed: the `age` crate (backup keys) pulls it in through its translation layer.
check crabploy  '^(crabploy-proxy|crabployd|rusqlite|libsqlite3-sys|instant-acme|x509-parser|bollard|rcgen)$' "server-side crates"
check crabployd '^(crabploy|keyring|keyring-core|rpassword|dialoguer|inquire|clap|clap_builder)$' "client-side crates (keychain, prompts, clap)"
exit $fail
