#!/bin/sh
# Fetch the two small images the Docker tests need, for GitHub's runners. The runners share
# addresses, and each registry limits downloads per address, so any one of them now and then
# refuses a whole job ("Data limit exceeded", 429). This takes each image from the first that
# answers and gives it a local name, so nothing is downloaded during the tests.
#   scripts/ci-test-images.sh     in a workflow, before the tests: sets the CRABPLOY_TEST_* images
set -eu
fetch() { # image variable
  for from in public.ecr.aws/docker/library mirror.gcr.io/library docker.io/library; do
    if timeout 90 docker pull -q "$from/$1" >/dev/null; then
      docker tag "$from/$1" "crabploy-ci/$1"
      echo "$1 from $from"
      echo "$2=crabploy-ci/$1" >> "$GITHUB_ENV"
      return
    fi
  done
  echo "::error::no registry would serve $1"
  exit 1
}
fetch busybox:1.37 CRABPLOY_TEST_BUSYBOX
fetch registry:2 CRABPLOY_TEST_REGISTRY_IMAGE
