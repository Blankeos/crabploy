#!/bin/sh
# The committed CLI reference pages are what the code generates now (`just cli-docs` writes them).
set -eu
cd "$(dirname "$0")/.."
out=$(mktemp)
trap 'rm -f "$out"' EXIT
for pkg in crabploy crabployd; do
  page="docs-site/docs/$pkg-cli.mdx"
  cargo run --locked -q -p "$pkg" --example gen_cli_docs > "$out"
  diff -u "$page" "$out" || {
    [ -z "${GITHUB_ACTIONS:-}" ] || printf '::error file=%s::' "$page"
    echo "The $pkg CLI reference is out of date. Run 'just cli-docs' and commit the result."
    exit 1
  }
done
echo "the CLI reference pages are up to date"
