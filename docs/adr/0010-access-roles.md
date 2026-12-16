# 0010. Access roles

- Status: 🟡 Proposed
- Date: 2026-12-17

## Context
Haloy has one API token per server: all or nothing, no read-only, no audit log (verified in source). Rotating means re-running `haloyd init`, and the daemon API is internet-facing.

## Decision (recommendation)
Start with **one token per role**, not per person:
- 🔑 `admin`: everything, including `destroy` of protected apps.
- 🚀 `deployer`: deploy, rollback, previews. No destroy of protected.
- 👀 `read-only`: status, logs, list.

Plus:
- Tokens are **rotatable without a restart** (new token valid, old one revoked on a timer).
- Every write call is appended to an **audit log** (who/role, what, when, result), stored in the daemon's database and exportable.
- Move to per-person tokens later, when a teammate actually joins.

## Consequences
- ➕ Smallest thing that fixes "all or nothing".
- ➖ Without per-person tokens, the audit log says *role*, not *person*.
- Depends on 0009: under option B, enforcement only works in the Crabploy layer.

## Alternatives considered
- Per-person tokens now: more to build and manage for a one-person setup.
- mTLS / SSO: powerful, heavy; revisit if clients get access.

## Open for Carlo
Do teammates or clients get access soon? If yes, per-person moves up.
