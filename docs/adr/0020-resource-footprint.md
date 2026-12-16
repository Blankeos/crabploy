# 0020. Resource footprint: low RAM is a first-class goal

- Status: ✅ Accepted (Carlo, 2026-12-17)
- Date: 2026-12-17

## Context
Carlo runs everything on one ~10 GB VPS. Moving from Dokploy to Haloy saved ~1.2-1.5 GB RAM, and that saving is a big part of why Crabploy exists. Carlo's own checks already established Haloy's footprint, so we do **not** re-benchmark it here.

## Decision
- 🪶 **Goal: the idle daemon (including the proxy) uses RAM at or below Haloy's idle footprint.** Better is welcome.
- The **CLI** is a short-lived process and should stay small and quick to start.
- ✅ The target in 0016 is confirmed by Carlo (2026-12-17): at or below Haloy's idle footprint, stretch 20% lower. The Haloy reading itself is taken once from his VPS at measurement time.
- 📏 No exact numbers are invented here. A **concrete, measurable target** (e.g. idle MB on a fresh VPS) is set when the first milestone is defined (0016) and checked against Haloy then.

### What this implies for the Rust design
- 📦 **Two small static binaries**, `crabployd` (daemon + proxy) and `crabploy` (client), so neither side carries the other's code (0018).
- 🚫 No heavy runtimes (no JVM/Node/Python in the daemon) and no always-on helper containers just for Crabploy itself.
- 🧩 Be picky with dependencies and features: every crate and every built-in feature has to earn its RAM.
- 🔀 **The proxy is part of the footprint.** It runs all day, so its memory counts as much as the daemon's (0012).
- 📊 Built-in features that run all day (monitoring, UI, schedulers) must be cheap or optional (0014, 0017).
- 💾 Prefer an embedded store (SQLite-style) over a separate database process.

## Consequences
- ➕ More RAM left for the apps that actually matter (Rybbit's ClickHouse, Chatwoot, etc.).
- ➕ Pushes toward simple designs, which fits 0017.
- ➖ Rules out some convenient but heavy options (big proxy stacks, always-on dashboards).
- ➖ Needs a measuring habit: the footprint must be checked at milestone time, not just assumed.

## Alternatives considered
- Not stating a RAM goal: leaves it to drift upward as features arrive.
- A fixed number now: would be a guess. Set it with real measurements at 0016.
