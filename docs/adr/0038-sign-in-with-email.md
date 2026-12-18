# 0038. Sign in with an email and a password; no usernames

- Status: ✅ Accepted and built (2026-12-18).
- Date: 2026-12-18
- Changes [ADR 0010](0010-access-and-login.md) (access and login) and [ADR 0030](0030-roles-owner-admin-developer.md) (roles): an account is named by its email. Keeps [ADR 0032](0032-sign-in-with-google-oidc.md) (Google sign-in) as it is.

## Context
Until now an account had a **username** (`carlo`), chosen by the install wizard or by whoever ran `crabploy user add`. Google sign-in (ADR 0032) added an **email** next to it, and an invitation by email made up a username from the part before the `@`. So a person had two names, one of which they had to remember, and the password sign-in asked for the one people forget.

Everyone who signs in already has an email, and every other tool they use signs them in with it.

## Decision

### 1. The email is the account
- People sign in with **email + password** (or with Google, unchanged). There is no username anywhere a person types or reads: the install wizard, `crabploy login`, the dashboard's sign-in, `crabploy user ...`, People, Activity, `crabploy ls` ("by ana@example.com") and the Google approval page all show the email.
- Inside the store the account's key **is** its email, in lowercase. Every record that names a person (sessions and keys, the activity log, who made a deploy or changed an env, who connected a GitHub repository) holds that key, so it shows the email with no lookup.
- Emails are unique without regard to case: `Ana@Example.com` and `ana@example.com` are one account. They are kept and shown in lowercase.
- Commands and the API name a person by email: `crabploy user add ana@example.com --role admin`, `crabploy user set-role ana@example.com developer`, `crabploy user transfer-owner ana@example.com`, `PUT /v1/users/ana@example.com/role`.

### 2. Changing an email
`crabploy user email <account> <new email>` (your own, or one your role manages) renames the account in one transaction: the account, its sessions and keys, and the records that name it, so the activity log and filters stay one person. Sessions keep working. A Google identity linked to the old address is unlinked, as before (ADR 0032): the new address links on its next Google sign-in. An email can be changed but never removed.

### 3. Invitations
`crabploy user add <email>` (and Add person in the dashboard) is the only way to invite. With a password (prompted, or `--password-stdin`), the person signs in with that email and password. With `--no-password` they sign in with Google only, which needs Google sign-in set up. No email is sent by the server: you tell them.

### 4. Every account has an email
Crabploy is not released yet, so there is no username left anywhere: an account always has an email, and the store requires it (the column is `NOT NULL`, and it is the account's key).

A store from an older build is migrated on start:
- every account that has an email gets it as its key, and every record that names it is renamed (as in section 2);
- **if any account has no email, the new version does not start.** It changes nothing, and says which accounts and how to fix it: `crabploy user email <name> <email>` from a laptop with the version that still runs, or `sudo crabployd user email <name> <email>` on the server with the new one. A safe upgrade ([ADR 0036](0036-safe-upgrades.md)) runs this migration before it starts the new version, so it puts the previous version back with the store as it was.

On the server, `crabployd reset-admin --email you@example.com` recovers or creates the Owner, as before.

*Update 2026-12-19: the first version of this decision let an account without an email keep signing in with its old username until it added one, and the CLI and the dashboard asked it to. That path is gone: it only existed for servers that do not exist yet.*

### 5. Not done
- Display names ("Ana Lima"). The email is enough for a small team; it can be added later without changing keys.
- Email delivery (invitations, password reset by mail). Recovery stays on the server (`crabployd reset-admin`), so the server needs no mail setup.

## Consequences
- One thing to remember per person, the same one every other tool uses.
- A typo in an invitation is fixed with `crabploy user email`, not by removing the account.
- The activity log shows emails, which are longer than usernames: the dashboard and the CLI shorten them where space is tight, never the stored record.
