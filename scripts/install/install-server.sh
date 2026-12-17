#!/bin/sh
# Crabploy server installer. One paste, as root, on a fresh Linux VPS with Docker:
#   curl -fsSL <release-url>/install-server.sh | sudo sh -s -- --host deploy.example.com
# It checks the machine, installs `crabployd`, starts it under systemd, waits for TLS and prints
# the exact line to paste on your laptop. Safe to re-run: re-running is the upgrade.
#
# Flags:   --host HOST      the API hostname (needed the first time)
#          --email EMAIL    contact address for Let's Encrypt (optional)
#          --version vX.Y   pin a release (default: latest)
#          --install-docker install Docker with get.docker.com if it is missing
#          --new-key        make a new bootstrap key (replaces the old one)
#          --public-ip IP   this server's public IPv4 address, for generated domains
#                           (domain = "auto"); detected when possible
#          --no-tls-wait    do not wait for the certificate before finishing
# Remove:  ... | sudo sh -s -- uninstall            (keeps your data and config)
#          ... | sudo sh -s -- uninstall --purge     (deletes data, containers and the network)
# Environment: CRABPLOY_BASE_URL (where releases live; default GitHub releases of Blankeos/crabploy)
#              CRABPLOY_DOWNLOAD_TOKEN (a GitHub token, only while the repository is private)

main() {
  set -eu
  repo="${CRABPLOY_REPO:-Blankeos/crabploy}" # override for a fork or a test
  host="" email="" version="" action="install" purge=0 yes=0 install_docker=0 tls_wait=1 new_key=0 public_ip=""
  bin=/usr/local/bin/crabployd
  conf=/etc/crabploy/server.toml
  data=/var/lib/crabploy
  unit=/etc/systemd/system/crabployd.service

  say() { printf '%s\n' "$*"; }
  step() { printf '\n== %s\n' "$*"; }
  warn() { printf 'warning: %s\n' "$*" >&2; }
  fail() { printf 'error: %s\n' "$1" >&2; [ -n "${2:-}" ] && printf 'next: %s\n' "$2" >&2; exit 1; }

  while [ $# -gt 0 ]; do
    case "$1" in
      --host) host="${2:-}"; shift 2 ;;
      --email) email="${2:-}"; shift 2 ;;
      --version) version="${2:-}"; shift 2 ;;
      --install-docker) install_docker=1; shift ;;
      --no-tls-wait) tls_wait=0; shift ;;
      --new-key) new_key=1; shift ;;
      --public-ip) public_ip="${2:-}"; shift 2 ;;
      --yes|-y) yes=1; shift ;;
      --purge) purge=1; shift ;;
      uninstall) action="uninstall"; shift ;;
      -h|--help) sed -n '2,19p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
      *) fail "unknown option: $1" "Run with --help." ;;
    esac
  done

  # --- 1. the machine -----------------------------------------------------------------------
  step "1/8 Checking this machine"
  [ "$(uname -s)" = "Linux" ] || fail "this installer is for Linux servers (this is $(uname -s))" "Use a Linux VPS."
  case "$(uname -m)" in
    x86_64|amd64) arch=amd64 ;;
    aarch64|arm64) arch=arm64 ;;
    *) fail "unsupported CPU: $(uname -m)" "Crabploy supports amd64 and arm64." ;;
  esac
  [ "$(id -u)" = "0" ] || fail "run this as root" "Put sudo before 'sh', exactly as in the pasted line."
  [ -d /run/systemd/system ] || fail "systemd was not found" "Crabploy runs as a systemd service. Use a systemd-based distro (Debian, Ubuntu, Fedora, ...)."
  say "ok: Linux $arch with systemd, running as root"

  if [ "$action" = "uninstall" ]; then
    uninstall_all
    exit 0
  fi

  # first run needs --host; later runs read it from the config
  if [ -z "$host" ] && [ -f "$conf" ]; then
    host="$(sed -n 's/^host *= *"\(.*\)"/\1/p' "$conf" | head -n1)"
  fi
  [ -n "$host" ] || fail "--host is needed the first time" "Example: ... | sudo sh -s -- --host deploy.example.com   (or --host auto to use a generated name, no DNS needed)"

  # the public address, for generated domains (domain = "auto"); --host auto needs it
  ip_val="$public_ip"
  [ -n "$ip_val" ] || ip_val="$(detect_public_ip)"
  if [ -n "$ip_val" ] && ! is_public_ipv4 "$ip_val"; then
    [ -z "$public_ip" ] || fail "--public-ip $public_ip is not a public IPv4 address" "Use this server's public address."
    ip_val=""
  fi
  auto_host=0
  if [ "$host" = "auto" ]; then
    [ -n "$ip_val" ] || fail "cannot work out this server's public IPv4 address, which --host auto needs" "Add --public-ip <address>, or use a real hostname with --host."
    auto_host=1
  fi

  # --- 2. Docker ----------------------------------------------------------------------------
  step "2/8 Docker"
  if ! docker_ok; then
    if [ "$install_docker" = 1 ]; then
      say "Installing Docker with get.docker.com ..."
      command -v curl >/dev/null 2>&1 || fail "curl is needed" "apt-get install -y curl  (or your distro's equivalent)"
      curl -fsSL https://get.docker.com | sh || fail "installing Docker failed" "Install Docker yourself (https://docs.docker.com/engine/install/) and run this again."
      systemctl enable --now docker >/dev/null 2>&1 || true
      docker_ok || fail "Docker was installed but is not answering" "Check: systemctl status docker"
    else
      fail "Docker is missing or not running" "Install it with: curl -fsSL https://get.docker.com | sh   (or add --install-docker to this command)"
    fi
  fi
  say "ok: Docker $(docker version --format '{{.Server.Version}}' 2>/dev/null || echo is running)"

  # --- 3. ports -----------------------------------------------------------------------------
  step "3/8 Ports 80 and 443"
  for p in 80 443; do
    owner="$(port_owner "$p")"
    if [ -n "$owner" ] && [ "$owner" != "crabployd" ]; then
      fail "port $p is already used by: $owner" "Stop it (for example: systemctl disable --now $owner) and run this again."
    fi
  done
  say "ok: free, or already held by crabployd"

  # --- 4. DNS -------------------------------------------------------------------------------
  step "4/8 DNS for $host"
  resolved="$(getent hosts "$host" 2>/dev/null | awk '{print $1}' | head -n1 || true)"
  if [ "$auto_host" = 1 ]; then
    say "ok: --host auto: the name is generated from $ip_val, so no DNS record is needed"
  elif [ -z "$resolved" ]; then
    warn "$host does not resolve yet. TLS will be issued as soon as it points at this machine; re-run this command then (it is safe)."
  elif have_local_ip "$resolved"; then
    say "ok: $host -> $resolved, which is an address of this machine"
  else
    warn "$host -> $resolved, which is not an address of this machine. Cloud servers often hide their public address, so this may be fine. If TLS does not become ready, point the DNS record at this server."
  fi

  # --- 5. the binary ------------------------------------------------------------------------
  step "5/8 Downloading crabployd"
  command -v curl >/dev/null 2>&1 || fail "curl is needed" "apt-get install -y curl"
  if [ -n "${CRABPLOY_BASE_URL:-}" ]; then base="${CRABPLOY_BASE_URL%/}"
  elif [ -n "$version" ]; then base="https://github.com/$repo/releases/download/$version"
  else base="https://github.com/$repo/releases/latest/download"; fi
  tmp="$(mktemp -d /tmp/crabploy-install.XXXXXX)"
  trap 'rm -rf "$tmp"' EXIT INT TERM
  case "$arch" in amd64) triple=x86_64-unknown-linux-musl ;; arm64) triple=aarch64-unknown-linux-musl ;; esac
  # cargo-dist names the archive crabployd-<target>.tar.gz and ships a .sha256 file next to it.
  asset="crabployd-$triple.tar.gz"
  fetch "$asset" "$tmp/$asset" || fail "could not download $asset (from $base)" "Check the version and your connection. If the repository is private, set CRABPLOY_DOWNLOAD_TOKEN to a GitHub token that can read it (see docs/guides/install.md)."
  fetch "$asset.sha256" "$tmp/$asset.sha256" || fail "could not download $asset.sha256 (from $base)" "The release may be incomplete."
  want="$(cut -d' ' -f1 "$tmp/$asset.sha256" | head -n1)"
  [ -n "$want" ] || fail "no checksum in $asset.sha256" "The release may be incomplete."
  [ "$(sha256sum "$tmp/$asset" | cut -d' ' -f1)" = "$want" ] || fail "checksum mismatch for $asset: not installing" "Try again; if it keeps happening, do not run this binary."
  mkdir -p "$tmp/unpack"
  tar -xzf "$tmp/$asset" -C "$tmp/unpack" || fail "could not unpack $asset" "Try again; the download may be damaged."
  newbin="$(find "$tmp/unpack" -type f -name crabployd | head -n1)"
  [ -n "$newbin" ] || fail "$asset does not contain crabployd" "The release may be incomplete."
  chmod +x "$newbin"
  old="$("$bin" --version 2>/dev/null || true)"
  new="$("$newbin" --version 2>/dev/null || true)"
  [ -n "$new" ] || fail "the downloaded binary does not run on this machine" "Check the CPU architecture ($arch)."
  if [ -n "$old" ] && [ "$old" = "$new" ]; then say "ok: $new is already installed"
  else
    install -m 0755 "$newbin" "$bin.new" && mv -f "$bin.new" "$bin"
    if [ -n "$old" ]; then say "ok: upgraded $old -> $new"; else say "ok: installed $new"; fi
  fi
  if [ "$auto_host" = 1 ]; then
    host="$("$bin" generated-host deploy "$ip_val")" || fail "could not generate a hostname for $ip_val"
    say "ok: the API will be served at $host"
  fi

  # --- 6. user, directories, config, service ------------------------------------------------
  step "6/8 Setting up the service"
  getent group docker >/dev/null 2>&1 || groupadd --system docker
  if ! id crabploy >/dev/null 2>&1; then
    useradd --system --home-dir "$data" --shell /usr/sbin/nologin --groups docker crabploy
  else
    usermod -aG docker crabploy
  fi
  install -d -m 0700 -o crabploy -g crabploy "$data"
  install -d -m 0755 /etc/crabploy
  key="" code=""
  if [ -f "$conf" ] && [ "$new_key" = 0 ]; then
    say "ok: $conf already exists (this server was set up before; the key is kept)"
  else
    set -- init --host "$host" --config "$conf" --data-dir "$data"
    [ -n "$email" ] && set -- "$@" --email "$email"
    [ -n "$ip_val" ] && set -- "$@" --public-ip "$ip_val"
    [ -f "$conf" ] && set -- "$@" --force
    out="$("$bin" "$@")" || fail "crabployd init failed" "Run it by hand to see why: $bin init --host $host"
    key="$(printf '%s\n' "$out" | sed -n 's/^Bootstrap key.*: \(cb_[0-9a-f]*\)$/\1/p')"
    [ -n "$key" ] || fail "could not read the bootstrap key from crabployd init"
    code="$(printf '%s\n' "$out" | sed -n 's/^Setup code.*: \([A-Z0-9]*-[A-Z0-9]*\)$/\1/p')"
  fi
  # a re-run can add (or, with --public-ip, change) the public address of an existing config
  if [ -n "$ip_val" ] && [ -z "$key" ]; then
    if ! grep -q '^public_ip' "$conf"; then
      printf 'public_ip = "%s"\n' "$ip_val" >> "$conf"
    elif [ -n "$public_ip" ]; then
      sed -i "s|^public_ip *=.*|public_ip = \"$ip_val\"|" "$conf"
    fi
  fi
  chown crabploy:crabploy "$conf"; chmod 0600 "$conf"
  cat > "$unit.new" <<UNIT
[Unit]
Description=Crabploy daemon (API, deploy engine and proxy)
After=network-online.target docker.service
Wants=network-online.target
Requires=docker.service

[Service]
User=crabploy
Group=crabploy
SupplementaryGroups=docker
ExecStart=$bin run --config $conf
Restart=on-failure
RestartSec=2
AmbientCapabilities=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
PrivateTmp=true
ProtectHome=true
ProtectSystem=strict
ReadWritePaths=$data

[Install]
WantedBy=multi-user.target
UNIT
  mv -f "$unit.new" "$unit"
  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q "Status: active"; then
    ufw allow 80/tcp >/dev/null && ufw allow 443/tcp >/dev/null && say "ok: opened ports 80 and 443 in ufw (it was active)"
  fi
  systemctl daemon-reload
  say "ok: user, directories, config and systemd unit are in place"

  # --- 7. start and wait ---------------------------------------------------------------------
  step "7/8 Starting crabployd"
  systemctl enable crabployd >/dev/null 2>&1 || true
  systemctl restart crabployd
  api_port="$(sed -n 's/^api_listen *= *"[^"]*:\([0-9]*\)"/\1/p' "$conf" | head -n1)"
  api_port="${api_port:-8787}"
  i=0
  until curl -fsS --max-time 2 "http://127.0.0.1:$api_port/v1/health" >/dev/null 2>&1; do
    i=$((i+1))
    [ "$i" -le 30 ] || fail "crabployd did not start" "See why: journalctl -u crabployd -n 50 --no-pager"
    sleep 1
  done
  say "ok: crabployd is answering"
  tls_ready=0
  if [ "$tls_wait" = 1 ]; then
    say "Waiting for the TLS certificate for $host (up to 2 minutes) ..."
    i=0
    while [ "$i" -lt 60 ]; do
      if curl -fsS --max-time 3 "https://$host/v1/health" >/dev/null 2>&1; then tls_ready=1; break; fi
      i=$((i+1)); sleep 2
    done
    if [ "$tls_ready" = 1 ]; then say "ok: https://$host is serving with a valid certificate"
    else warn "no valid certificate for $host yet. The most common reason is that its DNS record does not point at this server yet. Crabploy keeps trying; re-run this command when DNS is ready (it is safe), or check: journalctl -u crabployd -n 50 --no-pager"; fi
  fi

  # --- 8. the result ------------------------------------------------------------------------
  step "8/8 Done"
  say "crabployd $("$bin" --version 2>/dev/null | awk '{print $2}') is running at https://$host"
  if [ -n "$key" ]; then
    say ""
    inst_line="curl --proto '=https' --tlsv1.2 -LsSf $base/crabploy-installer.sh | sh"
    cli="\"\${CARGO_HOME:-\$HOME/.cargo}/bin/crabploy\""
    if [ -n "$code" ]; then
      say "Paste this on your laptop. It creates the first admin: you choose the username and password."
      say "The setup code works once."
      say ""
      say "  $inst_line && $cli login https://$host --code $code"
    else
      say "Paste this on your laptop (the key is shown once):"
      say ""
      say "  $inst_line && $cli login https://$host --token $key"
    fi
    say ""
    say "Logging in saves this server on your laptop. You can log in to other servers the same way and switch with: crabploy profiles, crabploy use <name>"
  else
    say ""
    say "The setup code and key were shown when this server was first set up and are not printed again."
    say "Already have an admin? Log in with: crabploy login https://$host"
    say "No admin yet and lost the code? Make a new one: re-run this command with --new-key (the old key and code stop working)."
    say "Lost the admin password? On this server: crabployd reset-admin --username <name>"
  fi
  if [ -n "$ip_val" ]; then
    say "No domain for an app yet? Put  domain = \"auto\"  in its crabploy.toml: it gets a generated name for $ip_val (no DNS needed)."
  fi
}

# --- helpers (defined as functions so main stays readable) -------------------------------------
docker_ok() { command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; }

# the process name listening on TCP port $1, or nothing
port_owner() {
  if command -v ss >/dev/null 2>&1; then
    ss -H -ltnp "sport = :$1" 2>/dev/null | sed -n 's/.*users:(("\([^"]*\)".*/\1/p' | head -n1
  elif command -v lsof >/dev/null 2>&1; then
    lsof -nP -iTCP:"$1" -sTCP:LISTEN 2>/dev/null | awk 'NR==2 {print $1}'
  fi
}

# the address this machine uses to reach the internet (empty if it cannot be worked out)
detect_public_ip() {
  command -v ip >/dev/null 2>&1 || return 0
  ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9][0-9.]*\).*/\1/p' | head -n1
}

# true for an IPv4 address that is not private, loopback, link-local or carrier-grade NAT
is_public_ipv4() {
  printf '%s' "$1" | awk -F. '
    NF != 4 { exit 1 }
    { for (i = 1; i <= 4; i++) if ($i !~ /^[0-9]+$/ || $i > 255) exit 1 }
    $1 == 10 || $1 == 127 || $1 == 0 || $1 >= 224 { exit 1 }
    $1 == 169 && $2 == 254 { exit 1 }
    $1 == 172 && $2 >= 16 && $2 <= 31 { exit 1 }
    $1 == 192 && $2 == 168 { exit 1 }
    $1 == 100 && $2 >= 64 && $2 <= 127 { exit 1 }
    { exit 0 }'
}

have_local_ip() {
  if command -v ip >/dev/null 2>&1; then ip -o addr 2>/dev/null | grep -qw "$1"; else hostname -I 2>/dev/null | tr ' ' '\n' | grep -qx "$1"; fi
}

confirm() { # $1 = prompt; reads from the terminal because stdin is the script itself
  [ "$yes" = 1 ] && return 0
  if [ -r /dev/tty ]; then
    printf '%s [y/N] ' "$1" > /dev/tty
    read -r a < /dev/tty
    case "$a" in y|Y|yes) return 0 ;; esac
  fi
  return 1
}

uninstall_all() {
  step "Removing Crabploy"
  systemctl disable --now crabployd >/dev/null 2>&1 || true
  rm -f "$unit" "$bin"
  systemctl daemon-reload || true
  say "ok: stopped and removed the service and the binary"
  if [ "$purge" = 1 ]; then
    confirm "This deletes ALL Crabploy data, config, apps (containers) and the network. Continue?" \
      || fail "not confirmed, nothing more was removed" "Add --yes to skip the question."
    if docker_ok; then
      docker ps -aq --filter label=crabploy.kind=app 2>/dev/null | xargs -r docker rm -f >/dev/null 2>&1 || true
      docker network rm crabploy >/dev/null 2>&1 || true
    fi
    rm -rf /etc/crabploy "$data"
    userdel crabploy >/dev/null 2>&1 || true
    say "ok: data, config, containers, network and user removed"
  else
    say "Your data ($data), config (/etc/crabploy) and app containers are kept."
    say "App containers keep running, but nothing proxies to them until crabployd is installed again."
  fi
}

# --- downloading release assets ----------------------------------------------------------------
# scripts/test-installers.sh extracts this block and tests it on its own. It uses $repo, $version, $base and $tmp from main.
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
