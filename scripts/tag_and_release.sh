#!/usr/bin/env bash

# Release script, same flow as the other Blankeos CLIs (crabcode, cftun): everything runs from
# your computer, there is no release PR. It bumps the version, regenerates CHANGELOG.md with
# git-cliff, commits, tags and pushes; the tag push starts the cargo-dist release workflow
# (.github/workflows/release.yml), which builds the archives and creates the GitHub release.
#
#   just tag            asks for patch, minor or major
#   just tag patch      (the bump can also be passed as an argument)

set -euo pipefail

if [ -n "$(git status --porcelain)" ]; then
    echo "❗ Please commit all changes before bumping the version."
    exit 1
fi

branch="$(git branch --show-current)"
if [[ "$branch" != "main" ]]; then
    echo "❗ Releases must be tagged from main (currently on '${branch:-detached HEAD}')."
    echo "   git checkout main && git pull && just tag"
    exit 1
fi

echo "🦋 Fetching origin/main..."
git fetch --quiet origin main

if ! git merge-base --is-ancestor origin/main HEAD; then
    echo "❗ local main has diverged from origin/main. Pull/rebase first."
    exit 1
fi

# The version lives once, in [workspace.package] of the root Cargo.toml.
NAME="crabploy"
CURRENT=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -n1)

BUMP="${1:-}"
if [ -z "$BUMP" ]; then
    echo "🦋 What kind of change is this for $NAME? (current version is $CURRENT) [patch, minor, major] >"
    read -r BUMP
fi

case "$BUMP" in
    patch) NEW=$(echo "$CURRENT" | awk -F. '{$NF+=1; OFS="."; print $1,$2,$3}') ;;
    minor) NEW=$(echo "$CURRENT" | awk -F. '{$(NF-1)+=1; $NF=0; OFS="."; print $1,$2,$3}') ;;
    major) NEW=$(echo "$CURRENT" | awk -F. '{$1+=1; $2=0; $3=0; OFS="."; print $1,$2,$3}') ;;
    *) echo "Please specify patch, minor, or major"; exit 1 ;;
esac

echo "🦋 Would tag and push $NAME $CURRENT -> $NEW"

read -p "Proceed? [Y/n] " -r CONFIRM
CONFIRM=${CONFIRM:-y}
if [[ ! "$CONFIRM" =~ ^[Yy]$ ]]; then
    echo "Aborted."
    exit 0
fi

# ============================================
# Update & Commit - release manifests
# ============================================

echo "🦋 Updating Cargo.toml to version ${NEW}"
sed -i.bak "s/^version *= *\"[^\"]*\"/version = \"${NEW}\"/" Cargo.toml
rm Cargo.toml.bak

# Refresh the lockfile for the new workspace version only (keeps dependency versions as they are).
echo "🦋 Updating Cargo.lock..."
cargo update --workspace

# Add the new version's section to the top of CHANGELOG.md from the conventional commits since the
# last tag (requires git-cliff), unless it already has a hand-written section (`## [x.y.z]`, as v0.1.0 does): then keep it as written.
if grep -q "^## \[${NEW}\]" CHANGELOG.md 2>/dev/null; then
  echo "🦋 CHANGELOG.md already has a section for ${NEW}, keeping it."
else
  echo "🦋 Adding ${NEW} to CHANGELOG.md..."
  git cliff --unreleased --tag "v${NEW}" --prepend CHANGELOG.md
fi

# The CLI reference pages name the version they were generated from: regenerate them for the new one.
echo "🦋 Regenerating the CLI reference pages..."
just cli-docs

echo "🦋 Committing version bump ${NEW}..."
git add .
git commit -m "release: ${NAME} v${NEW}"

# ============================================
# cargo-dist publishes the GitHub release from the tag
# ============================================

echo "🦋 Creating git tag v${NEW}"
git tag "v${NEW}"

echo "🦋 Pushing release commit and tag atomically..."
git push --atomic origin main "v${NEW}"
