# 0016. First milestone scope

- Status: 🟡 Proposed (0009 is settled: full Rust replacement, so the proxy and deploy engine are in scope)
- Date: 2026-12-17

## Context
We need the smallest version Carlo can actually use on his own VPS.

## Decision (draft, to be settled)
Milestone 1 is done when this works on a **real VPS with TLS**:
1. 🚀 Deploy an app with zero downtime while a `curl` loop hits it: no failed requests.
2. 💥 Deploy a **deliberately broken** version: it is rejected by health checks and the old version keeps serving.
3. ⏪ **Roll back** to the previous version.
4. 📋 `crabploy status --json` lists what runs on that server.

Stretch (only if cheap): \`crabploy login\` (0010), a preview with expiry (0005).

5. 🪶 **Footprint target set and measured:** pick a concrete idle-RAM number for daemon + proxy, compare it against Haloy's known idle footprint, and meet or beat it (0020).

Out of scope for milestone 1: multi-server registry join, dashboard, backups, monitoring.

## Consequences
- ➕ A clear pass/fail test for "is this real?".
- ➖ Previews, roles and backups come in later milestones.

## Open for Carlo
Is that the right first slice, or is previews/roles more urgent than rollback proof?
