# 0013. Where the registry lives

- Status: ✅ Accepted (2026-12-17); built **after** milestone 1
- Note (2026-12-18): the git registry file is no longer planned. The server is the source of truth and recovery uses encrypted backups; a cross-machine overview, if needed, comes from a primary that knows its nodes (proposal 0025).
- Date: 2026-12-17

## Context
The makeshift registry today is a GitHub repo that an agent keeps up to date. By 0003: daemons know what *runs*, git knows what's *intended*. The registry answers "which app is on which server, in which project?"

## Decision
🅒 **Both, joined by the CLI.**
- 📄 **Git file = intent.** One **registry repo** holds the file (for example `registry.toml`). Apps are grouped by **project** as a field in that file, so projects never mix.
- 🖥️ **Daemon = reality.** Each daemon already knows exactly what runs on its server.
- 🔀 **The CLI joins them** (`crabploy status` across contexts shows: matches, missing, extra). It only **reads and reports**; it never edits either side (0004).
- ⏭️ **Timing:** after milestone 1 (0016). In milestone 1 the CLI holds several server contexts (0018) and each daemon answers for itself, with no cross-server overview.

## Consequences
- ➕ Rebuild after disaster: the git file says what to put back (0007).
- ➕ Drift is visible.
- ➖ Two places to keep in sync by hand or by an agent.
- ➖ The file format is not designed yet. It gets its own short spec after milestone 1.

## Alternatives considered
- 🅐 Git file only: goes stale when someone deploys by hand.
- 🅑 Daemon database only: lost with the server, and no cross-server view without asking every daemon.
- Registry inside each app's repo: spreads the overview over many repos, so no single list of what runs where.
