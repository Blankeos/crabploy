#!/usr/bin/env bash
# Idle RAM and a small throughput/latency smoke for the proxy on Linux (a throwaway container).
# Builds the demo in release mode inside a container, starts it with two routes and a Python
# backend, lets it idle, then drives keep-alive requests and reads VmRSS/VmHWM from /proc.
# Uses its own cargo target volume and removes it at the end. Needs docker and the
# crabploy-linux-test image (scripts/test-in-linux.sh builds it).
set -euo pipefail
cd "$(dirname "$0")/../../.."
VOL=crabploy-proxy-measure-target
trap 'docker volume rm -f "$VOL" >/dev/null 2>&1 || true' EXIT
docker image inspect crabploy-linux-test >/dev/null 2>&1 || docker build -q -t crabploy-linux-test -f scripts/linux-test.Dockerfile scripts >/dev/null
docker run --rm -v "$PWD":/work -v "$VOL":/target -v crabploy-cargo-registry:/usr/local/cargo/registry \
  -e CARGO_TARGET_DIR=/target crabploy-linux-test sh -c '
set -e
cargo build --release -q -p crabploy-proxy --example demo
apt-get update -qq >/dev/null && apt-get install -y -qq python3 curl >/dev/null
python3 crates/crabploy-proxy/scripts/backend.py A 9101 >/dev/null 2>&1 &
python3 crates/crabploy-proxy/scripts/backend.py B 9102 >/dev/null 2>&1 &
mkdir -p /tmp/state
/target/release/examples/demo --http 127.0.0.1:8080 --admin 127.0.0.1:9900 --state /tmp/state 2>/dev/null &
P=$!
sleep 2
curl -s -X PUT http://127.0.0.1:9900/routes/a.test -d "{\"target\":\"127.0.0.1:9101\"}" >/dev/null
curl -s -X PUT http://127.0.0.1:9900/routes/b.test -d "{\"target\":\"127.0.0.1:9102\"}" >/dev/null
sleep 30
echo "binary bytes: $(stat -c %s /target/release/examples/demo)"
echo "idle after 30s:   $(grep -E "VmRSS" /proc/$P/status | tr -s " ")"
N=20000
START=$(date +%s.%N)
# one curl process, keep-alive, N sequential requests
curl -s -o /dev/null -w "" -H "Host: a.test" $(for i in $(seq 1 $N); do printf "http://127.0.0.1:8080/ "; done) 
END=$(date +%s.%N)
echo "sequential keep-alive requests: $N in $(echo "$END - $START" | bc 2>/dev/null || python3 -c "print(round($END-$START,2))") s"
echo "after load:       $(grep -E "VmRSS" /proc/$P/status | tr -s " ")  peak: $(grep VmHWM /proc/$P/status | tr -s " ")"
curl -s -o /dev/null -w "single request latency: %{time_total}s\n" -H "Host: a.test" http://127.0.0.1:8080/
kill $P
'
