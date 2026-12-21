# 0045. Renaming an app: a stable id, the name is a label

- Status: ✅ Accepted
- Date: 2026-12-22

## Context
An app was known by its `name` everywhere: it was the primary key in the store, the prefix of its
Docker volume names (`crabploy_<app>_<volume>`), the directory of its backups, its GitHub
connection, and what envs and previews were keyed by. Changing `name` in `crabploy.toml` was
therefore a new app: old volumes, backups, envs and history were left behind. Renaming is a normal
thing to want (a typo, a product name), and the name is the author's choice in `crabploy.toml`.

## Decision
- 🆔 **Every app has a stable id.** The daemon creates a root app when the app is first deployed
  (or its envs are first set); the id starts as the name it was created with and never changes.
  The CLI saves it as `id = "..."` in `crabploy.toml` after the first deploy (like a lockfile
  field), and every deploy sends it. A file without an id is a new app (or an older server's app,
  adopted with its old name as id).
- 🏷️ **`name` is a label.** The same id under a new `name` is a rename: the daemon updates the
  name in the store, rewrites the stored specs of its services and previews (and their deploy
  history, so a rollback after a rename rolls back the code, not the name), and follows it for
  GitHub connections, preview bypass secrets, open alerts and derived names
  (`<app>-<service>`, `<app>--<pr>`).
- 💾 **Data is not renamed.** Named volumes and backup objects keep the name the app was created
  under (its storage key): `crabploy_<first name>_<volume>`, `data/<first name>/...`. Env rows are
  keyed by the id plus service, and networks for multi-service apps by the id (and preview label),
  so neither moves. Docker containers take the current name on the next deploy; containers and
  routes are found by the stable ids/labels.
- 🔁 **A rename is a deploy.** Edit `name` (and any changed keys) in `crabploy.toml` and deploy.
  No separate rename command: deleting an old name is a destroy, not a rename. A rename is refused
  if the new name belongs to another app (deploying it as a new app with an old id does not steal
  the name). Hosts follow the deploy like any config change: an `auto` host changes on the next
  deploy, explicit domains stay unless edited, and routes the previous definition claimed are
  withdrawn once the new one is live.
- 🗃️ **No legacy migration is required** (no apps existed yet). Stores created before this change
  are still upgraded on open by filling in identities from their old names, so an upgraded server
  keeps working; the CLI writes the id on the next deploy.

## Consequences
- ➕ Renaming keeps volumes, backups, envs, previews, GitHub bindings and deploy history.
- ➕ Volumes, backups and networks remain readable (they carry the first name, not an opaque id).
- ➕ No change to `crabploy.toml` for people who never rename; templates need nothing new.
- ➖ A new deploy of a renamed app recreates its containers under the new name; a database that
  changed name is recreated (`recreate`) once, as on any definition change. After that, a rename is just another
  deploy.
- ➖ The id is a second key in the file; if it is lost (a fresh init) the app is new.
- ➖ A rename never changes the id or its volume/backup storage names. For a new id on purpose:
  create a fresh app under the desired name, restore its data (`crabploy restore`), verify, switch
  traffic and deploy hooks, then destroy the old app; old backups remain under the old prefix per
  retention.

## Alternatives considered
- `crabploy rename <old> <new>` command: a second path that mutates identities and data, while
  the config also says the name. Config-first matches the source of truth (ADR 0003).
- Stable random ids everywhere (volumes, backups, networks): safer against reusing an old name, but
  hurts readability of `docker volume ls` and object storage for no gain; first use of an old
  name as a new id gets a random suffix when it is already taken.
- Keeping `name` as the key and copying volumes/backup objects on rename: downtime and object
  copies proportional to data size, and old backups still split between names.
