# 0014. Monitoring

- Status: ✅ Accepted (Carlo, 2026-12-17: "go with your recommendations")
- Date: 2026-12-17

## Context
Carlo runs Beszel, deployed through Haloy. It showed that his RAM goes mostly to Rybbit's ClickHouse and Chatwoot, not the deploy tool. Haloy has no resource monitoring of its own, and a dashboard is not a v1 goal (0017).

## Decision
🅐 **Link to Beszel.** Crabploy has **no always-on collector** (0020).
- At most, `crabploy status` may show per-app memory **computed on demand** from Docker stats, only when the command runs. If that turns out not to be cheap, it is dropped.
- Beszel itself is deployed as a normal Crabploy app, like anything else.

## Footprint (0020)
Any always-on monitoring costs RAM, and RAM is a first-class goal. Full Beszel-like monitoring inside a dashboard (the Nov 8 idea) is the opposite of that goal and waits until a dashboard exists.

## Consequences
- ➕ No wheel reinvented, no extra RAM.
- ➖ Two tools to look at (Crabploy for deploys, Beszel for resources).

## Alternatives considered
- 🅑 Built-in per-app CPU/RAM view: only the on-demand version above.
- 🅒 Full built-in monitoring: rejected for now.
