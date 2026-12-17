# 0029. Environment variables: three ways (secrets manager recommended), static vs runtime, server envs

- Status: 🟡 Proposed (2026-12-17). Extends [ADR 0011](0011-env-integration.md); nothing in the "Decision" section is built yet.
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

## Decision (proposed)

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

## Open questions for Carlo
1. Is "Server envs" the right short name, or is another word preferred?
2. Should a name set both in `crabploy.toml` (`[env]` value) and as a server env be an error, or should the file win? Proposed: the file's explicit value wins and `env ls` marks the name as overridden.
3. Should `build`-scope names that look like secrets be refused (hard error) or only warned about? Proposed: warn only, because name patterns are a guess and a hard error would block legitimate public keys.
4. Per-service envs in a multi-service app: is a shared project-level set also wanted (variables every service gets)? Proposed: not in the first version.
5. Where should the master key live for disaster recovery: in the backup archive (proposed above) or only in a secrets manager? This is the question left open in [ADR 0011](0011-env-integration.md).

## Alternatives considered
- **Server envs only (Dokploy's model).** Simplest to explain, but it forces secrets onto the server for people who prefer a secrets manager.
- **Secrets manager only.** Matches the "no secrets on the server" ideal, but needs an external service for every project and gives a poor experience for small setups.
- **Generate `crabploy.toml` env names from a schema.** Rejected in ADR 0011; unchanged.
- **Send every variable of the deployer's shell.** Rejected: it leaks unrelated variables.
