# 0010. Access and login

- Status: ✅ Accepted and built (login, roles, API keys, session management and key rolling, audit, recovery); network exposure and an audit export are still 🟡 open (listed below). Revised 2026-12-18: sessions can be listed and ended, keys can be rolled, the no-usable-secret invariant is stated and tested, and the auth-library and dependency-policy decisions are recorded.
- Date: 2026-12-17

## Context
Haloy has one API token per server: all or nothing, no read-only, no audit log (verified in source). A raw shared API key is not the starting point. Authentication should be simple, feel natural from a laptop, and not constrain later additions (other login methods, roles, audit).

## Decision

### 🔐 The shape: one token kind, many ways to get one
Every way of logging in ends the same way: the server hands back a **session token**. Everything after that (the CLI, the daemon API, the audit log) only sees the token, never *how* you got it.

```
password login ─┐
device code ────┼──►  session token  ──►  every API call
(future methods)┘          ▲
API key (CI)  ─────────────┘  same kind of token, minted on the server
```

Think of a **wristband at a festival**: you can get it at the front gate with a ticket, or from the VIP desk, or staff can hand you one. Once it's on your wrist, every door only checks the wristband.

### 🔑 v1: username and password
- 👤 The **first admin** is created on the server by the install wizard (you choose the username and password there; see the 2026-12-18 update in item 5). For automated installs without `--admin`, the one-time setup code the installer prints is the fallback (0018). After that, an **admin creates accounts** with `crabploy user add <name>` (through the API, from any machine). No public sign-up.
- 💻 **`crabploy login`** asks for server, username and password once. The server checks the password and returns a session token.
- 🧂 Passwords are hashed with **Argon2id** and never stored or logged in plain text.
- 🛑 Failed logins are **rate limited** per account and per IP.

### 🎫 The token
- Opaque random string (256 bits, from the OS random source), shown **once**.
- The server stores only its **hash**, plus: id, owner, label, created, last used, expiry (optional), revoked flag.
- Revoking = flip the flag. Takes effect on the next request.
- **Session tokens** from `crabploy login` expire after a default period (proposed 30 days, sliding on use). **API keys** are the same kind of token with a **label** and an **optional expiry**.
- Stored in the same **embedded store** the daemon already uses for its state ([ADR 0020](0020-resource-footprint.md)): no extra process, no extra RAM.

### 🤖 API keys for CI
- Created and revoked **on the server**: `crabploy key add --label github-ci [--expires 90d]`. The key is printed once.
- Used by CI as an environment variable (`CRABPLOY_TOKEN`). The CLI picks it up automatically, so CI never needs `login`.
- They show up in `crabploy key list` and in the audit log by label.

### 💾 Client side
- Token is kept in the **OS keychain** when one is available.
- Fallback when there is none (a headless box, CI, a container): a file in the client config dir with `0600` permissions. The CLI says which one it used.
- One client config can hold **several servers** (contexts), each with its own token ([ADR 0018](0018-two-sided-ergonomics.md)).

### 📒 Audit log
Every write is recorded: **who** (token id and owner), **what**, **when**, **result**. How it is stored and exported is still open (below).

### 🔌 Later: device code
A browser or device-code flow is **allowed for later** and fits the design above: it is just another way to mint the same session token, so nothing else changes.

Honest cost: it needs a tiny **approval page served by the daemon**. That is the only place a web page might ever be needed for auth. It stays **out of v1** ([ADR 0017](0017-product-principle.md): no UI in v1; [ADR 0020](0020-resource-footprint.md): low RAM).

### 🧱 Why this won't hinder us later
- New login methods are additive: they only add a way to mint a token.
- Roles can be added by attaching a role to the token owner. The token format does not change.
- Token hashes live in the embedded store, so moving or exporting them is a normal data task.

## Decided while building (2026-12-18)
1. **Roles ✅ (extended by [ADR 0030](0030-roles-owner-admin-developer.md): Owner, Admin and Developer replace admin and member):** **admin and member only in v1**. Read-only comes later.
   - **admin:** everything: accounts, API keys, the audit log, destroying apps (including protected ones with the explicit flag).
   - **member:** deploy, roll back, status, logs, previews and cleanup, and destroying **previews**. Cannot manage accounts or keys, read the audit log, or destroy a real app.
   - An API key carries a role (default **member**). A login session always has the account's *current* role, so demoting someone applies immediately.
2. **Login mechanics ✅:** `POST /v1/login` with a username and password returns a session token. Passwords are hashed with **Argon2id** (the `argon2` crate's recommended defaults, a random salt per password, a PHC string so the parameters can be raised later). At most **two hashes run at once** (each uses about 19 MiB while it runs), so a burst of logins cannot spike memory. A password is 10 to 256 characters; length is the only rule.
3. **Tokens ✅:** `cbs_` (session) and `cbk_` (API key) followed by 256 random bits. Only the SHA-256 of the token is stored. A session lasts **30 days after its last use** (the expiry slides; it is written at most once a minute). API keys have an optional expiry in whole days (1 to 3650). Revoking takes effect on the next call. Changing a password ends that account's sessions; removing an account ends its sessions; API keys it created keep working until an admin revokes them (CI should not break because someone left).
4. **Rotation ✅:** there is no silent refresh to rotate. To rotate an API key use `crabploy key roll <id>` (see 11). To rotate a session: `crabploy logout` and `crabploy login`.
5. **First admin ✅:** `crabployd init` prints a **one-time setup code** (`XXXXX-XXXXX`, ten characters from a 31-letter alphabet, about 49 bits; only its hash is stored in `server.toml`). The first `crabploy login --code ...` chooses the admin's username and password and spends the code. The code is also refused once any admin exists, wrong codes are limited to **10 per hour** from anywhere, and the check-and-create step is serialised so two clients cannot both spend it. The slice 1 **bootstrap key stops working as soon as an admin exists**.
   **Update 2026-12-18:** the normal path now creates the first account **on the server**: the install wizard asks for a username and a password (typed twice without echo, or Enter for a generated one shown once) and runs `crabployd create-owner --username NAME`, which reads the password from standard input (never on a command line, in shell history or a log), hashes it with Argon2id, makes the account the Owner, spends the setup code, and refuses once an Owner exists. Non-interactive installs do the same with `--admin NAME` plus `--admin-password-file`, `--admin-password-stdin` or `CRABPLOY_ADMIN_PASSWORD` (without a password one is generated and printed once). The laptop then just runs `crabploy login https://HOST`. The setup code above stays as the fallback for automated installs without `--admin`.
6. **Rate limits ✅:** 5 failed logins per account and 20 per client address in 15 minutes; after that a login (even with the right password) gets `429 rate_limited` until the window ends. A missing account and a wrong password give the same answer and take the same time. The counters live in memory, so restarting the daemon clears them. The client address comes from the `X-Forwarded-For` header our proxy sets when the request arrives through it.
7. **Recovery ✅:** `crabployd reset-admin --username NAME` on the server sets a new random password for that admin (creating the account if needed), ends its sessions and prints the password once. It works directly on the data directory, so it needs the same access as root on that machine. This replaces the root-only socket idea: same trust level, nothing extra listening.
8. **Audit log destination ✅:** the daemon's own SQLite store (table `audit`), bounded to the newest 200 000 records. Read it with `crabploy audit [--since 1d] [--limit N] [--json]` (admin only); export is `crabploy audit --json`. Recorded: logins (ok and failed), the setup, user and key changes, password changes, deploy, rollback and destroy requests, and every refused (403) attempt. A deploy or rollback is recorded when it is *accepted*; the outcome is in the stream and in `status`. Unauthenticated bad-token calls are not recorded (a scan would fill the log); failed *logins* are. No password, token or key is ever written to it.
9. **Client storage ✅:** the **macOS keychain** when there is one, otherwise a file with `0600` permissions; the CLI says which. Linux and CI use the file (no dependable keychain on a server). `CRABPLOY_TOKEN` / `CRABPLOY_SERVER` override everything, for CI. `CRABPLOY_TOKEN_STORE=file|keychain` forces the choice.
10. **Sessions are visible and revocable ✅:** `crabploy session ls [--user NAME] [--all]` lists login sessions with id, user, created, last used, expiry, the host label the client sent, its user agent, and the source address as the server saw it, and marks the one that made the request. `crabploy session revoke <id>` ends one; `crabploy session revoke --all [--user NAME] [--keep-current]` signs a user out everywhere. An admin may do this for any user; a member may list and end only their own. The next request with an ended session fails with `401`. Ending the account's sessions also happens on `user rm` and on a password change or reset, and takes effect on the next request. `user rm` reports how many sessions ended and how many API keys the user created are still valid; `--revoke-keys` ends those too. API: `GET /v1/sessions`, `DELETE /v1/sessions/{id}`, `DELETE /v1/users/{name}/sessions`.
11. **API keys can be rolled and revoked in bulk ✅:** `crabploy key roll <id> [--grace 10m] [--expires 90d]` makes a new secret for the same key: same label, role and owner, and the same expiry policy (the number of days it was created with, unless `--expires` names another). The new secret is generated on the server, shown once, and only its hash is stored. The new key has its own id and records the key it replaced (`rolled_from`); the audit log records both ids. The old secret is revoked at once, or, with `--grace`, keeps working until the grace period ends (at most 30 days, and never longer than it had left anyway) so CI can be updated without a gap. `crabploy key revoke --user NAME` and `--label LABEL` revoke every live key matching (one of them is required; revoking all keys at once is not offered). API: `POST /v1/keys/{id}/roll`, `POST /v1/keys/revoke`.
12. **The server never holds a usable secret ✅ (invariant):** session tokens, API keys, rolled keys, passwords and the setup code exist in plain form only in the response that creates them (or, for a password, in the request that sets it). The store holds the SHA-256 of each token and an Argon2id hash of each password. List and audit endpoints, `--json` output and error messages carry ids, labels and times, never a secret. The audit log records actions and ids, not values. `secrets_never_stored.rs` proves this after logins, keys, rolls and password changes by searching for every secret handed out in the database files (including the write-ahead log), a snapshot of the database, the backup state archive and every list and audit answer; `sessions_e2e.rs` does the same for the real daemon's log output and the printed list commands.
13. **Timing ✅:** a presented token is hashed with SHA-256 and looked up by that hash in a unique index of the store. The hash of a secret cannot be steered by an attacker, so the time the lookup takes reveals nothing useful. The two direct comparisons of secret-derived values, the bootstrap key and the setup code, go through `auth::verify`, which compares equal-length digests without stopping at the first difference. Password checks use Argon2's own verification, and an unknown account is checked against a dummy hash so it takes as long as a wrong password. No change was needed; nothing else in the daemon compares a secret or a hash directly.
14. **Our own small auth layer, not a framework ✅:** the needs are small (password login, one kind of token, API keys, two roles, an audit log) and the design depends on hash-only storage and a single token kind that every login method mints. The layer sits on well-known primitives that were already dependencies: `argon2` for passwords, `sha2` for token hashes, `getrandom` for secrets. A full authentication framework would add dependency weight and supply-chain exposure, could constrain the single-token-kind design, and would be harder to audit than a few hundred lines that store only hashes.
15. **Dependency policy ✅:** `Cargo.lock` is committed and CI builds with `--locked`. `deny.toml` (cargo-deny) allows only permissive licenses, bans a second TLS stack (OpenSSL, native-tls), allows crates.io as the only source (no git dependencies), and fails on known vulnerabilities; unmaintained or yanked crates and duplicate versions are warnings. `.cargo/audit.toml` lists the few reviewed advisories (all for crates that are not compiled into a shipped binary), and CI runs `cargo audit --deny warnings`. Both run on every pull request, on pushes to `main`, and every Monday, because new advisories appear without any change here (`.github/workflows/supply-chain.yml`, with its action pinned by commit).

## Still open 🟡
- **Network exposure:** the API is reachable only through the proxy's HTTPS on the API host (it listens on loopback). An IP allowlist or a separate port is not built. Revisit with real traffic.
- **Audit export beyond the CLI:** shipping the log elsewhere (a file or a webhook) is not built. `crabploy audit --json` is the export for now.
- **Device-code login:** still later, still just another way to mint the same token (see above).

## Consequences
- ➕ One simple path for people (`crabploy login`) and one for CI (an API key), with a single token kind behind both.
- ➕ Adding device code or other methods later does not touch the CLI, the API or the audit log.
- ➖ A login system is more to build and get right than a static token. It must stay small and boring.
- ➖ Passwords mean we hold password hashes. Argon2id plus rate limiting is the mitigation.

## Alternatives considered
- **Raw per-server API token** (Haloy's model): rejected as the starting point. It is still available, in a better form, as an API key.
- **SSH-key challenge:** secure with no passwords, but hard for a non-technical teammate or client. Could be added later as another login method.
- **Device code first:** needs a web page, which conflicts with no-UI-in-v1 and the RAM goal. Allowed later (see above).
- **mTLS / full SSO:** powerful but heavy. Revisit if clients get access.
