# 0011. Env integration

- Status: 🟡 Proposed
- Date: 2026-12-17

## Context
Haloy (the tool Crabploy replaces) needs each env var listed by hand in the `env:` block. Carlo wants to write names once, in **varlock** (`.env.schema`) or **secretspec**. Haloy already supports 1Password and SOPS as secret sources (verified in source), so values can come from a provider; the *names* are the duplicated part.

## Options
- 🅐 **Generate** the deploy config's env section from `.env.schema`. Names written once; Crabploy never sees secret values until deploy time.
- 🅑 **Wrap** the deploy: `varlock run -- crabploy deploy`. Crabploy just receives env vars in its process and forwards them.

## Recommendation
**🅑 first** (wrap). It needs no format knowledge in Crabploy and works with varlock and secretspec alike. Add 🅐 later if the wrapped form proves awkward for agents.

1Password service accounts and Vaultwarden: treat as **sources behind varlock/secretspec**, not something Crabploy talks to itself.

## Consequences
- ➕ Tiny to build; no lock-in to one env tool.
- ➖ The deploy command depends on the wrapper being installed.
- ➖ Rebuilding a server (0007) needs the secret source reachable. Decide where the master key lives.

## Open for Carlo
Which source do you trust for disaster recovery: 1Password, Vaultwarden, or SOPS in git?
