default:
    just --list

# Run the client CLI locally.
dev *args:
    cargo r -p crabploy -- {{ args }}

# Run the daemon locally.
serve *args:
    cargo r -p crabployd -- {{ args }}

# Fast tests: unit, CLI, API and proxy tests that need no Docker (about 20 s warm). Run on every change.
test-fast *args:
    scripts/test-fast.sh {{ args }}

# Formatting, lints, the generated CLI pages, the committed dashboard build and its size: what CI
# checks first, and what most often makes it fail for nothing. It changes no committed file.
# Run before every push: the quick checks CI starts with.
check:
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    scripts/check-cli-docs.sh
    scripts/check-test-sleeps.sh
    cd ui && bun install --frozen-lockfile && bun run test && bun run lint:spacing && bun run build:check

# Every test, with real Docker, in a Linux container like a VPS (about 2 minutes warm). Run once per task.
# Set CRABPLOY_LINUX_TARGET_VOLUME=<name> to give a parallel run its own build cache.
test-full:
    scripts/test-in-linux.sh --workspace

# Some tests inside the Linux container, e.g. `just test-linux -p crabployd --test docker engine::`.
test-linux *args:
    scripts/test-in-linux.sh {{ args }}

# Build the web dashboard (ui/) and copy it to crates/crabployd/ui-dist, which the daemon embeds. Commit the result.
ui-build:
    cd ui && bun install --frozen-lockfile && bun run test && bun run lint:spacing && bun run build

# The dashboard in Chromium and WebKit (iPhone) against a real daemon in the Linux test container,
# then "Continue with Google" against a fake provider on this machine.
ui-e2e:
    scripts/dashboard-e2e.sh
    scripts/dashboard-google-e2e.sh

# The dashboard browser test alone, for a quick loop: `just e2e`, `just e2e --only 'logs|Server'`,
# `just e2e --browser webkit`. After a dashboard-only change it reuses the cached daemon (no Rust build).
[positional-arguments]
e2e *args:
    scripts/dashboard-e2e.sh "$@"

# The pages the daemon renders itself (GitHub setup, the CLI's sign-in approval page, ...): render
# them again into crates/crabployd/tests/server-pages/, then check their layout on a phone (WebKit
# as an iPhone, light and dark: gaps between blocks, 16px fields, nothing wider than the screen).
# Screenshots go to /tmp/crabploy-server-pages.
server-pages-check:
    UPDATE_SERVER_PAGES=1 cargo test -q -p crabployd --test fast server_pages
    cd ui && bun install --frozen-lockfile && node scripts/check-server-pages.mjs --shots /tmp/crabploy-server-pages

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

# Regenerate the two CLI reference pages: crabploy (from the clap definition in crates/crabploy) and
# crabployd (from crates/crabployd/src/cli_help.rs).
# Add a command or flag in clap with a doc comment and it shows up. CI fails if the page is stale.
cli-docs:
    cargo run -q -p crabploy --example gen_cli_docs > docs-site/docs/crabploy-cli.mdx.tmp
    mv docs-site/docs/crabploy-cli.mdx.tmp docs-site/docs/crabploy-cli.mdx
    cargo run -q -p crabployd --example gen_cli_docs > docs-site/docs/crabployd-cli.mdx.tmp
    mv docs-site/docs/crabployd-cli.mdx.tmp docs-site/docs/crabployd-cli.mdx

# Check our .env.schema reader against varlock's own loader (needs Node). varlock (the version pinned in
# scripts/env-spec-check/package.json) rewrites crates/crabploy-appfile/tests/env-spec/varlock.json, then the
# Rust test compares. Commit the JSON when it changes. CI runs this too.
env-spec-check:
    npm ci --prefix scripts/env-spec-check --no-audit --no-fund --silent
    node scripts/env-spec-check/varlock-oracle.mjs crates/crabploy-appfile/tests/env-spec crates/crabploy-appfile/tests/env-spec/varlock.json
    cargo test -q -p crabploy-appfile --test env_spec

# Build the docs site into a folder, safely (cross-worktree lock + a check that the output is one consistent build).
# Use this instead of calling gittydocs directly: gittydocs builds in ONE shared cache folder, so parallel builds mix their output.
docs-build out:
    node docs-site/scripts/docs-build.mjs --out {{ out }}

# Build the docs site and publish it to Cloudflare (Workers static assets, personal account), then check the live site.
# Needs `wrangler auth create personal` once, in a browser. Always uses the `personal` profile.
# Holds the build lock, refuses a mixed build, and runs the live smoke test (assets + a real browser) after the deploy.
docs-deploy: cli-docs
    node docs-site/scripts/docs-deploy.mjs

# Regenerate the bundled third-party license lists (THIRD_PARTY_LICENSES_RUST.md and _UI.md) after
# changing dependencies. Needs cargo-about (`cargo binstall cargo-about`) and the dashboard's packages.
third-party-licenses:
    cargo about generate -c scripts/licenses/about.toml scripts/licenses/about.hbs -o THIRD_PARTY_LICENSES_RUST.md
    cd ui && bun install --frozen-lockfile
    node scripts/licenses/ui-licenses.mjs > THIRD_PARTY_LICENSES_UI.md
