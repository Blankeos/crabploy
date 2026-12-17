# Installing Crabploy 📦

Two one-paste installers: one for the server, one for the client (a laptop, a CI runner, any machine that runs `crabploy`). Both are small shell scripts that download a release asset, check its SHA-256 checksum and install it. Both are safe to re-run: re-running is the upgrade.

> **Where the commands come from.** The release URL below is the GitHub release of this repository. If the installers move to a domain later, the only thing that changes is the base URL: it is built in one place in each script (`CRABPLOY_BASE_URL` overrides it, and the default is derived from `repo=` at the top of the script).

## 🖥️ Server (a fresh Linux VPS with Docker, as root)

```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh \
  | sudo sh -s -- --host deploy.example.com
```

No domain yet? Use a generated name that needs no DNS (needs the server's public IPv4, which the installer detects):

```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh \
  | sudo sh -s -- --host auto
```

At the end it prints the exact line to paste on your laptop, with a one-time key.

| Flag | What it does |
|---|---|
| `--host HOST` | The API hostname. Needed the first time; later runs read it from the config. `auto` generates one from the server IP. |
| `--public-ip IP` | The server's public IPv4, if detection fails (private, loopback and carrier-grade-NAT addresses are refused). |
| `--email EMAIL` | Contact address for Let's Encrypt. |
| `--version vX.Y.Z` | Pin a release instead of `latest`. |
| `--install-docker` | Install Docker with get.docker.com if it is missing (without this flag the installer stops and prints the fix). |
| `--new-key` | Make a new bootstrap key (replaces the old one). |
| `--no-tls-wait` | Do not wait for the certificate before finishing. |

Re-run the same command to upgrade. It keeps the data and the key and restarts the service.

Uninstall (keeps your data, config and containers):

```sh
curl -fsSL .../install-server.sh | sudo sh -s -- uninstall
```

Add `--purge` to delete data, config, containers and the network as well (it asks first; `--yes` skips the question).

What the installer checks, in order: it runs as root on Linux (amd64 or arm64) with systemd, Docker is present and running (or `--install-docker`), ports 80 and 443 are free, then it installs, starts the service, and waits for TLS. A failed check prints the next step and installs nothing. DNS not pointing at the server yet only warns.

## 💻 Client (laptop or CI)

```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-client.sh \
  | sh -s -- --server https://deploy.example.com --token <one-time-key>
```

Without `--server` it only installs the binary into `~/.local/bin` (change it with `--prefix DIR`). `--server` needs `--token`; it then runs `crabploy login` and stores the context (name it with `--name`). A login by one-time code is not available yet; use the key the server installer printed. `uninstall` removes the binary and keeps the config; `uninstall --purge` removes the config too.

## 🔒 Checking what you run

- Each script is short and readable. Download it first if you want to read it: `curl -fsSL <url> -o install-server.sh`, then `sh install-server.sh ...`.
- The installers download `checksums.txt` and verify every binary against it before installing anything. A mismatch aborts with nothing installed.
- Pin a version with `--version vX.Y.Z` so that a later release cannot change what you install.

## 🔐 While the repository is private

A private repository does not serve release assets to anonymous downloads, so the one-liners above fail with a 404 until the repository is public (or the assets are hosted elsewhere). Until then, set a GitHub token that can read the repository contents:

```sh
export CRABPLOY_DOWNLOAD_TOKEN=<token>
```

With it set, the installer downloads through the GitHub API. The token is sent only to the API host, never to the download location the API redirects to, and never printed. For a `curl | sudo sh` line, pass it through: `... | sudo CRABPLOY_DOWNLOAD_TOKEN=$CRABPLOY_DOWNLOAD_TOKEN sh -s -- ...`.

Other environment overrides: `CRABPLOY_BASE_URL` (download from any host that serves the release files), `CRABPLOY_REPO` (a fork), `CRABPLOY_API_URL` (a GitHub-compatible API).

## ✅ What is verified

See the status in `docs/spec/milestone-1-tasks.md` (task Z2). In short: the release workflow, both installers, upgrade, uninstall and the checksum and token behaviour are tested by `scripts/test-installers.sh`; the real one-liners against a real release and a public host are not yet.
