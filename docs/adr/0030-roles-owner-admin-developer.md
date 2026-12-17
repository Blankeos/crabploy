# 0030. Roles: Owner, Admin, Developer

- Status: 🟡 Proposed (2026-12-17). Extends [ADR 0010](0010-access-and-login.md), which built two roles (`admin` and `member`). Nothing in the "Decision" section is built yet.
- Date: 2026-12-17

## Context
Crabploy has accounts and API keys with two roles. As soon as server envs exist ([ADR 0029](0029-environment-variables-two-ways.md)) the server holds secrets, and "who may read a value" needs its own answer. Dokploy shows environment values to every signed-in user. A three-level role set is small enough to explain in one table and separates three real jobs: owning the server, running projects, and deploying code.

## Current state (what exists today)
- ✅ `admin`: everything, including accounts, API keys, the audit log and destroying apps (protected apps with `--force-protected`).
- ✅ `member`: deploy, rollback, status, logs, previews and cleanup, and destroying previews. Cannot manage accounts or keys, read the audit log, or destroy a real app.
- ✅ The first admin is created with the one-time setup code. An API key carries a role (default `member`); a login session always has the account's current role, so demoting applies at once.
- ❌ There is no environment access to control yet, and no distinction between the first admin and later admins.

## Decision (proposed)

### 1. Three roles
- **Owner.** The first account, created with the setup code. Everything an Admin can do, plus managing other admins and owners, changing server settings, and running backups and restores. There is always at least one Owner; the last Owner cannot be demoted or removed. Only an Owner creates another Owner.
- **Admin.** Runs the projects: deploy, destroy, edit and read envs, manage API keys, invite and manage Developers, read the audit log. Cannot change Owners or Admins, change server settings, or run backups and restores.
- **Developer.** Ships code: deploy, redeploy, rollback, logs, status, previews, destroy previews. Sees env **names and scope** but not values, and cannot edit envs. Deploys still inject the stored values. Cannot destroy a real app, manage accounts or keys, or read the audit log.

### 2. Mapping from today
| Today | Becomes |
| --- | --- |
| The first `admin`, created with the setup code | Owner |
| Any other `admin` | Admin |
| `member` | Developer |

`crabploy user add NAME --role developer|admin|owner` replaces `--role member|admin`. The old name `member` stays accepted as an alias for `developer` for one release so scripts do not break, and `crabploy whoami` prints the new names. API keys: `crabploy key add --role developer|admin`, default `developer`. A key cannot be an Owner.

### 3. Permission matrix
| Action | Owner | Admin | Developer |
| --- | --- | --- | --- |
| Deploy, redeploy, rollback | ✅ | ✅ | ✅ |
| Logs and status | ✅ | ✅ | ✅ |
| Create and destroy previews | ✅ | ✅ | ✅ |
| See env names and scope | ✅ | ✅ | ✅ |
| Read env values | ✅ | ✅ | ❌ |
| Edit envs | ✅ | ✅ | ❌ |
| Destroy a real app | ✅ | ✅ | ❌ |
| Manage API keys | ✅ | ✅ | ❌ |
| Read the audit log | ✅ | ✅ | ❌ |
| Invite and manage Developers | ✅ | ✅ | ❌ |
| Manage Admins and Owners, change roles | ✅ | ❌ | ❌ |
| Backups, restore, server settings | ✅ | ❌ | ❌ |

A viewer role (read-only: status and logs) is a possible later addition and does not change the three above.

### 4. Where this is documented
The user docs get a "Roles and access" page with the matrix and the commands to invite people and create keys. It marks what is built today (two roles) and what is planned (this ADR).

## Consequences
- ➕ The default for people who only deploy is safe: they cannot read secrets.
- ➕ One extra role (Owner) protects against the last admin being removed by mistake, and keeps server-level actions away from day-to-day admins.
- ➖ A rename of roles touches the CLI, the API, the audit log wording and the docs. The alias keeps existing scripts working.
- ➖ Developers who need to debug a missing variable see only its name. Seeing names is deliberate: "is `DATABASE_URL` set?" is the most common question and does not need the value.

## Open questions for Carlo
1. Should Developers see env **names and scope** (proposed) or nothing about envs at all?
2. Should an Admin be able to read env values, or is that Owner-only? Proposed: Admins can, since they run the projects.
3. Should Admins be able to run backups and restores? Proposed: Owner only, because a restore replaces the whole server state.
4. Is a read-only Viewer role wanted in the first version, or later?

## Alternatives considered
- **Keep two roles and add per-permission flags.** More flexible, much harder to explain and to audit.
- **Show env values to every signed-in user (Dokploy's behaviour).** Simplest, but a contractor who only needs to deploy could read production secrets.
- **Per-project roles.** Useful for larger teams. Left out to keep the first version small; the role names do not prevent adding it.
