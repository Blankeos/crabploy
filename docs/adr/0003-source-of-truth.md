# 0003. Source of truth

- Status: ✅ Accepted
- Note (2026-12-18): with the git registry dropped, the daemon holds the deployed definition and recovery comes from encrypted off-server backups; each app's own `crabploy.toml` stays the author's intent. See also proposal 0025 for several machines.
- Date: 2026-12-17

## Context
Two questions get mixed up: "what is running?" and "what should be running?"

## Decision
- 🟢 **The daemon on each server** is the truth for what is **running**.
- 📄 **Git** is the truth for what is **intended**.
- 🔍 The CLI can **show the difference** between the two (read-only, no fixing: see 0004).

## Consequences
- ➕ No stale "what's deployed" file pretending to be reality.
- ➕ The existing agent-kept GitHub list becomes the *intended* side, which is what it's good at.
- ➖ Showing the difference needs both sides reachable.

## Alternatives considered
- Git as the only truth: wrong whenever someone deploys by hand.
- Daemon as the only truth: nothing to rebuild from after a disaster (see 0007).
