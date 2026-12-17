#!/bin/sh
# Build release assets into dist/: static Linux binaries for this machine's Docker architecture
# (musl, built in a container), the macOS client when run on macOS, checksums.txt, and the two
# installers. CI builds the other architectures (task Z2).
#   scripts/release-build.sh
set -eu
cd "$(dirname "$0")/.."
mkdir -p dist
rm -f dist/crabploy* dist/checksums.txt dist/install-*.sh
# stamped into `--version` (see crates/*/build.rs)
CRABPLOY_GIT_SHA="${CRABPLOY_GIT_SHA:-$(git rev-parse --short=12 HEAD 2>/dev/null || true)}"
export CRABPLOY_GIT_SHA

arch="$(docker version --format '{{.Server.Arch}}' 2>/dev/null || true)"
case "$arch" in
  amd64|x86_64) larch=amd64; triple=x86_64-unknown-linux-musl ;;
  arm64|aarch64) larch=arm64; triple=aarch64-unknown-linux-musl ;;
  *) echo "Docker is needed to build the Linux binaries (got arch: '$arch')" >&2; exit 1 ;;
esac
echo "Building static linux-$larch binaries in a container ..."
docker run --rm -v "$PWD":/work -v crabploy-cargo-registry:/usr/local/cargo/registry -v crabploy-release-target:/target \
  -e CARGO_TARGET_DIR=/target -e "TRIPLE=$triple" -e CRABPLOY_GIT_SHA -w /work rust:1-bookworm sh -c '
    set -e
    apt-get update -qq && apt-get install -y -qq musl-tools >/dev/null
    rustup target add "$TRIPLE" >/dev/null
    cargo build --release --target "$TRIPLE" -p crabploy -p crabployd
    cp "/target/$TRIPLE/release/crabployd" /work/dist/crabployd-linux-'"$larch"'
    cp "/target/$TRIPLE/release/crabploy" /work/dist/crabploy-linux-'"$larch"'
  '

if [ "$(uname -s)" = "Darwin" ]; then
  case "$(uname -m)" in arm64) march=arm64 ;; *) march=amd64 ;; esac
  echo "Building the macOS client ..."
  cargo build --release -p crabploy
  cp target/release/crabploy "dist/crabploy-darwin-$march"
fi

cp scripts/install/install-server.sh scripts/install/install-client.sh dist/
if command -v sha256sum >/dev/null 2>&1; then sumcmd="sha256sum"; else sumcmd="shasum -a 256"; fi
( cd dist && $sumcmd crabploy* > checksums.txt )
echo "dist/:"; ls -la dist
