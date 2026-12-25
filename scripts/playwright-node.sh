#!/bin/sh
# `node` inside Playwright's own image, for GitHub's runners: the browsers and the ~190 Ubuntu
# packages they need are already in it. Installing those packages in the job took half a minute on
# a good day and ran into the job's time limit whenever the Ubuntu mirror was slow.
#   scripts/playwright-node.sh e2e/google.e2e.mjs
# Same user, network, folders and CRABPLOY_* variables as outside, and Docker, for the tests that
# run commands in the daemon's container. The image is that of the Playwright in ui/node_modules.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' "$root/ui/node_modules/playwright/package.json")
[ -n "$version" ] || { echo "no Playwright in ui/node_modules: run bun install in ui/ first" >&2; exit 1; }
vars=$(env | sed -n 's/^\(CRABPLOY_[A-Z0-9_]*\)=.*/-e \1/p')
# shellcheck disable=SC2086 # $vars is a list of options
exec docker run --rm --init --ipc=host --network host \
  --user "$(id -u):$(id -g)" --group-add "$(stat -c %g /var/run/docker.sock)" \
  -v "$root:$root" -v /tmp:/tmp -w "$PWD" -e HOME=/tmp $vars \
  -v /var/run/docker.sock:/var/run/docker.sock -v "$(command -v docker):/usr/local/bin/docker:ro" \
  "mcr.microsoft.com/playwright:v$version-noble" node "$@"
