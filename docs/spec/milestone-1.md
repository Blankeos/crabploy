# 🦀 Milestone 1 spec

Status: 🟢 Slice 1 is built and tested (see `milestone-1-tasks.md` for what is done and what is left, and the section **As built** at the end of this file for where the code differs from this text). Slices 2 and 3 are not started. Items marked 🟡 are open; items marked ❓ are real choices for the owner.

## 🔭 One-screen summary

**What you can do when milestone 1 is done**

```sh
# on the VPS: ONE paste (daemon + proxy + first admin; prints the next line for you)
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh -s -- --host deploy.example.com

# on your laptop: ONE paste (the server prints this exact line at the end)
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/Blankeos/crabploy/releases/latest/download/crabploy-installer.sh | sh && crabploy login https://deploy.example.com --code 7KQ2-M9XD

# in an app repo, every deploy
varlock run -- crabploy deploy                     # build is yours, ship + swap is ours
crabploy status --json
crabploy rollback myapp
crabploy deploy --preview pr-42                    # slice 3: temp copy that expires in 7 days
```

**What `crabploy deploy` does** (in plain words): you give it an app config (`crabploy.toml`) and an image tag. The server pulls the image, starts it next to the running version, and **waits until it answers the health check**. Only then does it move traffic to the new version, lets old requests finish, and stops the old one. If the new version never gets healthy, **nothing changes** and you get an error. Rollback is the same trick with an older version.

**Three slices** (ADR 0016): 1) engine, 2) login + API keys, 3) previews. Slice 1 alone is a usable deploy tool.

## 🧭 Ground rules (from the ADRs)
- **Two binaries** (0018): `crabploy` (client CLI, small, no server code) and `crabployd` (daemon + proxy, server side). Two separate one-paste installers.
- Rust, all in one daemon process including the proxy (0001, 0012).
- Embedded store, no extra database process (0020).
- Docker is the container runtime. It must already be installed on the VPS; the server installer checks and says what to do if it is missing.
- `--json` everywhere, no prompts with `--yes` or in CI (0017).
- No reconcile engine: Crabploy acts only on the target you name (0004).

---

## 🧰 Installers: seamless, one paste each (ADR 0018)

Two binaries, two installers: `crabployd` on the server, `crabploy` on the client. The server installer is a **first-class feature**, not an afterthought.

**Server (as root, on a fresh VPS):**
```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh -s -- --host deploy.example.com
```
Optional flags: `--email` (contact for Let's Encrypt), `--version v0.1.0` (pin), `--install-docker` (opt in), and `uninstall` / `--purge`. The URL shape assumes the repo's releases are public; until then a hosted URL is needed.

**What it checks and does, in order** (each failure says what is wrong and the next step):
1. Linux (amd64 or arm64) with systemd, running as root.
2. Docker is installed and running. If not: stop with the exact one-line fix (or install it with `--install-docker`).
3. Ports 80 and 443 are free, or already held by `crabployd` (a re-run). If not: name the process using them and how to stop it.
4. DNS: does `--host` point at this machine? A mismatch is a **warning, not a stop** (cloud machines often hide their public IP). TLS is issued as soon as DNS points here, and re-running is safe.
5. Download `crabployd` for this CPU, **verify its checksum**, install to `/usr/local/bin`.
6. Create the `crabploy` system user, data directories, the Docker network, `server.toml` and the systemd unit. Open 80/443 in `ufw` only if `ufw` is active, and say so.
7. Start the daemon, wait for `/v1/health`, then wait (up to about 2 minutes) for the API host's certificate.
8. Print the result and the exact line for the laptop.

```
✔ crabployd 0.1.0 is running at https://deploy.example.com (TLS ready)

  Paste this on your laptop (one-time code, valid 1 hour):
  curl --proto '=https' --tlsv1.2 -LsSf https://github.com/Blankeos/crabploy/releases/latest/download/crabploy-installer.sh | sh && crabploy login https://deploy.example.com --code 7KQ2-M9XD
```
(Slice 1 has no login yet, so the line carries `--token <bootstrap-key>` instead of `--code`.)

**Idempotent:** re-running is safe and **is the upgrade** (it reads the existing `server.toml`, so `--host` is optional the second time; data is kept; the daemon restarts, with the short blip from 1.7). The setup code is only printed while no admin exists yet.
**Uninstall:** `... | sudo sh -s -- uninstall` stops and removes the daemon, binary and unit, and **keeps your data**. App containers keep running but have no proxy in front until a daemon is back. `--purge` also deletes the data, the Crabploy-labeled containers and the network (with a confirmation unless `--yes`).

**Client (any laptop or CI box, no sudo):**
```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/Blankeos/crabploy/releases/latest/download/crabploy-installer.sh | sh && crabploy login https://deploy.example.com --code 7KQ2-M9XD
```
Installs `crabploy` into `~/.local/bin` (macOS and Linux), says how to fix `PATH` if needed, and, because `--server` is present, logs in (the first login lets you choose the admin username and password, then the code is spent). Without flags it only installs. Re-running upgrades; `uninstall` removes the binary and keeps your config and tokens unless `--purge`.

**Trust, briefly:** `curl | sh` means trusting the script. Ours is short and readable, and pasting is not the only way: download it first (`curl -fsSLO <url>`), read it, then `sh install-server.sh`. You can pin a version, and every release ships a checksums file that the script verifies before installing. (Signed releases are a later idea.)

### ⏱️ The first 5 minutes (fresh VPS to first deployed app)

| Time | What you do | What you see |
|---|---|---|
| 0:00 | You have: a VPS with Docker, a DNS name (`deploy.example.com`) pointing at it, an image in a registry. | |
| 0:30 | `ssh` in and **paste the server line**. | Checks scroll by, then `✔ crabployd … running (TLS ready)` and the laptop line. |
| 2:00 | **Paste the laptop line** on your laptop. | `crabploy` installed and logged in (slice 2: you choose the admin password; slice 1: the bootstrap key is saved). |
| 3:00 | In your app repo, add `crabploy.toml` (4 lines: name, image, domain, port). Point `myapp.example.com` at the VPS. | |
| 3:30 | `varlock run -- crabploy deploy` | Pull, health check, swap, then `https://myapp.example.com` is live. If the domain's DNS isn't pointing here yet, `deploy` says so instead of failing silently. |
| 4:30 | `crabploy status` | Your app, its version and health. |

---

## 1️⃣ Slice 1: the engine

### 1.1 App config: `crabploy.toml`
The smallest thing that can work. It lives in the app's repo.

```toml
name   = "myapp"                          # required: lowercase letters, digits, dashes
image  = "ghcr.io/blankeos/myapp"         # required: image name; the tag is chosen at deploy time
domain = "myapp.example.com"              # required: where it is served over HTTPS
port   = 3000                             # optional, default 3000: the port inside the container
health = "/up"                            # optional, default "/up": must return 2xx when ready
# server = "prod"                         # optional: a saved profile name or a host (see 1.5); default = the current profile
# protected = true                        # optional: refuses destroy without --force-protected (0006)
# env = ["DATABASE_URL", "SECRET_KEY"]    # ❓ see 1.4, or use env_names_from
# env_names_from = ".env.schema"          # ❓ see 1.4
```

Defaults that are not in the file: health timeout 60 s (2 consecutive successes, checked every 2 s), drain time 30 s, keep the last 5 deploys, restart policy `unless-stopped`.

❓ **Choice 1: where does the image come from?**
- **A. A registry only (recommended).** CI or you build and push the image; the server pulls it. Simple, and it is how CI works anyway. Private registries via `CRABPLOY_REGISTRY_USER` / `_PASSWORD` in the deploy environment.
- **B. Also build locally and upload** the image straight to the server (no registry). Nicer for solo hacking, but we write and test an image-upload path. Can be added later without changing anything else. *Update: not built as written. [ADR 0028](../adr/0028-build-on-the-server.md) added a different no-registry path, `build = "."`: the folder is uploaded and the server builds the Dockerfile.*

### 1.2 Commands (slice 1)

| Command | Where | What it does |
|---|---|---|
| `crabploy login <host> [--name <profile>] --token <key>` | client | Logs in and saves the server as a *profile* (there is no separate add step) with its token. Slice 1 takes the bootstrap key via `--token`; slice 2 adds username and password and `--code`. The client installer can run this for you. |
| `crabploy profiles` (alias `servers`), `crabploy use <name>`, `crabploy logout [<name>]` | client | List the servers you are logged in to, switch the current one, or remove one. The old `context ls / use` still work. |
| `crabploy deploy [--tag <tag>] [--yes] [--json]` | client | The deploy described above. Default tag `latest`. |
| `crabploy status [<app>] [--json]` | client | What runs on the server: apps, versions, health. |
| `crabploy rollback <app> [--to <deploy-id>] [--json]` | client | Re-deploys the previous (or chosen) version through the same health-checked swap. |
| `crabploy logs <app> [--follow] [--lines N]` | client | App container logs through the API. |
| `crabploy destroy <app> [--force-protected] [--yes]` | client | Removes an app. Protected apps refuse without the flag (0006). Admin only (slice 2). |

Global flags: `--server <host>`, `--profile/-p <name>` (`--context`, `-c` still work), `--json`, `--yes`, `--no-color`.

### 1.3 Output and exit codes (so agents can rely on them)

Exit codes: `0` ok · `1` unexpected error · `2` usage error · `3` not logged in / not allowed · `4` **deploy rejected, previous version still serving** · `5` server unreachable.

With `--json`, stdout carries machine output only. `deploy` streams one JSON object per line (progress events) and ends with a result line:

```json
{"event":"pull","status":"ok"}
{"event":"health","status":"waiting","attempt":3}
{"event":"swap","status":"ok"}
{"ok":true,"app":"myapp","deploy_id":"d_01HZ…","image":"ghcr.io/blankeos/myapp:1.4.2","url":"https://myapp.example.com","previous":"d_01HY…"}
```

A rejected deploy ends with:

```json
{"ok":false,"error":{"code":"health_check_failed","message":"New version never returned 2xx on /up within 60s. Previous version is still serving.","hint":"Check `crabploy logs myapp`.","last_logs":["…"]}}
```

`status --json`:

```json
{"server":"prod","apps":[{"name":"myapp","kind":"app","protected":false,"domain":"myapp.example.com","deploy_id":"d_01HZ…","image":"ghcr.io/blankeos/myapp:1.4.2","health":"healthy","since":"2026-12-17T10:02:11Z"}]}
```

Human output stays short: a few lines per command, errors say what to do next.

### 1.4 Env vars (ADR 0011)
Run as `varlock run -- crabploy deploy`. `deploy` takes the variables it needs from **its own environment** and sends them to the server with the deploy. The server keeps them with the deploy record so a rollback can reuse them.

❓ **Choice 2: how does `deploy` know which names to send?** (the process environment also contains `PATH`, `HOME`, ...)
- **A. List the names in `crabploy.toml`** (`env = [...]`). Simplest, but it is the "write the names twice" problem.
- **B. Read the names from a file** (`env_names_from = ".env.schema"`): a plain line scan that takes only `NAME` from lines starting `NAME=`. Values still come from the environment. Tiny, not a parser. 🟡 varlock's exact file syntax is **unverified**: task F3 checks it first.
- **Recommended: B**, with A available too (names from both are merged).

Secrets are sent only over the TLS API and stored in the daemon's store with `0600` permissions. 🟡 Encryption at rest of that store is open (the machine's disk is the trust boundary in v1).

### 1.5 Client config (ADR 0018)
`~/.config/crabploy/config.toml` (same path on macOS and Linux):

```toml
current = "prod"
[profiles.prod]
server = "https://deploy.example.com"
username = "carlo"   # shown by `crabploy profiles`; not a secret
role = "admin"
```
A profile is created by `crabploy login`; files written before the rename (`[contexts.*]`) are read as profiles and rewritten on first use.
Tokens are **not** in this file: they go to the OS keychain, or if there is none, to `~/.config/crabploy/tokens` with `0600` (ADR 0010). Which server a command uses, first match wins: `--server <host>` or `--profile <name>`; `CRABPLOY_SERVER` or `CRABPLOY_PROFILE`; the app file's `server = "..."`; the current profile. `CRABPLOY_TOKEN` replaces the saved token (and with a host needs no profile: CI).

### 1.6 Server layout
```
/usr/local/bin/crabployd         the daemon + proxy (the installer puts it here)
/etc/crabploy/server.toml       host, ACME email, listen ports, drain time (written by the installer; you should never need to edit it)
/var/lib/crabploy/crabploy.db   embedded SQLite: apps, deploys, env, routes, (later) users, tokens, audit
/var/lib/crabploy/certs/        ACME account key and certificates (0600)
/run/crabploy/admin.sock        root-only local socket, for recovery only (slice 2)
```
Daemon logs go to journald. The daemon runs as a dedicated `crabploy` user with the `docker` group and permission to bind 80/443 (honest note: docker group access is root-equivalent on that machine).

### 1.7 How it fits together (the proxy and TLS)

```
internet ──► :443/:80  crabploy daemon (proxy built in)
                 │  Host: myapp.example.com        ──► container myapp-d_01HZ (Docker network `crabploy`, never published on a host port)
                 │  Host: deploy.example.com /v1/* ──► the daemon's own API
```
- **One listener, one hostname for the API** (`deploy.example.com`): no extra port to expose. TLS only. This settles the "network exposure" part of ADR 0010 for v1; an optional IP allowlist can come later.
- **TLS** comes from Let's Encrypt via HTTP-01 on port 80, requested only for hosts the daemon actually serves, renewed before expiry without a restart (ADR 0012, 0021). Wildcard certs (DNS-01) are later.
- **Zero-downtime swap:** start the new container, wait for health, switch the route in one atomic step, drain the old one (default 30 s), stop and remove it.
- **State survives restart:** routes are in the store; containers use `restart: unless-stopped`. Known limit: restarting the **daemon itself** (upgrade) drops new connections for a moment because the proxy lives in it. Socket handover is a later improvement, not a milestone-1 goal.
- The proxy is ours, with no fallback (0012). It sits behind one small internal interface to keep the code tidy. Anything the spike left unproven (real Let's Encrypt order, HTTP/2, real Docker containers, TLS during a swap) gets fixed in our own proxy; each has a task (P1 to P4).

### 1.8 Daemon API (v1, JSON over HTTPS)
All routes under `/v1`, `Authorization: Bearer <token>`, errors in the shape of 1.3.

| Route | Purpose | Slice |
|---|---|---|
| `GET /health` | daemon alive (no auth) | 1 |
| `GET /status`, `GET /apps/{name}` | what runs | 1 |
| `POST /apps/{name}/deploys` | body: config, image, tag, env; streams events | 1 |
| `GET /apps/{name}/deploys` | history (last 5) | 1 |
| `POST /apps/{name}/rollback` | optional `to` | 1 |
| `GET /apps/{name}/logs?follow&lines` | container logs | 1 |
| `DELETE /apps/{name}` | destroy (`force_protected`) | 1 |
| `POST /login`, `POST /logout`, `GET /whoami` | session tokens | 2 |
| `GET/POST/DELETE /users` | admin only | 2 |
| `GET/POST/DELETE /keys` | API keys, admin only | 2 |
| `GET /audit` | admin only | 2 |
| `POST /apps/{name}/previews/{label}` | deploy a preview | 3 |
| `POST /cleanup?dry_run=1` | list or run cleanup | 3 |

Every routine CLI action maps to one of these (ADR 0018: no SSH for routine work).

### 1.9 Failure behavior

| What goes wrong | What happens |
|---|---|
| Image pull fails | Deploy rejected, exit 4, old version keeps serving. |
| New container never gets healthy (or exits) | Container removed, last log lines returned, **old version keeps serving**, exit 4. |
| A version crashes **after** it was swapped in | Marked unhealthy in `status`. **No automatic rollback** (ADR 0004). You roll back on purpose. |
| Second deploy for the same app at the same time | Rejected (`409`), one deploy per app at a time. |
| Daemon restarts mid-deploy | On start, the deploy is marked `interrupted`, leftover new containers (found by labels) are removed, the route was not swapped yet, so old traffic is unaffected. |
| Certificate can't be issued | That host fails TLS; other hosts are unaffected; the error is in `status` and the daemon log. |
| Bad or missing token | `401`, exit 3. |
| Disk full / Docker down | Clear error, no route change. |

---

## 2️⃣ Slice 2: login and API keys (ADR 0010)

- **`crabploy login <host>`** asks for username and password once, saves a session token (keychain, else owner-only file). `logout`, `whoami`.
- **Accounts:** `crabploy user add <name> --role admin|member`, `user ls`, `user rm`, `user passwd`. Passwords hashed with Argon2id, failed logins rate limited per account and per IP.
- **API keys for CI:** `crabploy key add --label github-ci [--role member] [--expires 90d]` prints the key once. `key ls`, `key revoke`. CI sets `CRABPLOY_TOKEN`.
- **Roles:** admin and member as defined in 0010.
- **First admin:** the server installer prints a **one-time setup code**; the first `crabploy login --code ...` lets you choose the admin username and password, and the code is spent. After that, user and key commands work from any machine with an admin token. The **bootstrap key from slice 1 stops working** once an admin exists. Recovery on the server itself: `crabployd reset-admin --username NAME` (ADR 0010).
- **Audit:** every write is recorded (who, what, when, result) in the store. `crabploy audit [--since 1d] [--json]`, admin only. 🟡 Export destination is open (ADR 0010).
- 🟡 Token rotation tooling and the exact session lifetime stay open (default 30 days sliding, as in 0010).

## 3️⃣ Slice 3: previews (ADR 0005)

- `crabploy deploy --preview pr-42 [--ttl 7d]` deploys a **separate copy** of the app: container `myapp--pr-42`, host `pr-42.myapp.example.com`, labeled `preview`, expiry = now + 7 days.
- **Label rule:** lowercase letters, digits, dashes, up to 30 characters.
- **Another deploy to the same label resets the expiry.**
- The **daemon** sleeps until the earliest expiry and deletes expired previews (container, route, records; the audit keeps the history). It re-arms whenever previews change. No polling loop.
- `crabploy cleanup --dry-run` prints exactly what the timer would delete; `crabploy cleanup` does it now. **Only items labeled preview can expire**; production apps and databases never do. Previews cannot be marked protected.
- Env for a preview comes from the deploy call (same mechanism as 1.4), so a preview can point at a separate test database.
- ⚠️ **Risk:** one HTTP-01 certificate per preview host. If many PRs are open, Let's Encrypt rate limits (unverified, check current docs) could block new certs. Mitigation later: a wildcard cert via DNS-01. Not a milestone-1 goal.

---

## ✅ The done test (on a real VPS, not a mock)

1. Fresh VPS: the **one-paste server installer** gives a running daemon with a valid cert, prints the laptop line, and re-running it is a clean no-op/upgrade. The failure paths (no Docker, port 80 busy, DNS not pointing yet) each print the right next step. The "first 5 minutes" table above works end to end on a clean laptop.
2. **Slice 1:** deploy a small app; run a `curl` loop against it **during** a second deploy: zero failed requests. Deploy a deliberately broken image: rejected, curl loop unaffected, exit code 4. Roll back: works with zero failed requests. Restart the daemon: routes come back.
3. The conformance checklist in ADR 0021 (🟢 rows) passes as our own Rust tests.
4. **Slice 2:** from a different machine: `login`, deploy, `status`. A CI-style call with an API key. A member cannot create users or destroy; revoking a key makes its next call fail.
5. **Slice 3:** create a preview with a short test expiry; see it expire by itself; `cleanup --dry-run` matched what the timer did. Production app untouched.
6. 🪶 **Footprint (ADR 0020):** idle RAM of daemon + proxy together after ~10 minutes idle with one small app, proxy measured separately, compared with **one idle reading from the current Haloy install**. Bar: at or below it. Stretch: 20% lower (a guess).

## ❓ Open choices (everything else is decided)
1. **Image source:** registry only (A, recommended) or also build-and-upload from the laptop (B).
2. **Env names:** list in `crabploy.toml` (A) or read from the `.env.schema` names (B, recommended).

## 🟡 Still open (not blocking the start)
Encryption at rest of stored env values · audit log export · token rotation tooling · IP allowlist · DR key location (0011) · where the installer scripts are hosted (GitHub release URLs need a public repo; no domain chosen) · whether the installer may install Docker by default · wildcard certs for previews.

---

## 🧱 As built (slice 1): where the code differs from the text above

Written 2026-12-18. Everything not listed here was built as described.

- **Routes table:** there is no separate `routes` table in SQLite. The live route of an app is derived from its live deploy (container name and address). One source of truth for "what is running".
- **Daemon commands:** `crabployd run`, `crabployd init` (writes `server.toml`, prints the bootstrap key once; `--force` replaces it), `crabployd --version`. The installer calls `init`; nobody edits `server.toml` by hand. The installer also has `--new-key`, `--install-docker`, `--no-tls-wait`, `uninstall` and `uninstall --purge`.
- **Extra config key:** `health_interval_ms` (default 2000, as the spec's "every 2 s"); tests use a smaller value. `tls = false` serves plain HTTP only, for local development and tests.
- **Where the proxy sends traffic:** to the container's address on the `crabploy` Docker network (`ip:port`), never a published host port. On Linux the host reaches that address directly. **On macOS (Docker Desktop and OrbStack) host-to-container traffic stalls for about 5 s whenever another container starts or stops** (reproduced with plain `curl` and `docker run`, no Crabploy), so the Docker tests run in Linux through `scripts/test-in-linux.sh` and skip on macOS. This only affects developing on a Mac, not servers.
- **Exit codes:** `deploy_in_progress` (a second deploy of the same app) is exit 4 (rejected, previous version still serving). `docker_unavailable` is exit 1. A destroy refused because the app is protected is exit 3. A server-side input error is exit 2.
- **Client:** `--no-color` is accepted and does nothing (nothing is colored). `destroy` without `--yes` in a non-interactive session refuses (exit 2) instead of guessing. With a terminal it asks you to type the app name. Tokens live in `~/.config/crabploy/tokens.toml` (0600), not the keychain (task N2).
- **Env names:** a name listed in `crabploy.toml` `env` that is not set is an error (exit 2, nothing is sent). A name that only the schema file lists and is not set is skipped with a note.
- **Rollback target:** "previous" means the most recent deploy that was live and is not the live one, so rolling back twice goes forward again. Rollback creates a new deploy record with the old image, config and env; the old image is reused if it is still on the server, otherwise pulled.
- **A crash during startup counts as a rejection:** the engine treats any container exit or restart before the health check passes as `health_check_failed`, without waiting for the 60 s deadline, and returns the last 20 log lines.
- **WebSockets during a swap** keep their slot until they close or the drain time ends (kamal-proxy closes them at once).
- **Certificates:** saved to `/var/lib/crabploy/certs/<host>.crt|.key` (0600) the moment they are issued, and loaded at start, so a restart does not ask Let's Encrypt again. The ACME account key is also 0600. After a failed order the daemon waits 15 minutes before asking for that host again.
- **Release assets** (built by cargo-dist, see `docs/guides/install.md`): `crabploy-<target>.tar.gz` and `crabployd-<target>.tar.gz` with `.sha256` files, `sha256.sum`, `crabploy-installer.sh` (generated client installer) and `install-server.sh`. `CRABPLOY_BASE_URL` points the server installer at another location, and `CRABPLOY_DOWNLOAD_URL` does the same for the client installer (a local web server works, which is how they were tested).
- **Not done in slice 1:** HTTP/2 (P2), a real Let's Encrypt order (P1), amd64 and Ubuntu installer runs (N5), refreshing a container's address if Docker changes it (N1).

### Added after the first build (2026-12-18): apps that run together
- `crabploy.toml` and the API gained: an optional `domain` (an app without one is internal: no route, no certificate, reachable by other apps as `<app>:<port>`), `health = "tcp"`, `command` and `entrypoint` as argv, named `volumes`, `strategy` (`bluegreen` or `recreate`; apps with volumes default to `recreate` and an explicit `bluegreen` with a volume is refused), `${VAR}` / `${VAR:-default}` / `$${X}` interpolation in `image`, `domain`, `command`, `entrypoint` and `[env]` values, and `env` as a table of values as well as a list of names.
- Every container gets a network alias equal to its app name. Named volumes are created as `crabploy_<app>_<volume>` and are deleted only by `destroy`.
- `crabploy deploy --dry-run` prints what would be sent (variable names only) and needs no server.
- Details, gaps and what is not built (multi-service in one file, per-app networks, shipped files, routes): [`templates.md`](templates.md). Worked example: [`../guides/deploy-ledger.md`](../guides/deploy-ledger.md).
- **Generated domains** ([ADR 0023](../adr/0023-generated-domains-wildcard-dns.md)): `domain = "auto"` gives `<app>.<ip-with-dashes>.sslip.io`. `server.toml` gets an optional `public_ip` (public IPv4 only; private, loopback and carrier-grade-NAT addresses are refused). The installer detects it, accepts `--public-ip`, and accepts `--host auto` for the API itself. `crabployd generated-host NAME IP` prints a name (the provider lives in one constant). Without `public_ip`, `domain = "auto"` is a clear error and creates nothing. If a certificate cannot be issued the app stays on plain HTTP; there is no self-signed fallback.
