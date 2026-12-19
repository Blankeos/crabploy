# 0042. Optional email: account emails, failure alerts, and "verified emails only"

- Status: ✅ Accepted and built (2026-12-19).
- Date: 2026-12-19
- Extends [ADR 0038](0038-sign-in-with-email.md) (accounts are emails), [ADR 0039](0039-sign-in-with-github-and-server-env.md) (server.env) and [ADR 0040](0040-your-account-page.md) (your account page). Changes 0038's "Not done: email delivery".

## Context
Every account is an email (ADR 0038), but the server could not write to one. So an Admin had to pass a password on, a lost password needed an Admin or `reset-admin` on the server, nobody could prove an address was theirs, and when a deploy failed at night, or the disk filled up, nobody heard about it until they looked.

Most people who self-host want a few of these, and some want none: a server must keep working with no mail setup at all.

## Decision

### 1. Email is optional, and off until it is set
- **SMTP settings live in `server.env`**, with the other server secrets, in the names people know: `SMTP_HOST`, `SMTP_PORT`, `SMTP_TLS`, `SMTP_USER`, `SMTP_PASSWORD`, `SMTP_FROM`. Same file, same hot reload, same rules as the sign-in clients (ADR 0039): an unknown key or half a setting (`SMTP_HOST` without `SMTP_FROM`, a user without a password) is reported, and email stays off until it is fixed.
- **Without `SMTP_HOST` and `SMTP_FROM` nothing changes.** No email feature is offered: no "Forgot password?", no invitation email, no alerts; the API says `email: false` and the flows that need it answer that this server does not send email.
- **One command for the file: `crabployd env set|ls|unset`.** `server.env` is no longer only about sign-in, so the command is named for the file. `crabployd auth` stays as the same command (scripts and docs that use it keep working). `env unset SMTP_HOST` (or `SMTP_FROM`) removes every `SMTP_` key: email without a host or a sender is no email.
- **`crabployd email test <address>`** sends one email with the file's settings, without a running daemon, and prints what the mail server answered.

### 2. A small SMTP client of our own
Like the Docker and S3 clients: `EHLO`, `STARTTLS` (port 587, the default) or TLS from the first byte (465), `AUTH PLAIN` or `AUTH LOGIN`, one message, `QUIT`; rustls with the same roots and crypto as the rest of the daemon. No mail library.
- **Encryption is required.** When the server does not offer `STARTTLS`, nothing is sent. `SMTP_TLS=none` is accepted only for a host on this machine (a local relay, or a test's catcher).
- **Messages** are `multipart/alternative`: plain text and a small HTML part in the Crabploy look, base64, with `Auto-Submitted: auto-generated`. Header values cannot carry a line break.
- **Sending never blocks a request.** It runs in the background; a failure goes to the log and to the activity log (`email`, with the mail server's answer).

### 3. Account emails
| Email | Sent when | Link |
|---|---|---|
| Invitation | `crabploy user add` / Invite. With no password: a link to choose one. With one chosen by the Admin: a link to verify the address. | `/invite` (7 days) or `/verify-email` (7 days) |
| Verify your email | Asked for on Your account; after an email change (to the new address); when `verified_emails_only` holds back a sign-in | `/verify-email` (24 h) |
| Reset your password | **Forgot password?** on the sign-in screen | `/reset-password` (30 min) |
| Security notice | Password changed; a provider removed (ADR 0040); email changed (to the old address); an API key made from a session | none |

- **Links are single-use tokens.** The server keeps only their SHA-256 (`mail_tokens`), deletes one when it is used, and a new link of the same kind replaces the older ones. A link is refused when the account's email changed since it was sent.
- **Opening a link proves the address**: an invitation or reset link marks the email verified too.
- **A reset ends every session** of the account; choosing the first password from an invitation sends no "password changed" notice.
- **"Forgot password?" says the same for any address**, so it does not tell who has an account. It is rate limited per client address, and every account gets at most 3 emails in 15 minutes.
- The pages are the dashboard's own (`/forgot-password`, `/reset-password`, `/invite`, `/verify-email`): they work signed out, and the token leaves the address bar as soon as the page loads.

### 4. Verified emails only
- **`verified_emails_only = true` in `server.toml`**, off by default. An email counts as verified when its owner opened a link we emailed, or signed in with Google or GitHub (which match only addresses the provider verified, ADR 0039). Accounts linked to either before this change start verified.
- **A right password on an unverified account gets no session**: the answer is `email_unverified` (403), a fresh link goes out when email is set up, and the dashboard shows "Verify your email" with "Send the link again". Google and GitHub sign-ins always pass.
- **Owners are never held back**, so the server always has someone who can sign in and fix it. Their account page shows whether their email is verified, with a button to send the link.
- **It needs a way to verify**: email, or Google or GitHub sign-in. With none, the daemon logs that the setting cannot work and leaves it off (it does not refuse to start: apps keep serving).
- It is checked when someone signs in. Sessions that already exist are not ended by turning it on.

### 5. Failure alerts
- **Only failures, to Owners and Admins**, each of whom can turn them off for themselves on Your account (`users.alerts_off`).
- **One message per problem, one when it is over.** Every problem has a key; it is opened in `alerts` the first time it is seen, and seeing it again tells nobody. When it recovers, the people who were told get one "recovered" message. At most 20 messages an hour in all; a problem that could not be told (over the budget, or email set up later) is told by the watcher on its next round.
- **The problems:**
  - a deploy of a real app failed in its build, pull, start or health check (`deploy:<app>`), from the CLI or a GitHub push; closed by its next good deploy. Previews are left out: their pull request says it.
  - an app's container is not running two checks in a row (`down:<app>`), or was restarted 3 times in 10 minutes (`restarts:<app>`); closed when it runs steadily again.
  - a scheduled backup failed (`backup`), or none finished for twice the interval plus an hour (`backup-overdue`).
  - the data folder's disk is 90% full (`disk`); closed below 85%.
  - a certificate the server already had failed to renew 3 times (`cert:<host>`). A new domain whose DNS is not set yet is not an alert.
  - an upgrade was rolled back (one message, nothing left open).
- **One list of events, one list of senders.** Email is the first sender; Slack or Discord can sit next to it later without touching the places that raise problems. Problems are recorded (and written to the activity log) with or without email.
- A watcher looks every minute (apps, disk, backups, certificates): one container inspect per app, nothing written unless something changes.

## Consequences
- A self-hoster who adds five lines gets invitations without passing passwords, a way back in without SSH, proof of addresses, and a heads-up when something breaks. One who adds nothing sees no difference.
- Store schema 16 adds `users.email_verified`, `users.alerts_off`, `mail_tokens` and `alerts`. The safe upgrade (ADR 0036) migrates it; older versions refuse a newer store as before.
- `server.toml` gains `verified_emails_only`. Like every key, an older version does not know it: a server rolled back after setting it must remove it first.
- The dashboard's code budget is 185 KB (ADR 0035): the link pages are a 2 KB chunk that loads only when a link is opened.
- The SMTP password sits in the same mode-600 file as the sign-in secrets, and travels in the encrypted backup with it.
