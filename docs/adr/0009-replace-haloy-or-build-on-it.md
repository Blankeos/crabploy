# 0009. Full Rust replacement of Haloy

- Status: ✅ Accepted (2026-12-17)
- Date: 2026-12-17

## Context
Haloy works well in the current setup and saved ~1.2-1.5 GB RAM versus Dokploy. The gaps (access control, audit log, registry, previews with expiry, env integration) are mostly about *control and visibility*, so a layer on top of Haloy was a real option (that was the leaning on Nov 8).

What we verified in Haloy's source (see README fact log): MIT, Go, its own reverse proxy, SQLite state, a **single bearer token** with no roles or audit, 1Password/SOPS secret sources.

## Decision
🅐 **Build our own Rust daemon, proxy, deploy logic and CLI. Immediately.**
- Crabploy does **not** run on top of Haloy and does **not** reuse Haloy's parts.
- Haloy's source stays a **reference design** only (daemon, proxy, deploy logic). It is MIT, so reading it is fine.
- Because the engine is ours, the access model, previews and protected apps (0005, 0006, 0010) are built into the daemon from day one.

## Consequences
- ➕ Everything fits one design. No ceiling from Haloy's one-token API.
- ➕ One language across the owner's tools (matches crabcode).
- ➕ Preview expiry lives in our daemon, so 0005 holds as written.
- ➖ Biggest job: the proxy, TLS, zero-downtime switching and rollback all have to be built and tested (see 0012, 0016).
- ➖ The whole maintenance load is ours.
- ➖ Haloy stays the production tool until Crabploy passes the milestone (0016). Nothing breaks in the meantime.

## Alternatives considered (rejected)
- 🅑 **Control layer over Haloy.** Fastest, but Haloy's single token is a hard ceiling (anyone with it bypasses our roles), preview expiry would live outside the daemon, and we'd depend on Haloy's API staying stable.
- 🅒 **B first, then swap Haloy's parts over time.** Quick win, but two systems for a while and a real risk the swaps never finish. The decision was to go straight to Rust.
