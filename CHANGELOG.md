# Changelog

All notable changes to this project will be documented in this file.

## [0.1.6] - 2027-01-01

### Features

- **feat: host networking with one line.** `network = "host"` puts a service on the server's own network, for game relays and others with very many ports. Docker keeps two helper programs per published port, so 200 ports cost 0.5 GB of memory or more. This way there are none. Off unless you write it, and an Owner or Admin deploys it the first time. [What you give up](https://crabploy.carloantonioct.workers.dev/game-servers#-host-networking).
- **feat: `crabploy deploy` suggests it** for a service that publishes 100 ports or more.
- **feat: a clean-up shows how far it is**, in the dashboard and in `crabploy server clean`: which step, how many of how many, and a clock while Docker clears the build cache. Close the page or start a second CLI and it is still followed. If the server restarts halfway, both say so.

### Dashboard

- **feat: an app's details show its network**, and Restart, Redeploy and Roll back say when there is a short gap.
- **Setup says "Send emails (SMTP)"** where it said "Email".

### Fixes

- **fix: status shows the ports of the version that runs**, not of a deploy that failed.
- **fix: security updates** for `zbus` and `zvariant`, which the CLI uses to keep your login in the Linux keyring.

## [0.1.5] - 2027-01-01

### Changed

- **`crabploy logs -f` follows every service of an app at once**, each line prefixed with its service. Before, it refused and asked for `--service`.

### Features

- **feat: `crabploy init` writes your first `crabploy.toml`** from the folder: its name, the Dockerfile and the port it exposes.
- **feat: use a template with one command.** `crabploy template use directus --set DOMAIN=cms.example.com` gets that one app, secrets included. No clone. Find one with `crabploy template ls`, see what it needs with `crabploy template info`.
- **feat: `crabploy history <app>` lists an app's deploys**: who made each one, why a failed one failed, and the id `crabploy rollback --to` takes.
- **fix: a warning when `DOMAIN=auto` would end up inside an app's own settings.** Many templates also put the domain in a public URL, where it has to be a real hostname.
- **feat: `crabploy logs`, `rollback` and `restart` need no app name** in the folder of a `crabploy.toml`, like `deploy` and `env`.
- **feat: `crabploy server clean` frees disk space** on the server: `--dry-run` shows what would go, `--daily on` does it every night. `crabploy server usage` shows what uses its memory.
- **feat: Google and GitHub logos on the approval page.** The buttons `crabploy login` leads to now look like the dashboard's.

### Dashboard

- **feat: clean up a full server.** Server → Clean up shows how much disk space old images and build cache take, removes what you pick, and can run every day (off until you turn it on). Volumes, running containers and images a rollback needs always stay.
- **feat: open "Docker" in the memory breakdown** to see what is inside: containers Crabploy did not make, the helpers Docker runs for published ports, builds, and Docker itself.
- **feat: Setup shows the callback address that Google and GitHub sign-in ask for**, ready to copy, with a link to the page to paste it on.

### Fixes

- **fix: `crabploy status` no longer calls a stopped app healthy** when Docker has given its address to another app. Its visitors already got the right page.
- **fix: scrolling up in the dashboard's logs stays put** when a new line arrives at that very moment.
- **fix: Tab in a dashboard sheet scrolls to the field it lands on**, also when it goes from the last one back to the first.

## [0.1.4] - 2026-12-25

### Fixes

- **fix: `crabploy login` with Google or GitHub works again.** Since 0.1.2 the button on the approval page led to "Start from the approval page" and the terminal kept waiting. Update the server to get the fix.
- **fix: `crabploy env set KEY -` asks for the value.** In a terminal it prompts, hides what you type and takes one line, no Ctrl+D. Piping works as before. An empty value is refused: write `KEY=` for one on purpose.
- **fix: no more silent waits in the CLI.** Any wait over 1.5 seconds says what it is waiting for, and a server or download that stops answering is given up with an error. Only in a terminal: scripts and `--json` print what they did before.
- **fix: an empty result says so**, in `env rm`, `env pull`, `logs`, `backup`, `restore` and `key revoke`.

## [0.1.3] - 2026-12-24

### Features

- **feat: add env vars from the dashboard, one or a whole `.env`.** **Add Env** is at the top of Env, also for apps with several services. Paste a `.env` and see what is new and what it replaces before you save.
- **feat: rename an env var, or change whether it is for production, previews or both**, in the dashboard or with `crabploy env mv`. The value stays on the server, and nobody has to see it.

### Fixes

- **fix: dropdown arrows in the dashboard no longer stick to the edge.**
- **fix: Delete variable is red**, like every other delete in the dashboard.
- **fix: changing only when a variable is read no longer empties its value** in the dashboard.
- **fix: `crabploy env push` and `env edit` read quoted values that span lines**, such as a private key. Before, only the first line was kept.
- **fix: the CLI no longer hangs on the macOS Keychain.** It says when it is waiting for a permission popup, and gives up after 30 seconds (5 without a terminal) with the command that gets you going again.
- **fix: `crabploy whoami` always shows something.** Without an answer from the server it prints the login saved on your computer, marked as not confirmed, and why.

## [0.1.2] - 2026-12-24

This release has security fixes. Everyone should upgrade: `crabploy server upgrade`, or `sudo crabployd upgrade` on the server.

### Changed

- **Push to deploy reads only files inside the repository.** A build folder, Dockerfile or env file that points outside it is refused.
- **An app deploys only as itself.** An `id` that belongs to another app is refused, and so is a service whose full name is another app's: a service `admin` in `shop`, next to an app called `shop-admin`. Give one of them another name.
- **A pull request's preview no longer renames the app.** The new name applies when the change is deployed to production.
- **`health_timeout` is at most a day** (86400 seconds).

### Features

- **feat: all of an app's env vars in one list.** Apps with several services open on All, with each service's color from Logs. Pick a service to see only its own.

### Fixes

- **fix: Env names the service that misses a value**, and offers a restart and a rebuild together when a change needs both.
- **fix: a smaller dashboard download.**

## [0.1.1] - 2026-12-22

### Features

- **feat: rename an app by editing `name` in `crabploy.toml`.** Every app gets a stable `id` on first deploy, so renaming keeps its volumes, backups, envs, previews, GitHub bindings and deploy history. `crabploy deploy` applies the new name; no extra command.
- **feat: Setup accordions animate their height.** Expanding and collapsing eases open and closed, and stays instant when reduced motion is on.
- **fix: the dashboard sidebar stays viewport-high and scrolls on its own.** The main content and sidebar scroll independently, with no empty space below the sidebar.

### Docs

- Explain how to get a new app `id` (and volume/backup storage names) when a rename is not enough.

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
