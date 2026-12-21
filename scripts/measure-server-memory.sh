#!/bin/sh
# Memory of the daemon the way a real server runs it, in a Linux container: the static musl
# release build, HTTPS on with certificates loaded, five small apps deployed, traffic through the
# proxy over HTTPS, one dashboard load, then $SETTLE seconds idle. This matches the reading taken
# on the first real VPS (docs/spec/footprint.md), where `ps` showed ~9.1 MB RSS.
#   scripts/measure-server-memory.sh [rev ...]          e.g.  main HEAD
#   SETTLE=120  RUNS=1  MEMLAB_ENV="NAME=value ..." (extra environment for the daemon)
#   MEMLAB_SEED=N adds N activity rows and reads the activity feed, like a server with history. The full /proc/<pid>/smaps of each run is kept in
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

docker image inspect crabploy-memlab-client:3 >/dev/null 2>&1 || printf 'FROM alpine:3.20\nRUN apk add --no-cache curl openssl docker-cli docker-cli-buildx sqlite\n' \
  | docker build -q -t crabploy-memlab-client:3 - >/dev/null
docker pull -q traefik/whoami:v1.10 >/dev/null

printf '%-9s %3s %7s %7s %7s %7s %6s %7s %4s %6s %6s %6s %6s %7s %9s %s\n' rev run rss anon file pss swap peak thr text ro heap stacks binary lat/feed env
for rev in "$@"; do
  sha="$(git rev-parse --short=7 "$rev^{commit}")"
  run=0
  while [ "$run" -lt "$RUNS" ]; do
    run=$((run + 1))
    docker run --rm --network host -v /var/run/docker.sock:/var/run/docker.sock \
      -v "$OUT/$sha":/bin-under-test:ro -v "$OUT":/out -e "SETTLE=$SETTLE" -e "SHA=$sha" -e "RUN=$run" -e "MEMLAB_ENV=${MEMLAB_ENV:-}" -e "MEMLAB_SEED=${MEMLAB_SEED:-0}" crabploy-memlab-client:3 sh -c '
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
        env $MEMLAB_ENV $B/crabployd run --config $D/server.toml > $D/daemon.log 2>&1 &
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
        # one more app built on the server from its folder, an env change and a look at the logs
        mkdir -p $D/built && printf "FROM traefik/whoami:v1.10\n" > $D/built/Dockerfile
        printf "name = \"memlab6\"\nbuild = \".\"\nport = 80\ndomain = \"memlab6.test\"\n" > $D/built/crabploy.toml
        (cd $D/built && $B/crabploy deploy >/dev/null 2>$D/deploy6.err) || { cat $D/deploy6.err; exit 1; }
        (cd $D/app1 && $B/crabploy env set GREETING=hello >/dev/null && $B/crabploy logs --tail 20 >/dev/null 2>&1 || true)
        $B/crabploy status >/dev/null
        # traffic over HTTPS to every app, and one dashboard load on the server host
        for n in 1 2 3 4 5; do
          j=0; while [ $j -lt 40 ]; do
            curl -sk -o /dev/null --resolve memlab$n.test:19443:127.0.0.1 https://memlab$n.test:19443/ || { echo "app $n did not answer over HTTPS"; exit 1; }
            j=$((j+1)); done
        done
        curl -sk -o /dev/null --resolve memlab.test:19443:127.0.0.1 https://memlab.test:19443/dashboard/
        # a store with history, like a server that has run for a while: MEMLAB_SEED activity rows,
        # then the activity feed read through the API, as the dashboard and `crabploy audit` do
        if [ "$MEMLAB_SEED" -gt 0 ]; then
          q=$(printf "\047")
          sqlite3 $D/data/crabploy.db "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x < $MEMLAB_SEED)
            INSERT INTO audit (at, actor, action, target, result, detail, ip) SELECT CAST(strftime(${q}%s${q}, ${q}now${q}) AS INTEGER) - x,
            ${q}you@example.com${q}, ${q}deploy${q}, ${q}memlab${q} || (x % 6), ${q}ok${q}, ${q}version ${q} || x || ${q} went live after its health check${q}, ${q}203.0.113.9${q} FROM c;"
          for q in "limit=1000" "limit=1000&kind=apps" "limit=1000&app=memlab3" "limit=500&kind=access"; do
            curl -s -o /dev/null -H "authorization: Bearer $key" "http://127.0.0.1:19081/v1/audit?$q"; done
        fi
        sleep "$SETTLE"
        # how long the first request after the idle wait takes (ms), through the proxy over HTTPS
        lat=$(curl -sk -o /dev/null -w "%{time_total}" --resolve memlab1.test:19443:127.0.0.1 https://memlab1.test:19443/ | awk "{printf \"%d\", \$1*1000}")
        # and the activity feed (the biggest read from the store): the slowest of 5 reads, ms
        alat=$(for i in 1 2 3 4 5; do curl -s -o /dev/null -w "%{time_total}\n" -H "authorization: Bearer $key" "http://127.0.0.1:19081/v1/audit?limit=1000&kind=apps"; done | sort -n | tail -1 | awk "{printf \"%d\", \$1*1000}")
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
        printf "%-9s %3s %7s %7s %7s %7s %6s %7s %4s %s %7s %9s %s\n" "$SHA" "$RUN" "$(v VmRSS)" "$(v RssAnon)" \
          "$(v RssFile)" "$pss" "$(v VmSwap)" "$(v VmHWM)" "$(v Threads)" "$sm" \
          "$(($(wc -c < $B/crabployd) / 1024))" "$lat/$alat" "${MEMLAB_ENV:--}"
        cp /proc/$pid/smaps /out/smaps-$SHA-$RUN.txt
        kill $pid'
    docker ps -aq --filter label=crabploy.app | while read -r c; do
      case "$(docker inspect -f '{{index .Config.Labels "crabploy.app"}}' "$c")" in
        memlab*) docker rm -f "$c" >/dev/null ;;
      esac
    done
  done
done
