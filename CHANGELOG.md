# Changelog

All notable changes to this project will be documented in this file.

## [0.1.0]

First release. Deploy to your own server, like a tiny Vercel you own.

### Features

- **feat: deploy with one command.** `crabploy deploy` ships your app with no downtime. A failed health check keeps the old version serving.
- **feat: one-paste server install.** A short wizard sets up HTTPS, your admin account and the service. Free generated address if you have no domain.
- **feat: push to deploy from GitHub.** Push to main and it's live. Your server builds it, GitHub shows the ✅.
- **feat: a preview for every pull request.** Each PR gets its own link, posted on the PR. Works with no DNS setup, private by default.
- **feat: roll back in one step.** Bad deploy? `crabploy rollback` puts the last good one back.
- **feat: apps with a database, as one stack.** Web, Postgres and Redis in one `crabploy.toml`. They deploy together on their own network.
- **feat: a dashboard for your phone.** Apps, logs, env, deploys and server stats. Big tap targets, no zooming.
- **feat: sign in with email, Google or GitHub.** Bring your own OAuth keys. Invite people by email, give each one a role.
- **feat: encrypted backups.** Daily, off the server, to any S3-compatible bucket. Restore with one command.
- **feat: safe upgrades.** `crabploy server upgrade` backs up, swaps and checks. If anything fails, it rolls itself back.
- **feat: optional email.** Invites, password resets and failure alerts. Skip it and nothing changes.
- **feat: tiny on purpose.** The daemon idles at about 10 MB of RAM. The CLI is under 3 MB.
