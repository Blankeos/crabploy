#!/bin/bash
# End-to-end checks for the two installers (ADR 0018, task Z2). Nothing here touches the real
# system: the client installs into a temporary prefix and home, and the server installer runs in
# a throwaway OrbStack Linux machine that is deleted at the end.
#
#   scripts/test-installers.sh DIST_V1 [DIST_V2]
#
# DIST_V1 / DIST_V2 are release-build.sh outputs (dist/) built with different CRABPLOY_GIT_SHA
# values; V2 is used for the upgrade check. Environment:
#   SKIP_VM=1   run only the host checks (client installer, private-repo download, checksums)
#   KEEP_VM=1   do not delete the machine at the end
set -u
cd "$(dirname "$0")/.."
V1="${1:?usage: test-installers.sh DIST_V1 [DIST_V2]}"
V2="${2:-}"
V1="$(cd "$V1" && pwd)"
[ -z "$V2" ] || V2="$(cd "$V2" && pwd)"

work="$(mktemp -d "${TMPDIR:-/tmp}/crabploy-installer-test.XXXXXX")"
pass=0 failn=0
pids=""
machine="crabploy-install-test"
cleanup() {
  for p in $pids; do kill "$p" 2>/dev/null || true; done
  if [ "${KEEP_VM:-0}" != 1 ] && command -v orb >/dev/null 2>&1; then
    orb delete -f "$machine" >/dev/null 2>&1 || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT INT TERM

ok() { pass=$((pass+1)); printf '  ok    %s\n' "$1"; }
bad() { failn=$((failn+1)); printf '  FAIL  %s\n' "$1"; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /'; }
check() { # check "description" command...
  local d="$1"; shift
  if out="$("$@" 2>&1)"; then ok "$d"; else bad "$d" "$out"; fi
}
has() { printf '%s' "$1" | grep -q -- "$2"; }
free_port() { python3 -I -c 'import socket; s=socket.socket(); s.bind(("0.0.0.0",0)); print(s.getsockname()[1])'; }
serve() { # serve DIR PORT
  ( cd "$1" && exec python3 -I -m http.server "$2" --bind 0.0.0.0 >/dev/null 2>&1 ) &
  pids="$pids $!"
}

case "$(uname -s)" in Darwin) os=darwin ;; *) os=linux ;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; *) arch=amd64 ;; esac
host_asset="crabploy-$os-$arch"
[ -f "$V1/$host_asset" ] || { echo "$V1/$host_asset is missing: build it on this machine first (scripts/release-build.sh)"; exit 2; }

echo "== 0. the shared download block is identical in both installers"
block() { sed -n '/^# --- downloading release assets/,/^}$/p' "$1"; }
if [ -n "$(block scripts/install/install-client.sh)" ] && [ "$(block scripts/install/install-client.sh)" = "$(block scripts/install/install-server.sh)" ]; then
  ok "fetch() is the same in install-client.sh and install-server.sh"
else bad "fetch() differs between the two installers"; fi

echo "== 1. client installer, public host (a local web server stands in for the release host)"
port="$(free_port)"; serve "$V1" "$port"; sleep 1
base="http://127.0.0.1:$port"
prefix="$work/bin"; home="$work/home"; mkdir -p "$home"
run_client() { HOME="$home" CRABPLOY_CONFIG_DIR="$home/cfg" CRABPLOY_BASE_URL="$base" sh scripts/install/install-client.sh "$@"; }

out="$(run_client --prefix "$prefix" 2>&1)"; rc=$?
[ $rc = 0 ] && has "$out" "Installed" && ok "fresh install" || bad "fresh install (exit $rc)" "$out"
ver="$("$prefix/crabploy" --version 2>&1)"
has "$ver" "aaaa11111111" && ok "--version carries the build commit ($ver)" || bad "--version has no commit: $ver"
out="$(run_client --prefix "$prefix" 2>&1)"
has "$out" "Already up to date" && ok "re-run is a no-op (idempotent)" || bad "re-run was not a no-op" "$out"
out="$(run_client --prefix "$prefix" --server https://deploy.example.test 2>&1)"; rc=$?
{ [ $rc != 0 ] && has "$out" "needs --code"; } && ok "--server without --code or --token fails with a hint" || bad "--server without --code or --token" "$out"
out="$(run_client --prefix "$prefix" --bogus 2>&1)"; rc=$?
{ [ $rc != 0 ] && has "$out" "unknown option"; } && ok "unknown option is refused" || bad "unknown option" "$out"

if [ -n "$V2" ]; then
  port2="$(free_port)"; serve "$V2" "$port2"; sleep 1
  out="$(HOME="$home" CRABPLOY_BASE_URL="http://127.0.0.1:$port2" sh scripts/install/install-client.sh --prefix "$prefix" 2>&1)"
  { has "$out" "Upgraded" && has "$out" "bbbb22222222"; } && ok "upgrade by re-run ($(printf '%s' "$out" | grep Upgraded))" || bad "upgrade by re-run" "$out"
fi

echo "== 2. client installer refuses a bad download"
bad_dir="$work/bad"; mkdir -p "$bad_dir"; cp "$V1"/* "$bad_dir"/
printf 'tampered' >> "$bad_dir/$host_asset"
portb="$(free_port)"; serve "$bad_dir" "$portb"; sleep 1
out="$(HOME="$home" CRABPLOY_BASE_URL="http://127.0.0.1:$portb" sh scripts/install/install-client.sh --prefix "$work/bin-bad" 2>&1)"; rc=$?
{ [ $rc != 0 ] && has "$out" "checksum mismatch" && [ ! -e "$work/bin-bad/crabploy" ]; } && ok "tampered binary: checksum mismatch, nothing installed" || bad "tampered binary was not refused" "$out"
rm -f "$bad_dir/$host_asset"
out="$(HOME="$home" CRABPLOY_BASE_URL="http://127.0.0.1:$portb" sh scripts/install/install-client.sh --prefix "$work/bin-bad" 2>&1)"; rc=$?
[ $rc != 0 ] && has "$out" "could not download" && ok "missing asset: clear error" || bad "missing asset" "$out"
out="$(HOME="$home" CRABPLOY_BASE_URL="http://127.0.0.1:1" sh scripts/install/install-client.sh --prefix "$work/bin-bad" 2>&1)"; rc=$?
[ $rc != 0 ] && has "$out" "private" && ok "unreachable host: error hints at the private-repository token" || bad "unreachable host" "$out"

echo "== 3. client installer, private repository (a mock GitHub API stands in for api.github.com)"
apiport="$(free_port)"; tok="test-token-$$"; : > "$work/api.log"
python3 -I scripts/test-support/mock_github_api.py "$V1" "$apiport" "$tok" "$work/api.log" & pids="$pids $!"
sleep 1
run_priv() { HOME="$home" CRABPLOY_REPO=o/r CRABPLOY_API_URL="http://127.0.0.1:$apiport" "$@"; }
out="$(run_priv env CRABPLOY_DOWNLOAD_TOKEN="$tok" sh scripts/install/install-client.sh --prefix "$work/bin-priv" 2>&1)"; rc=$?
[ $rc = 0 ] && [ -x "$work/bin-priv/crabploy" ] && ok "latest release downloaded through the API with the token" || bad "private latest install (exit $rc)" "$out"
out="$(run_priv env CRABPLOY_DOWNLOAD_TOKEN="$tok" sh scripts/install/install-client.sh --prefix "$work/bin-priv2" --version v1.2.3 2>&1)"; rc=$?
[ $rc = 0 ] && grep -q "releases/tags/v1.2.3" "$work/api.log" && ok "--version pins the release tag (asked the API for tags/v1.2.3)" || bad "private pinned install (exit $rc)" "$out"
out="$(run_priv env CRABPLOY_DOWNLOAD_TOKEN="wrong" sh scripts/install/install-client.sh --prefix "$work/bin-priv3" 2>&1)"; rc=$?
{ [ $rc != 0 ] && has "$out" "CRABPLOY_DOWNLOAD_TOKEN" && [ ! -e "$work/bin-priv3/crabploy" ]; } && ok "wrong token: refused with a hint" || bad "wrong token" "$out"
if has "$out$(cat "$work/api.log")" "$tok"; then bad "the token appeared in output or logs"; else ok "the token is never printed"; fi
if grep -q "download/.*auth=yes" "$work/api.log"; then bad "the token was sent to the download location"; else ok "the token is not sent on the redirected download"; fi

echo "== 4. client uninstall"
out="$(HOME="$home" CRABPLOY_CONFIG_DIR="$home/cfg" sh scripts/install/install-client.sh uninstall --prefix "$prefix" 2>&1)"
{ [ ! -e "$prefix/crabploy" ] && has "$out" "kept"; } && ok "uninstall removes the binary and keeps the config" || bad "uninstall" "$out"
mkdir -p "$home/cfg" && echo x > "$home/cfg/config.toml"
out="$(HOME="$home" CRABPLOY_CONFIG_DIR="$home/cfg" sh scripts/install/install-client.sh uninstall --purge --prefix "$prefix" 2>&1)"
[ ! -e "$home/cfg" ] && ok "uninstall --purge removes the config too" || bad "uninstall --purge" "$out"

if [ "${SKIP_VM:-0}" = 1 ]; then
  echo "== server installer checks skipped (SKIP_VM=1)"
else
  echo "== 5. server installer in a throwaway OrbStack Debian machine"
  command -v orb >/dev/null 2>&1 || { bad "orb is not installed: cannot run the server checks"; echo "passed $pass, failed $failn"; exit 1; }
  orb delete -f "$machine" >/dev/null 2>&1 || true
  if ! orb create debian:bookworm "$machine" >/dev/null 2>&1; then bad "could not create the Debian machine"; echo "passed $pass, failed $failn"; exit 1; fi
  vm() { orb -m "$machine" -u root "$@"; }
  # the machine reaches the Mac through host.orb.internal
  svport="$(free_port)"; serve "$V1" "$svport"; sleep 1
  vbase="http://host.orb.internal:$svport"
  vm sh -c "command -v curl >/dev/null || (apt-get update -qq && apt-get install -y -qq curl >/dev/null)" >/dev/null 2>&1
  check "the machine can reach the local release host" vm curl -fsS "$vbase/checksums.txt" -o /dev/null
  inst() { vm env CRABPLOY_BASE_URL="$vbase" sh /dev/stdin "$@" < scripts/install/install-server.sh; }

  out="$(vm env CRABPLOY_BASE_URL="$vbase" sh -c 'curl -fsSL "$CRABPLOY_BASE_URL/install-server.sh" | sh -s -- --host deploy.example.test' 2>&1)"; rc=$?
  { [ $rc != 0 ] && has "$out" "Docker is missing"; } && ok "no Docker: stops with the exact fix, installs nothing" || bad "no-Docker run (exit $rc)" "$out"
  out="$(inst --host auto 2>&1)"; rc=$?
  [ $rc != 0 ] && ok "--host auto on a private address is refused" || bad "--host auto on a private address" "$out"

  out="$(inst --host deploy.example.test --public-ip 203.0.113.10 --install-docker --no-tls-wait 2>&1)"; rc=$?
  if [ $rc = 0 ]; then ok "fresh install (Docker installed by --install-docker)"; else bad "fresh install (exit $rc)" "$out"; fi
  has "$out" "install-client.sh | sh -s -- --server https://deploy.example.test --code " && ok "prints the laptop line with the one-time setup code" || bad "no laptop line" "$out"
  check "daemon answers on its health endpoint" vm sh -c 'curl -fsS http://127.0.0.1:8787/v1/health'
  v="$(vm crabployd --version 2>&1)"
  has "$v" "aaaa11111111" && ok "installed daemon is stamped: $v" || bad "daemon version" "$v"
  check "systemd reports the service active" vm systemctl is-active crabployd

  out="$(inst --host deploy.example.test --no-tls-wait 2>&1)"; rc=$?
  { [ $rc = 0 ] && has "$out" "already installed" && has "$out" "key is kept"; } && ok "re-run is idempotent: same version, key and code kept" || bad "re-run (exit $rc)" "$out"

  if [ -n "$V2" ]; then
    sv2="$(free_port)"; serve "$V2" "$sv2"; sleep 1
    out="$(vm env CRABPLOY_BASE_URL="http://host.orb.internal:$sv2" sh /dev/stdin --no-tls-wait < scripts/install/install-server.sh 2>&1)"; rc=$?
    { [ $rc = 0 ] && has "$out" "upgraded" && has "$out" "bbbb22222222"; } && ok "upgrade by re-run: $(printf '%s' "$out" | grep upgraded | head -n1)" || bad "upgrade by re-run (exit $rc)" "$out"
    check "service is active after the upgrade" vm systemctl is-active crabployd
  fi

  out="$(inst uninstall 2>&1)"; rc=$?
  { [ $rc = 0 ] && ! vm test -e /usr/local/bin/crabployd && vm test -d /var/lib/crabploy; } && ok "uninstall removes the service and binary, keeps the data" || bad "uninstall (exit $rc)" "$out"
  out="$(inst uninstall --purge --yes 2>&1)"; rc=$?
  { [ $rc = 0 ] && ! vm test -d /var/lib/crabploy && ! vm test -d /etc/crabploy; } && ok "uninstall --purge removes data and config" || bad "uninstall --purge (exit $rc)" "$out"
  out="$(inst --host deploy.example.test --public-ip 203.0.113.10 --no-tls-wait 2>&1)"; rc=$?
  [ $rc = 0 ] && ok "reinstall after purge works" || bad "reinstall after purge (exit $rc)" "$out"
fi

echo
echo "passed $pass, failed $failn"
[ "$failn" = 0 ]
