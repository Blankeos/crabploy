# 0014. Monitoring

- Status: 🟡 Proposed
- Date: 2026-12-17

## Context
Carlo runs Beszel, deployed through Haloy. It showed that his RAM goes mostly to Rybbit's ClickHouse and Chatwoot, not the deploy tool. Haloy has no resource monitoring of its own, and a dashboard is not a v1 goal (0017).

## Options
- 🅐 **Rely on Beszel.** Zero build. Crabploy just links to it.
- 🅑 **Build a minimal built-in view:** per-app CPU/RAM from Docker stats, shown in `crabploy status`.
- 🅒 **Full Beszel-like monitoring** inside a dashboard (the Nov 8 idea).

## Footprint (0020)
Any always-on monitoring costs RAM, and RAM is a first-class goal. That pushes toward 🅐 (Beszel already exists and is a separate, optional choice) and a very light 🅑 that reads Docker stats **only when asked**, with no background collector. 🅒 is the opposite of this goal.

## Recommendation
**🅐 for v1, 🅑 as a stretch (computed on demand, no always-on collector).** Beszel already answers the real question (who eats the RAM). Show per-app memory in `status` only if it's cheap. 🅒 waits until a dashboard exists.

## Consequences
- ➕ No wheel reinvented.
- ➖ Two tools to look at until 🅑 or 🅒.

## Open for Carlo
Is "link to Beszel" good enough, or do you want numbers inside `crabploy status`?
