# 🦀 Crabploy overview

**Crabploy** (crab + deploy) is a self-hosted deployment tool written in Rust, by Carlo ([@Blankeos](https://github.com/Blankeos)). It is a sister project to **crabcode**.

## ✅ What it is
- A **CLI-first** tool to put containerized apps on your own VPS, with zero-downtime deploys, HTTPS, and rollbacks.
- Built to be **driven by agents**: `--json` output and non-interactive flags.
- A small **per-server daemon**, one per VPS, tied together by a light registry. No clustering.
- Safe by default: **protected apps** can't be destroyed by accident, and **previews expire** on their own.
- Built around **recovery**: a whole server can be rebuilt on a fresh VPS from git + off-server backups.

## 🚫 What it is not
- Not Kubernetes, Swarm, or any orchestrator.
- Not a reconcile engine: no `plan`/`apply`, no auto-fixing drift.
- Not an automatic-failover system (not for v1).
- Not a Dokploy/Coolify clone with a big feature list.

## 🔗 Relation to Haloy
Carlo runs **Haloy** (MIT, Go) today and it works well. Crabploy exists because of gaps: one all-or-nothing API token, no audit log, no cross-server registry, no previews that expire, no env-schema integration, no UI.

Whether Crabploy **replaces** Haloy, sits **on top** of it, or starts on top and **swaps parts over time** is still open: see [ADR 0009](adr/0009-replace-haloy-or-build-on-it.md). Haloy's source is the reference design either way.

## 📚 Where to look
- Decisions: [`adr/`](adr/README.md)

