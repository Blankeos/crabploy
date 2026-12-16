# 0022. Native templates; no Haloy importer

- Status: ✅ Accepted (2026-12-18)
- Date: 2026-12-18

## Context
Real apps are rarely one container. Of the 385 Dokploy templates that convert, 191 have more than one service, 167 include a database or cache, and 352 use volumes (see `crabploy-templates/GAPS.md`). Haloy templates were derived from the Dokploy ones. The question was whether Crabploy should read Haloy's `haloy.toml` format through an importer.

## Decision
- **No `crabploy import-haloy` and no Haloy importer.** Haloy templates are a sibling conversion of the same Dokploy sources, not a source of truth, and an importer would tie Crabploy's format to a tool it replaces.
- **Templates are native Crabploy templates**: a plain folder with a `crabploy.toml`, optional variables and generators, and optional shipped files. They are produced directly from the Dokploy templates by a separate conversion tool (`crabploy-templates`), and can also be written by hand.
- `crabploy.toml` must be able to express what a Dokploy `docker-compose.yml` plus `template.toml` express. The gaps are tracked in [`docs/spec/templates.md`](../spec/templates.md).
- Whether the converted templates live in their own repository is a separate, later decision. The format keeps a template self-contained (one folder) so either choice works.

## Consequences
- ➕ One format to maintain, designed for Crabploy's engine (internal networking, `tcp` health, `recreate`).
- ➕ Templates convert from the original Dokploy sources, so improvements to the converter apply to all of them.
- ➖ Templates already converted for Haloy are not reused. They were only a reference for what the format must express.

## Alternatives considered
- Importing `haloy.toml`: rejected, see above.
- Importing Dokploy compose files at deploy time: possible later; the converter already does it offline, which keeps the engine free of compose parsing.
