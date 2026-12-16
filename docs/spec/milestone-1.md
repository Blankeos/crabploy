# 🦀 Milestone 1 spec

Status: 🟡 Draft for Carlo's review. Everything here follows the accepted ADRs (0001 to 0021). Items marked 🟡 are open; items marked ❓ are real choices for Carlo.

## 🔭 One-screen summary

**What you can do when milestone 1 is done**

```sh
# on the VPS, once
sudo crabploy server install --host deploy.example.com --email you@example.com

# on your laptop, once
crabploy login https://deploy.example.com          # slice 2 (slice 1 uses a bootstrap key)

# in an app repo, every deploy
varlock run -- crabploy deploy                     # build is yours, ship + swap is ours
crabploy status --json
crabploy rollback myapp
crabploy deploy --preview pr-42                    # slice 3: temp copy that expires in 7 days
```

**What `crabploy deploy` does** (in plain words): you give it an app config (`crabploy.toml`) and an image tag. The server pulls the image, starts it next to the running version, and **waits until it answers the health check**. Only then does it move traffic to the new version, lets old requests finish, and stops the old one. If the new version never gets healthy, **nothing changes** and you get an error. Rollback is the same trick with an older version.

**Three slices** (ADR 0016): 1) engine, 2) login + API keys, 3) previews. Slice 1 alone is a usable deploy tool.

## 🧭 Ground rules (from the ADRs)
- One binary: `crabploy` (client and server subcommands) (0018).
- Rust, all in one daemon process including the proxy (0001, 0012).
- Embedded store, no extra database process (0020).
- Docker is the container runtime. It must already be installed on the VPS; `server install` checks and says what to do if it is missing.
- `--json` everywhere, no prompts with `--yes` or in CI (0017).
- No reconcile engine: Crabploy acts only on the target you name (0004).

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
# server = "prod"                         # optional: client context name (see 1.5); default = current context
# protected = true                        # optional: refuses destroy without --force-protected (0006)
# env = ["DATABASE_URL", "SECRET_KEY"]    # ❓ see 1.4, or use env_names_from
# env_names_from = ".env.schema"          # ❓ see 1.4
```

Defaults that are not in the file: health timeout 60 s (2 consecutive successes, checked every 2 s), drain time 30 s, keep the last 5 deploys, restart policy `unless-stopped`.

❓ **Choice 1: where does the image come from?**
- **A. A registry only (recommended).** CI or you build and push the image; the server pulls it. Simple, and it is how CI works anyway. Private registries via `CRABPLOY_REGISTRY_USER` / `_PASSWORD` in the deploy environment.
- **B. Also build locally and upload** the image straight to the server (no registry). Nicer for solo hacking, but we write and test an image-upload path. Can be added later without changing anything else.

### 1.2 Commands (slice 1)

| Command | Where | What it does |
|---|---|---|
| `crabploy server install --host <domain> --email <acme-email>` | VPS (root) | Installs the daemon as a systemd service, creates data dir and the Docker network `crabploy`, starts it, waits for its own TLS cert, prints the bootstrap key and the exact `context add` command. |
| `crabploy server run` | VPS | Runs the daemon in the foreground (systemd calls this). |
| `crabploy server upgrade` | VPS (root) | Replaces the binary and restarts the daemon (a short blip, see 1.7). |
| `crabploy context add <name> --server <url> --token <key>` | client | Saves a server in the client config. Slice 2 adds `login` as the normal way. |
| `crabploy context ls / use <name>` | client | List or switch servers. |
| `crabploy deploy [--tag <tag>] [--yes] [--json]` | client | The deploy described above. Default tag `latest`. |
| `crabploy status [<app>] [--json]` | client | What runs on the server: apps, versions, health. |
| `crabploy rollback <app> [--to <deploy-id>] [--json]` | client | Re-deploys the previous (or chosen) version through the same health-checked swap. |
| `crabploy logs <app> [--follow] [--lines N]` | client | App container logs through the API. |
| `crabploy destroy <app> [--force-protected] [--yes]` | client | Removes an app. Protected apps refuse without the flag (0006). Admin only (slice 2). |

Global flags: `--context/-c <name>`, `--json`, `--yes`, `--no-color`.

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
[contexts.prod]
server = "https://deploy.example.com"
```
Tokens are **not** in this file: they go to the OS keychain, or if there is none, to `~/.config/crabploy/tokens` with `0600` (ADR 0010). `CRABPLOY_TOKEN` and `CRABPLOY_SERVER` override everything (CI).

### 1.6 Server layout
```
/etc/crabploy/server.toml       host, ACME email, listen ports, drain time (small, human-edited)
/var/lib/crabploy/crabploy.db   embedded SQLite: apps, deploys, env, routes, (later) users, tokens, audit
/var/lib/crabploy/certs/        ACME account key and certificates (0600)
/run/crabploy/admin.sock        root-only local socket (slice 2)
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
- The proxy sits behind one small internal interface so the kamal-proxy fallback (0012) stays possible if the spike fails.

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

- **`crabploy login <server-url>`** asks for username and password once, saves a session token (keychain, else owner-only file). `logout`, `whoami`.
- **Accounts:** `crabploy user add <name> --role admin|member`, `user ls`, `user rm`, `user passwd`. Passwords hashed with Argon2id, failed logins rate limited per account and per IP.
- **API keys for CI:** `crabploy key add --label github-ci [--role member] [--expires 90d]` prints the key once. `key ls`, `key revoke`. CI sets `CRABPLOY_TOKEN`.
- **Roles:** admin and member as defined in 0010.
- **First admin:** user and key commands work from any machine with an admin token. **On the server itself** they also work with no token through the root-only socket `/run/crabploy/admin.sock`: that is how the first admin is created. Once an admin exists, the **bootstrap key from slice 1 is revoked** (it is not kept as a second way in).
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

1. Fresh VPS: `server install`, TLS cert issued for the API host.
2. **Slice 1:** deploy a small app; run a `curl` loop against it **during** a second deploy: zero failed requests. Deploy a deliberately broken image: rejected, curl loop unaffected, exit code 4. Roll back: works with zero failed requests. Restart the daemon: routes come back.
3. The conformance checklist in ADR 0021 (🟢 rows) passes as our own Rust tests.
4. **Slice 2:** from a different machine: `login`, deploy, `status`. A CI-style call with an API key. A member cannot create users or destroy; revoking a key makes its next call fail.
5. **Slice 3:** create a preview with a short test expiry; see it expire by itself; `cleanup --dry-run` matched what the timer did. Production app untouched.
6. 🪶 **Footprint (ADR 0020):** idle RAM of daemon + proxy together after ~10 minutes idle with one small app, proxy measured separately, compared with **one idle reading from Carlo's current Haloy install**. Bar: at or below it. Stretch: 20% lower (a guess).

## ❓ Choices for Carlo (everything else is decided)
1. **Image source:** registry only (A, recommended) or also build-and-upload from the laptop (B).
2. **Env names:** list in `crabploy.toml` (A) or read from the `.env.schema` names (B, recommended).

## 🟡 Still open (not blocking the start)
Encryption at rest of stored env values · audit log export · token rotation tooling · IP allowlist · DR key location (0011) · the install script's home (no domain chosen yet) · wildcard certs for previews.
