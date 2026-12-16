# 0013. Where the registry lives

- Status: 🟡 Proposed
- Date: 2026-12-17

## Context
Carlo's makeshift registry today is a GitHub repo an agent keeps up to date. By 0003: daemons know what *runs*, git knows what's *intended*. The registry answers "which app is on which server, in which project?"

## Options
- 🅐 **Git file only** (e.g. `registry.toml`). Easy to diff and review. Rebuild-friendly. Goes stale when someone deploys by hand.
- 🅑 **Daemon database only.** Always true for that server. Lost if the server dies; no cross-server view without asking every daemon.
- 🅒 **Both:** git holds intent, each daemon reports reality, and the CLI joins them (`crabploy status` shows matches, missing, and extra).

## Recommendation
**🅒.** It is exactly the split from 0003. The CLI does the join and never edits either side (0004).

## Consequences
- ➕ Rebuild after disaster: the git file says what to put back (0007).
- ➕ Drift is visible.
- ➖ Two places to keep in sync by hand or agent.
- Projects (grouping apps so they don't mix) become a field in the git file.

## Open for Carlo
Should the registry live in its own repo or inside each app's repo?
