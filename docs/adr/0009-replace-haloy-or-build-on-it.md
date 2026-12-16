# 0009. Replace Haloy or build on it?

- Status: 🟡 Proposed (settle this first: it changes every other ADR)
- Date: 2026-12-17

## Context
Haloy already works for Carlo and saved him ~1.2-1.5 GB RAM vs. Dokploy. The gaps (access control, audit log, registry, previews with expiry, env integration, UI) are mostly about *control and visibility*, not about running containers.

On Nov 8 Carlo leaned toward a **team dashboard on top of Haloy** instead of a rewrite. The dashboard would itself be a Haloy app, use SQLite + Litestream, and have its own Beszel-like monitoring.

What we verified in Haloy's source (see README fact log): it is MIT, has its own Go reverse proxy, SQLite state, a **single bearer token** with no roles or audit, and 1Password/SOPS secret sources.

## The three options

### 🅐 Full Rust replacement
Build daemon, proxy, deploy logic, CLI and registry in Rust.
- ➕ Everything fits your design (roles, previews, protected apps from day one).
- ➕ One language, matches crabcode.
- ➖ Biggest job by far. Proxy, TLS, zero-downtime and rollback must all be re-won and tested.
- ➖ You carry the full maintenance load alone.

### 🅑 Control layer over Haloy
Keep Haloy as the engine. Build a Crabploy app (CLI + dashboard) that talks to haloyd's API and adds roles, audit log, registry, preview expiry, monitoring.
- ➕ Smallest path to fixing the gaps people feel.
- ➕ The deploy engine stays proven and upstream-maintained.
- ➖ The one-token API is a hard ceiling: Crabploy holds the master token, so real per-user enforcement lives in *your* layer only. Anyone with the token bypasses it.
- ➖ Preview expiry would live outside the daemon, which conflicts with 0005 ("daemon owns it") unless Haloy changes.
- ➖ Depends on Haloy's API staying stable.

### 🅒 B first, then swap Haloy parts over time
Ship B now. Later replace pieces (proxy, daemon) with Rust, one at a time, behind the same Crabploy interface.
- ➕ Useful in weeks, not months, and a clear path to A.
- ➕ Each swap is small and testable.
- ➖ Two systems to run for a while. Risk of never finishing the swaps (then it is just B).

## Recommendation
**🅒.** It gives the quick win (B) without locking out the long-term goal (A), and it keeps 0007 honest by never leaving Carlo without a working deploy path. Start by deciding whether Haloy can accept upstream changes (roles, preview TTL); that tells us how far B can go.

## Decision
*Pending Carlo.*

## Consequences
Depends on the choice. If A or C, 0012 (proxy) matters a lot. If B only, 0012 can be dropped.
