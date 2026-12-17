# 0003. Source of truth

- Status: ✅ Accepted; revised 2026-12-18 (the separate git registry was dropped, see 0013; backups are 0026)
- Note (2026-12-18): see also proposal 0025 for several machines (a primary that knows its nodes).
- Date: 2026-12-17

## Context
Two questions get mixed up: "what is running?" and "what should be running?" A third question follows: what survives if the server is lost?

## Decision
- 🟢 **The daemon on each server is the source of truth** for what runs there and for the definition of each app (its deploy history, specs, routes, accounts and keys).
- 📄 Each app's own `crabploy.toml` stays in that app's own repository. That is the author's input to a deploy; it is not a second copy of the server's state.
- 💾 The server's state is protected by **encrypted off-server backups** (0026), not by a hand-kept registry. A fresh server is rebuilt from those backups (0007).
- 🔍 A multi-server overview, if wanted later, is a read-only view that asks each configured server. It is not a file anyone maintains.

## Consequences
- ➕ One place to look for what is deployed, and it cannot go stale.
- ➕ Nothing to keep in sync by hand.
- ➖ If the server is lost, its state exists only as far as the last backup (0026 defines the schedule and retention).

## Alternatives considered
- Git as the only truth: wrong whenever someone deploys by hand.
- A registry repository kept next to the servers: dropped (0013). It duplicated what the daemon already knows and went stale.
