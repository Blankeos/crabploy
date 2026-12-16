# 0010. Access and login

- Status: ✅ Accepted (direction); sub-questions below are 🟡 open
- Date: 2026-12-17

## Context
Haloy has one API token per server: all or nothing, no read-only, no audit log (verified in source). Carlo does not want a raw shared API key as the first thing. He wants something simple but secure that feels natural from a laptop.

## Decision
- 🔐 A simple but **secure login system** on the server.
- 💻 **`crabploy login`** is the everyday way a person authenticates from the CLI. After that, commands just work.
- 🤖 **API keys** exist as *one option*, mainly for **CI**. They are **created and revoked on the server** (so you mint/rotate them where the daemon lives).
- 📒 Every write is recorded in an **audit log** (who, what, when, result).

## Open sub-questions (not decided yet)
1. **How login works technically:** username + password vs. device-code/browser flow vs. SSH-key challenge. (Proposed: see the question Carlo is being asked next.)
2. **Roles model:** one admin only at first? Or `admin` / `deployer` / `read-only` from the start? Per-person vs. per-role matters most once a teammate or client joins.
3. **Token storage on the client:** OS keychain vs. a `0600` file in the client config dir.
4. **Rotation and expiry:** session lifetime, refresh, how API keys are rotated.
5. **Audit log destination:** the daemon's database only, exportable file, or shipped elsewhere.
6. **Network exposure:** the daemon's API must not be a wide-open internet surface (rate limiting, optional allowlist, TLS only).

## Consequences
- ➕ Fixes "all or nothing" and gives one natural path for humans and one for CI.
- ➖ A login system is more to build and to get right than a static token. It must be small and boring.
- ➖ Until the sub-questions are settled, nothing here can be implemented.

## Alternatives considered
- Raw per-server API token as the first thing (Haloy's model): rejected by Carlo as the starting point.
- mTLS / full SSO: powerful but heavy; revisit if clients get access.
