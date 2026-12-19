#!/bin/sh
# Remove what Crabploy's tests left on this Docker host: test apps, the containers tests start
# themselves, and the networks and named volumes those used. Called at the start and the end of
# every real-Docker run (scripts/test-in-linux.sh, scripts/dashboard-e2e.sh), which hold the
# Docker test lock, so no other test run is live while it sweeps.
#
# What counts as a test's:
#   - containers labelled crabploy.server=test-* (every test daemon's server_id starts with
#     `test-`) or crabploy.server=dash-e2e (the dashboard's browser test);
#   - containers named crabploy-test-* that tests start directly, except the shared image
#     registry crabploy-test-registry, which is kept so images are not rebuilt every run;
#   - containers labelled crabploy.test=1 (helpers a test starts with the Docker CLI);
#   - the crabploy networks and named volumes attached to those, once nothing else uses them.
# Real Crabploy apps on this host (another server_id) and anything else are never touched.
#   scripts/sweep-test-docker.sh
set -u
ids=$(
  {
    docker ps -aq --filter label=crabploy.test=1
    docker ps -a --filter label=crabploy.server --format '{{.ID}} {{.Label "crabploy.server"}}' \
      | awk '$2 ~ /^test-/ || $2 == "dash-e2e" { print $1 }'
    docker ps -a --filter name=crabploy-test- --format '{{.ID}} {{.Names}}' \
      | awk '$2 != "crabploy-test-registry" { print $1 }'
  } | sort -u
)
[ -n "$ids" ] || exit 0
# the networks and volumes they use, before the containers go
nets=$(echo "$ids" | xargs docker inspect -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}} {{end}}' 2>/dev/null | tr ' ' '\n' | grep '^crabploy' | sort -u)
vols=$(echo "$ids" | xargs docker inspect -f '{{range .Mounts}}{{if .Name}}{{.Name}} {{end}}{{end}}' 2>/dev/null | tr ' ' '\n' | grep -v '^$' | sort -u)
n=$(echo "$ids" | wc -l | tr -d ' ')
echo "$ids" | xargs docker rm -f -v >/dev/null 2>&1
for x in $nets; do docker network rm "$x" >/dev/null 2>&1; done
for x in $vols; do docker volume rm "$x" >/dev/null 2>&1; done
echo "removed $n leftover test container(s)" >&2
