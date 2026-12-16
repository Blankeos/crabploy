# 0006. Protected apps

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
Deleting a database by mistake is the worst thing a deploy tool can do.

## Decision
- 🛡️ Databases, and anything marked **protected**, **refuse `destroy`** unless an explicit flag is passed.
- The flag has to be deliberate (a long, named flag, never a short one, never implied by `--yes`).
- Protected status is stored by the daemon, so it applies no matter who calls.

## Consequences
- ➕ Agents and scripts can't wipe data by accident.
- ➖ One extra step when you really mean it.

## Alternatives considered
- Confirmation prompt only: doesn't work for agents (they auto-confirm).
- No protection: unacceptable.
