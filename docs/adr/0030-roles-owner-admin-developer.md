# 0030. Roles: Owner, Admin, Developer

- Status: ✅ Accepted (2026-12-17). Extends [ADR 0010](0010-access-and-login.md), which built two roles (`admin` and `member`). Built and tested, except the environment rows of the matrix, which wait for [ADR 0029](0029-environment-variables-two-ways.md): no route reads or edits envs yet, and the permission table already holds their rules (`EnvNames`, `EnvRead`, `EnvEdit`).
- Date: 2026-12-17

## Context
Crabploy has accounts and API keys with two roles. As soon as server envs exist ([ADR 0029](0029-environment-variables-two-ways.md)) the server holds secrets, and "who may read a value" needs its own answer. Dokploy shows environment values to every signed-in user. A three-level role set is small enough to explain in one table and separates three real jobs: owning the server, running projects, and deploying code.

## Current state (what exists today)
- ✅ `admin`: everything, including accounts, API keys, the audit log and destroying apps (protected apps with `--force-protected`).
- ✅ `member`: deploy, rollback, status, logs, previews and cleanup, and destroying previews. Cannot manage accounts or keys, read the audit log, or destroy a real app.
- ✅ The first admin is created with the one-time setup code. An API key carries a role (default `member`); a login session always has the account's current role, so demoting applies at once.
- ❌ There is no environment access to control yet, and no distinction between the first admin and later admins.

## Decision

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
| Clean up images and build cache ([ADR 0047](0047-clean-up-old-images-and-build-cache.md)) | ✅ | ✅ | ❌ |
| Put an app on the server's network ([ADR 0048](0048-host-networking.md)) | ✅ | ✅ | ❌ |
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

## Decisions on the open questions (2026-12-17)
1. Developers see env **names and scope**, not values. ✅
2. Admins can **read and edit** env values. ✅
3. **Backups and restores are Owner-only**, as is anything that changes server settings. ✅
4. A read-only **Viewer** role comes **later**, if at all; it does not change the three roles. ✅
5. The mapping from today's accounts is the one in section 2. ✅

## Built (2026-12-17)
- **One table.** `crabploy_types::Action::min_role` is the permission matrix. `can(role, action)` answers every question, and every API route asks it through one function (`action_for` in `api.rs`). Handlers that need a finer rule (your own sessions and password, who may manage whom) use `can_manage_account`, `can_assign` and `key_role_allowed` from the same module.
- **Exactly one Owner.** The install wizard creates the Owner on the server (`crabployd create-owner`, refused once an Owner exists); for automated installs without `--admin`, the setup code does (update 2026-12-18, see ADR 0010 item 5). `crabploy user add` gives only `developer` or `admin`; `crabploy user transfer-owner NAME` swaps the Owner and the target in one transaction and needs a login session and the Owner's password. An Owner cannot be removed, demoted or have a password reset by anyone else. `crabployd reset-admin --username NAME` on the server makes that account the only Owner.
- **Who manages whom.** Developers are managed (invited, removed, password reset, sessions ended) by Admins and the Owner; Admins only by the Owner; the Owner by nobody.
- **Keys.** A key carries `developer` or `admin` (default `developer`), never exceeds the account that made it, and is never an Owner. Demoting an account lowers its keys to match. A key made by an Admin or Owner can never itself create keys unless it is an Admin key; a Developer key creates none.
- **Sessions** always use the account's current role, so a change applies on the next request.
- **Migration** (schema 6): the first account made becomes the Owner, other admins stay Admin, `member` becomes `developer`; API keys keep their power. The old word `member` is still read as `developer` in requests and on the command line, and is never written.
- **Audit.** Role changes (`user.set-role`, `owner.transfer`) and every refused attempt are recorded with who, what and the role that was missing, never a secret. A refusal tells the person the role and permission needed and the name of the Owner to ask.
- **Backups, restore and their job status** need the Owner (the `ServerAdmin` action). The audit log needs an Admin or the Owner.
- **Tests:** every cell of the matrix, the migration, the hand-over, last-Owner protection, key limits, demotion at once, the audit trail, through the in-process API and through the real binaries (`tests/roles.rs`, `tests/roles_cli.rs`, and the store unit tests).

## Alternatives considered
- **Keep two roles and add per-permission flags.** More flexible, much harder to explain and to audit.
- **Show env values to every signed-in user (Dokploy's behaviour).** Simplest, but a contractor who only needs to deploy could read production secrets.
- **Per-project roles.** Useful for larger teams. Left out to keep the first version small; the role names do not prevent adding it.
