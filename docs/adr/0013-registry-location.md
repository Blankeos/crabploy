# 0013. Where the registry lives

- Status: ⚪ Dropped for now (superseded 2026-12-18 by the server being the source of truth, 0003, and by encrypted state backups, 0026)
- Note (2026-12-18): a cross-machine overview, if needed, comes from a primary that knows its nodes (proposal 0025), not from a file.
- Date: 2026-12-17 (accepted), 2026-12-18 (dropped)

## Context
A registry was proposed for two reasons: to rebuild servers after a disaster (0007), and to see which app runs on which server across several servers (an overview).

For one server the daemon already knows exactly what runs and what each app's definition is. The disaster-recovery reason is met better by backing up the daemon's own state off the server (0026): a git file would have to be kept in sync by hand or by an agent and would drift from what the server actually holds.

## Decision
- 🟢 **No separately maintained registry.** The server is the source of truth (0003).
- 💾 Disaster recovery uses the server state snapshot and data backups (0026).
- 🔭 A multi-server overview, if it is wanted later, is a **read-only CLI view**: `crabploy status --all-contexts` asks each configured server (contexts, 0018) and prints one table. It stores nothing and nobody edits it.
- 🔁 This ADR is revisited only if a real need appears that a read-only view cannot meet.

## Consequences
- ➕ Nothing extra to maintain, and nothing that can go stale.
- ➕ The registry file format never has to be designed.
- ➖ The overview exists only while the servers are reachable.

## Alternatives considered (the original options)
- 🅐 Git file only: goes stale when someone deploys by hand.
- 🅑 Daemon database only: this is what we now do, with off-server backups (0026) covering the loss of the server.
- 🅒 Git file for intent plus the daemon for reality, joined by the CLI (the earlier decision): two places to keep in sync for little gain on one server.
