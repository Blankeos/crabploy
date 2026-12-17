# 0033. A smaller crabploy.toml: build shorthand, no env name lists, and the keys decide where builds happen

- Status: ✅ Accepted
- Date: 2026-12-18
- Amends [ADR 0028](0028-build-on-the-server.md) (`image` and `build` are no longer exclusive) and [ADR 0031](0031-build-locally-and-upload-the-image.md) (`build_where` leaves the file)

## Context
`crabploy.toml` had grown keys that either belonged to the person deploying rather than to the app (`server`, `build_where`), repeated what other files already say (`env = [...]` name lists next to a `.env` or `.env.schema`, `env_names_from`), or took two keys for one idea (`build` + `dockerfile` + `build_args`). `ports` was easy to confuse with `port`. Separately, `image` and `build` could not be written together, although "build here, push to my registry, the server pulls" is the flow most teams coming from Kamal want, and it fits those two keys exactly.

## Decision
**Build.** `build` takes a folder (its `Dockerfile` is used) or the path of a Dockerfile: `build = "Dockerfile.prod"`, `build = "docker/web.Dockerfile"`. A path is a Dockerfile when it names an existing file, or when its file name is `Dockerfile`, `Dockerfile.*` or `*.Dockerfile`; the build context is then the folder the file is in. For the rare cases a `[build]` table takes `context`, `dockerfile` and `args`. The flat `dockerfile` and `build_args` keys are deprecated aliases.

**Where a build runs and how the image ships follows the keys written:**

| Keys | Where it builds | How it ships | `build_mode` |
| --- | --- | --- | --- |
| `image` only | nowhere (already built) | the server pulls it | `pull` |
| `build` only | on the server | the folder is uploaded | `server` |
| `build` only, `--build local` | on this machine | the image is uploaded (ADR 0031) | `local-upload` |
| `build` and `image` | on this machine / CI | pushed to `image`, the server pulls | `local-push-registry` |

For `build` + `image`, the CLI builds for the server's platform (`GET /v1/build/platform`), tags it `<image name>:<written tag>-<id>` (or `<id>` alone when `image` has no tag), runs `docker push` with this machine's Docker credentials, and deploys the pushed tag as an ordinary pull; the server pulls with `CRABPLOY_REGISTRY_USER` / `CRABPLOY_REGISTRY_PASSWORD` like any image. The id is the short git commit when the folder is a git checkout with nothing uncommitted, else the UTC time (`20261218T093000Z`). A digest in `image` next to `build` is refused (nothing can be pushed to a digest). `--build local` with both keys changes nothing; `--build server` with both keys is refused with a message, since the file says the image is pushed from where the deploy runs. A refused push says which registry to `docker login` to; a refused pull says to set the registry credentials.

Every deploy prints exactly one mode line per service before anything else (`▸ Image: pull …`, `▸ Build: on the server …`, `▸ Build: on this machine → upload …`, `▸ Build: on this machine → push to … → the server pulls it`), then the steps as they run. `--json` emits it as `{"event":"mode","build_mode":…,"steps":[…]}`; `--dry-run` shows it with the planned steps.

**Where the server and the build location come from.** `server` and `build_where` leave the file: whoever deploys chooses (`crabploy use`, `--profile`, `CRABPLOY_SERVER`; `--build`, `CRABPLOY_BUILD`). Both are still read, with a warning.

**Env: no name lists.** What is sent:
1. server envs are added on the server, as before;
2. every key of `.env`, `.env.production` / `.env.preview` and `--env-file` files (the files are the allowlist);
3. when a `.env.schema` (varlock) is next to `crabploy.toml`, exactly its keys instead, without items marked `@internal`; the guard against sending unresolved varlock functions stays;
4. plain shell variables only when named: `forward = [...]` in the file, or `--env KEY` / `--env KEY=value` on the command line;
5. `env = { ... }` stays the table of written values with `${VAR}`.

Precedence, weakest first: file keys, `forward`, the `env` table, `--env`. A `forward`ed name with no value here is an error unless the server holds it; a file key with no value is skipped. In a multi-service app, database and infrastructure services (`kind = "database"`, or an image named postgres, mysql, mariadb, redis, valkey, clickhouse, mongo, rabbitmq, nats and similar) get only their own `env` table, so the app's secrets do not land in them. `--dry-run` lists the sources and the names per service, never values. `env = [...]` (a list) and `env_names_from` are deprecated aliases.

**Renamed.** `ports` is `publish`; `ports` stays an alias.

**Migration.** Deprecated keys keep working and print one line each with the exact replacement, on every deploy and with `crabploy config check` (which needs no server). There is no automatic rewrite: it would need a TOML editor that keeps comments, which is not worth a dependency for a handful of lines.

## Consequences
- ➕ A typical app is still four lines, and nothing in the file depends on who deploys or from where.
- ➕ The Kamal flow (build in CI, push, the server pulls) is one extra key, with no separate CI script.
- ➕ Adding a variable to `.env` or `.env.schema` is enough; no list to keep in step.
- ➖ Every key of a local `.env` is now sent. A `.env` holding values meant only for local tools sends them too; such values go in a file that is not read (or the schema lists only what the app needs).
- ➖ The infrastructure image list is a heuristic: an app image named like one (`…/redis`) gets no shared envs until it uses `kind` or `forward`.
- The pushed tag of a dirty tree is a time stamp, so it does not say which commit was built.
