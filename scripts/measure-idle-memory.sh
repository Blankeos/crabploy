#!/bin/sh
# Idle memory of the daemon on Linux, the way a server runs it: the static musl release build
# (`--profile dist`), started fresh with `crabployd init`, read from /proc after it has been
# idle. Builds each revision given (default: HEAD) in a container, then measures them one at a
# time with nothing else of ours running:
#   1. no apps, idle for $SETTLE seconds
#   2. three small apps deployed with the real client (traefik/whoami), idle for $SETTLE seconds
#   scripts/measure-idle-memory.sh [rev ...]          e.g.  be5433b^ e8bf3ac HEAD
# Prints one row per revision and stage. Numbers are kB from /proc/<pid>/status and
# /proc/<pid>/smaps_rollup:
#   rss   VmRSS (what `ps` and `top` show)          anon  RssAnon (the daemon's own heap and stacks)
#   file  RssFile (mapped binary pages)              pss   Pss (rss with shared pages split)
#   swap  VmSwap (anon pages the kernel moved out)   peak  VmHWM (highest rss so far)
# A container VM may reclaim idle pages, which lowers rss and raises swap: anon + swap is the
# daemon's real footprint. Results: docs/spec/footprint.md.
#   SETTLE=120 (seconds idle before each reading)    MEMLAB_KEEP=1 keeps the build volume
#   MEMLAB_BUILD_ONLY=1 builds the binaries into target/idle-memory/<sha>/ and stops
set -eu
cd "$(dirname "$0")/.."
SETTLE="${SETTLE:-120}"
[ $# -gt 0 ] || set -- HEAD
OUT="$PWD/target/idle-memory"
mkdir -p "$OUT"
VOL=crabploy-memlab-target

arch="$(docker version --format '{{.Server.Arch}}')"
case "$arch" in
  amd64|x86_64) triple=x86_64-unknown-linux-musl ;;
  arm64|aarch64) triple=aarch64-unknown-linux-musl ;;
  *) echo "unsupported Docker architecture: $arch" >&2; exit 1 ;;
esac

# ── build: one container per revision, sharing one target volume so dependencies build once ──
for rev in "$@"; do
  sha="$(git rev-parse --short=7 "$rev^{commit}")"
  [ -x "$OUT/$sha/crabployd" ] && continue
  echo "building $rev ($sha) ..." >&2
  mkdir -p "$OUT/$sha"
  git archive --format=tar "$sha" | docker run --rm -i -v "$OUT/$sha":/out \
    -v crabploy-cargo-registry:/usr/local/cargo/registry -v "$VOL":/target \
    -e CARGO_TARGET_DIR=/target -e "TRIPLE=$triple" -e "CRABPLOY_GIT_SHA=$sha" rust:1-bookworm sh -c '
      set -e
      rm -rf /src && mkdir /src && tar -x -m -C /src && cd /src
      command -v musl-gcc >/dev/null || { apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null; }
      rustup target add "$TRIPLE" >/dev/null 2>&1
      # C code (SQLite, ring) for the musl target: the native musl-gcc wrapper
      export "CC_$(echo "$TRIPLE" | tr - _)=musl-gcc"
      cargo build -q --locked --profile dist --target "$TRIPLE" -p crabploy -p crabployd
      cp "/target/$TRIPLE/dist/crabployd" "/target/$TRIPLE/dist/crabploy" /out/'
done
[ -n "${MEMLAB_KEEP:-}" ] || docker volume rm -f "$VOL" >/dev/null
# scripts/measure-server-memory.sh uses this script to build, then measures its own way
[ -z "${MEMLAB_BUILD_ONLY:-}" ] || exit 0

# ── measure: one revision at a time, in a plain Linux container on the host network ──
docker pull -q traefik/whoami:v1.10 >/dev/null
printf '%-9s %-8s %7s %7s %7s %7s %7s %7s %4s %7s\n' rev stage rss anon file pss swap peak thr binary
for rev in "$@"; do
  sha="$(git rev-parse --short=7 "$rev^{commit}")"
  docker run --rm --network host -v /var/run/docker.sock:/var/run/docker.sock \
    -v "$OUT/$sha":/bin-under-test:ro -e "SETTLE=$SETTLE" -e "SHA=$sha" busybox:1.37 sh -c '
      set -e
      D=/m; mkdir -p $D/app1 $D/app2 $D/app3
      /bin-under-test/crabployd init --host memlab.test --no-tls --config $D/server.toml \
        --data-dir $D/data --http-listen 127.0.0.1:19080 --api-listen 127.0.0.1:19081 > $D/init.out
      key=$(sed -n "s/.*: \(cb_[A-Za-z0-9_]*\).*/\1/p" $D/init.out | head -n1)
      /bin-under-test/crabployd run --config $D/server.toml > $D/daemon.log 2>&1 &
      pid=$!
      i=0; until wget -q -O /dev/null http://127.0.0.1:19081/v1/health 2>/dev/null; do
        i=$((i+1)); [ $i -lt 100 ] || { cat $D/daemon.log; exit 1; }; sleep 0.1; done
      export CRABPLOY_CONFIG_DIR=$D/client
      /bin-under-test/crabploy login http://127.0.0.1:19081 --name memlab --token "$key" >/dev/null
      read_mem() {
        s=/proc/$pid/status
        v() { awk -v k="$1:" "\$1==k{print \$2}" $s; }
        pss=$(awk "\$1==\"Pss:\"{print \$2}" /proc/$pid/smaps_rollup)
        printf "%-9s %-8s %7s %7s %7s %7s %7s %7s %4s %7s\n" "$SHA" "$1" "$(v VmRSS)" "$(v RssAnon)" \
          "$(v RssFile)" "$pss" "$(v VmSwap)" "$(v VmHWM)" "$(v Threads)" \
          "$(($(wc -c < /bin-under-test/crabployd) / 1024))"
      }
      sleep "$SETTLE"; read_mem "0 apps"
      for n in 1 2 3; do
        printf "name = \"memlab$n\"\nimage = \"traefik/whoami:v1.10\"\nport = 80\ndomain = \"memlab$n.test\"\n" > $D/app$n/crabploy.toml
        (cd $D/app$n && /bin-under-test/crabploy deploy >/dev/null 2>$D/deploy$n.err) || { cat $D/deploy$n.err; exit 1; }
      done
      sleep "$SETTLE"; read_mem "3 apps"
      kill $pid'
  docker ps -aq --filter label=crabploy.app | while read -r c; do
    case "$(docker inspect -f '{{index .Config.Labels "crabploy.app"}}' "$c")" in
      memlab*) docker rm -f "$c" >/dev/null ;;
    esac
  done
done
