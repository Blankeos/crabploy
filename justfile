default:
    just --list

# Run the client CLI locally.
dev *args:
    cargo r -p crabploy -- {{ args }}

# Run the daemon locally.
serve *args:
    cargo r -p crabployd -- {{ args }}

# Run the workspace tests inside a Linux container with real Docker (see scripts/test-in-linux.sh).
test-linux *args:
    scripts/test-in-linux.sh {{ args }}

# Build release artifacts with cargo-dist.
dist-build *args:
    dist build {{ args }}

# Show what the next release would publish.
dist-plan:
    dist plan

preview *args:
    ./target/release/crabploy {{ args }}

dpreview *args:
    ./target/debug/crabploy {{ args }}

# Release: bump versions, update the changelog, create a release commit and a git tag.
# Must be run from an up-to-date main; the script refuses other branches.
# Usage: just tag [patch|minor|major]
tag bump="":
    sh scripts/tag_and_release.sh {{ bump }}

# Build the docs site and publish it to Cloudflare (Workers static assets, personal account).
# Needs `wrangler auth create personal` once, in a browser. Always uses the `personal` profile.
docs-deploy:
    gittydocs build docs-site/docs --out docs-site/dist
    node docs-site/scripts/brand.mjs inject docs-site/dist
    node docs-site/scripts/open-hash.mjs docs-site/dist
    cd docs-site && WRANGLER_HIDE_BANNER=true bunx wrangler@latest deploy --profile personal
