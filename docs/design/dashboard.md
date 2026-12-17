# 📱 Dashboard design (prototype)

A design for the optional web dashboard in [ADR 0024](../adr/0024-optional-web-dashboard-static-spa.md). The driving use case: **you are away from your laptop, with only a phone, and something on the server needs you.** You can see what is running, spot what broke, read its logs, roll back or restart, check env values, clean up previews and manage who has access, without SSH or the CLI.

The clickable prototype lives in [`dashboard-prototype/`](dashboard-prototype/). It is plain HTML, CSS and vanilla JS with fake data, no build step: open `index.html` or serve the folder with any static server. A small dark pill in the corner switches the role (Owner, Admin, Developer) and the theme; it is not part of the product.

🎨 **Design canvas (doop):** https://doop.design/c/xqri8q8WUN. The same screens as design frames on a token-based component system (StatusDot, Chip, Button, Banner, Tab, AppRow, DeployRow, EnvRow, LogLine, ListRow, BottomNav, TopBar, SideItem and more): sign in, apps (light and dark), app detail (light and dark), live logs (dark), env, previews, activity, people and access, server, the destroy confirm sheet, and a 1280px desktop split view. The light and dark themes are the canvas's tokens, so a token change restyles every frame.

## 🧭 Navigation

- **Phone (first):** a bottom bar with four tabs: Apps, Activity, People, Server. Apps carries a red count when something needs you. Inside an app, tabs: Overview, Logs, Env, Previews. Destructive or disruptive actions open a bottom sheet to confirm.
- **Desktop (from 900 px):** the same four sections in a left sidebar; the app page uses two columns (deploy history left, details right).
- Look: the landing page's brand (warm paper, Rethink Sans and Fragment Mono, the pixel crab), flat lists with hairline dividers, status colour only where it carries meaning: green running, amber building or warning, grey stopped, red failed or destructive. Crabploy red is the logo only. Light and dark. Reduced motion turns every animation off.

## 🖼️ Screens

| Screen | What it shows and does | Role differences |
|---|---|---|
| Sign in | Password sign-in for the server shown. "Continue with Google" shown as planned (ADR 0032). | Same for everyone. |
| Apps | Every app with a status dot, domain or published ports, last version and who deployed it, a CPU sparkline and memory. A banner lists apps that need you (down, deploy refused). Search and filters (Needs you, Running, Building, Stopped). | Same for everyone. |
| App: Overview | Status and URL, Restart, Redeploy, Logs. Deploy history with commit, author, CI or CLI, duration; a failed deploy shows why it never got traffic; one-tap **Roll back** on any previous version. Details: services, route, published ports, memory, certificate. Danger zone: Destroy (type the name to confirm). Banners when the app is down, a deploy was refused, or a build is running. | Destroy is hidden for Developers. |
| App: Logs | Live tail with timestamps, a service switcher for multi-service apps, search with highlights, follow on or off, error lines highlighted. | Same. |
| App: Env | Production and Preview tabs, names for everyone, values masked with a reveal, build or runtime scope, who changed it last. "Restart needed" banner with Apply. Add and edit in a sheet. | Developers see names and targets only. |
| App: Previews | Each preview deployment with its URL, commit, age and expiry, and Delete. | Same. |
| Activity | The audit log in plain words: deploys, refusals, restarts by the daemon, rollbacks, env changes (names only), invites, backups, failed sign-ins. | Same in the prototype (see the API note: the audit read is admin-only today). |
| People | People with roles, Invite, API keys with Roll and New key, and signed-in sessions with Sign out. | Developers see only their own sessions. Admins invite Developers; only the Owner can make Admins. |
| Server | Update available banner, CPU and memory (sparklines), disk, the daemon's own memory, memory by app, backups (last, where, encrypted, last restore test) with Back up now and Test a restore. | Update and backups are Owner-only. |

## 🔌 What each screen calls

| Screen | Existing API (see `docs/spec/ui-api-readiness.md`) | Missing |
|---|---|---|
| Sign in | `POST /v1/session` (cookie) | The cookie login, `GET /v1/me` (gap 1). |
| Apps | `GET /v1/status`, `crabploy ls` data | Per-app memory and a small CPU history (see Metrics below). |
| Overview | `GET /v1/apps/{app}/deploys`, `POST .../rollback`, `crabploy restart`, `DELETE /v1/apps/{app}` | `actor`, `finished_at` and `error` on deploys (gap 4); a "redeploy the current version" endpoint. |
| Logs | `GET /v1/apps/{app}/logs?follow=` | NDJSON with timestamps, stream and service (gap 3); same-origin streaming works once the cookie exists (gap 9). |
| Env | The server envs API behind `crabploy env ls/get/set/rm` | Nothing new beyond the cookie. |
| Previews | `GET /v1/status` (previews), `crabploy cleanup`, destroy a preview | `label` and `expires_at` in status (gap 7). |
| Activity | `GET /v1/audit` | Plain-language rendering in the UI only; decide whether Developers may read a filtered audit. |
| People | `/v1/users`, `/v1/keys`, `/v1/sessions` (all built) | Invite links (today accounts are created with a password by an Admin). |
| Server | `crabploy backup now/verify` | Box metrics (CPU, memory, disk) and the update check. |

**Metrics.** The Server screen and the sparklines are the only new kind of data. Keep them cheap: the daemon samples `/proc` and `docker stats` once a minute into a fixed ring buffer (24 hours at 1-minute resolution is about 1,440 points per series), no time-series database, no collector. If that is too much, drop the sparklines and show current values only.

## 💸 Cost

- Built as static files: target **under 150 KB gzipped** for the whole app (the prototype's JS and CSS are about 60 KB uncompressed before minification, icons included; fonts are the existing self-hosted ones, about 60 KB).
- Embedded in the `crabployd` binary (`rust-embed` or `include_bytes!`) and served by the daemon on the API host under `/` with `/v1/` for the API, precompressed, immutable caching for hashed assets. No extra process, no Node runtime, no server-side rendering. Idle RAM cost: nothing beyond the embedded bytes.
- Same API, same login, roles and audit log as the CLI. The UI can never do more than the CLI.

## ⚖️ Scope against ADR 0024

ADR 0024 caps the UI at four screens (apps list, app page, previews, admin) and rules out monitoring charts. This prototype goes further on purpose, to show what the phone-only use case wants:

- **Inside the cap:** Sign in, Apps, the app page (Overview with history and rollback, Logs), Previews, and People (the admin screen).
- **Beyond the cap (needs an ADR that supersedes 0024's limit):** Env on the app page, Activity, the Server screen (box health, memory by app, backups, update), Restart and Redeploy buttons, and the sparklines.

The phone-only case is new context since ADR 0024 was accepted. If the extra screens are wanted, the next step is a short ADR that raises the cap to these screens and keeps the other rules (no create or deploy from the UI, no settings maze, no charts beyond the sparklines).

## 🪜 Build plan

1. **v1, the rescue kit:** sign in (cookie session), Apps, App page with deploy history, Roll back, Restart, Redeploy, Destroy, and live Logs. API: the cookie login and `/v1/me`, NDJSON logs, `actor` and `error` on deploys, static serving.
2. **v2, everyday:** Env (Production and Preview), Previews with expiry, People (invite, keys, sessions), Activity.
3. **v3, the box:** the Server screen (metrics ring buffer, backups, update), only if v1 and v2 stay within the size and RAM budget.
4. Each step ships behind the daemon's `ui` switch and must not add idle work to the daemon beyond the metrics sampler in v3.
