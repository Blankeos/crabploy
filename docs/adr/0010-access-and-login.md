# 0010. Access and login

- Status: ✅ Accepted and built (login, roles, API keys, audit, recovery); network exposure and an audit export are still 🟡 open (listed below)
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
- 👤 The **first admin** is created with the one-time setup code the server installer prints (0018). After that, an **admin creates accounts** with `crabploy user add <name>` (through the API, from any machine). No public sign-up.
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
1. **Roles ✅:** **admin and member only in v1**. Read-only comes later.
   - **admin:** everything: accounts, API keys, the audit log, destroying apps (including protected ones with the explicit flag).
   - **member:** deploy, roll back, status, logs, previews and cleanup, and destroying **previews**. Cannot manage accounts or keys, read the audit log, or destroy a real app.
   - An API key carries a role (default **member**). A login session always has the account's *current* role, so demoting someone applies immediately.
2. **Login mechanics ✅:** `POST /v1/login` with a username and password returns a session token. Passwords are hashed with **Argon2id** (the `argon2` crate's recommended defaults, a random salt per password, a PHC string so the parameters can be raised later). At most **two hashes run at once** (each uses about 19 MiB while it runs), so a burst of logins cannot spike memory. A password is 10 to 256 characters; length is the only rule.
3. **Tokens ✅:** `cbs_` (session) and `cbk_` (API key) followed by 256 random bits. Only the SHA-256 of the token is stored. A session lasts **30 days after its last use** (the expiry slides; it is written at most once a minute). API keys have an optional expiry in whole days (1 to 3650). Revoking takes effect on the next call. Changing a password ends that account's sessions; removing an account ends its sessions; API keys it created keep working until an admin revokes them (CI should not break because someone left).
4. **Rotation ✅:** there is no silent refresh to rotate. To rotate a leaked API key: create a new one, switch CI to it, revoke the old one (`crabploy key add`, then `crabploy key revoke`). To rotate a session: `crabploy logout` and `crabploy login`.
5. **First admin ✅:** `crabployd init` prints a **one-time setup code** (`XXXXX-XXXXX`, ten characters from a 31-letter alphabet, about 49 bits; only its hash is stored in `server.toml`). The first `crabploy login --code ...` chooses the admin's username and password and spends the code. The code is also refused once any admin exists, wrong codes are limited to **10 per hour** from anywhere, and the check-and-create step is serialised so two clients cannot both spend it. The slice 1 **bootstrap key stops working as soon as an admin exists**.
6. **Rate limits ✅:** 5 failed logins per account and 20 per client address in 15 minutes; after that a login (even with the right password) gets `429 rate_limited` until the window ends. A missing account and a wrong password give the same answer and take the same time. The counters live in memory, so restarting the daemon clears them. The client address comes from the `X-Forwarded-For` header our proxy sets when the request arrives through it.
7. **Recovery ✅:** `crabployd reset-admin --username NAME` on the server sets a new random password for that admin (creating the account if needed), ends its sessions and prints the password once. It works directly on the data directory, so it needs the same access as root on that machine. This replaces the root-only socket idea: same trust level, nothing extra listening.
8. **Audit log destination ✅:** the daemon's own SQLite store (table `audit`), bounded to the newest 200 000 records. Read it with `crabploy audit [--since 1d] [--limit N] [--json]` (admin only); export is `crabploy audit --json`. Recorded: logins (ok and failed), the setup, user and key changes, password changes, deploy, rollback and destroy requests, and every refused (403) attempt. A deploy or rollback is recorded when it is *accepted*; the outcome is in the stream and in `status`. Unauthenticated bad-token calls are not recorded (a scan would fill the log); failed *logins* are. No password, token or key is ever written to it.
9. **Client storage ✅:** the **macOS keychain** when there is one, otherwise a file with `0600` permissions; the CLI says which. Linux and CI use the file (no dependable keychain on a server). `CRABPLOY_TOKEN` / `CRABPLOY_SERVER` override everything, for CI. `CRABPLOY_TOKEN_STORE=file|keychain` forces the choice.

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
