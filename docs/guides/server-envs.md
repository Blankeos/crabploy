# Manage envs on the server

The user guide is the docs page "Manage envs on the server" (`docs-site/docs/server-envs.mdx`); the design is [ADR 0029](../adr/0029-environment-variables-two-ways.md). Same text:

Server envs are variables you keep on the server instead of in a file next to your code. Set them once and every deploy, restart and preview uses them. This is [way 3](../../docs-site/docs/env.mdx) on the Environment variables page; read that first if you are choosing between the three ways.

## 🚀 A short session

```bash
cd myapp                                   # the folder with crabploy.toml
crabploy env set DATABASE_URL=postgres://app:pw@db:5432/app APP_MODE=one
crabploy env set --build NEXT_PUBLIC_API_URL=https://api.example.com
crabploy deploy                            # the app starts with both

crabploy env set APP_MODE=two
# Set APP_MODE.
# restart needed: myapp still runs with the old values. `crabploy restart myapp` applies them without a rebuild.
crabploy status
# myapp  healthy  myapp.example.com  crabploy-build/myapp:d_...
#   restart needed: its server envs changed (`crabploy restart` applies them)
crabploy restart myapp                     # same image, new values, no downtime
```

Your Dockerfile receives a build value with `ARG`:

```dockerfile
ARG NEXT_PUBLIC_API_URL
ENV NEXT_PUBLIC_API_URL=$NEXT_PUBLIC_API_URL
RUN npm run build
```

## 🧱 Runtime or build

| | runtime (default) | build (`--build`) |
| --- | --- | --- |
| Read | when the container starts | while the image is built |
| Lives in | the container's environment | **the image** |
| After a change | `crabploy restart` (no rebuild) | `crabploy deploy` (rebuilds) |
| Put secrets here | yes | **no** |

Names starting `NEXT_PUBLIC_`, `VITE_` or `PUBLIC_` default to build. Override with `--runtime` or `--build`. A build value only matters for a service that [builds on the server](build-on-the-server.md); for an app that deploys a ready-made image it has nothing to rebuild, so Crabploy does not ask for a rebuild. A build value whose name looks like a secret (`KEY`, `TOKEN`, `SECRET`, `PASSWORD`) prints a warning and is still saved.

## 🔁 Restart needed, rebuild needed

- A **runtime** change shows `restart needed` in `crabploy status` and `crabploy env ls`. `crabploy restart <app>` starts the same image with the new values through the health-checked swap. `--apply` on `env set`, `rm`, `mv`, `edit` or `push` does the restart for you.
- A **build** change shows `rebuild needed`. A restart cannot change what is in the image, so the marker stays until `crabploy deploy` rebuilds.
- Setting a value to the text it already has changes nothing and asks for nothing.
- A rollback brings back the values that version ran with, and the app shows `restart needed` if the server envs have changed since.

In a test, a restart took about 12 seconds (most of it the health check and the drain of the old version) and never rebuilt; a deploy for a build change took about 13 seconds with the layer cache.

## ✏️ Edit, pull and push

```bash
crabploy env edit            # $EDITOR on a private temporary file
crabploy env pull > .env     # or: crabploy env pull --out .env   (refuses to overwrite without --force)
crabploy env push < .env     # or: crabploy env push --from .env --prune --yes
crabploy env mv OLD NEW      # another name, the same value, scope and target
crabploy env mv KEY --target production --to all      # the same value, now for previews too
crabploy env set STRIPE_SECRET_KEY -                             # asks for the value, hidden
printf '%s' "$SECRET" | crabploy env set STRIPE_SECRET_KEY -     # no value in your shell history
```

- `env edit` writes the values to a file only you can read, in a folder only you can read, opens your editor, shows what changed with **the values masked**, asks you to confirm (`--yes` skips the question; without it a script is refused), applies it, and overwrites and deletes the file.
- The file marks scopes with `# [runtime]` and `# [build]` lines. Names under a marker take its scope; a new name takes the default for its name.
- `env edit` and `env push` read the usual `.env` lines: comments, `export`, single and double quotes, and a quoted value that spans lines (a private key). A name written twice counts once, the last one.
- `env mv` renames on the server in one step: the value never leaves it, and a refused rename changes nothing. Your app must read the new name, so change the code (and `.env.schema`) with it.
- `env mv --to` changes which deployments a value is for, in the same one step. It is refused when the name already has a value for exactly that target. A value for `all` can stand next to one for `production` or `preview`, which keeps winning there.
- `env pull --out FILE` warns when `.gitignore` has no line for the file. `env push --prune` also deletes names that are not in the file, after asking.
- Values on the command line (`env set KEY=value`) stay in your shell history. The command says so; use `KEY -` or `push`.
- `env set KEY -` asks for one line in a terminal and never shows it. For a value with several lines, use a file: `crabploy env set KEY - < key.pem`. An empty value is refused; `KEY=` sets one on purpose.

## 🖥️ In the dashboard

Open the app, then **Env**, and press **Add Env**, in the row with Production and Preview. With several services you choose which one it goes to.

- **One:** fill in the name and the value.
- **Many:** paste a whole `.env` into **Name**. You see every variable before it is saved: which ones are new, which replace a value the server has, and which lines were skipped. Switch one between runtime and build, or leave it out, then **Save**. It is read by the same rules as `crabploy env push`.

- **Change, rename or move:** open one with the button at the end of its row. You can change the name, **For** (production, previews or both) and when it is read; the value stays, and nobody has to see it. The sheet says when production or previews would be left without one. A name that is already set for that target is refused.

Saving never restarts anything. **Restart needed** or **Redeploy needed** then says what is left to do, and **Restart** applies runtime values with no downtime. Adding and changing needs an Admin or the Owner.

## 🔖 Preview deployments

A preview inherits the app's server envs. Override one just for that preview:

```bash
crabploy deploy --preview pr-12 --env DATABASE_URL=postgres://preview-db/app
```

The override is kept with that preview and goes away with it. The app's own values are not touched.

## 🧩 With a secrets manager

Server envs and a secrets manager combine. `varlock run -- crabploy deploy` keeps working with server envs present: for one deploy, the values varlock puts in the environment **win**, and the server fills in the names it has that you did not send. For the recommended pattern where the secrets never sit on the server, keep only the manager's token as a runtime server env (`OP_SERVICE_ACCOUNT_TOKEN` for 1Password) and start your app through varlock inside the image. See [way 1](../../docs-site/docs/env.mdx).

## 🔒 Who can do what

| | Developer | Admin | Owner |
| --- | --- | --- | --- |
| list names and scope, see restart needed | ✅ | ✅ | ✅ |
| `restart`, `deploy` | ✅ | ✅ | ✅ |
| read values (`get`, `pull`, `ls --reveal`, `edit`) | ❌ | ✅ | ✅ |
| set, rename, move, remove, push | ❌ | ✅ | ✅ |

A refused command says which role it needed. Every set, rename, move, remove and read is in the audit log with **who, which app and which names, never a value**.

## ⚠️ Know what it does not do

- Values are encrypted on the server's disk and in its backups, but a **runtime value is an environment variable of the running container**: anyone with Docker access on the server host can read it with `docker inspect`, and your app's code can read it.
- A Developer cannot read values through Crabploy but can deploy code, and code can print its environment. The roles stop accidents, not a person you let ship code you do not trust.
- The master key that seals the values is in `master.key` in the data folder and inside every state backup. Whoever can open a backup can read the values.
- Destroying an app deletes its server envs. A preview's destruction leaves the app's.

## 🔬 For maintainers

- Code: `crates/crabployd/src/envcrypt.rs` (sealing), `store.rs` (tables `server_envs`, `env_revs`, sealed `deploys.env_json`, `env_sent_json`), `envs.rs` (API), `engine.rs` (`merge_envs`, `run_restart`), `crates/crabploy/src/envs.rs` (CLI).
- Tests: `tests/envs_api.rs` (permissions, audit, limits, precedence, needs), `tests/envs_e2e.rs` (real Docker: restart vs rebuild, baked values, editor, pull and push, preview, Developer, audit, disk search): `scripts/test-in-linux.sh -p crabployd --test envs_e2e -- --nocapture`.
