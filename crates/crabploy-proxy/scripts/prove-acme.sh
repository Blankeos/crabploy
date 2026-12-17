#!/usr/bin/env bash
# ADR 0012 proof 1: real ACME order against Pebble (Let's Encrypt's test CA), served
# over TLS, then renewed WITHOUT restarting the proxy. Needs: docker, curl, python3, cargo.
# Pebble validates HTTP-01 by connecting to <host>:5002, so the proxy's HTTP listener
# is on :5002 here (it is :80 in production) and a.test/b.test resolve to the host
# inside the Pebble container via --add-host.
set -euo pipefail
cd "$(dirname "$0")/.."
WORK=$(mktemp -d "${TMPDIR:-/tmp}/crabploy-acme.XXXXXX")
PEBBLE=crabploy-pebble
cleanup() { kill ${PROXY_PID:-} ${A_PID:-} ${B_PID:-} 2>/dev/null || true; docker rm -f "$PEBBLE" >/dev/null 2>&1 || true; }
trap cleanup EXIT

# Pebble's own test certs (public, test-only) come out of its image.
rm -rf pebble/certs; docker rm -f pebble-tmp >/dev/null 2>&1 || true
docker create --name pebble-tmp ghcr.io/letsencrypt/pebble:latest >/dev/null
docker cp pebble-tmp:/test/certs pebble/certs; docker rm pebble-tmp >/dev/null

docker rm -f "$PEBBLE" >/dev/null 2>&1 || true
docker run -d --name "$PEBBLE" -p 14000:14000 -p 15000:15000 \
  --add-host a.test:host-gateway --add-host b.test:host-gateway --add-host blocked.test:host-gateway \
  -e PEBBLE_VA_NOSLEEP=1 \
  -v "$PWD/pebble/pebble-config.json:/test/config/pebble-config.json:ro" \
  -v "$PWD/pebble/certs:/test/certs:ro" \
  ghcr.io/letsencrypt/pebble:latest -config /test/config/pebble-config.json >/dev/null
for i in $(seq 1 30); do curl -sk https://localhost:14000/dir >/dev/null && break; sleep 1; done

cargo build --release --quiet --example demo
TARGET_DIR=$(cargo metadata --format-version 1 --no-deps 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
python3 scripts/backend.py A 9101 & A_PID=$!
python3 scripts/backend.py B 9102 & B_PID=$!
"$TARGET_DIR/release/examples/demo" --http 0.0.0.0:5002 --https 127.0.0.1:5443 --admin 127.0.0.1:9900 \
  --acme-directory https://localhost:14000/dir --acme-root pebble/certs/pebble.minica.pem \
  --acme-email spike@example.com --state "$WORK/state" 2> "$WORK/proxy.log" & PROXY_PID=$!
sleep 1
put() { curl -s -X PUT "http://127.0.0.1:9900/routes/$1" -d "{\"target\":\"127.0.0.1:$2\"}"; echo; }
put a.test 9101; put b.test 9102

serial() { echo | openssl s_client -connect 127.0.0.1:5443 -servername "$1" 2>/dev/null | openssl x509 -noout -serial -enddate 2>/dev/null | tr '\n' ' '; }
echo "waiting for the first certificates (HTTP-01 through Pebble)..."
for i in $(seq 1 60); do [ -n "$(serial a.test)" ] && [ -n "$(serial b.test)" ] && break; sleep 1; done

curl -sk https://localhost:15000/roots/0 > "$WORK/root.pem"
curl_tls() { curl -s --max-time 5 --cacert "$WORK/root.pem" --resolve "$1:5443:127.0.0.1" "https://$1:5443/"; }
echo "PROOF 1a  a.test over verified TLS -> $(curl_tls a.test)   b.test -> $(curl_tls b.test)"
echo "          a.test cert: $(serial a.test)"
S1=$(serial a.test | sed 's/ notAfter.*//')

echo "PROOF 1b  unknown name gets no certificate: $(serial evil.test | wc -c | tr -d ' ') bytes of cert info (0 = refused)"
echo "PROOF 1c  HTTP redirects once a cert exists: $(curl -s -o /dev/null -w '%{http_code} -> %{redirect_url}' -H 'Host: a.test' http://127.0.0.1:5002/x)"

echo "PROOF 1d  renewal without restart: polling a.test every 2s while a request loop runs (certs live 90s, renew at 1/3 left)..."
OK=0; FAIL=0; CHANGED=""
START=$(date +%s)
while [ $(( $(date +%s) - START )) -lt 120 ]; do
  if [ "$(curl_tls a.test)" = "A" ]; then OK=$((OK+1)); else FAIL=$((FAIL+1)); fi
  S2=$(serial a.test | sed 's/ notAfter.*//')
  if [ -n "$S2" ] && [ "$S2" != "$S1" ]; then CHANGED="$S2"; break; fi
  sleep 1
done
echo "          requests during the wait: ok=$OK failed=$FAIL"
echo "          serial before: $S1"
echo "          serial after : ${CHANGED:-<unchanged>}"
kill -0 "$PROXY_PID" 2>/dev/null && echo "          proxy PID $PROXY_PID is the same process (no restart)"
echo "IDLE RAM (full proxy: HTTP+HTTPS+ACME+2 certs, after the loop, macOS RSS): $(ps -o rss= -p "$PROXY_PID" | tr -d " ") KB; binary $(stat -f %z "$TARGET_DIR/release/examples/demo" 2>/dev/null || stat -c %s "$TARGET_DIR/release/examples/demo") bytes"

# PROOF 1e: a restart reuses the saved ACME account and the saved certificates (no new account,
# the same certificates are served right away, no new order is needed for hosts that are fresh).
ACC_BEFORE=$(md5 -q "$WORK/state/acme-account.json" 2>/dev/null || md5sum "$WORK/state/acme-account.json" | cut -d" " -f1)
SERIAL_BEFORE=$(serial a.test | sed 's/ notAfter.*//' || true)
kill "$PROXY_PID"; wait "$PROXY_PID" 2>/dev/null || true
"$TARGET_DIR/release/examples/demo" --http 0.0.0.0:5002 --https 127.0.0.1:5443 --admin 127.0.0.1:9900 \
  --acme-directory https://localhost:14000/dir --acme-root pebble/certs/pebble.minica.pem \
  --acme-email spike@example.com --state "$WORK/state" 2> "$WORK/proxy2.log" & PROXY_PID=$!
sleep 1; put a.test 9101 >/dev/null; put b.test 9102 >/dev/null
SERIAL_AFTER=""
for i in $(seq 1 20); do SERIAL_AFTER=$(serial a.test | sed 's/ notAfter.*//' || true); [ -n "$SERIAL_AFTER" ] && break; sleep 0.5; done
ACC_AFTER=$(md5 -q "$WORK/state/acme-account.json" 2>/dev/null || md5sum "$WORK/state/acme-account.json" | cut -d" " -f1)
echo "PROOF 1e  restart: account file unchanged: $([ "$ACC_BEFORE" = "$ACC_AFTER" ] && echo yes || echo NO); served cert right after restart: ${SERIAL_AFTER:-<none>} (before: $SERIAL_BEFORE)"
echo "          certificates installed by the second run (0 = all reused from disk): $(grep -c 'installed' "$WORK/proxy2.log" || true)"
echo "--- proxy log ---"; cat "$WORK/proxy.log"
[ -n "$CHANGED" ] && [ "$FAIL" = 0 ] && echo "RESULT: PROVED" || { echo "RESULT: NOT PROVED"; exit 1; }
