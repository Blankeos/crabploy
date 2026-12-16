# 0010. Access and login

- Status: ✅ Accepted (login design and roles: admin + member); the rest is 🟡 open (listed below)
- Date: 2026-12-17

## Context
Haloy has one API token per server: all or nothing, no read-only, no audit log (verified in source). Carlo does not want a raw shared API key as the first thing. He wants "nice and simple auth" that feels natural from a laptop, and that does not "hinder us too hard" later.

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

## Still open 🟡 (not decided yet)
1. ~~**Roles model**~~ ✅ Settled (Carlo, 2026-12-17: "go with your recommendations"): **admin and member only in v1**. Read-only comes later.
   - **admin:** everything, including users, API keys, the audit log, and destroying protected apps.
   - **member:** deploy, roll back, status, logs, previews and cleanup. Cannot manage users or keys, and cannot destroy.
   - An API key carries a role (default **member**).
2. **Rotation:** exact session lifetime, whether sessions refresh silently, how a leaked key is rotated.
3. **Audit log destination:** the daemon's store only, an exportable file, or shipped elsewhere.
4. **Network exposure:** the API must not be a wide-open internet surface (TLS only, optional IP allowlist, port choice). Likely settles together with the proxy ([ADR 0012](0012-proxy.md)).

## Consequences
- ➕ One simple path for people (`crabploy login`) and one for CI (an API key), with a single token kind behind both.
- ➕ Adding device code or other methods later does not touch the CLI, the API or the audit log.
- ➖ A login system is more to build and get right than a static token. It must stay small and boring.
- ➖ Passwords mean we hold password hashes. Argon2id plus rate limiting is the mitigation.

## Alternatives considered
- **Raw per-server API token** (Haloy's model): rejected by Carlo as the starting point. It is still available, in a better form, as an API key.
- **SSH-key challenge:** secure with no passwords, but hard for a non-technical teammate or client. Could be added later as another login method.
- **Device code first:** needs a web page, which conflicts with no-UI-in-v1 and the RAM goal. Allowed later (see above).
- **mTLS / full SSO:** powerful but heavy. Revisit if clients get access.
