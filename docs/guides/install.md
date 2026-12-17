# Installing Crabploy 📦

Two one-paste installers: one for the server, one for the client (a laptop, a CI runner, any machine that runs `crabploy`). Both check a SHA-256 checksum before installing anything. Both are safe to re-run: re-running is the upgrade.

- The **client installer** is the shell installer that [cargo-dist](https://axodotdev.github.io/cargo-dist/) generates for every release, the same as for the other Blankeos CLIs.
- The **server installer** (`install-server.sh`) is ours, because it also sets up systemd, checks Docker and the ports, waits for TLS and creates the setup code for the first admin. It downloads the daemon archive that cargo-dist built.

> **Where the commands come from.** The URLs below are the GitHub release of this repository. If the installers move to a domain later, only the base URL changes: `CRABPLOY_BASE_URL` overrides it for the server installer, and the client installer's address is the first part of the line.

## 🖥️ Server (a fresh Linux VPS, as root)

```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh
```

In a terminal this is a **wizard**: a few plain questions, each with the answer in `[brackets]` that Enter accepts. The questions go to the terminal (`/dev/tty`), so it works through `curl | sudo sh`.

1. **Check this machine.** Linux, systemd, Docker (if it is missing it offers to install it), ports 80 and 443, the public address.
2. **Where will your server live?** A free generated address (needs no domain and no DNS, uses the public IP) or your own domain (it asks for the domain, and an optional email for certificate notices, then checks where the name points and tells you what to add if it is not this server yet; see [Point your domain first](#-point-your-domain-first)).
3. **Your first admin.** Create it on your laptop (you choose the name and password there with a one-time setup code, the default), or create it here now (you pick a username and it shows a random password once).
4. **Backups.** A short explanation and a yes or no to print the `crabploy backup init` pointer on the last screen. Backups need a login, so they are set up from the laptop.
5. **Install.** A summary of what will happen, a confirmation, then download (checksum checked), install, start and a health check. Output is short; use `--verbose` to see the Docker install.
6. **The last screen** has the exact line to paste on your laptop, with the one-time code or the admin's username and password.

A recorded run is in [`install-wizard-transcript.txt`](install-wizard-transcript.txt).

Run it again on an installed server and it offers the upgrade (one question). Answer no and nothing changes.

**It never asks when nobody is there to answer**: with `--host`, with `--yes` or `--non-interactive`, or without a terminal (CI, an agent). Then it behaves exactly as it did before the wizard existed:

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

### 🌐 Point your domain first

With your own domain the order matters: **add the DNS record before (or while) you run the installer**, because Let's Encrypt can only issue the certificate once the name points at the server. Add an `A` record for the domain (for example `deploy.example.com`) with the server's public IPv4 address. The wizard prints that address and the exact record, and checks DNS after you type the domain:

- ✓ **It points here:** nothing more to do.
- ! **It points elsewhere or nowhere yet:** the wizard shows the record to add. Press Enter to check again after adding it, `c` to continue anyway (HTTPS is issued by itself as soon as DNS is ready; Crabploy keeps trying), or `f` to use the free generated address instead.
- ! **It resolves to Cloudflare:** the orange-cloud proxy is on. Turn the proxy off (grey cloud) until the certificate is issued, then you can turn it back on.

Without a terminal (`--host`, `--yes`, CI, an agent) the check never asks anything: it prints the warning and the record to add, and the install goes on. `--skip-dns-check` (or `CRABPLOY_SKIP_DNS_CHECK=1`) skips the check for scripted installs where DNS is set up later. A generated address (`auto`) needs no DNS, so it is never checked.

| Flag | What it does |
|---|---|
| `--host HOST` | The API hostname. Given, the installer asks nothing. Without the wizard it is needed the first time; later runs read it from the config. `auto` generates one from the server IP. |
| `--skip-dns-check` | Do not check that your domain points at this server (also `CRABPLOY_SKIP_DNS_CHECK=1`). The install never stops on DNS; this only silences the warning. |
| `--public-ip IP` | The server's public IPv4, if detection fails (private, loopback and carrier-grade-NAT addresses are refused). |
| `--email EMAIL` | Contact address for Let's Encrypt. |
| `--admin NAME` | Create the first admin on the server with a random password shown once (the default is a one-time setup code to use on your laptop). Only on a first setup. |
| `--yes`, `-y` / `--non-interactive` | Never ask. A missing `--host` is then an error. |
| `--verbose` | Show the output of the steps (the Docker install). |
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

What the installer checks, in order (the wizard shows each as a ✓ or ✗ line): it runs as root on Linux (amd64 or arm64) with systemd, Docker is present and running (or `--install-docker`), ports 80 and 443 are free, then it installs, starts the service, and waits for TLS. A failed check prints the next step and installs nothing. DNS not pointing at the server yet only warns (with the record to add).

## 💻 Client (laptop or CI)

Install `crabploy`, then log in to your server. The server installer prints this as one line with your server address and the one-time setup code filled in; the login asks you to choose the first admin's username and password: Logging in saves the server as a *profile* on your machine, named after its host; log in to more servers the same way, list them with `crabploy profiles` and switch with `crabploy use <name>` (or pick one per command with `--server <host>`).

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/Blankeos/crabploy/releases/latest/download/crabploy-installer.sh | sh \
  && "${CARGO_HOME:-$HOME/.cargo}/bin/crabploy" login https://deploy.example.com --code <setup-code>
```

The installer puts `crabploy` in `$CARGO_HOME/bin` (`~/.cargo/bin` by default), adds that folder to your shell's `PATH` for new terminals, and verifies the archive's checksum. Pin a version with a versioned URL (`.../releases/download/vX.Y.Z/crabploy-installer.sh`). To install to another folder, set `CRABPLOY_INSTALL_DIR`; to leave your shell profile alone, set `CRABPLOY_NO_MODIFY_PATH=1`. Other settings are listed in the installer's `--help`.

There is no uninstall command: delete the `crabploy` binary and, to remove your saved servers too, the config folder (`~/.config/crabploy`).

## ⚙️ GitHub Actions: the third way

In CI, the composite action in this repository (`action.yml`, used as `uses: Blankeos/crabploy@<ref>`) installs the **client** on the runner from the same release assets, with the same SHA-256 check, and exports the server and an API key to later steps. The order does not change: the server is installed once beforehand, then the client, then the login (an API key is enough, so there is no login step), then the deploy. Sample workflows for push to deploy, pull-request previews and template deploys are in `examples/ci/`, and the docs-site page "GitHub Actions" explains them.

## 🔒 Checking what you run

- Each installer is a script you can read first: `curl -fsSL <url> -o install-server.sh`, then `sh install-server.sh ...`.
- Both installers verify the SHA-256 checksum of what they download before installing it. A mismatch aborts with nothing installed.
- Pin a version so that a later release cannot change what you install (`--version vX.Y.Z` for the server installer, a versioned URL for the client).

## 🔐 While the repository is private

A private repository does not serve release assets to anonymous downloads, so the one-liners above fail with a 404 until the repository is public (or the assets are hosted elsewhere). Until then, give the installers a GitHub token that can read the repository contents:

- Server installer: `export CRABPLOY_DOWNLOAD_TOKEN=<token>`, and pass it through `sudo`: `... | sudo CRABPLOY_DOWNLOAD_TOKEN=$CRABPLOY_DOWNLOAD_TOKEN sh -s -- ...`. The installer downloads through the GitHub API; the token is sent only to the API host, never to the download location the API redirects to, and never printed.
- Client installer: `export CRABPLOY_GITHUB_TOKEN=<token>` (the cargo-dist installer's own variable).

Other environment overrides for the server installer: `CRABPLOY_BASE_URL` (download from any host that serves the release files), `CRABPLOY_REPO` (a fork), `CRABPLOY_API_URL` (a GitHub-compatible API).

## 🏷️ What a release contains

Built by cargo-dist from a `v*` tag (see `docs/guides/releasing.md`):

| Asset | Contents |
|---|---|
| `crabploy-<target>.tar.gz` (+ `.sha256`) | The client for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-musl`, `x86_64-unknown-linux-musl` |
| `crabployd-<target>.tar.gz` (+ `.sha256`) | The daemon for the two Linux musl targets (static, runs on any distribution) |
| `crabploy-installer.sh` | The generated client installer |
| `install-server.sh` | The server installer |
| `sha256.sum`, `source.tar.gz` | All checksums in one file; the source |

## ✅ What is verified

See the status in `docs/spec/milestone-1-tasks.md` (task Z2). In short: the release workflow builds every target on GitHub runners, and `scripts/test-installers.sh` tests both installers locally, including a throwaway Debian machine for the server. The real one-liners against a real published release are not yet verified.

The wizard has its own test, `scripts/test-install-wizard.sh DIST`. It types answers into a real terminal (a pty, through `expect`) in a throwaway Debian machine and checks the questions, wrong answers, Ctrl-D, the upgrade question, an admin created on the server (and a login with the password it printed), and the paths that must never ask (`--host`, `--yes`, no terminal). Not verified: a real VPS, a real release download, and the real Docker install on other distributions.
