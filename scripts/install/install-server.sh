#!/bin/sh
# Crabploy server installer. One paste, as root, on a fresh Linux VPS:
#   curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh
# In a terminal it walks you through a few questions (a wizard), then installs `crabployd`, starts
# it under systemd and prints the exact line to paste on your laptop. With flags (--host ...), with
# --yes, or without a terminal (CI, an agent) it never asks anything. Safe to re-run: re-running is
# the upgrade.

usage() {
  cat <<'HELP'
Crabploy server installer

  curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh                       (the wizard, in a terminal)
  curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh -s -- --host HOST     (no questions)

Flags:   --host HOST        the server's address. 'auto' makes a free generated one (no DNS needed).
                            Given, the installer never asks anything (needed the first time without the wizard).
         --email EMAIL      contact address for Let's Encrypt (optional)
         --admin EMAIL      the first account (the Owner), made here; you sign in with this
                            email. Its password comes from
                            --admin-password-stdin, --admin-password-file or CRABPLOY_ADMIN_PASSWORD;
                            without one a strong password is generated and printed once.
                            (The wizard asks for both. Automated installs without --admin get a
                            one-time setup code instead, for creating the account from the laptop.)
         --admin-password-stdin       read the admin password from one line of standard input
                                      (when the script is run from a file, not piped from curl)
         --admin-password-file PATH   read the admin password from the first line of PATH
         --version vX.Y     pin a release (default: latest)
         --install-docker   install Docker with get.docker.com if it is missing
         --new-key          make a new bootstrap key and setup code (replaces the old ones)
         --public-ip IP     this server's public IPv4 address, for generated domains
                            (domain = "auto"); detected when possible
         --no-tls-wait      do not wait for the certificate before finishing
         --skip-dns-check   do not check that your domain points at this server (also CRABPLOY_SKIP_DNS_CHECK=1)
         --yes, -y          answer yes to questions, never ask
         --non-interactive  never ask (this is also the case when there is no terminal)
         --verbose          show the output of the steps (Docker install, systemd)
Remove:  ... | sudo sh -s -- uninstall            (keeps your data and config)
         ... | sudo sh -s -- uninstall --purge     (deletes data, containers and the network)
Environment: CRABPLOY_BASE_URL (where releases live; default GitHub releases of Blankeos/crabploy)
             CRABPLOY_DOWNLOAD_TOKEN (a GitHub token, only while the repository is private)
             CRABPLOY_SKIP_DNS_CHECK=1 (same as --skip-dns-check)
             CRABPLOY_ADMIN_PASSWORD (the --admin password; read once, then removed from the environment)
             NO_COLOR (no colours)
HELP
}

main() {
  set -eu
  repo="${CRABPLOY_REPO:-Blankeos/crabploy}" # override for a fork or a test
  docs="https://crabploy.carloantonioct.workers.dev" # the docs site (crabploy_types::DOCS_URL)
  host="" email="" version="" action="install" purge=0 yes=0 install_docker=0 tls_wait=1 new_key=0 public_ip=""
  admin="" never_ask=0 verbose=0 wiz=0 want_backups=0 skip_dns=0
  admin_pw="" admin_pw_stdin=0 admin_pw_file=""
  # the admin password from the environment is read once and removed, so nothing started from here sees it
  if [ -n "${CRABPLOY_ADMIN_PASSWORD:-}" ]; then admin_pw="$CRABPLOY_ADMIN_PASSWORD"; fi
  unset CRABPLOY_ADMIN_PASSWORD
  case "${CRABPLOY_SKIP_DNS_CHECK:-}" in 1|y|yes|true) skip_dns=1 ;; esac
  bin=/usr/local/bin/crabployd
  conf=/etc/crabploy/server.toml
  data=/var/lib/crabploy
  unit=/etc/systemd/system/crabployd.service

  while [ $# -gt 0 ]; do
    case "$1" in
      --host) host="${2:-}"; shift 2 ;;
      --email) email="${2:-}"; shift 2 ;;
      --admin) admin="${2:-}"; shift 2 ;;
      --admin-password-stdin) admin_pw_stdin=1; shift ;;
      --admin-password-file) admin_pw_file="${2:-}"; shift 2 ;;
      --version) version="${2:-}"; shift 2 ;;
      --install-docker) install_docker=1; shift ;;
      --no-tls-wait) tls_wait=0; shift ;;
      --skip-dns-check) skip_dns=1; shift ;;
      --new-key) new_key=1; shift ;;
      --public-ip) public_ip="${2:-}"; shift 2 ;;
      --yes|-y) yes=1; shift ;;
      --non-interactive) never_ask=1; shift ;;
      --verbose) verbose=1; shift ;;
      --purge) purge=1; shift ;;
      uninstall) action="uninstall"; shift ;;
      -h|--help) usage; exit 0 ;;
      *) pre_fail "unknown option: $1" "Run with --help." ;;
    esac
  done
  setup_output
  if [ "$admin_pw_stdin" = 1 ]; then
    IFS= read -r admin_pw || [ -n "$admin_pw" ] || pre_fail "--admin-password-stdin: nothing on standard input" "Pipe the password in, for example from a file: sudo sh install-server.sh --admin NAME --admin-password-stdin < pw.txt"
  elif [ -n "$admin_pw_file" ]; then
    [ -r "$admin_pw_file" ] || pre_fail "cannot read $admin_pw_file" "Check the path given to --admin-password-file."
    IFS= read -r admin_pw < "$admin_pw_file" || [ -n "$admin_pw" ] || pre_fail "$admin_pw_file is empty" "Put the password on its first line."
  fi
  if [ -n "$admin_pw" ] && [ -z "$admin" ]; then
    pre_fail "an admin password was given without --admin EMAIL" "Add --admin <your email>."
  fi
  if [ -n "$admin_pw" ] && [ "${#admin_pw}" -lt 10 ]; then
    pre_fail "the admin password needs at least 10 characters" "Choose a longer one."
  fi

  # The wizard asks questions only when a person is there to answer them: a terminal can be opened
  # (stdin is the script itself when it is piped from curl, so questions go to /dev/tty), nothing
  # said "do not ask", and no --host was given (a given host means the whole command is spelled out).
  if [ "$action" = "install" ] && [ "$yes" = 0 ] && [ "$never_ask" = 0 ] && [ -z "$host" ] && tty_ok; then
    wiz=1
  fi

  tmp="$(mktemp -d /tmp/crabploy-install.XXXXXX)"
  trap 'rm -rf "$tmp"' EXIT INT TERM

  if [ "$wiz" = 1 ]; then
    banner
  fi

  # --- 1. the machine -----------------------------------------------------------------------
  step "Checking this machine"
  [ "$(uname -s)" = "Linux" ] || fail "this installer is for Linux servers (this is $(uname -s))" "Use a Linux VPS."
  case "$(uname -m)" in
    x86_64|amd64) arch=amd64 ;;
    aarch64|arm64) arch=arm64 ;;
    *) fail "unsupported CPU: $(uname -m)" "Crabploy supports amd64 and arm64." ;;
  esac
  [ "$(id -u)" = "0" ] || fail "run this as root" "Put sudo before 'sh', exactly as in the pasted line."
  [ -d /run/systemd/system ] || fail "systemd was not found" "Crabploy runs as a systemd service. Use a systemd-based distro (Debian, Ubuntu, Fedora, ...)."
  ok "Linux $arch with systemd, running as root"

  if [ "$action" = "uninstall" ]; then
    uninstall_all
    exit 0
  fi

  # without the wizard the host must be known before anything else is touched
  if [ "$wiz" = 0 ] && [ -z "$host" ] && ! [ -f "$conf" ]; then
    fail "no host was given" "Run it in a terminal for the wizard, or: ... | sudo sh -s -- --host deploy.example.com   (or --host auto for a generated name, no DNS needed)"
  fi

  installed_before=0
  [ -f "$conf" ] && [ -x "$bin" ] && installed_before=1
  fresh=1 # a first setup (or --new-key): the questions about the admin and backups apply
  [ -f "$conf" ] && [ "$new_key" = 0 ] && fresh=0

  # Docker
  if ! docker_ok; then
    if [ "$install_docker" = 0 ] && [ "$wiz" = 1 ]; then
      bad "Docker is not installed (or not running)"
      if ask_yn "Install Docker now with get.docker.com?" y; then install_docker=1; fi
    fi
    if [ "$install_docker" = 1 ]; then
      say "Installing Docker with get.docker.com (this takes a minute) ..."
      command -v curl >/dev/null 2>&1 || fail "curl is needed" "apt-get install -y curl  (or your distro's equivalent)"
      run_quiet "$tmp/docker-install.log" sh -c 'curl -fsSL --proto =https --tlsv1.2 https://get.docker.com | sh' \
        || fail "installing Docker failed" "Install Docker yourself (https://docs.docker.com/engine/install/) and run this again."
      systemctl enable --now docker >/dev/null 2>&1 || true
      docker_ok || fail "Docker was installed but is not answering" "Check: systemctl status docker"
    else
      fail "Docker is missing or not running" "Install it with: curl -fsSL https://get.docker.com | sh   (or add --install-docker to this command)"
    fi
  fi
  ok "Docker $(docker version --format '{{.Server.Version}}' 2>/dev/null || echo is running)"
  # Building an app's Dockerfile on the server (`build = "."`) needs the buildx plugin; deploying
  # an image does not, so a missing plugin is a warning and not a stop.
  if ! docker buildx version >/dev/null 2>&1; then
    warn "Docker's buildx plugin is not installed: deploys of ready-made images work, but \`build = \".\"\` will not. Install it with: apt-get install -y docker-buildx-plugin  (or your distro's equivalent)"
  fi

  # ports 80 and 443
  for p in 80 443; do
    owner="$(port_owner "$p")"
    if [ -n "$owner" ] && [ "$owner" != "crabployd" ]; then
      fail "port $p is already used by: $owner" "Stop it (for example: systemctl disable --now $owner) and run this again."
    fi
  done
  ok "ports 80 and 443 are free, or already held by crabployd"

  # the public address, for generated domains (domain = "auto"); --host auto needs it
  ip_val="$public_ip"
  [ -n "$ip_val" ] || ip_val="$(detect_public_ip)"
  if [ -n "$ip_val" ] && ! is_public_ipv4 "$ip_val"; then
    [ -z "$public_ip" ] || fail "--public-ip $public_ip is not a public IPv4 address" "Use this server's public address."
    ip_val=""
  fi
  if [ -n "$ip_val" ]; then ok "this server's public address is $ip_val"
  else note "could not work out a public IPv4 address (generated addresses need one)"; fi

  # --- 2. the server's address --------------------------------------------------------------
  if [ -f "$conf" ] && [ -z "$host" ]; then
    host="$(sed -n 's/^host *= *"\(.*\)"/\1/p' "$conf" | head -n1)"
  fi
  if [ "$wiz" = 1 ] && [ "$installed_before" = 1 ] && [ "$new_key" = 0 ]; then
    # --- already installed: offer the upgrade, ask nothing else
    step "Crabploy is already installed here"
    note "version $("$bin" --version 2>/dev/null | awk '{print $2}'), reachable at https://$host"
    ask_yn "Check for a newer release and upgrade? (your data and key are kept)" y || { say "Nothing changed."; exit 0; }
  elif [ -z "$host" ] && [ "$wiz" = 1 ]; then
    step "Where will your server live?"
    say "  This is the address of Crabploy itself. Each app can still get its own domain later."
    say ""
    if [ -n "$ip_val" ]; then
      say "  1) A free generated address            no domain or DNS needed, good to start and to try it out"
      say "  2) My own domain                       like deploy.example.com, you point it at this server"
      choose 1 2
    else
      note "no public address was found, so the generated address is not available here"
      say "  2) My own domain                       like deploy.example.com, you point it at this server"
      choose 2 2
    fi
    if [ "$REPLY" = 1 ]; then
      host="auto"
    else
      say ""
      say "  Point an A record for your domain at this server (${ip_val:-its IP address}) first, so HTTPS can be issued."
      n=0
      while [ -z "$host" ]; do
        n=$((n+1)); [ "$n" -le 3 ] || fail "no valid domain was given" "Run this again with: ... | sudo sh -s -- --host deploy.example.com"
        ask "Your domain" "deploy.example.com"
        if valid_hostname "$REPLY"; then host="$REPLY"; else bad "'$REPLY' does not look like a domain name"; fi
      done
      [ -n "$email" ] || { ask "Email for certificate notices (optional)" "skip"; [ "$REPLY" = "skip" ] || email="$REPLY"; }
    fi
  fi
  [ -n "$host" ] || fail "no host was given" "Run it in a terminal for the wizard, or: ... | sudo sh -s -- --host deploy.example.com   (or --host auto for a generated name, no DNS needed)"
  auto_host=0
  if [ "$host" = "auto" ]; then
    [ -n "$ip_val" ] || fail "cannot work out this server's public IPv4 address, which --host auto needs" "Add --public-ip <address>, or use a real hostname with --host."
    auto_host=1
  fi
  if [ "$auto_host" = 0 ] && ! { [ "$wiz" = 1 ] && [ "$fresh" = 0 ]; }; then
    # your own domain (not an upgrade through the wizard, where the address already works): its DNS
    # record has to point at this server before a certificate can be issued
    dns_check
  fi
  if [ "$auto_host" = 1 ]; then
    ok "generated address: the name is made from $ip_val, so no DNS record is needed"
  fi

  # --- 3. the first admin and backups (first install only) ---------------------------------------
  if [ "$wiz" = 1 ] && [ "$fresh" = 1 ] && [ -z "$admin" ]; then
    step "Create your admin account"
    say "  You sign in with your email and a password. It is the Owner: it can do everything on this server."
    n=0
    while [ -z "$admin" ]; do
      n=$((n+1)); [ "$n" -le 3 ] || fail "no valid email was given" "Run this again, or use --admin EMAIL."
      ask "Your email" ""
      if valid_email "$REPLY"; then admin="$(lower "$REPLY")"; else bad "that is not an email address, like you@example.com"; fi
    done
    n=0
    while :; do
      n=$((n+1)); [ "$n" -le 3 ] || fail "no password was set" "Run this again; press Enter at the password question to get a generated one."
      ask_secret "Password (10+ characters, or Enter to generate one)"
      if [ -z "$REPLY" ]; then admin_pw=""; note "a strong password will be generated and shown once at the end"; break; fi
      if [ "${#REPLY}" -lt 10 ]; then bad "a password needs at least 10 characters"; continue; fi
      first="$REPLY"
      ask_secret "Type it again"
      if [ "$REPLY" = "$first" ]; then admin_pw="$first"; first=""; ok "password set"; break; fi
      first=""; bad "the two passwords do not match, try again"
    done
  fi
  if [ -n "$admin" ] && ! valid_email "$admin"; then
    fail "--admin $admin is not an email address" "Accounts sign in with an email: --admin you@example.com."
  fi
  [ -z "$admin" ] || admin="$(lower "$admin")"
  if [ "$wiz" = 1 ] && [ "$fresh" = 1 ]; then
    step "Backups"
    say "  Crabploy can send an encrypted daily copy of this server's state to S3-compatible storage"
    say "  (Cloudflare R2, Backblaze B2, AWS S3, MinIO). It is set up from your laptop after you log in."
    if ask_yn "Show me how, at the end?" y; then want_backups=1; fi
  fi

  # --- 4. summary and go ------------------------------------------------------------------------
  if [ "$wiz" = 1 ] && [ "$fresh" = 1 ]; then
    step "Ready to install"
    if [ "$auto_host" = 1 ]; then say "  • Server address: a free generated one for $ip_val"; else say "  • Server address: https://$host (your domain)"; fi
    if [ -n "$admin_pw" ]; then say "  • Admin account: $admin (the Owner), with the password you chose"
    else say "  • Admin account: $admin (the Owner), with a generated password shown once at the end"; fi
    say "  • Crabploy runs as a systemd service; apps and the proxy run in Docker"
    ask_yn "Install now?" y || { say "Nothing was installed."; exit 0; }
  fi

  # --- 5. the binary ------------------------------------------------------------------------
  # Already installed, with a crabployd that can upgrade itself (ADR 0036): use that, so a re-run
  # gets the same backup, migration check and automatic rollback as `crabployd upgrade`.
  if [ "$installed_before" = 1 ] && [ "$new_key" = 0 ] && [ -z "${CRABPLOY_BASE_URL:-}" ] \
     && "$bin" --help 2>/dev/null | grep -q "crabployd upgrade"; then
    step "Upgrading"
    set -- upgrade --config "$conf"
    [ -n "$version" ] && set -- "$@" --version "$version" --force
    if "$bin" "$@"; then exit 0; fi
    fail "the upgrade did not complete" "What happened is above (and in $data/upgrade/status.json). Your data and the previous version were kept."
  fi
  step "Installing"
  command -v curl >/dev/null 2>&1 || fail "curl is needed" "apt-get install -y curl"
  if [ -n "${CRABPLOY_BASE_URL:-}" ]; then base="${CRABPLOY_BASE_URL%/}"
  elif [ -n "$version" ]; then base="https://github.com/$repo/releases/download/$version"
  else base="https://github.com/$repo/releases/latest/download"; fi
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
  ok "downloaded and checked $new (checksum matches)"
  if [ -n "$old" ] && [ "$old" = "$new" ]; then ok "$new is already installed"
  else
    install -m 0755 "$newbin" "$bin.new" && mv -f "$bin.new" "$bin"
    if [ -n "$old" ]; then ok "upgraded $old -> $new"; else ok "installed $new"; fi
  fi
  if [ "$auto_host" = 1 ]; then
    host="$("$bin" generated-host deploy "$ip_val")" || fail "could not generate a hostname for $ip_val"
    ok "the API will be served at $host"
  fi

  # --- 6. user, directories, config, service ------------------------------------------------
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
    ok "$conf already exists (this server was set up before; the key is kept)"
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
  # server.env: the sign-in providers' client credentials (ADR 0039), next to server.toml. Made
  # empty here so crabployd (the service user) can fill it; `crabployd auth set` edits it.
  env_file=/etc/crabploy/server.env
  if [ ! -e "$env_file" ]; then
    printf '%s\n' "# Crabploy server secrets (ADR 0039). Read by crabployd at start and whenever this file changes." \
      "# Edit by hand, or with \`sudo crabployd auth set KEY=value\` / \`auth unset KEY\`. Keep it mode 600." > "$env_file"
  fi
  chown crabploy:crabploy "$env_file"; chmod 0600 "$env_file"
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
LimitNOFILE=65536
RestartSec=2
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
PrivateTmp=true
ProtectHome=true
ProtectSystem=strict
ReadWritePaths=$data
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
LockPersonality=true
RestrictRealtime=true
RestrictSUIDSGID=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
UMask=0077
# The docker group can start a privileged container, so this account is as powerful as root
# whatever the options above say: they limit mistakes, not someone who took over the daemon.

[Install]
WantedBy=multi-user.target
UNIT
  mv -f "$unit.new" "$unit"
  # Upgrades asked for through the API (`crabploy server upgrade`, the dashboard): the daemon
  # writes a request file, this path unit sees it and runs `crabployd upgrade` as root (ADR 0036).
  cat > /etc/systemd/system/crabployd-upgrade.service <<UNIT
[Unit]
Description=Crabploy upgrade asked for through the API (ADR 0036)

[Service]
Type=oneshot
ExecStart=$bin upgrade --from-request --config $conf
UNIT
  cat > /etc/systemd/system/crabployd-upgrade.path <<UNIT
[Unit]
Description=Crabploy: start an upgrade the Owner asked for

[Path]
PathExists=$data/upgrade/request.json
Unit=crabployd-upgrade.service

[Install]
WantedBy=multi-user.target
UNIT
  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q "Status: active"; then
    ufw allow 80/tcp >/dev/null && ufw allow 443/tcp >/dev/null && ok "opened ports 80 and 443 in ufw (it was active)"
  fi
  systemctl daemon-reload
  ok "user, directories, config and systemd unit are in place"

  # the first admin, made here, before the daemon starts (as the service user, so the data files
  # belong to it). The bootstrap key and the setup code stop working once an admin exists.
  admin_made=0 admin_pw_shown=""
  if [ -n "$admin" ] && [ -n "$key" ]; then
    if [ -n "$admin_pw" ]; then
      # the password goes in on standard input (printf is a shell builtin), never on a command line
      admin_out="$(printf '%s\n' "$admin_pw" | as_crabploy "$bin" create-owner --email "$admin" --config "$conf" 2>&1)" \
        || fail "could not create the admin $admin" "$admin_out"
    else
      admin_out="$(as_crabploy "$bin" reset-admin --email "$admin" --config "$conf" 2>&1)" \
        || fail "could not create the admin $admin" "Try by hand: $bin reset-admin --email $admin   ($admin_out)"
      admin_pw_shown="$(printf '%s\n' "$admin_out" | sed -n 's/.*after logging in): \(.*\)$/\1/p' | head -n1)"
      [ -n "$admin_pw_shown" ] || fail "the admin was created but its password could not be read" "Set a new one: $bin reset-admin --email $admin"
    fi
    admin_pw="" admin_out=""
    admin_made=1
    ok "created the admin account $admin (the Owner)"
  elif [ -n "$admin" ]; then
    note "--admin only applies to a first setup (or with --new-key); this server already has its accounts"
  fi

  # --- 7. start and wait ---------------------------------------------------------------------
  step "Starting Crabploy"
  systemctl enable crabployd >/dev/null 2>&1 || true
  systemctl enable --now crabployd-upgrade.path >/dev/null 2>&1 || true
  systemctl restart crabployd
  api_port="$(sed -n 's/^api_listen *= *"[^"]*:\([0-9]*\)"/\1/p' "$conf" | head -n1)"
  api_port="${api_port:-8787}"
  i=0
  until curl -fsS --max-time 2 "http://127.0.0.1:$api_port/v1/health" >/dev/null 2>&1; do
    i=$((i+1))
    [ "$i" -le 30 ] || fail "crabployd did not start" "See why: journalctl -u crabployd -n 50 --no-pager"
    sleep 1
  done
  ok "crabployd is answering"
  tls_ready=0
  if [ "$tls_wait" = 1 ]; then
    say "Waiting for the TLS certificate for $host (up to 2 minutes) ..."
    i=0
    while [ "$i" -lt 60 ]; do
      if curl -fsS --max-time 3 "https://$host/v1/health" >/dev/null 2>&1; then tls_ready=1; break; fi
      i=$((i+1)); sleep 2
    done
    if [ "$tls_ready" = 1 ]; then ok "https://$host is serving with a valid certificate"
    else warn "no valid certificate for $host yet. The most common reason is that its DNS record does not point at this server yet. Crabploy keeps trying; re-run this command when DNS is ready (it is safe), or check: journalctl -u crabployd -n 50 --no-pager"; fi
  fi

  # --- 8. the result ------------------------------------------------------------------------
  step "Done"
  ok "crabployd $("$bin" --version 2>/dev/null | awk '{print $2}') is running at https://$host"
  # the laptop: install the CLI, then log in. The installer adds its folder to PATH for NEW
  # terminals, so the login runs in a new one (or after the `source` line the installer prints).
  inst_line="curl -fsSL $base/crabploy-installer.sh | sh"
  laptop_steps() { # laptop_steps LOGIN-ARGS
    say ""
    say "On your laptop:"
    say ""
    say "  1. Install the CLI:     $inst_line"
    say "  2. In a new terminal:   crabploy login https://$host$1"
  }
  if [ "$admin_made" = 1 ]; then
    say ""
    say "Your admin account:"
    say ""
    say "  email     $admin"
    if [ -n "$admin_pw_shown" ] && [ -t 1 ]; then
      say "  password  $admin_pw_shown"
      say ""
      say "Save this password now: it is shown once. Change it after logging in: crabploy user passwd"
    elif [ -n "$admin_pw_shown" ]; then
      # no terminal (cloud-init, CI, an agent): the output is probably kept in a log, so the
      # password goes to a file only root can read instead
      pw_file=/root/crabploy-admin-password
      if ! ( umask 077; rm -f "$pw_file"; printf '%s\n' "$admin_pw_shown" > "$pw_file" ); then
        fail "could not save the generated password" "Set a new one: $bin reset-admin --email $admin"
      fi
      say "  password  in $pw_file (readable by root only; not printed, because this output may be logged)"
      say ""
      say "Read it with: sudo cat $pw_file   then delete the file. Change it after logging in: crabploy user passwd"
    fi
    admin_pw_shown=""
    laptop_steps ""
    say ""
    say "The login asks for your email and password."
    say "Optional: Google or GitHub sign-in -> $docs/sign-in/"
  elif [ -n "$key" ]; then
    if [ -n "$code" ]; then
      say ""
      say "No admin account was made (an automated install without --admin). The login below creates it:"
      say "you give your email and choose a password there. The setup code works once."
      laptop_steps " --code $code"
    else
      say ""
      say "No admin account was made. Log in with the bootstrap key (shown once):"
      laptop_steps " --token $key"
    fi
  else
    say ""
    say "The setup code and key were shown when this server was first set up and are not printed again."
    say "Already have an admin? Log in with: crabploy login https://$host"
    say "No admin yet and lost the code? Make a new one: re-run this command with --new-key (the old key and code stop working)."
    say "Lost the admin password? On this server: crabployd reset-admin --email <your email>"
  fi
  if [ -n "$key" ]; then
    say ""
    say "Logging in saves this server on your laptop. You can log in to other servers the same way and switch with: crabploy profiles, crabploy use <name>"
  fi
  if [ "$want_backups" = 1 ]; then
    say ""
    say "Backups, once you are logged in (an S3-compatible bucket, for example Cloudflare R2):"
    say ""
    say "  crabploy backup init --endpoint https://<account>.r2.cloudflarestorage.com --bucket my-backups"
    say ""
    say "The steps are in docs/guides/backups.md (Blankeos/crabploy)."
  fi
  if [ -n "$ip_val" ]; then
    say ""
    say "No domain for an app yet? Put  domain = \"auto\"  in its crabploy.toml: it gets a generated name for $ip_val (no DNS needed)."
  fi
}

# --- output (colours and icons only on a terminal) ---------------------------------------------
setup_output() {
  if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != "dumb" ]; then
    esc="$(printf '\033')"
    c_green="${esc}[32m" c_red="${esc}[31m" c_yellow="${esc}[33m" c_dim="${esc}[2m" c_bold="${esc}[1m" c_off="${esc}[0m"
  else
    c_green="" c_red="" c_yellow="" c_dim="" c_bold="" c_off=""
  fi
  if [ -t 1 ]; then mark_ok="✓" mark_bad="✗" mark_warn="!" mark_step="▸" mark_dot="·" mark_arrow="→"
  else mark_ok="ok:" mark_bad="error:" mark_warn="warning:" mark_step="==" mark_dot="-" mark_arrow="->"; fi
}
say() { printf '%s\n' "$*"; }
step() { printf '\n%s%s %s%s\n' "$c_bold" "$mark_step" "$*" "$c_off"; }
ok() { printf '  %s%s%s %s\n' "$c_green" "$mark_ok" "$c_off" "$*"; }
note() { printf '  %s%s %s%s\n' "$c_dim" "$mark_dot" "$*" "$c_off"; }
bad() { printf '  %s%s%s %s\n' "$c_red" "$mark_bad" "$c_off" "$*"; }
warn() { printf '  %s%s%s %s\n' "$c_yellow" "$mark_warn" "$c_off" "$*" >&2; }
fail() { printf '\n  %s%s%s %s\n' "$c_red" "$mark_bad" "$c_off" "$1" >&2; [ -z "${2:-}" ] || printf '    next: %s\n' "$2" >&2; exit 1; }
pre_fail() { printf 'error: %s\n' "$1" >&2; [ -z "${2:-}" ] || printf 'next: %s\n' "$2" >&2; exit 1; }

banner() {
  printf '\n%s🦀 Crabploy server setup%s\n' "$c_bold" "$c_off"
  printf '%s   A few questions, then it is installed. Press Enter to accept the answer in [brackets].%s\n' "$c_dim" "$c_off"
}

# --- questions (read from the terminal: stdin is the script itself when it is piped from curl) ---
tty_ok() { ( : </dev/tty ) 2>/dev/null && ( : >/dev/tty ) 2>/dev/null; }

tty_print() { printf '%s' "$1" >/dev/tty; }

read_line() { # sets REPLY; Ctrl-D (end of input) cancels
  if ! IFS= read -r REPLY </dev/tty; then
    printf '\n' >/dev/tty
    fail "cancelled (no more input)" "Run it again when you are ready."
  fi
}

ask() { # ask QUESTION DEFAULT -> REPLY
  if [ -n "$2" ]; then printf '  %s%s%s [%s] ' "$c_bold" "$1" "$c_off" "$2" >/dev/tty
  else printf '  %s%s%s: ' "$c_bold" "$1" "$c_off" >/dev/tty; fi
  read_line
  [ -n "$REPLY" ] || REPLY="$2"
}

ask_secret() { # ask_secret QUESTION -> REPLY, typed without echo
  # echo off before the prompt shows, so even fast typing (or a paste) is never displayed
  stty -echo </dev/tty 2>/dev/null || true
  printf '  %s%s%s: ' "$c_bold" "$1" "$c_off" >/dev/tty
  if ! IFS= read -r REPLY </dev/tty; then
    stty echo </dev/tty 2>/dev/null || true
    printf '\n' >/dev/tty
    fail "cancelled (no more input)" "Run it again when you are ready."
  fi
  stty echo </dev/tty 2>/dev/null || true
  printf '\n' >/dev/tty
}

ask_yn() { # ask_yn QUESTION y|n -> exit status 0 for yes
  d="$2"; hint="Y/n"; [ "$d" = n ] && hint="y/N"
  tries=0
  while [ "$tries" -lt 3 ]; do
    tries=$((tries+1))
    printf '  %s%s%s [%s] ' "$c_bold" "$1" "$c_off" "$hint" >/dev/tty
    read_line
    case "${REPLY:-$d}" in y|Y|yes|YES|Yes) return 0 ;; n|N|no|NO|No) return 1 ;; esac
  done
  [ "$d" = y ]
}

choose() { # choose DEFAULT MAX -> REPLY is a number from 1 to MAX
  tries=0
  while [ "$tries" -lt 3 ]; do
    tries=$((tries+1))
    printf '\n  %sChoose%s [%s] ' "$c_bold" "$c_off" "$1" >/dev/tty
    read_line
    [ -n "$REPLY" ] || REPLY="$1"
    case "$REPLY" in
      [1-9]) [ "$REPLY" -le "$2" ] && return 0 ;;
    esac
    bad "type a number from 1 to $2"
  done
  REPLY="$1"
}

valid_hostname() { # a DNS name with at least one dot (not 'auto', not an IP address)
  printf '%s' "$1" | awk '
    length($0) > 253 || length($0) < 4 { exit 1 }
    $0 !~ /^[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$/ { exit 1 }
    $0 ~ /^[0-9.]+$/ { exit 1 }
    { exit 0 }'
}

valid_email() { # the same rule as the server: one @, something before it, a dotted domain after
  [ "${#1}" -le 254 ] && printf '%s' "$1" | grep -Eq '^[^@[:space:][:cntrl:]]+@[^@.[:space:][:cntrl:]][^@[:space:][:cntrl:]]*\.[^@[:space:][:cntrl:]]*[^@.[:space:][:cntrl:]]$'
}

lower() { printf '%s' "$1" | tr 'A-Z' 'a-z'; }

# --- helpers --------------------------------------------------------------------------------
docker_ok() { command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; }

# run a command; its output goes to a log file and is shown only when it fails (or with --verbose)
run_quiet() { # run_quiet LOGFILE command...
  log="$1"; shift
  if [ "$verbose" = 1 ]; then "$@"; return $?; fi
  if "$@" >"$log" 2>&1; then return 0; fi
  tail -n 15 "$log" >&2 || true
  return 1
}

# run a command as the crabploy service user
as_crabploy() {
  if command -v runuser >/dev/null 2>&1; then runuser -u crabploy -- "$@"
  else su -s /bin/sh crabploy -c "$(printf '%s ' "$@")"; fi
}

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
  if tty_ok; then
    printf '%s [y/N] ' "$1" > /dev/tty
    read -r a < /dev/tty
    case "$a" in y|Y|yes) return 0 ;; esac
  fi
  return 1
}

uninstall_all() {
  step "Removing Crabploy"
  systemctl disable --now crabployd crabployd-upgrade.path >/dev/null 2>&1 || true
  rm -f "$unit" "$bin" /etc/systemd/system/crabployd-upgrade.service /etc/systemd/system/crabployd-upgrade.path
  systemctl daemon-reload || true
  ok "stopped and removed the service and the binary"
  if [ "$purge" = 1 ]; then
    confirm "This deletes ALL Crabploy data, config, apps (containers) and the network. Continue?" \
      || fail "not confirmed, nothing more was removed" "Add --yes to skip the question."
    if docker_ok; then
      docker ps -aq --filter label=crabploy.kind=app 2>/dev/null | xargs -r docker rm -f >/dev/null 2>&1 || true
      docker network rm crabploy >/dev/null 2>&1 || true
    fi
    rm -rf /etc/crabploy "$data"
    userdel crabploy >/dev/null 2>&1 || true
    ok "data, config, containers, network and user removed"
  else
    say "Your data ($data), config (/etc/crabploy) and app containers are kept."
    say "App containers keep running, but nothing proxies to them until crabployd is installed again."
  fi
}

# --- the DNS check for your own domain ------------------------------------------------------
# scripts/test-install-dns.sh extracts this block and tests it on its own. It uses $host, $ip_val, $wiz,
# $skip_dns and the output and question helpers from main; the resolver commands are looked up on PATH.
#   A name that does not point at this server yet only makes the certificate wait, so the check
#   never stops an install: it says what to add, and in the wizard it offers to check again.

# the A or AAAA records of a name, one address per line (nothing when it does not resolve)
dns_records() { # dns_records NAME A|AAAA
  d_name="$1" d_type="$2"
  if command -v dig >/dev/null 2>&1; then
    dig +short +time=3 +tries=1 "$d_type" "$d_name" 2>/dev/null
  elif command -v host >/dev/null 2>&1; then
    host -W 3 -t "$d_type" "$d_name" 2>/dev/null | awk '/has (IPv6 )?address/ { print $NF }'
  elif command -v getent >/dev/null 2>&1; then
    if [ "$d_type" = AAAA ]; then d_db=ahostsv6; else d_db=ahostsv4; fi
    if command -v timeout >/dev/null 2>&1; then timeout 5 getent "$d_db" "$d_name" 2>/dev/null; else getent "$d_db" "$d_name" 2>/dev/null; fi | awk '{ print $1 }'
  fi | if [ "$d_type" = AAAA ]; then grep -E '^[0-9a-fA-F:]*:[0-9a-fA-F:]*$'; else grep -E '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$'; fi | sort -u || true
}

# true for an IPv4 address inside one of Cloudflare's published ranges (its proxy, the orange cloud)
is_cloudflare_ip() {
  printf '%s' "$1" | awk '
    function num(ip,  a) { split(ip, a, "."); return ((a[1] * 256 + a[2]) * 256 + a[3]) * 256 + a[4] }
    function inside(ip, cidr,  p, size) { split(cidr, p, "/"); size = 2 ^ (32 - p[2]); return num(ip) >= num(p[1]) && num(ip) < num(p[1]) + size }
    BEGIN { n = split("104.16.0.0/13 172.64.0.0/13 173.245.48.0/20 103.21.244.0/22 103.22.200.0/22 103.31.4.0/22 141.101.64.0/18 108.162.192.0/18 190.93.240.0/20 188.114.96.0/20 197.234.240.0/22 198.41.128.0/17 162.158.0.0/15 131.0.72.0/22", r, " ") }
    { for (i = 1; i <= n; i++) if (inside($1, r[i])) found = 1; exit(found ? 0 : 1) }'
}

# looks the name up and sets dns_a, dns_aaaa and dns_result: ok | cloudflare | elsewhere | none
dns_state() {
  dns_a="$(dns_records "$1" A | tr '\n' ' ' | sed 's/ *$//')"
  dns_aaaa="$(dns_records "$1" AAAA | tr '\n' ' ' | sed 's/ *$//')"
  dns_result=none
  [ -n "$dns_a$dns_aaaa" ] || return 0
  for dns_x in $dns_a; do
    if is_cloudflare_ip "$dns_x"; then dns_result=cloudflare; return 0; fi
  done
  dns_result=elsewhere
  for dns_x in $dns_a $dns_aaaa; do
    if { [ -n "$ip_val" ] && [ "$dns_x" = "$ip_val" ]; } || have_local_ip "$dns_x"; then dns_result=ok; return 0; fi
  done
}

# prints what the lookup found
dns_report() {
  case "$dns_result" in
    ok)
      ok "$host points to this server"
      if [ -n "$dns_aaaa" ]; then
        dns_six=0
        for dns_x in $dns_aaaa; do have_local_ip "$dns_x" && dns_six=1; done
        [ "$dns_six" = 1 ] || note "$host also has an IPv6 (AAAA) record ($dns_aaaa) that is not this server: remove it, or point it here, or HTTPS can fail for IPv6 visitors"
      fi
      ;;
    none)
      warn "$host doesn't point to this server yet (it doesn't resolve)"
      ;;
    elsewhere)
      warn "$host doesn't point to this server yet (it resolves to ${dns_a:-$dns_aaaa})"
      ;;
    cloudflare)
      warn "$host resolves to Cloudflare ($dns_a), so its proxy is on. Turn the proxy off (grey cloud) until the certificate is issued, or continue if you know what you are doing."
      ;;
  esac
  case "$dns_result" in none|elsewhere)
    say "    Add this record at your DNS provider:"
    say "      A  $host  $mark_arrow  ${ip_val:-the IP address of this server}"
  esac
}

# checks that $host points at this server. In the wizard a miss offers to check again; everywhere
# else (flags, --yes, no terminal: an agent or CI) it only says what to add and goes on.
# Choosing the free generated address in the wizard sets host=auto and auto_host=1.
dns_check() {
  if [ "$skip_dns" = 1 ]; then note "not checking DNS for $host (--skip-dns-check)"; return 0; fi
  step "Checking DNS for $host"
  while :; do
    dns_state "$host"
    dns_report
    [ "$dns_result" = ok ] && return 0
    [ "$wiz" = 1 ] || return 0
    if [ -n "$ip_val" ]; then
      say "    Press Enter to check again, c to continue anyway, or f for a free generated address instead."
    else
      say "    Press Enter to check again, or c to continue anyway."
    fi
    tty_print "  ${c_bold}Check again${c_off} [Enter] "
    read_line
    case "$REPLY" in
      "") say "  Checking again ..." ;;
      c|C) note "Continuing. HTTPS is issued automatically once DNS is ready: Crabploy keeps trying in the background."; return 0 ;;
      f|F)
        if [ -n "$ip_val" ]; then host="auto"; auto_host=1; return 0; fi
        bad "no free generated address is available here (no public IPv4 address was found)"
        ;;
      *) bad "press Enter, c or f" ;;
    esac
  done
}

# --- downloading release assets ----------------------------------------------------------------
# scripts/test-installers.sh extracts this block and tests it on its own. It uses $repo, $version, $base and $tmp from main.
#   Public repository, or CRABPLOY_BASE_URL set: plain download from $base.
#   Private repository: set CRABPLOY_DOWNLOAD_TOKEN to a GitHub token that can read the
#   repository contents. Assets are then downloaded through the GitHub API (the token is only
#   ever sent to the API host and is never printed).
#   An https address may not be redirected to plain http and needs TLS 1.2 or newer (a test
#   server on http://127.0.0.1, set with CRABPLOY_BASE_URL, is fetched as it is).
fetch_url() { case "$1" in https://*) set -- --proto '=https' --tlsv1.2 "$@" ;; esac; curl -fsSL "$@"; }
fetch() { # fetch ASSET-NAME DEST-FILE
  if [ -n "${CRABPLOY_DOWNLOAD_TOKEN:-}" ] && [ -z "${CRABPLOY_BASE_URL:-}" ]; then
    rel="${CRABPLOY_API_URL:-https://api.github.com}/repos/$repo/releases"
    if [ -n "$version" ]; then rel="$rel/tags/$version"; else rel="$rel/latest"; fi
    if [ ! -s "$tmp/release.json" ]; then
      fetch_url "$rel" -H "Authorization: Bearer $CRABPLOY_DOWNLOAD_TOKEN" -H "Accept: application/vnd.github+json" \
        -o "$tmp/release.json" || return 1
    fi
    asset_api="$(tr ',' '\n' < "$tmp/release.json" | awk -v n="$1" '
      /"url" *: *"[^"]*\/releases\/assets\/[0-9]+"/ { u = $0; sub(/.*"url" *: *"/, "", u); sub(/".*/, "", u) }
      $0 ~ "\"name\" *: *\"" n "\"" { print u; exit }')"
    [ -n "$asset_api" ] || return 1
    fetch_url "$asset_api" -H "Authorization: Bearer $CRABPLOY_DOWNLOAD_TOKEN" -H "Accept: application/octet-stream" \
      -o "$2"
  else
    fetch_url "$base/$1" -o "$2"
  fi
}

main "$@"
