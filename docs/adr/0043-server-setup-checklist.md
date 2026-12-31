# 0043. The server setup checklist

- Status: ✅ Accepted and built (2026-12-19).
- Date: 2026-12-19
- Extends [ADR 0035](0035-web-dashboard-scope-stack-and-cost.md) (the dashboard) and [ADR 0039](0039-sign-in-with-github-and-server-env.md) (server.env) and [ADR 0042](0042-optional-email-and-alerts.md) (email, verified emails only).

## Context
Most of a server's optional setup (its own domain, Google and GitHub sign-in, backups, push to deploy) is done once, from a shell, and nothing showed what was done and what was left. Self-hosters asked for one place that says so, and links to how.

A setting must live in one place. Server settings live in `server.toml` and `server.env`; app settings in `crabploy.toml`. A checklist that kept its own "done" flags, or a second copy of a setting, would drift from the real one.

## Decision
1. **`GET /v1/server/setup` returns the checklist**, every row read live from where its setting really lives: the server's `host` and its certificate, `server.env` for Google and GitHub, the store for backups and the GitHub App. Nothing is stored for it. Adding a row is one function in `crabployd::setup`.
2. **Each row has** a title, one line of why, done or not, a short status, the docs page, and, when not done, the exact command and where to run it (on the server, or on your computer with the CLI). Order goes from most to least important; nothing on it is required.
3. **Secrets are never typed into the dashboard.** A row whose setting is a secret shows the `sudo crabployd env set ...` (or `auth set`) command, which asks for the secret itself. `verified_emails_only` is a plain switch in `server.toml`, read when the daemon starts, so its row shows how to set it and restart. It may get a toggle later, if that writes the file itself (in place, keeping comments, atomically, Owner only, audited) and the daemon learns to apply it without a restart: the file stays the one source.
4. **Owner and Admins see it** (a new permission, `ServerSetup`, Admin and up). On the Server screen it is one closed row, **Setup**, under the numbers (the numbers matter more); tapping it opens the list in place, with **Check again**. There is no count and no reminder elsewhere.
5. **Almost everything is optional.** Only **Verified emails only** and **Backups** are recommended. **Send emails (SMTP)** is tagged "Recommended if you use verified emails" and counts as missing only when `verified_emails_only` is on and SMTP is not set. Next to **Setup** a quiet "2 recommended" says how many recommended items are not done; otherwise nothing. (Changed 2026-12-20: first it was the top section, with "3 of 7 set up" and a reminder on the apps list.)

## Consequences
- The rows today: server domain with HTTPS, verified emails only, email (SMTP), Google sign-in, GitHub sign-in, backups, push to deploy from GitHub. Push to deploy is done when the server's GitHub App is registered and installed on at least one account: the installations are asked live from GitHub (one call per check), and the row says "Connected as <account>" with the number of connected apps. Registered but not installed, it links to GitHub's install page.
- The docs address lives in one constant (`crabploy_types::DOCS_URL`), used by the checklist and `crabployd help`.

## Alternatives considered
- **Toggles for every row.** Refused for secrets (they would pass through the browser and the API) and for the domain (it needs DNS first and a restart).
- **A "done" flag per row in the store.** Refused: it would be a second source that can disagree with the real setting.
