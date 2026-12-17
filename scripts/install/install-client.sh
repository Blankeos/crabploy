#!/bin/sh
# Crabploy client installer. One paste:
#   curl -fsSL <release-url>/install-client.sh | sh -s -- --server https://deploy.example.com --token <key>
# Installs `crabploy` into ~/.local/bin (no sudo), verifies its checksum, and, when --server is
# given, logs in. Re-running upgrades. `uninstall` removes the binary and keeps your config
# (add --purge to remove that too).
#
# Flags: --server URL  --code SETUP-CODE | --token KEY  --name CONTEXT  --version vX.Y.Z  --prefix DIR  --yes
#        uninstall  --purge
# Environment: CRABPLOY_BASE_URL (where releases live; default GitHub releases of Blankeos/crabploy)
#              CRABPLOY_DOWNLOAD_TOKEN (a GitHub token, only while the repository is private)

# Everything lives in main() and runs on the last line, so a download cut short in the middle
# of a `curl | sh` can never run half a script.
main() {
  set -eu
  repo="${CRABPLOY_REPO:-Blankeos/crabploy}" # override for a fork or a test
  server="" token="" code="" name="" version="" prefix="${HOME:-}/.local/bin" action="install" purge=0

  say() { printf '%s\n' "$*"; }
  fail() { printf 'error: %s\n' "$1" >&2; [ -n "${2:-}" ] && printf 'hint: %s\n' "$2" >&2; exit 1; }

  while [ $# -gt 0 ]; do
    case "$1" in
      --server) server="${2:-}"; shift 2 ;;
      --token) token="${2:-}"; shift 2 ;;
      --code) code="${2:-}"; shift 2 ;;
      --name) name="${2:-}"; shift 2 ;;
      --version) version="${2:-}"; shift 2 ;;
      --prefix) prefix="${2:-}"; shift 2 ;;
      --yes|-y) shift ;;
      --purge) purge=1; shift ;;
      uninstall) action="uninstall"; shift ;;
      -h|--help) sed -n '2,13p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
      *) fail "unknown option: $1" "Run with --help." ;;
    esac
  done
  [ -n "${HOME:-}" ] || fail "HOME is not set" "Set HOME, or pass --prefix."

  if [ "$action" = "uninstall" ]; then
    if [ -e "$prefix/crabploy" ]; then rm -f "$prefix/crabploy"; say "Removed $prefix/crabploy"; else say "Nothing to remove at $prefix/crabploy"; fi
    if [ "$purge" = 1 ]; then
      cfg="${CRABPLOY_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/crabploy}"
      rm -rf "$cfg"; say "Removed $cfg"
    else
      say "Your saved servers and keys are kept (use --purge to remove them)."
    fi
    exit 0
  fi

  # what machine is this?
  case "$(uname -s)" in
    Darwin) os=darwin ;;
    Linux) os=linux ;;
    *) fail "unsupported system: $(uname -s)" "The client supports macOS and Linux." ;;
  esac
  case "$(uname -m)" in
    x86_64|amd64) arch=amd64 ;;
    arm64|aarch64) arch=arm64 ;;
    *) fail "unsupported CPU: $(uname -m)" "The client supports amd64 and arm64." ;;
  esac

  if [ -n "${CRABPLOY_BASE_URL:-}" ]; then
    base="${CRABPLOY_BASE_URL%/}"
  elif [ -n "$version" ]; then
    base="https://github.com/$repo/releases/download/$version"
  else
    base="https://github.com/$repo/releases/latest/download"
  fi

  command -v curl >/dev/null 2>&1 || fail "curl is needed to download Crabploy" "Install curl and run this again."
  if command -v sha256sum >/dev/null 2>&1; then sum() { sha256sum "$1" | cut -d' ' -f1; }
  elif command -v shasum >/dev/null 2>&1; then sum() { shasum -a 256 "$1" | cut -d' ' -f1; }
  else fail "no sha256 tool found (sha256sum or shasum)" "Install coreutils or perl's shasum."; fi

  tmp="$(mktemp -d "${TMPDIR:-/tmp}/crabploy-install.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT INT TERM
  asset="crabploy-$os-$arch"
  say "Downloading $asset ..."
  fetch "$asset" "$tmp/$asset" || fail "could not download $asset (from $base)" "Check the version and your connection. If the repository is private, set CRABPLOY_DOWNLOAD_TOKEN to a GitHub token that can read it (see docs/guides/install.md)."
  fetch checksums.txt "$tmp/checksums.txt" || fail "could not download checksums.txt (from $base)"
  want="$(grep " $asset\$" "$tmp/checksums.txt" | cut -d' ' -f1 | head -n1)"
  [ -n "$want" ] || fail "no checksum listed for $asset" "The release may be incomplete."
  [ "$(sum "$tmp/$asset")" = "$want" ] || fail "checksum mismatch for $asset: not installing" "Try again; if it keeps happening, do not run this binary."

  mkdir -p "$prefix"
  old=""
  [ -x "$prefix/crabploy" ] && old="$("$prefix/crabploy" --version 2>/dev/null || true)"
  chmod +x "$tmp/$asset"
  mv -f "$tmp/$asset" "$prefix/crabploy"
  new="$("$prefix/crabploy" --version 2>/dev/null || echo crabploy)"
  if [ -n "$old" ] && [ "$old" != "$new" ]; then say "Upgraded: $old -> $new"
  elif [ -n "$old" ]; then say "Already up to date: $new"
  else say "Installed $new into $prefix"; fi

  case ":$PATH:" in
    *":$prefix:"*) ;;
    *) say ""; say "$prefix is not on your PATH. Add this to your shell profile:"; say "  export PATH=\"$prefix:\$PATH\"" ;;
  esac

  if [ -n "$server" ]; then
    [ -n "$token" ] || [ -n "$code" ] || fail "--server needs --code <setup code> (or --token <key>)" "The server installer printed the exact line to paste."
    say ""
    set -- login "$server"
    if [ -n "$code" ]; then set -- "$@" --code "$code"; else set -- "$@" --token "$token"; fi
    [ -n "$name" ] && set -- "$@" --name "$name"
    # Run through curl | sh, our stdin is the script itself, so a person types into the terminal.
    if [ -t 0 ] || [ ! -r /dev/tty ]; then
      "$prefix/crabploy" "$@" || fail "installed, but logging in failed" "Check the server URL, then run: crabploy login $server"
    else
      "$prefix/crabploy" "$@" </dev/tty || fail "installed, but logging in failed" "Check the server URL, then run: crabploy login $server"
    fi
  else
    say ""; say "Next: crabploy login <server-url>"
  fi
}

# --- downloading release assets ----------------------------------------------------------------
# This block is identical in install-client.sh and install-server.sh; scripts/test-installers.sh
# checks that. It uses $repo, $version, $base and $tmp from main.
#   Public repository, or CRABPLOY_BASE_URL set: plain download from $base.
#   Private repository: set CRABPLOY_DOWNLOAD_TOKEN to a GitHub token that can read the
#   repository contents. Assets are then downloaded through the GitHub API (the token is only
#   ever sent to the API host and is never printed).
fetch() { # fetch ASSET-NAME DEST-FILE
  if [ -n "${CRABPLOY_DOWNLOAD_TOKEN:-}" ] && [ -z "${CRABPLOY_BASE_URL:-}" ]; then
    rel="${CRABPLOY_API_URL:-https://api.github.com}/repos/$repo/releases"
    if [ -n "$version" ]; then rel="$rel/tags/$version"; else rel="$rel/latest"; fi
    if [ ! -s "$tmp/release.json" ]; then
      curl -fsSL -H "Authorization: Bearer $CRABPLOY_DOWNLOAD_TOKEN" -H "Accept: application/vnd.github+json" \
        "$rel" -o "$tmp/release.json" || return 1
    fi
    asset_api="$(tr ',' '\n' < "$tmp/release.json" | awk -v n="$1" '
      /"url" *: *"[^"]*\/releases\/assets\/[0-9]+"/ { u = $0; sub(/.*"url" *: *"/, "", u); sub(/".*/, "", u) }
      $0 ~ "\"name\" *: *\"" n "\"" { print u; exit }')"
    [ -n "$asset_api" ] || return 1
    curl -fsSL -H "Authorization: Bearer $CRABPLOY_DOWNLOAD_TOKEN" -H "Accept: application/octet-stream" \
      "$asset_api" -o "$2"
  else
    curl -fsSL "$base/$1" -o "$2"
  fi
}

main "$@"
