#!/bin/bash
# The server installer's wizard, end to end (ADR 0018, task Z2): typed answers in a real terminal
# (a pty, driven by `expect`) inside a throwaway OrbStack Debian machine, plus the paths that must
# never ask anything (flags, --yes, no terminal). The machine is deleted at the end.
#
#   scripts/test-install-wizard.sh DIST [TRANSCRIPT_DIR]
#
# DIST is a scripts/release-build.sh output (it needs crabployd-<musl target>.tar.gz and its
# .sha256 for this machine's Docker architecture). TRANSCRIPT_DIR keeps the colour-stripped
# transcript of every scenario. Needs: orb, expect, python3.
# shellcheck disable=SC2015,SC2010,SC2086,SC2016
set -u
cd "$(dirname "$0")/.." || exit 2
DIST="${1:?usage: test-install-wizard.sh DIST [TRANSCRIPT_DIR]}"
DIST="$(cd "$DIST" && pwd)"
OUT="${2:-}"
[ -z "$OUT" ] || { mkdir -p "$OUT"; OUT="$(cd "$OUT" && pwd)"; }

work="$(mktemp -d "${TMPDIR:-/tmp}/crabploy-wizard-test.XXXXXX")"
machine="crabploy-wizard-test"
pass=0 failn=0
pid=""
cleanup() {
  [ -z "$pid" ] || kill "$pid" 2>/dev/null || true
  if [ "${KEEP_VM:-0}" != 1 ] && command -v orb >/dev/null 2>&1; then orb delete -f "$machine" >/dev/null 2>&1 || true; fi
  rm -rf "$work"
}
trap cleanup EXIT INT TERM

ok() { pass=$((pass+1)); printf '  ok    %s\n' "$1"; }
bad() { failn=$((failn+1)); printf '  FAIL  %s\n' "$1"; [ -z "${2:-}" ] || printf '%s\n' "$2" | tail -n 25 | sed 's/^/        /'; }
has() { printf '%s' "$1" | grep -qF -- "$2"; }
strip() { sed 's/\x1b\[[0-9;?]*[A-Za-z]//g; s/\x1b\][^\x07]*\x07//g; s/\x1b\\//g' "$1" | tr -d '\r'; }

for t in orb expect python3; do command -v "$t" >/dev/null 2>&1 || { echo "$t is needed"; exit 2; }; done
asset="$(ls "$DIST" | grep '^crabployd-.*-linux-musl\.tar\.gz$' | head -n1)"
[ -n "$asset" ] && [ -f "$DIST/$asset.sha256" ] || { echo "$DIST has no crabployd Linux archive: run scripts/release-build.sh first"; exit 2; }

# the local release host: the archive, its checksum and the installer under test
mkdir -p "$work/site"
cp "$DIST/$asset" "$DIST/$asset.sha256" "$work/site/"
cp scripts/install/install-server.sh "$work/site/"
client="$(ls "$DIST" | grep '^crabploy-.*-linux-musl\.tar\.gz$' | head -n1)"
[ -z "$client" ] || cp "$DIST/$client" "$work/site/"
port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("0.0.0.0",0)); print(s.getsockname()[1])')"
( cd "$work/site" && exec python3 -I -m http.server "$port" --bind 0.0.0.0 >/dev/null 2>&1 ) &
pid=$!
base="http://host.orb.internal:$port"

orb delete -f "$machine" >/dev/null 2>&1 || true
orb create debian:bookworm "$machine" >/dev/null 2>&1 || { echo "could not create the Debian machine"; exit 1; }
vm() { orb -m "$machine" -u root "$@"; }
vm sh -c 'command -v curl >/dev/null || (apt-get update -qq && apt-get install -y -qq curl >/dev/null 2>&1)' >/dev/null 2>&1
vm curl -fsS "$base/install-server.sh" -o /dev/null && ok "the machine reaches the local release host" || { bad "the machine cannot reach the local release host"; exit 1; }

n=0
# wiz NAME "INSTALLER ARGS" ANSWER...   (sets $text and $rc)
wiz() {
  n=$((n+1)); local name="$1" args="$2"; shift 2
  expect -f scripts/test-support/wizard.exp "$machine" "$base" "$work/$n.log" "$args" -- "$@" >/dev/null 2>&1; rc=$?
  text="$(strip "$work/$n.log" | grep -v '^spawn ')"
  [ -z "$OUT" ] || printf '%s\n' "$text" > "$OUT/$(printf '%02d' "$n")-$name.txt"
}
# plain NAME ARGS...: no terminal at all (stdin is closed), like an agent or CI
plain() {
  n=$((n+1)); local name="$1"; shift
  text="$(vm env CRABPLOY_BASE_URL="$base" sh -c 'curl -fsSL "$CRABPLOY_BASE_URL/install-server.sh" | sh -s -- "$@"' sh "$@" </dev/null 2>&1)"; rc=$?
  [ -z "$OUT" ] || printf '%s\n' "$text" > "$OUT/$(printf '%02d' "$n")-$name.txt"
}
IP="--public-ip 203.0.113.10 --no-tls-wait"

echo "== no terminal, no flags: nothing is asked, the error says what to do"
plain no-terminal $IP
{ [ $rc != 0 ] && has "$text" "no host was given" && has "$text" "--host" && ! has "$text" "Choose"; } && ok "no terminal and no --host: fails with the fix, asks nothing" || bad "no terminal and no --host (exit $rc)" "$text"

echo "== wizard: Docker is missing and the answer is no"
wiz docker-declined "$IP" n
{ [ $rc != 0 ] && has "$text" "Install Docker now" && has "$text" "Docker is missing or not running"; } && ok "declining Docker stops with the exact fix, installs nothing" || bad "declined Docker (exit $rc)" "$text"
vm test ! -e /etc/crabploy/server.toml && ok "nothing was written" || bad "files were written after a declined Docker"

echo "== wizard: free generated address, admin account created here with a typed password, no backup hint"
PW="correct-horse-42"
# a too-short password, then two that do not match, then the same one twice
wiz generated-own-password "$IP" y 1 Carlo@Example.test short "$PW" wrong-horse-42 "$PW" "$PW" n y
{ [ $rc = 0 ] && has "$text" "Where will your server live?" && has "$text" "Create your admin account" && has "$text" "Ready to install"; } && ok "the wizard asked its questions in order and finished" || bad "generated + own password (exit $rc)" "$text"
has "$text" "at least 10 characters" && has "$text" "do not match" && ok "a short password and a mismatch are refused, then accepted" || bad "password checks" "$text"
has "$text" "created the admin account carlo@example.test (the Owner)" && ok "the account was created on the server as the Owner, its email in lowercase" || bad "no admin account created" "$text"
{ ! has "$text" "$PW" && ! has "$text" "wrong-horse-42" && ! has "$text" "): short"; } && ok "no typed password ever appears in the terminal" || bad "a password was echoed" "$text"
has "$text" "deploy.203-0-113-10.sslip.io" && ok "the address was generated from the public IP" || bad "no generated address" "$text"
{ has "$text" "1. Install the CLI:     curl -fsSL $base/crabploy-installer.sh | sh" && has "$text" "2. In a new terminal:   crabploy login https://deploy.203-0-113-10.sslip.io" && ! has "$text" "--code"; } && ok "the last screen has the two plain laptop steps, no code" || bad "laptop steps" "$text"
! has "$text" "backup init" && ok "no backup hint when it was declined" || bad "backup hint shown after declining" "$text"
vm sh -c 'curl -fsS http://127.0.0.1:8787/v1/health >/dev/null' && ok "the daemon answers" || bad "the daemon does not answer"
vm systemctl is-active crabployd >/dev/null && ok "systemd reports the service active" || bad "service not active"
[ "$(vm stat -c %U /var/lib/crabploy)" = crabploy ] && ok "the data folder belongs to the service user" || bad "wrong owner for /var/lib/crabploy"
if [ -n "$client" ]; then
  vm sh -c "mkdir -p /tmp/cb && cd /tmp/cb && curl -fsS $base/$client | tar -xz && install -m 0755 \$(find . -name crabploy -type f | head -n1) /usr/local/bin/crabploy" >/dev/null 2>&1
  who="$(printf '%s\n' "$PW" | vm sh -c 'HOME=/tmp/h1 crabploy login http://127.0.0.1:8787 --email carlo@example.test --password-stdin >/dev/null 2>&1 && HOME=/tmp/h1 crabploy whoami' 2>&1)"
  has "$who" "carlo@example.test" && has "$who" "owner" && ok "the laptop login works with the typed email and password (Owner)" || bad "login with the typed password failed" "$who"
fi
out="$(printf 'another-pass-99\n' | vm runuser -u crabploy -- crabployd create-owner --email zed@example.test --config /etc/crabploy/server.toml 2>&1)"; rc2=$?
{ [ $rc2 != 0 ] && has "$out" "already has an Owner (carlo@example.test)"; } && ok "create-owner refuses a second Owner" || bad "create-owner made a second Owner (exit $rc2)" "$out"

echo "== wizard: running it again offers the upgrade and keeps the key"
wiz rerun-upgrade "$IP" y
{ [ $rc = 0 ] && has "$text" "already installed here" && has "$text" "is already installed" && ! has "$text" "--code" && ! has "$text" "Ready to install" && ! has "$text" "Create your admin account"; } && ok "re-run: upgrade offered, same version, no new key, the account step is skipped" || bad "re-run upgrade (exit $rc)" "$text"
wiz rerun-no "$IP" n
{ [ $rc = 0 ] && has "$text" "Nothing changed"; } && ok "re-run, answering no: nothing changes" || bad "re-run, no (exit $rc)" "$text"

echo "== wizard: my own domain, a generated password shown once, backup hint"
plain purge uninstall --purge --yes
{ [ $rc = 0 ] && vm test ! -d /etc/crabploy; } && ok "purged for the next scenario" || bad "purge (exit $rc)" "$text"
wiz domain-generated-password "$IP" 2 deploy.example.test me@example.test c bob@example.test "" y y
{ [ $rc = 0 ] && has "$text" "https://deploy.example.test (your domain)" && has "$text" "created the admin account bob@example.test (the Owner)" && has "$text" "email     bob@example.test" && has "$text" "password  " && has "$text" "Save this password now"; } && ok "own domain; Enter at the password question generates one, shown once" || bad "domain + generated password (exit $rc)" "$text"
has "$text" "Point an A record for your domain at this server (203.0.113.10) first" && has "$text" "doesn't point to this server yet" && ok "the domain step says to point DNS first, and the check says it does not yet (the test domain does not resolve)" || bad "no DNS note or check" "$text"
has "$text" "crabploy backup init" && ok "the backup hint is on the last screen" || bad "no backup hint" "$text"
vm grep -q '^host = "deploy.example.test"' /etc/crabploy/server.toml && vm grep -q 'me@example.test' /etc/crabploy/server.toml && ok "the config has the domain and the email" || bad "config is missing the domain or email"
if [ -n "$client" ]; then
  pw="$(printf '%s\n' "$text" | sed -n 's/^  password  //p' | head -n1)"
  vm sh -c "mkdir -p /tmp/cb && cd /tmp/cb && curl -fsS $base/$client | tar -xz && install -m 0755 \$(find . -name crabploy -type f | head -n1) /usr/local/bin/crabploy" >/dev/null 2>&1
  who="$(printf '%s' "$pw" | vm sh -c 'HOME=/tmp/h2 crabploy login http://127.0.0.1:8787 --email bob@example.test --password-stdin >/dev/null 2>&1 && HOME=/tmp/h2 crabploy whoami' 2>&1)"
  has "$who" "bob@example.test" && has "$who" "owner" && ok "the admin created by the wizard can log in with the shown password" || bad "login with the shown password failed" "$who"
fi

echo "== wizard: wrong answers are caught and cancelling installs nothing"
plain purge2 uninstall --purge --yes
wiz bad-answers "$IP" 9 2 nope deploy.example.test "" c no-email ana@example.test "" n n
{ [ $rc = 0 ] && has "$text" "type a number from 1 to 2" && has "$text" "'nope' does not look like a domain name" && has "$text" "that is not an email address"; } && ok "a bad menu number and a bad domain are refused with a plain message, then accepted" || bad "bad answers (exit $rc)" "$text"
plain purge3 uninstall --purge --yes
wiz declined-at-the-end "$IP" 1 ana@example.test "" n n
{ [ $rc = 0 ] && has "$text" "Nothing was installed" && vm test ! -e /etc/crabploy/server.toml; } && ok "answering no at the summary installs nothing" || bad "declined at the summary (exit $rc)" "$text"
wiz ctrl-d "$IP" 1 EOF
{ [ $rc != 0 ] && has "$text" "cancelled" && vm test ! -e /etc/crabploy/server.toml; } && ok "Ctrl-D cancels and installs nothing" || bad "Ctrl-D (exit $rc)" "$text"

echo "== never asks: flags, --yes, no terminal"
wiz flags-in-a-terminal "$IP --host deploy.example.test"
{ [ $rc = 0 ] && ! has "$text" "Choose" && ! has "$text" "Install now?" && has "$text" "crabploy login https://deploy.example.test --code " && has "$text" "No admin account was made"; } && ok "with --host in a real terminal it asks nothing; without --admin it falls back to a one-time code" || bad "--host in a terminal (exit $rc)" "$text"
plain purge4 uninstall --purge --yes
wiz yes-no-host "$IP --yes"
{ [ $rc != 0 ] && has "$text" "no host was given" && ! has "$text" "Choose"; } && ok "--yes without a host in a terminal: fails, asks nothing" || bad "--yes without host (exit $rc)" "$text"
plain flags-no-terminal --host deploy.example.test --admin carol@example.test $IP
{ [ $rc = 0 ] && ! has "$text" "Choose"; } && ok "flags with no terminal: installs, asks nothing (re-run keeps the server)" || bad "flags no terminal (exit $rc)" "$text"
plain purge5 uninstall --purge --yes
plain flags-admin --host deploy.example.test --admin carol@example.test $IP
{ [ $rc = 0 ] && has "$text" "email     carol@example.test" && has "$text" "password  in /root/crabploy-admin-password"; } && ok "--admin EMAIL creates the admin without any question" || bad "--admin (exit $rc)" "$text"
pw="$(vm cat /root/crabploy-admin-password 2>/dev/null)"
{ [ -n "$pw" ] && [ "$(vm stat -c %a /root/crabploy-admin-password)" = 600 ] && ! has "$text" "$pw"; } && ok "with no terminal the generated password goes to a root-only file, not into the (logged) output" || bad "generated password not kept out of the output" "$text"
vm rm -f /root/crabploy-admin-password
plain purge6 uninstall --purge --yes
vm sh -c 'printf "%s\n" file-pass-1234 > /tmp/pw && chmod 600 /tmp/pw'
plain flags-admin-file --host deploy.example.test --admin dave@example.test --admin-password-file /tmp/pw $IP
{ [ $rc = 0 ] && has "$text" "email     dave@example.test" && ! has "$text" "password  " && ! has "$text" "file-pass-1234" && ! has "$text" "--code"; } && ok "--admin with --admin-password-file: the account is made with that password, nothing printed" || bad "--admin-password-file (exit $rc)" "$text"
plain purge7 uninstall --purge --yes
n=$((n+1))
text="$(vm env CRABPLOY_BASE_URL="$base" sh -c 'curl -fsSL "$CRABPLOY_BASE_URL/install-server.sh" -o /tmp/inst.sh && printf "%s\n" stdin-pass-5678 | sh /tmp/inst.sh --host deploy.example.test --admin erin@example.test --admin-password-stdin --public-ip 203.0.113.10 --no-tls-wait' 2>&1)"; rc=$?
[ -z "$OUT" ] || printf '%s\n' "$text" > "$OUT/$(printf '%02d' "$n")-flags-admin-stdin.txt"
{ [ $rc = 0 ] && has "$text" "email     erin@example.test" && ! has "$text" "stdin-pass-5678"; } && ok "--admin-password-stdin (script run from a file) creates the account, password never printed" || bad "--admin-password-stdin (exit $rc)" "$text"
plain short-pw --host deploy.example.test --admin frank@example.test --admin-password-file /dev/null $IP
{ [ $rc != 0 ] && has "$text" "empty"; } && ok "an empty password file is refused" || bad "empty password file (exit $rc)" "$text"
plain bad-admin --host deploy.example.test --admin 'carol' $IP
{ [ $rc != 0 ] && has "$text" "is not an email address"; } && ok "an --admin that is not an email is refused" || bad "invalid --admin (exit $rc)" "$text"
plain help --help
{ [ $rc = 0 ] && has "$text" "--non-interactive" && has "$text" "--admin EMAIL"; } && ok "--help lists the options" || bad "--help (exit $rc)" "$text"

echo
echo "passed $pass, failed $failn"
[ "$failn" = 0 ]
