# 0029. Environment variables: three ways (secrets manager recommended), static vs runtime, server envs

- Status: ✅ Accepted (2026-12-17). Extends [ADR 0011](0011-env-integration.md). Ways 1 and 2 worked before; way 3 (server envs) is built and tested: see "Built" below.
- Date: 2026-12-17

## Context
Apps need configuration and secrets. There are many ways to supply them (a `.env` file in the repo, CI secrets, a secrets manager, a dashboard on the server). Too many ways make the docs hard to follow and each one needs its own explanation, so the docs name a small number of ways, say clearly when to pick which, and recommend one.

Two things are easy to confuse and need names:
- **Static (build-time) variables** are read while the image is built. They end up inside the image. Frameworks that inline public values into client code, such as `NEXT_PUBLIC_*`, `VITE_*` and `PUBLIC_*`, are the usual case.
- **Runtime variables** are read when the container starts. Most backend settings are runtime: `DATABASE_URL`, API keys, feature flags.

## Update (2026-12-17): the local `.env` is a way of its own
The first version of this ADR recommended two ways and left the `.env` next to `crabploy.toml` as an unlisted fallback. On request, the `.env` is now documented as its own way, so the docs describe **three** ways with pros and cons for each and state one recommendation: the **secrets manager**. The "Decision" section below keeps its original structure; read "two recommended ways" there as "ways 1 and 3 of the three". Nothing about the mechanics changed: the `.env` already works today.

## Current state (what exists today)
- ✅ **Names in `crabploy.toml`.** `env = ["A", "B"]` (names only), `env_names_from = ".env.schema"` (names read from a varlock schema), or an `[env]` table with values that may use `${VAR}`. Per service in a multi-service file.
- ✅ **Values come from the deployer.** `crabploy deploy` reads the values from its own process environment, then from a `.env` next to the file. `varlock run -- crabploy deploy` therefore delivers whatever varlock resolves from a secrets manager ([ADR 0011](0011-env-integration.md)). Values travel over the TLS API only.
- ✅ **Values are stored with each deploy** (`deploys.env_json` in the daemon's SQLite store, file mode `0600`), so a rollback brings back the environment that version ran with. They are not shown in `--dry-run`, logs, `status` or the audit log. [ADR 0026](0026-encrypted-offserver-backups.md) backups contain them inside the age-encrypted archive. The store itself is **not** encrypted at rest (an open item in the milestone-1 spec; the machine's disk is the trust boundary).
- ✅ **`crabploy env init`** writes a local `.env` from a template's `vars.toml` (your inputs, plus secrets generated once). It is a local-file helper for templates.
- ❌ **No server-side editing.** There is no `env set`, `env ls` or `env edit`. To change a value you change it where it comes from and deploy again.
- ❌ **No build/runtime distinction.** Everything is sent as a runtime variable. Build arguments arrive with building on the server (the build-on-the-server ADR).

## Decision

### 1. Three ways, with short names; one is recommended
| | Name in the docs | What it means | Status |
| --- | --- | --- | --- |
| 1 | **Secrets manager (varlock)** (recommended) | Values live in a secrets manager such as 1Password. varlock resolves them. Crabploy stores no secret except, at most, the manager's access token. | Works today |
| 2 | **Local `.env`** | A `.env` file next to `crabploy.toml`, read at deploy time and sent with the deploy. Zero setup; plaintext on the deployer's disk; keep it out of git. `crabploy env init` can generate one for a template. | Works today |
| 3 | **Server envs** | Values live on your Crabploy server and are edited with `crabploy env`. Similar to the environment screen in Dokploy, from the terminal. | Planned |

"Server envs" is the shortest plain name for way 2 and is used in the CLI help too. Plain CI secrets keep working (export them for the `crabploy deploy` step) and are described under "What to do today" rather than as a separate way. The docs list pros and cons for each of the three ways and recommend the secrets manager.

### 2. How way 1 can work (both are documented)
- **(i) Resolve at deploy time.** `varlock run -- crabploy deploy` on the laptop or in CI. Nothing secret needs to be set up on the server beforehand; the resolved values are sent with the deploy and stored with it (as today). Choose this when the deployer can reach the secrets manager and you accept that the values are stored on the server.
- **(ii) Resolve at runtime inside the container.** The app starts through varlock, and the only server env is the secrets-manager token (for 1Password: a service account token such as `OP_SERVICE_ACCOUNT_TOKEN`). The values never sit on the server. Choose this when you want the secrets manager to stay the single place where secrets live. The image must contain varlock and the app must start through it.

Ways 1 and 3 combine: server envs hold the one token for (ii).

### 3. Each variable has a scope: runtime or build
- `runtime` (default). Injected when the container starts. Changing it needs a restart, not a rebuild.
- `build` (static). Passed as a build argument when the image is built on the server. Changing it needs a new build.
- Because a build value is written into the image, **build-scope values must not be secrets**. `crabploy env set --build` warns when a name looks secret (`*_KEY`, `*_SECRET`, `*_TOKEN`, `*PASSWORD*`) and the docs say it plainly.
- Names that start with `NEXT_PUBLIC_`, `VITE_` or `PUBLIC_` default to `build` scope when set through `crabploy env set`.

### 4. Server envs: terminal UX
Per project (an app, or one service of a multi-service app with `--service`):
```
crabploy env ls                      # names and scope, never values
crabploy env get KEY                 # one value (roles that may read values)
crabploy env set KEY=value [--build] # add or change; several KEY=value pairs allowed
crabploy env rm KEY
crabploy env mv OLD NEW              # rename on the server: same value, scope and target
crabploy env mv KEY --to all         # move it to production, preview or all: same value and scope
crabploy env edit                    # opens $EDITOR on a temporary dotenv file; on save, shows what changed (values masked) and applies the diff
crabploy env pull > .env             # bulk read (roles that may read values)
crabploy env push < .env             # bulk write
```
- **Applying.** A change is stored at once and marks the app "restart needed". `--apply` on any of the commands, or `crabploy restart <app>`, creates a new deploy of the **same image** with the new environment through the usual health-checked swap, so rollback restores the previous environment. A `build`-scope change needs `crabploy deploy`, which rebuilds. `crabploy status` shows "restart needed".
- **Where values come from at deploy.** For each name listed in `crabploy.toml`: the deployer's environment if set, otherwise the server env, otherwise an error if required. This keeps `varlock run -- crabploy deploy` working unchanged and lets the server fill in the rest.
- **Previews** inherit the project's server envs and can override a name with `crabploy env set --preview pr-12 KEY=value`.
- **Naming.** `crabploy env init` stays and is described as "make a local `.env` for a template". The other subcommands always act on the server.
- A small environment screen in the web dashboard ([ADR 0024](0024-optional-web-dashboard-static-spa.md)) is a later addition and uses the same API.

### 5. Storage and security
- Values are **encrypted at rest** in the store with a key from a root-only file in the daemon's data directory, created on first start. This closes the open item above. Logs, `status`, `--json` output and the audit log never contain values.
- The **audit log records who changed which name** (set, removed, applied, read), never the value.
- `env ls` never prints values. Reading values (`env get`, `env pull`, `env edit`) needs a role that may read them ([ADR 0030](0030-roles-owner-admin-developer.md)).
- Backups: the existing archive is age-encrypted. The master key file is included in the archive so a restore can decrypt, so protecting the backup passphrase protects the values. This is stated in the backup guide.

## Consequences
- ➕ The docs show three clear ways with pros and cons, one recommendation, and one rule (runtime vs build).
- ➕ A server-held environment means a teammate or an agent can change a value without the secrets manager or a laptop with the right `.env`.
- ➕ Rollback keeps working because the environment stays attached to each deploy.
- ➖ A server holds secrets, so the at-rest encryption and role checks are required before this ships, not optional.
- ➖ Way 1 (ii) needs the app image to include varlock.
- ➖ A new `restart` path adds one more kind of deploy (same image, new environment).

## Decisions on the open questions (2026-12-17)
1. **"Server envs"** is the name. ✅
2. A **value sent with a deploy wins** over a server env of the same name, **for that deploy only**; the server env is unchanged and `env ls` is not touched. (This replaces the proposal that the file's value wins and the name is marked overridden: the deployer's value, from the shell, a `.env` or `varlock run --`, always wins.) ✅
3. A **build-scope name that looks like a secret only warns**; it is never refused. ✅
4. **Per-service** envs only; no shared project-level set in the first version. A multi-service app needs `--service`. ✅
5. The **decryption key travels inside the encrypted state backup** (`master.key`), so a restore on a fresh server opens the values; the backup guide says that whoever can open the backup can read them. ✅
6. **Targets: production and preview.** There are two environments, as on Vercel. Every server env has a **target**: `production`, `preview` or `all` (the default). A name can exist once per target. A production deploy uses the `production` and `all` values and a preview deployment the `preview` and `all` values; for a deploy, the value for its own target wins over the one for `all`, and a value sent with the deploy still wins over both. Scope (runtime or build) and target are independent, so a build value can differ between production and preview, and each is rebuilt on its own. Restart-needed and rebuild-needed are tracked per target: a preview-only change never marks production, a production-only change marks only production, and a change for `all` marks both (and every existing preview deployment). Roles are unchanged. ✅
7. **Developers** see names, scope and targets, not values; **Admins and the Owner** read and edit values; backups and restores are Owner-only ([ADR 0030](0030-roles-owner-admin-developer.md)). ✅

8. **Production and preview for the local `.env` and the secrets manager too** (2026-12-18). ✅
   - **Local files.** `crabploy deploy` reads `.env`, then `.env.production` for a normal deploy or `.env.preview` for `deploy --preview <label>`, then any `--env-file PATH` (repeatable, later wins), then the process environment, then `--env KEY=value`. No `.env.local`: one extra file per environment is enough. A missing file is not an error. Only the names `crabploy.toml` asks for are read. `--dry-run` reports the files it read and the names, never values.
   - **Secrets manager.** varlock already has environments: `@currentEnv=$APP_ENV` in `.env.schema` makes it load `.env.production` or `.env.preview`. The documented pattern is one schema, per-environment files whose 1Password references point at that environment's vault, and one service account token per environment (`APP_ENV=preview varlock run -- crabploy deploy --preview ...` with the preview token). Swapping only the token does not redirect a reference to another vault, because a reference names its vault; the token limits what can be read. For runtime resolution the token and `APP_ENV` are server envs with targets.
   - **Shared file names.** varlock's per-environment files use the same names and hold varlock functions such as `op(...)`. When a `.env.schema` sits next to `crabploy.toml` and a value that would be sent looks like a varlock function call, the deploy stops and asks to run it through `varlock run --`, so a raw reference is never sent as a value.

## Built (2026-12-17)
- **Storage.** Tables `server_envs` (app, name, scope, sealed value, who and when) and `env_revs` (a counter per scope). Values are sealed with XChaCha20-Poly1305, a random 192-bit nonce each, bound to their row (app and name) so a value copied elsewhere does not open. The key is `master.key` next to the database, created owner-only at first start; a damaged key file is an error, never silently replaced. The environment a deploy ran with (`deploys.env_json`, and `env_sent_json` for what the deployer sent) is sealed too; deploys from before are sealed at the next start. Decrypt errors say only that the master key does not match.
- **Deploy.** For one deploy the container's environment is the app's runtime server envs under the values the deployer sent. Build-scope server envs are build arguments under the deployer's `build_args`, in the server-side build ([ADR 0028](0028-build-on-the-server.md)). Both revisions are recorded with the deploy.
- **Needs.** `status` and `env ls` show `restart` when the app's runtime revision is newer than the running deploy's, and `rebuild` when the service builds on the server and the build revision is newer. Setting a value to its current text moves nothing. A restart keeps the build revision of the running image.
- **Restart.** `crabploy restart <app>` (`POST /v1/apps/{app}/restart`) makes a new deploy of the same image with the current server envs and the values the last deploy sent, through the health-checked swap; rollback can still go back.
- **Names from the server.** A name in `env = [...]` with no local value no longer stops a deploy when the server holds it.
- **Targets.** `server_envs` is keyed by app, name and target; `env_revs` keeps a runtime and a build counter for production and for preview. A change bumps a target's counter only when what a deploy of that target would SEE changes: a value set to its current text, or a value for `all` that a target-specific row shadows, moves nothing. Each deploy records the counters of its own target. `crabploy env set KEY=value --target production|preview|all` (alias `--for`; both words together mean `all`), `env ls [--target]` with a TARGET column (`prod`, `preview`, `both`; the filter shows the rows that apply to that target), `env get/rm --target` (a name that exists for several targets without `--target` is an error that lists them; `rm` removes exactly the named target's row), `env pull/push --target` (a pulled target file pushes back to the same target and `--prune` only removes within it), and `env edit` shows `# target: all|production|preview` section headers (the file is the diff per target). `crabploy restart <app> --preview pr-N` restarts one preview deployment; `--apply` restarts production and every preview that is behind on a runtime value.
- **Previews** inherit the envs of the app they copy (the server derives the source from the preview's own names, never from a client field), using the preview and all-target values, and take `crabploy deploy --preview pr-N --env KEY=value`, kept only with that deploy.
- **API and roles.** `GET/PUT /v1/apps/{app}/envs`, `GET /v1/apps/{app}/envs/{key}`; names need `EnvNames`, values `EnvRead`, changes `EnvEdit` in the one permission table. Reads, sets and removals are audited by name; a value is never in the audit log, logs, errors or `--json` lists.
- **Backup.** `master.key` is a member of the state archive; restore moves any existing key aside and unpacks the archive's.
- **Destroy.** Destroying an app deletes its server envs; destroying a preview does not.
- **CLI.** `env ls | get | set | rm | edit | pull | push`, `restart`, `deploy --env`. `env init` stays local. `env edit` uses a private temporary file (0700 folder, 0600 file), shows a masked diff, and overwrites and removes the file.
- **Not built:** `env set --preview` (the `--env` flag on `deploy --preview` covers it), key rotation, a shared project-level set, the dashboard screen.
- **Limits.** 500 names per app, 64 KiB per value, 512 KiB per request.
- **Tests.** Unit tests for the cipher, the store (sealing on disk, revisions, old rows), the dotenv text and the diff; in-process API tests for roles, audit, limits, scopes, needs, precedence and destroy; an end-to-end test with real Docker (`tests/envs_e2e.rs`).

## Alternatives considered
- **Server envs only (Dokploy's model).** Simplest to explain, but it forces secrets onto the server for people who prefer a secrets manager.
- **Secrets manager only.** Matches the "no secrets on the server" ideal, but needs an external service for every project and gives a poor experience for small setups.
- **Generate `crabploy.toml` env names from a schema.** Rejected in ADR 0011; unchanged.
- **Send every variable of the deployer's shell.** Rejected: it leaks unrelated variables.
