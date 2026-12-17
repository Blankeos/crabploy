# 🦀 Crabploy overview

**Crabploy** (crab + deploy) is a self-hosted deployment tool written in Rust, by [@Blankeos](https://github.com/Blankeos)). It is a sister project to **crabcode**.

## ✅ What it is
- A **CLI-first** tool to put containerized apps on your own VPS, with zero-downtime deploys, HTTPS, and rollbacks.
- Built to be **driven by agents**: `--json` output and non-interactive flags. It should feel like Dokploy, but CLI-first ([ADR 0017](adr/0017-product-principle.md)).
- Easy on **both sides**: two binaries, `crabployd` (server) and `crabploy` (client), each with its own **one-paste installer**. The server installer is seamless and hands you the line to paste on your laptop ([ADR 0018](adr/0018-two-sided-ergonomics.md), [0010](adr/0010-access-and-login.md)).
- A small **per-server daemon**, one per VPS, each independent and the source of truth for itself. No clustering and no registry file; the CLI can hold several server contexts, and recovery uses encrypted off-server backups.
- **Light on RAM**: idle footprint at or below Haloy's ([ADR 0020](adr/0020-resource-footprint.md)).
- Safe by default: **protected apps** can't be destroyed by accident, and **previews expire** on their own.
- Built around **recovery**: a whole server can be rebuilt on a fresh VPS from encrypted off-server backups ([ADR 0025](adr/0025-encrypted-offserver-backups.md), [guide](guides/backups.md)).

## 🚫 What it is not
- Not Kubernetes, Swarm, or any orchestrator.
- Not a reconcile engine: no `plan`/`apply`, no auto-fixing drift.
- Not an automatic-failover system (not for v1).
- Not a Dokploy/Coolify clone with a big feature list, and **no UI in v1**.

## 🚀 What `crabploy deploy` does
You run it in your app's repo (usually as `varlock run -- crabploy deploy`, so your env vars come along). The server pulls your image, starts it **next to** the running version, and waits until the new one passes its health check. Only then does it move traffic over, let old requests finish, and stop the old version. If the new version never gets healthy, nothing changes and you get a clear error. `crabploy rollback` is the same swap with an older version.

## 🔗 Relation to Haloy
**Haloy** (MIT, Go) is the tool in use today and it works well. Crabploy exists because of gaps: one all-or-nothing API token, no audit log, no cross-server overview, no previews that expire, no env-schema integration.

Crabploy is a **full Rust replacement**, not a layer on top of Haloy ([ADR 0009](adr/0009-replace-haloy-or-build-on-it.md)). Haloy's source is only a reference design. Until Crabploy passes its first milestone, Haloy stays in production.

**First milestone ([ADR 0016](adr/0016-first-milestone-scope.md)):** built in three slices, each testable on a real VPS: 1) the deploy engine (zero downtime, broken-deploy rejection, rollback, TLS), 2) login and API keys, 3) previews with daemon-owned expiry.

## 📚 Where to look
- Decisions: [`adr/`](adr/README.md)
- User docs: built with gittydocs ([ADR 0019](adr/0019-user-docs-gittydocs.md))
- Milestone 1 spec and build tasks: [`spec/`](spec/milestone-1.md)

