#!/bin/sh
# Local release fixtures into dist/, laid out exactly like the assets of a real release, so the
# installers can be tested end to end without publishing anything (scripts/test-installers.sh):
#   - crabployd-<musl target>.tar.gz and crabploy-<musl target>.tar.gz plus .sha256 files, built
#     as static binaries in a container for this machine's Docker architecture (CI builds the
#     other architectures; the real release is built by cargo-dist, see dist-workspace.toml),
#   - the client archive for this machine, plus the generated crabploy-installer.sh, built with
#     `dist build` (needs `dist` on PATH; skipped with a notice when it is missing),
#   - install-server.sh.
#   scripts/release-build.sh
set -eu
cd "$(dirname "$0")/.."
mkdir -p dist
rm -rf dist/* target/distrib
# stamped into `--version` (see crates/*/build.rs)
CRABPLOY_GIT_SHA="${CRABPLOY_GIT_SHA:-$(git rev-parse --short=12 HEAD 2>/dev/null || true)}"
export CRABPLOY_GIT_SHA

if command -v sha256sum >/dev/null 2>&1; then sumcmd="sha256sum"; else sumcmd="shasum -a 256"; fi

# CRABPLOY_RELEASE_ARCH=amd64|arm64 builds for another architecture than Docker's own (under
# emulation: slower), e.g. an amd64 VPS from an Apple-silicon Mac.
arch="${CRABPLOY_RELEASE_ARCH:-$(docker version --format '{{.Server.Arch}}' 2>/dev/null || true)}"
case "$arch" in
  amd64|x86_64) triple=x86_64-unknown-linux-musl ;;
  arm64|aarch64) triple=aarch64-unknown-linux-musl ;;
  *) echo "Docker is needed to build the Linux binaries (got arch: '$arch')" >&2; exit 1 ;;
esac
echo "Building static $triple binaries in a container ..."
stage="$(mktemp -d "${TMPDIR:-/tmp}/crabploy-release-stage.XXXXXX")"
trap 'rm -rf "$stage"' EXIT INT TERM
case "$triple" in x86_64*) platform=linux/amd64 ;; *) platform=linux/arm64 ;; esac
docker run --rm --platform "$platform" -v "$PWD":/work -v "$stage":/out -v crabploy-cargo-registry:/usr/local/cargo/registry -v "crabploy-release-target${CRABPLOY_RELEASE_ARCH:+-$CRABPLOY_RELEASE_ARCH}":/target \
  -e CARGO_TARGET_DIR=/target -e "TRIPLE=$triple" -e CRABPLOY_GIT_SHA -w /work rust:1-bookworm sh -c '
    set -e
    apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null
    rustup target add "$TRIPLE" >/dev/null
    cargo build --locked --profile dist --target "$TRIPLE" -p crabploy -p crabployd
    cp "/target/$TRIPLE/dist/crabployd" "/target/$TRIPLE/dist/crabploy" /out/
  '
# cargo-dist's archive layout: <app>-<target>.tar.gz holding a <app>-<target>/ directory.
for app in crabployd crabploy; do
  d="$stage/$app-$triple"; mkdir -p "$d"; cp "$stage/$app" "$d/$app"
  tar -czf "dist/$app-$triple.tar.gz" -C "$stage" "$app-$triple"
  ( cd dist && $sumcmd "$app-$triple.tar.gz" | sed 's/ / */' > "$app-$triple.tar.gz.sha256" )
done

if command -v dist >/dev/null 2>&1; then
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) host=aarch64-apple-darwin ;;
    Darwin-x86_64) host=x86_64-apple-darwin ;;
    *) host="$triple" ;;
  esac
  echo "Building the client archive and installer for $host with dist ..."
  dist build --target "$host" >/dev/null
  cp target/distrib/crabploy-"$host".tar.gz target/distrib/crabploy-"$host".tar.gz.sha256 target/distrib/crabploy-installer.sh dist/
else
  echo "notice: 'dist' (cargo-dist) is not installed; the client installer fixture is skipped" >&2
fi

cp scripts/install/install-server.sh dist/
echo "dist/:"; ls -la dist
