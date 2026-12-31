# 📚 Crabploy ADRs

An ADR (Architecture Decision Record) is one short page: *what we decided and why*.

**Status key:** ✅ Accepted · 🟡 Proposed (open, needs a decision) · ⛔ Superseded

**Build plan:** [`../spec/milestone-1.md`](../spec/milestone-1.md) (spec) and [`../spec/milestone-1-tasks.md`](../spec/milestone-1-tasks.md) (ordered tasks).

## Template

```md
# NNNN. Title

- Status: Accepted | Proposed | Superseded by NNNN
- Date: YYYY-MM-DD

## Context
Why this decision exists.

## Decision
What we do. (For Proposed: our recommendation.)

## Consequences
What gets easier, what gets harder.

## Alternatives considered
What we didn't pick, and why.
```

## Index

| # | Title | Status |
|---|-------|--------|
| 0001 | Language and shape | ✅ |
| 0002 | Multi-server model | ✅ |
| 0003 | Source of truth: the server (revised: no registry repository) | ✅ |
| 0004 | No reconcile engine | ✅ |
| 0005 | Preview deployments | ✅ |
| 0006 | Protected apps | ✅ |
| 0007 | Failover vs. recovery | ✅ |
| 0008 | Philosophy | ✅ |
| 0009 | Full Rust replacement of Haloy | ✅ |
| 0010 | Access and login | ✅ built: login, setup code, roles (admin + member), API keys, audit in the store, reset-admin; 🟡 network exposure, audit export beyond the CLI |
| 0011 | Env integration: wrap the deploy with varlock | ✅ (🟡 which names `deploy` sends, see spec) |
| 0012 | Proxy: our own Rust proxy in the daemon, no fallback | ✅ |
| 0013 | Where the registry lives: dropped; the server is the source of truth (0003), recovery through backups (0026) | ⚪ Dropped |
| 0014 | Monitoring: link to Beszel, no always-on collector | ✅ |
| 0015 | Database backups: pg_dump to S3-compatible storage (R2), tested restore | ✅ |
| 0016 | First milestone scope (ambitious: engine, login, previews, in 3 slices) | ✅ |
| 0017 | Product principle: Dokploy feel, CLI-first, no bloat | ✅ |
| 0018 | Two-sided ergonomics: two binaries (`crabploy`, `crabployd`), two one-paste installers, seamless server install | ✅ |
| 0019 | User docs use gittydocs | ✅ |
| 0020 | Resource footprint: low RAM is a first-class goal | ✅ |
| 0021 | Conformance tests from existing proxies (kamal-proxy, Haloy) | ✅ |
| 0022 | Native templates; no Haloy importer | ✅ |
| 0023 | Generated domains (wildcard DNS) | ✅ HTTP; 🟡 TLS unverified |
| 0024 | Optional web dashboard: a static client-side SPA on the existing API (after milestone 1) | ✅ |
| 0025 | A primary server and extra nodes (several machines, one login; single machine unchanged) | 🟡 Proposed |
| 0026 | Encrypted off-server backups: server state snapshots and application data (age, S3-compatible storage) | ✅ |
| 0027 | Published TCP and UDP ports (game servers and other non-HTTP services) | ✅ |
| 0028 | Build on the server from the app's Dockerfile | ✅ |
| 0029 | Environment variables: three ways, production and preview | ✅ |
| 0030 | Roles: Owner, Admin, Developer | ✅ |
| 0031 | Build locally or in CI and upload the image (no registry) | ✅ |
| 0032 | Sign in with Google (OpenID Connect, bring your own client; easy and passwordless) | ✅ Accepted and built |
| 0033 | A smaller crabploy.toml: build shorthand, no env name lists, the keys decide where builds happen | ✅ |
| 0034 | Never send a visitor to an address that may belong to another app | ✅ |
| 0035 | The web dashboard: phone-first scope, React on accessible primitives, cost | ✅ |
| 0036 | Safe upgrades: one mechanism in the daemon, for the server CLI, the API and the dashboard | ✅ |
| 0037 | Push to deploy from GitHub, through the server's own GitHub App | ✅ |
| 0038 | Sign in with an email and a password; no usernames | ✅ |
| 0039 | Sign in with GitHub; sign-in clients live in server.env | ✅ |
| 0040 | Your account page: your password and your sign-in providers | ✅ |
| 0041 | Preview addresses without DNS setup: a generated address until the record exists | ✅ |
| 0042 | Optional email: account emails, failure alerts, and "verified emails only" | ✅ |
| 0043 | The server setup checklist | ✅ |
| 0044 | Templates generate their secrets | ✅ |
| 0045 | Renaming an app: a stable id, the name is a label | ✅ |
| 0046 | Use one template without cloning the repository | ✅ |
| 0047 | Clean up old images and build cache, and show what Docker's memory is | ✅ |
| 0048 | Host networking for services with very many ports | ✅ |

## 🔎 Fact check log (verified 2026-12-17)

Facts about other tools that these ADRs lean on. Source: `haloydev/haloy` at commit `b73c78e` (2026-12-13), and Kamal docs via Context7.

**Haloy (verified in source)**
- MIT license, Go. Three entry points: `cmd/haloy` (CLI), `cmd/haloyd` (daemon), `cmd/haloy-proxy` (its own reverse proxy in `internal/proxy`). The handoff said "single binary". Whether the installer ships them as one file is **unverified**.
- API auth is **one bearer token**, compared in constant time (`internal/api/middleware.go`). No role or audit-log code anywhere. ✅ matches gap 1.
- Daemon stores state in SQLite (`modernc.org/sqlite`, `internal/storage`).
- Config supports **1Password and SOPS** secret sources (`internal/config/secret_providers.go`). No varlock or secretspec. So gap 5 is only partly true: secrets can come from providers, but names are still listed by hand.
- Rollback exists (`internal/deploy/rollback.go`) and multi-target config exists (`targets`).
- README lists "Preview environments", but grep finds **no preview/TTL/expiry code** in source. Docs site not checked. So "no daemon-owned expiring previews" holds, but "no previews at all" is **unverified**.

**Kamal / kamal-proxy (from docs)**
- kamal-proxy is written in Go. It does automatic TLS via Let's Encrypt, host-based routing (one proxy, many apps), and health checks (default `GET /up`).
- Kamal can run a local registry (`registry: server: localhost:5555`). The claim "no registry needed as of Rails 8.1.2" is **unverified**.
- kamal-proxy license: **MIT**, Copyright 37signals, LLC (verified 2026-12-17 from its `MIT-LICENSE` file).
- Haloy license: **MIT**, Copyright 2025 Andreas Meistad (verified from its `LICENSE` file). Caddy and Pingora: Apache-2.0; Traefik: MIT (GitHub license API).

**Update 2026-12-17:** 0009 settled as a full Rust replacement. The Haloy facts above are now *reference-design notes*, not dependencies. Unverified items (single binary, previews, Kamal registry, kamal-proxy license) are still unverified; kamal-proxy's license is now verified (MIT).
