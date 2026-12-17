# Roles: who can do what

The user guide is the docs page "Roles and access" (`docs-site/docs/roles.mdx`); the design is [ADR 0030](../adr/0030-roles-owner-admin-developer.md). This page is the short version with commands to copy.

| Role | Can |
| --- | --- |
| **Owner** (the first account, one only) | everything an Admin can, plus manage Admins, change roles, run backups and restores, change server settings |
| **Admin** | deploy and destroy, read and edit env values, API keys, the audit log, invite and manage Developers |
| **Developer** | deploy, redeploy, rollback, logs, status, previews; sees env names, not values |

## Invite a teammate

```sh
crabploy user add dev                    # Developer (default); asks for a password
crabploy user add ada --role admin       # Owner only
crabploy user ls
```

## Change a role

```sh
crabploy user set-role dev admin         # Owner only; applies on dev's next request
crabploy user set-role dev developer     # a demoted account's API keys are lowered too
```

## Hand the server to someone else

```sh
crabploy user transfer-owner ada         # asks for your password; you become an Admin
```

If the Owner's password is lost, on the server: `crabployd reset-admin --username <name>`. That account becomes the Owner.

## API keys for CI

```sh
crabploy key add --label github-ci --expires 90d             # a Developer key
crabploy key add --label ops --role admin                    # an Admin key
```

A key never has more power than the account that made it, and is never an Owner.

## What a refusal looks like

```text
error: This needs the Admin role to manage API keys (you are a Developer). Ask an Admin or the Owner, carlo.
```

Exit code 3. The audit log (`crabploy audit`) records the attempt with the role that was missing, and every role change.
