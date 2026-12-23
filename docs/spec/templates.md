# 🧩 Templates and `crabploy.toml` gaps

Status: 2026-12-18. Source of the numbers: `crabploy-templates/GAPS.md` and `COVERAGE.md` (conversion of the local Dokploy mirror: 385 converted, 2 do not parse). Decision record: [ADR 0022](../adr/0022-native-templates-no-haloy-importer.md).

## What an app can express today (built and tested)

One `crabploy.toml` describes **one container** (an "app"). Several apps on the same server can talk to each other by name, which is how an app and its database run together today.

| Feature | Key | Built | Tested with |
|---|---|---|---|
| Public app | `domain`, `port` | ✅ | real containers, Pebble TLS |
| Internal app (no route, no cert) | leave `domain` out | ✅ | real containers |
| Reach another app by name | `<app-name>:<port>` on the shared network | ✅ | busybox apps and real Postgres |
| `tcp` health mode | `health = "tcp"` | ✅ | rejects an app that never listens |
| Command / entrypoint as argv | `command`, `entrypoint` | ✅ | busybox and real Postgres |
| Named volumes, kept across deploys, removed only by `destroy` | `volumes = ["data:/path"]` | ✅ | real Postgres: data survives a redeploy |
| Stateful rule | `strategy = "recreate"`, which is the default whenever `volumes` is set | ✅ | an explicit `bluegreen` with a volume is refused |
| `${VAR}`, `${VAR:-default}`, `$${X}` | in `image`, `domain`, `command`, `entrypoint`, `[env]` values | ✅ | unit tests, `deploy --dry-run` |
| Env as a table | `[env]` NAME = "value" | ✅ | real Postgres |
| Env names from a schema file | `env_names_from` | ✅ | unit tests, end-to-end |
| `deploy --dry-run` | prints what would be sent (names only) | ✅ | golden-free manual run |

## Gap status (G1 to G12 from the conversion report)

| # | Gap | Status |
|---|---|---|
| G1 | Multi-service apps in one file (`[services.<name>]`) | ⏳ not built. Today: one app per file, deploy them in order |
| G2 | Per-app network, service names as hostnames | ⏳ not built. Today: one shared network, the app name is the hostname, so two apps cannot both be called `database` |
| G3 | Named volumes, namespaced per app, removed only by `destroy` | ✅ built (`crabploy_<app>_<volume>`) |
| G4 | Config files shipped with the app (`./files/...`) | ⏳ not built (host-path mounts are refused on purpose) |
| G5 | `${VAR}` interpolation | ✅ built, client side |
| G6 | Inputs and generators (`vars.toml`: passwords, base64, uuid) | ⏳ not built; the converter's `gen-env` is a stand-in |
| G7 | `tcp` health mode | ✅ built |
| G8 | Several routes per service, path routing | ⏳ not built (one domain per app) |
| G9 | More than one public hostname | ⏳ not built |
| G10 | `command` / `entrypoint` as argv | ✅ built |
| G11 | `depends_on` ordering and waiting for health | ⏳ not built (deploy order is up to the caller; `tcp` health makes "wait until the database is up" a property of each deploy) |
| G12 | Stateful services never swapped blue-green | ✅ rule built: volumes imply `recreate` (the old copy stops first; a short gap by nature) |

**Order for the rest** (as agreed): G1 + G2 + G11 (multi-service with a per-app network and dependency order), then G4 (files) and G6 (generators), then G8/G9 (routes), with the converter's five outputs (adminer, directus, nginx, plausible, rybbit) as the first multi-service test targets.

## Features the converter reports as unsupported
Host-path mounts (45 templates), the Docker socket (25), published host ports (9), `cap_add` (9), device passthrough (5), `build:` services (5), host networking and sysctls (2 each). Policy: host paths and the Docker socket are refused for now because they give an app access to the server itself; each needs an explicit, separate decision before it is allowed.

## Template folder layout (native)
```
templates/<id>/
  crabploy.toml    the app (today: one container; later: [services.*])
  vars.toml        [inputs] the deploy needs (DOMAIN, ...) and [generate] secrets (password:32, base64:64, base64url:32, hash:64, uuid, jwt:SECRET:{payload})
  files/           config files shipped with the app (when G4 exists)
  meta.json        name, description, links, source
  REPORT.md        how it was converted, and what needs a human
```
`crabploy template use <id>` downloads one such folder ([ADR 0046](../adr/0046-templates-without-a-clone.md)). This is the layout `crabploy-templates` already emits. A template is a plain folder, so it works the same inside this repository, a separate templates repository, or a local directory.

## Is a separate templates repository needed?
Yes, for the converted Dokploy templates: hundreds of generated folders and a converter with its own release cycle do not belong next to the engine, and the conversion must track upstream `Dokploy/templates` (about 800 blueprints now). A handful of **hand-written examples** (like `examples/` here) stay in this repository. Creating the repository is the owner's decision; nothing here creates it.

## Importing from Dokploy at deploy time
Feasible later (the converter already does the same mapping offline), but it would put compose parsing in the client. Not planned: converting ahead of time keeps the engine small and lets each template carry its own review notes.
