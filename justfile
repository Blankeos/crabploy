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

# Regenerate the CLI reference page (docs-site/docs/cli.mdx) from the clap definition in crates/crabploy.
# Add a command or flag in clap with a doc comment and it shows up. CI fails if the page is stale.
cli-docs:
    cargo run -q -p crabploy --example gen_cli_docs > docs-site/docs/cli.mdx.tmp
    mv docs-site/docs/cli.mdx.tmp docs-site/docs/cli.mdx

# Build the docs site into a folder, safely (cross-worktree lock + a check that the output is one consistent build).
# Use this instead of calling gittydocs directly: gittydocs builds in ONE shared cache folder, so parallel builds mix their output.
docs-build out:
    node docs-site/scripts/docs-build.mjs --out {{ out }}

# Build the docs site and publish it to Cloudflare (Workers static assets, personal account), then check the live site.
# Needs `wrangler auth create personal` once, in a browser. Always uses the `personal` profile.
# Holds the build lock, refuses a mixed build, and runs the live smoke test (assets + a real browser) after the deploy.
docs-deploy: cli-docs
    node docs-site/scripts/docs-deploy.mjs
