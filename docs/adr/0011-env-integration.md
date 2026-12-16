# 0011. Env integration

- Status: ✅ Accepted (Carlo, 2026-12-17: "go with your recommendations"); one detail is 🟡 open (below)
- Date: 2026-12-17

## Context
Haloy (the tool Crabploy replaces) needs each env var listed by hand in the `env:` block. Carlo wants to write names once, in **varlock** (`.env.schema`) or **secretspec**. Haloy already supports 1Password and SOPS as secret sources (verified in source), so values can come from a provider; the *names* are the duplicated part.

## Decision
🎁 **Wrap the deploy:** `varlock run -- crabploy deploy` (or the secretspec equivalent).

In plain words:
1. **varlock** reads `.env.schema`, fetches every value from wherever it lives (1Password, a file, ...) and puts them into the environment of the command it runs.
2. **`crabploy deploy`** runs as that command. It reads the variables it needs from its own environment and sends them to the server together with the deploy.
3. Crabploy has **no env-format code**: it never reads or understands varlock's or secretspec's format, so it works with both (and with plain `export`s in CI).

1Password service accounts and Vaultwarden are **sources behind varlock/secretspec**, not something Crabploy talks to itself.

Generating the config from `.env.schema` (the old option 🅐) is **not** in v1. We add it only if the wrapped form proves awkward for agents.

## 🟡 Still open: which variable names does `deploy` send?
A process environment holds far more than the app needs (`PATH`, `HOME`, ...), so `deploy` must know which names to forward. Two real options (detailed in the milestone-1 spec):
- **A. Names listed in `crabploy.toml`** (`env = ["DATABASE_URL", ...]`). Simplest, but it is the "write the names twice" problem again.
- **B. Names read from a names-only file** (`env_names_from = ".env.schema"`): Crabploy scans for `NAME=` at the start of a line and takes **only the names** (values still come from the environment). A tiny line scan, not a parser. varlock's exact file syntax is **unverified**: check it before building.

Recommendation: **B**, with **A** as the fallback and for apps without a schema.

## Consequences
- ➕ Tiny to build; no lock-in to one env tool.
- ➖ The deploy command depends on the wrapper being installed (not in CI that already exports its env).
- ➖ Rebuilding a server (0007) needs the secret source reachable. Where the master key lives for disaster recovery is still open: 1Password, Vaultwarden, or SOPS in git?
- Values are stored on the server so a rollback can re-run an old deploy. At-rest encryption of that store is an open item in the spec.
