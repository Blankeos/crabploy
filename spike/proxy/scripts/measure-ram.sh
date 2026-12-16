#!/usr/bin/env bash
# Rough idle-RAM reading of the proxy, HTTP-only with 2 routes (no ACME client active).
# RSS from `ps` after IDLE seconds. Platform matters: run it on the VPS for a real number.
set -euo pipefail
cd "$(dirname "$0")/.."
IDLE=${1:-60}
cargo build --release --quiet
python3 scripts/backend.py A 9101 & A=$!; python3 scripts/backend.py B 9102 & B=$!
trap 'kill $A $B $P 2>/dev/null || true' EXIT
./target/release/spike-proxy --http 127.0.0.1:8080 --admin 127.0.0.1:9900 2>/dev/null & P=$!
sleep 1
for h in a b; do curl -s -X PUT "http://127.0.0.1:9900/routes/$h.test" -d "{\"target\":\"127.0.0.1:$([ $h = a ] && echo 9101 || echo 9102)\"}" >/dev/null; done
echo "after start:        $(ps -o rss= -p $P | tr -d ' ') KB"
for i in $(seq 1 50); do curl -s -H 'Host: a.test' http://127.0.0.1:8080/ >/dev/null; done
echo "after 50 requests:  $(ps -o rss= -p $P | tr -d ' ') KB"
sleep "$IDLE"
echo "after ${IDLE}s idle:    $(ps -o rss= -p $P | tr -d ' ') KB   ($(uname -sm), binary $(stat -f %z target/release/spike-proxy 2>/dev/null || stat -c %s target/release/spike-proxy) bytes)"
