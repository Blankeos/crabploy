#!/bin/bash
# The server installer's DNS check for your own domain: every outcome, with stand-in resolvers and a
# stand-in for the machine's addresses (no real DNS is used). The check's code is cut out of
# scripts/install/install-server.sh and run under dash (what /bin/sh is on Debian and Ubuntu), by
# default on this machine and, with IN_DOCKER=1, inside a throwaway Debian container.
#
#   scripts/test-install-dns.sh                 on this machine
#   IN_DOCKER=1 scripts/test-install-dns.sh     inside debian:bookworm-slim (needs Docker)
# shellcheck disable=SC2015
set -u
cd "$(dirname "$0")/.." || exit 2
ROOT="$PWD"

if [ "${IN_DOCKER:-0}" = 1 ] && [ -z "${INSIDE:-}" ]; then
  exec docker run --rm -e INSIDE=1 -v "$ROOT/scripts:/r/scripts:ro" debian:bookworm-slim sh -c \
    'apt-get update -qq >/dev/null 2>&1; apt-get install -y -qq bash >/dev/null 2>&1; ls -l /bin/sh | sed "s/.*-> /sh is: /"; bash /r/scripts/test-install-dns.sh'
fi

SH="${DNS_TEST_SH:-$(command -v dash || command -v sh)}"
work="$(mktemp -d "${TMPDIR:-/tmp}/crabploy-dns-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT INT TERM
pass=0 failn=0
ok() { pass=$((pass+1)); printf '  ok    %s\n' "$1"; }
bad() { failn=$((failn+1)); printf '  FAIL  %s\n' "$1"; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /'; }
has() { printf '%s' "$1" | grep -qF -- "$2"; }

block="$work/block.sh"
sed -n '/^# --- the DNS check for your own domain/,/^# --- downloading release assets/p' "$ROOT/scripts/install/install-server.sh" | sed '$d' > "$block"
[ -s "$block" ] && ok "cut the DNS check out of the installer ($(wc -l < "$block" | tr -d ' ') lines)" || { bad "could not find the DNS check block in the installer"; exit 1; }

# the stand-in resolvers: dig reads its answers from $CASE_DIR/a and $CASE_DIR/aaaa; getent and host the same
mkshims() { # mkshims DIR WHICH   (WHICH: dig | getent | host)
  mkdir -p "$1"
  case "$2" in
    dig) cat > "$1/dig" <<'SHIM'
#!/bin/sh
# dig +short +time=3 +tries=1 TYPE NAME
case "$4" in A) f=a ;; AAAA) f=aaaa ;; *) exit 0 ;; esac
[ -s "$CASE_DIR/$f" ] && tr ' ' '\n' < "$CASE_DIR/$f"
echo "cname.example." # dig +short prints CNAME targets too; the check must skip them
exit 0
SHIM
    ;;
    getent) cat > "$1/getent" <<'SHIM'
#!/bin/sh
# getent ahostsv4|ahostsv6 NAME
case "$1" in ahostsv4) f=a ;; ahostsv6) f=aaaa ;; *) exit 2 ;; esac
[ -s "$CASE_DIR/$f" ] || exit 2
for x in $(cat "$CASE_DIR/$f"); do echo "$x STREAM $2"; done
SHIM
    ;;
    host) cat > "$1/host" <<'SHIM'
#!/bin/sh
# host -W 3 -t TYPE NAME
t="$4"; case "$t" in A) f=a; w="has address" ;; AAAA) f=aaaa; w="has IPv6 address" ;; *) exit 0 ;; esac
[ -s "$CASE_DIR/$f" ] || { echo "Host $5 not found: 3(NXDOMAIN)"; exit 1; }
for x in $(cat "$CASE_DIR/$f"); do echo "$5 $w $x"; done
SHIM
    ;;
  esac
  chmod +x "$1"/*
}
mkshims "$work/bin-dig" dig
mkshims "$work/bin-getent" getent
mkshims "$work/bin-host" host

n=0
# run NAME RESOLVER A AAAA ANSWERS... -- with WIZ, IP_VAL, LOCAL_IPS, SKIP_DNS taken from the environment
run() {
  n=$((n+1)); local name="$1" resolver="$2" a="$3" aaaa="$4"; shift 4
  local d="$work/case$n"; mkdir -p "$d"
  cp "$block" "$d/block.sh"
  [ -z "$a" ] && : > "$d/a" || printf '%s\n' "$a" > "$d/a"
  [ -z "$aaaa" ] && : > "$d/aaaa" || printf '%s\n' "$aaaa" > "$d/aaaa"
  : > "$d/answers"; for x in "$@"; do printf '%s\n' "$x" >> "$d/answers"; done
  # a PATH with only the basics plus the chosen stand-in resolver, so the real resolvers never answer
  local p="$work/path$n"; mkdir -p "$p"
  for t in sh dash awk gawk mawk sed tr sort grep cat printf head cut wc env timeout; do
    tp="$(command -v "$t" 2>/dev/null || true)"; [ -n "$tp" ] && [ -x "$tp" ] && ln -sf "$tp" "$p/$t" 2>/dev/null
  done
  cp "$work/bin-$resolver"/* "$p/"
  text="$(env -i PATH="$p" ROOT="$ROOT" CASE_DIR="$d" WIZ="${WIZ:-1}" IP_VAL="${IP_VAL-203.0.113.10}" LOCAL_IPS="${LOCAL_IPS:-}" SKIP_DNS="${SKIP_DNS:-0}" HOST_NAME="${HOST_NAME:-deploy.example.com}" "$SH" "$ROOT/scripts/test-support/dns-case.sh" 2>&1)"; rc=$?
  [ -z "${OUT:-}" ] || { mkdir -p "$OUT"; printf '%s\n' "$text" > "$OUT/$(printf '%02d' "$n")-$name.txt"; }
}

echo "== Cloudflare ranges"
for t in "104.16.0.0 y" "104.23.255.255 y" "104.24.0.0 n" "172.64.0.1 y" "172.71.255.255 y" "172.72.0.0 n" "162.159.255.1 y" "162.160.0.0 n" "131.0.72.5 y" "131.0.76.0 n" "173.245.48.9 y" "188.114.97.3 y" "198.41.200.1 y" "203.0.113.10 n" "1.1.1.1 n"; do
  ip="${t% *}" want="${t#* }"
  got="$(printf '%s' "$ip" | "$SH" -c ". '$block'; is_cloudflare_ip \"\$(cat)\" && echo y || echo n")"
  [ "$got" = "$want" ] && ok "$ip is $([ "$want" = y ] && echo '' || echo 'not ')a Cloudflare address" || bad "$ip: expected $want, got $got"
done

echo "== the wizard (questions are asked)"
WIZ=1; IP_VAL=203.0.113.10; LOCAL_IPS="203.0.113.10"; SKIP_DNS=0; HOST_NAME=deploy.example.com
run points-here dig "203.0.113.10" ""
{ [ $rc = 0 ] && has "$text" "ok: deploy.example.com points to this server" && ! has "$text" "Check again" && has "$text" "RESULT host=deploy.example.com auto_host=0"; } && ok "DNS ready: a ✓ line and no question" || bad "DNS ready (exit $rc)" "$text"

run wrong-then-fixed dig "198.51.100.7" "" "" fix
{ [ $rc = 0 ] && has "$text" "warn: deploy.example.com doesn't point to this server yet (it resolves to 198.51.100.7)" && has "$text" "A  deploy.example.com  ->  203.0.113.10" && has "$text" "Checking again" && has "$text" "ok: deploy.example.com points to this server"; } && ok "wrong address: shows the record to add, Enter checks again, then it passes" || bad "wrong then fixed (exit $rc)" "$text"

run wrong-continue dig "198.51.100.7" "" c
{ [ $rc = 0 ] && has "$text" "Continuing. HTTPS is issued automatically" && has "$text" "RESULT host=deploy.example.com auto_host=0"; } && ok "wrong address, c: continues with the domain and says HTTPS follows" || bad "wrong, continue (exit $rc)" "$text"

run wrong-free dig "198.51.100.7" "" f
{ [ $rc = 0 ] && has "$text" "RESULT host=auto auto_host=1"; } && ok "wrong address, f: switches to the free generated address" || bad "wrong, free address (exit $rc)" "$text"

run no-record dig "" "" c
{ [ $rc = 0 ] && has "$text" "doesn't point to this server yet (it doesn't resolve)" && has "$text" "A  deploy.example.com  ->  203.0.113.10"; } && ok "no record at all: says it doesn't resolve and what to add" || bad "no record (exit $rc)" "$text"

run cloudflare dig "104.16.5.5 104.16.6.6" "" c
{ [ $rc = 0 ] && has "$text" "resolves to Cloudflare (104.16.5.5 104.16.6.6), so its proxy is on. Turn the proxy off (grey cloud)" && ! has "$text" "Add this record"; } && ok "Cloudflare proxy: warns to turn it off, does not block" || bad "cloudflare (exit $rc)" "$text"

run bad-keys-then-c dig "198.51.100.7" "" x "" c
{ [ $rc = 0 ] && has "$text" "bad: press Enter, c or f" && has "$text" "Checking again" && has "$text" "Continuing."; } && ok "an unknown key is refused politely; Enter re-checks; c continues" || bad "bad keys (exit $rc)" "$text"

IP_VAL=""; LOCAL_IPS=""
run f-without-ip dig "198.51.100.7" "" f c
{ [ $rc = 0 ] && has "$text" "no free generated address is available here" && ! has "$text" "or f for a free generated address" && has "$text" "RESULT host=deploy.example.com auto_host=0" && has "$text" "A  deploy.example.com  ->  the IP address of this server"; } && ok "no public IPv4 found: f is not offered, and refused if typed" || bad "f without a public IP (exit $rc)" "$text"
IP_VAL=203.0.113.10; LOCAL_IPS="203.0.113.10"

LOCAL_IPS="10.0.0.5"; IP_VAL=203.0.113.10
run behind-nat dig "10.0.0.5" ""
{ [ $rc = 0 ] && has "$text" "points to this server"; } && ok "an address that belongs to this machine counts as pointing here" || bad "local address (exit $rc)" "$text"
LOCAL_IPS="203.0.113.10"

run aaaa-elsewhere dig "203.0.113.10" "2001:db8::99"
{ [ $rc = 0 ] && has "$text" "points to this server" && has "$text" "also has an IPv6 (AAAA) record (2001:db8::99) that is not this server"; } && ok "A is right but a stray AAAA record: still passes, with a note" || bad "aaaa elsewhere (exit $rc)" "$text"

echo "== the resolver fallbacks"
run via-getent getent "203.0.113.10" ""
{ [ $rc = 0 ] && has "$text" "points to this server"; } && ok "no dig or host: getent is used" || bad "getent fallback (exit $rc)" "$text"
run via-host host "203.0.113.10" ""
{ [ $rc = 0 ] && has "$text" "points to this server"; } && ok "no dig: host is used" || bad "host fallback (exit $rc)" "$text"
run via-getent-wrong getent "198.51.100.7" "" c
{ [ $rc = 0 ] && has "$text" "it resolves to 198.51.100.7"; } && ok "getent also reports a wrong address" || bad "getent wrong (exit $rc)" "$text"

echo "== never asks: flags, --yes, no terminal"
WIZ=0
run noninteractive-wrong dig "198.51.100.7" ""
{ [ $rc = 0 ] && has "$text" "warn: deploy.example.com doesn't point to this server yet" && has "$text" "A  deploy.example.com  ->  203.0.113.10" && ! has "$text" "Check again" && ! has "$text" "CANCELLED" && has "$text" "RESULT host=deploy.example.com auto_host=0"; } && ok "without a terminal: a warning with the record to add, no question, the install goes on" || bad "non-interactive wrong (exit $rc)" "$text"
run noninteractive-ok dig "203.0.113.10" ""
{ [ $rc = 0 ] && has "$text" "points to this server" && ! has "$text" "CANCELLED"; } && ok "without a terminal: a correct record just passes" || bad "non-interactive ok (exit $rc)" "$text"
SKIP_DNS=1
run skipped dig "198.51.100.7" ""
{ [ $rc = 0 ] && has "$text" "not checking DNS for deploy.example.com (--skip-dns-check)" && ! has "$text" "doesn't point"; } && ok "--skip-dns-check: nothing is looked up" || bad "skip (exit $rc)" "$text"
SKIP_DNS=0
WIZ=1

echo "== the real installer"
installer="$ROOT/scripts/install/install-server.sh"
out="$("$SH" "$installer" --help 2>&1)"
{ has "$out" "--skip-dns-check" && has "$out" "CRABPLOY_SKIP_DNS_CHECK"; } && ok "--help lists --skip-dns-check and CRABPLOY_SKIP_DNS_CHECK" || bad "--help" "$out"
out="$("$SH" "$installer" --bogus 2>&1)"; { has "$out" "unknown option: --bogus"; } && ok "an unknown option is still refused" || bad "unknown option" "$out"
"$SH" -n "$installer" && ok "the installer parses under $(basename "$SH")" || bad "the installer does not parse"
command -v shellcheck >/dev/null 2>&1 && { shellcheck -s sh "$installer" >/dev/null 2>&1 && ok "shellcheck is clean" || bad "shellcheck found problems" "$(shellcheck -s sh "$installer" | head -20)"; }

echo
echo "passed $pass, failed $failn"
[ "$failn" = 0 ]
