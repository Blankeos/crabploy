#!/bin/sh
# Memory of the daemon the way a real server runs it, in a Linux container: the static musl
# release build, HTTPS on with certificates loaded, five small apps deployed, traffic through the
# proxy over HTTPS, one dashboard load, then $SETTLE seconds idle. This matches the reading taken
# on the first real VPS (docs/spec/footprint.md), where `ps` showed ~9.1 MB RSS.
#   scripts/measure-server-memory.sh [rev ...]          e.g.  main HEAD
#   SETTLE=120  RUNS=1. The full /proc/<pid>/smaps of each run is kept in
#   target/idle-memory/smaps-<sha>-<run>.txt.
# Builds with scripts/measure-idle-memory.sh (MEMLAB_BUILD_ONLY=1). Prints, in kB:
#   rss (VmRSS, what ps shows) = anon (heap, stacks) + file (resident pages of the binary)
#   pss, swap, peak (VmHWM), threads, and from smaps: text (r-x pages of the binary resident),
#   ro (read-only data resident), heap ([heap] + anonymous mappings), stacks ([stack] and
#   thread stacks), binary size.
set -eu
cd "$(dirname "$0")/.."
SETTLE="${SETTLE:-120}"
RUNS="${RUNS:-1}"
[ $# -gt 0 ] || set -- HEAD
MEMLAB_BUILD_ONLY=1 MEMLAB_KEEP=1 scripts/measure-idle-memory.sh "$@"
OUT="$PWD/target/idle-memory"

docker image inspect crabploy-memlab-client >/dev/null 2>&1 || printf 'FROM alpine:3.20\nRUN apk add --no-cache curl openssl\n' \
  | docker build -q -t crabploy-memlab-client - >/dev/null
docker pull -q traefik/whoami:v1.10 >/dev/null

printf '%-9s %3s %7s %7s %7s %7s %6s %7s %4s %6s %6s %6s %6s %7s\n' rev run rss anon file pss swap peak thr text ro heap stacks binary
for rev in "$@"; do
  sha="$(git rev-parse --short=7 "$rev^{commit}")"
  run=0
  while [ "$run" -lt "$RUNS" ]; do
    run=$((run + 1))
    docker run --rm --network host -v /var/run/docker.sock:/var/run/docker.sock \
      -v "$OUT/$sha":/bin-under-test:ro -v "$OUT":/out -e "SETTLE=$SETTLE" -e "SHA=$sha" -e "RUN=$run" crabploy-memlab-client sh -c '
        set -e
        D=/m; B=/bin-under-test; mkdir -p $D
        $B/crabployd init --host memlab.test --config $D/server.toml --data-dir $D/data \
          --http-listen 127.0.0.1:19080 --https-listen 127.0.0.1:19443 --api-listen 127.0.0.1:19081 > $D/init.out
        # no real certificate authority in here: issuance fails fast, the loaded certificates serve
        sed -i "s|^acme_directory = .*|acme_directory = \"http://127.0.0.1:9/directory\"|" $D/server.toml
        mkdir -p $D/data/certs
        for h in memlab.test memlab1.test memlab2.test memlab3.test memlab4.test memlab5.test; do
          openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 30 -subj "/CN=$h" \
            -addext "subjectAltName=DNS:$h" -keyout $D/data/certs/$h.key -out $D/data/certs/$h.crt 2>/dev/null
        done
        key=$(sed -n "s/.*: \(cb_[A-Za-z0-9_]*\).*/\1/p" $D/init.out | head -n1)
        $B/crabployd run --config $D/server.toml > $D/daemon.log 2>&1 &
        pid=$!
        i=0; until curl -s -o /dev/null http://127.0.0.1:19081/v1/health; do
          i=$((i+1)); [ $i -lt 100 ] || { cat $D/daemon.log; exit 1; }; sleep 0.1; done
        export CRABPLOY_CONFIG_DIR=$D/client
        $B/crabploy login http://127.0.0.1:19081 --name memlab --token "$key" >/dev/null
        for n in 1 2 3 4 5; do
          mkdir -p $D/app$n
          printf "name = \"memlab$n\"\nimage = \"traefik/whoami:v1.10\"\nport = 80\ndomain = \"memlab$n.test\"\n" > $D/app$n/crabploy.toml
          (cd $D/app$n && $B/crabploy deploy >/dev/null 2>$D/deploy$n.err) || { cat $D/deploy$n.err; exit 1; }
        done
        # traffic over HTTPS to every app, and one dashboard load on the server host
        for n in 1 2 3 4 5; do
          j=0; while [ $j -lt 40 ]; do
            curl -sk -o /dev/null --resolve memlab$n.test:19443:127.0.0.1 https://memlab$n.test:19443/ || { echo "app $n did not answer over HTTPS"; exit 1; }
            j=$((j+1)); done
        done
        curl -sk -o /dev/null --resolve memlab.test:19443:127.0.0.1 https://memlab.test:19443/dashboard/
        sleep "$SETTLE"
        s=/proc/$pid/status
        v() { awk -v k="$1:" "\$1==k{print \$2}" $s; }
        pss=$(awk "\$1==\"Pss:\"{print \$2}" /proc/$pid/smaps_rollup)
        # per mapping: the binary s r-x and r-- pages, the heap and anonymous maps, the stacks
        sm=$(awk -v bin=crabployd "
          /^[0-9a-f]+-[0-9a-f]+ / { perm=\$2; name=\$6; kind=\"\";
            if (name ~ bin && perm ~ /x/) kind=\"text\"; else if (name ~ bin) kind=\"ro\";
            else if (name ~ /stack/) kind=\"stacks\"; else if (name == \"\" || name ~ /heap/) kind=\"heap\"; next }
          \$1==\"Rss:\" && kind != \"\" { t[kind] += \$2 }
          END { printf \"%6d %6d %6d %6d\", t[\"text\"], t[\"ro\"], t[\"heap\"], t[\"stacks\"] }" /proc/$pid/smaps)
        printf "%-9s %3s %7s %7s %7s %7s %6s %7s %4s %s %7s\n" "$SHA" "$RUN" "$(v VmRSS)" "$(v RssAnon)" \
          "$(v RssFile)" "$pss" "$(v VmSwap)" "$(v VmHWM)" "$(v Threads)" "$sm" \
          "$(($(wc -c < $B/crabployd) / 1024))"
        cp /proc/$pid/smaps /out/smaps-$SHA-$RUN.txt
        kill $pid'
    docker ps -aq --filter label=crabploy.app | while read -r c; do
      case "$(docker inspect -f '{{index .Config.Labels "crabploy.app"}}' "$c")" in
        memlab*) docker rm -f "$c" >/dev/null ;;
      esac
    done
  done
done
