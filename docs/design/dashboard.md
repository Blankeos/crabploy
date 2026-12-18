# 📱 Dashboard design

A design for the optional web dashboard in [ADR 0024](../adr/0024-optional-web-dashboard-static-spa.md), with its scope, stack and cost set by [ADR 0035](../adr/0035-web-dashboard-scope-stack-and-cost.md). **Status: the dashboard is built** (v1 to v3: Sign in with a password or Google, Apps, the app page's Overview, Logs, Env and Previews, Activity, People, Server) in [`ui/`](../../ui/). The driving use case: **you are away from your laptop, with only a phone, and something on the server needs you.** You can see what is running, spot what broke, read its logs, roll back or restart, check env values, clean up previews and manage who has access, without SSH or the CLI.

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
| App: Overview | Status and URL, Restart, Redeploy, Logs. Deploy history with commit, author, CI or CLI, duration; a failed deploy states what Crabploy knows and quotes the app's own output (see Honest failure messages below); one-tap **Roll back** on any previous version. Details: services, route, published ports, memory, certificate. Danger zone: Destroy (type the name to confirm). Banners when the app is down, a deploy was refused, or a build is running. | Destroy is hidden for Developers. |
| App: Logs | Live tail with timestamps, a service switcher for multi-service apps, search with highlights, follow on or off, error lines highlighted. | Same. |
| App: Env | Production and Preview tabs, names for everyone, values masked with a reveal, build or runtime scope, who changed it last. "Restart needed" banner with Apply. Add and edit in a sheet. | Developers see names and targets only. |
| App: Previews | Each preview deployment with its URL, commit, age and expiry, and Delete. | Same. |
| Activity | The audit log in plain words: deploys, refusals, restarts by the daemon, rollbacks, env changes (names only), invites, backups, failed sign-ins. | Developers read it too, without IP addresses or token ids (ADR 0035). |
| People | People with roles, Invite, API keys with Roll and New key, and signed-in sessions with Sign out. | Developers see only their own sessions. Admins invite Developers; only the Owner can make Admins. |
| Server | Update available banner, memory and disk cards (a big figure; memory's bar split into each app, crabployd, Docker itself and the rest of Linux, disk's bar with its 85% warning mark), CPU and memory over 24 hours (sparklines), memory by app as a ring with a legend naming every part, backups (last, where, encrypted, last restore test) with Back up now and Test a restore. | Update and backups are Owner-only. |

## 🔌 What each screen calls

| Screen | Existing API (see `docs/spec/ui-api-readiness.md`) | Missing |
|---|---|---|
| Sign in | `POST /v1/session` (cookie), `DELETE /v1/session`, `GET /v1/me` | Built in v1. |
| Apps | `GET /v1/status`, `crabploy ls` data | Per-app memory and a small CPU history (see Metrics below). |
| Overview | `GET /v1/apps/{app}/deploys`, `POST .../rollback`, `POST .../restart`, `POST .../redeploy`, `DELETE /v1/apps/{app}` | Built in v1: `created_by`, `live_since`, `error` and a failed deploy's `last_logs`; the redeploy endpoint. |
| Logs | `GET /v1/apps/{app}/logs?format=ndjson&follow=1` | Built in v1: one `{ts, stream, line}` per line; a group's services are switched by app name. |
| Env | The server envs API behind `crabploy env ls/get/set/rm` | `missing` (required names with no value) in the list; `env_from` in status for a preview's page. |
| Previews | `GET /v1/status` (previews), `crabploy cleanup`, destroy a preview | `label` and `expires_at` in status (gap 7). |
| Activity | `GET /v1/audit` | Plain-language rendering in the UI only. Developers may read it; the daemon blanks IPs and token ids for them (done in v1). |
| People | `/v1/users`, `/v1/keys`, `/v1/sessions` (all built) | Invite links (today accounts are created with a password by an Admin). |
| Server | `crabploy backup now/verify` | Box metrics (CPU, memory, disk) and the update check. |

**Metrics.** The Server screen and the sparklines are the only new kind of data. Keep them cheap: the daemon samples `/proc` and `docker stats` once a minute into a fixed ring buffer (24 hours at 1-minute resolution is about 1,440 points per series), no time-series database, no collector. If that is too much, drop the sparklines and show current values only.

## 💸 Cost

Measured on v1 (details and the budget in ADR 0035):
- **Code: 153 KB gzipped** (JS, CSS, HTML; budget 175 KB, checked by the build). The Apps list needs about 106 KB; the app page is a separate 44 KB chunk loaded on first visit. The two self-hosted fonts add about 60 KB, cached.
- Embedded in the `crabployd` binary by `build.rs` from the committed `crates/crabployd/ui-dist/`, served by the daemon on the API host with `/v1/` for the API, precompressed gzip, immutable caching for hashed assets. No extra process, no Node on the server, no idle work.
- Same API, same login, roles and audit log as the CLI. The UI can never do more than the CLI.

## 📏 Spacing and layout rules

One 4 px scale, as tokens in `ui/src/styles/tokens.css`: **4, 8, 12, 16, 24, 32, 48**. Every margin, padding, gap and size uses a token; `ui/scripts/check-spacing.mjs` (`bun run lint:spacing`, run in CI) fails on a raw length anywhere else.

| Rule | Phone | Desktop (from 900 px) |
|---|---|---|
| Page padding (left and right) | 16 | 24 |
| Top of every screen: banner, search, filters, list | 16 between blocks, 12 from search to its filter chips | same |
| Between sections | 24 | 32 |
| List rows | 12 top and bottom, 16 left and right, a hairline between rows | same |
| Icon to text, chip to chip, button to button | 8 | 8 |
| Touch targets | at least 44 | 44 (36 for compact buttons) |
| Top bar, bottom bar | 64 each | a 248 wide sidebar |

Type scale 12, 13, 15, 17, 22, 28 px; radii 6, 10, 16 and full. The muted grey (`--color-ink-3`) and the warning amber are a shade darker than on the doop canvas (a shade lighter in dark mode), so small text passes WCAG AA (4.5:1) on both surfaces; the axe scan in the browser tests checks every screen. Every screen starts with the same stack, so moving between tabs never shifts the content.

## ✅ Honest failure messages

A failed deploy says only what Crabploy knows: which version failed, Crabploy's own reason (the health check, the exit code, the build), and that the previous version kept serving. Below it, the app's last output lines are quoted **verbatim** under "Your app said", in the app's words, never rephrased. The actions are **View logs** (primary) and **Redeploy**; Roll back stays in the history.

The dashboard never turns app output into a suggested fix such as "Add STRIPE_KEY": Crabploy cannot know what arbitrary text means. **Rule for Env (v2):** an "Add <VAR>" action is allowed only when declared data backs it, for example a variable the app's varlock `.env.schema` marks as required with no value for the target, found by a check before the deploy, never by reading logs.

## 🎞️ Motion and sheets

- Fluid Functionalism (Base UI flavour) gives the tabs their sliding indicator and the tab content a short cross-fade; motion is ease-out or ease-in-out with critically damped springs.
- Confirm sheets use vaul: a drag handle, the sheet follows the finger 1:1, a fling dismisses, it settles with a damped snap, and the backdrop fades with the drag. The primary action sits at the bottom within thumb reach; destructive actions are red; the type-the-name field is focused only after the sheet settles, so the keyboard does not make it jump. Focus is trapped, Esc closes, focus returns to the button that opened it.
- `prefers-reduced-motion`: no animation; sheets open and close at once.

## ⚖️ Scope

ADR 0024 capped the UI at four screens. [ADR 0035](../adr/0035-web-dashboard-scope-stack-and-cost.md) replaces that cap with the screens above (Sign in, Apps, the app page with Overview, Logs, Env and Previews, Activity, People, Server) and keeps the other rules: no create or deploy from the UI, no settings maze, no charts beyond the sparklines.

## 🪜 Build plan

1. ✅ **v1, the rescue kit (built):** sign in (cookie session), Apps, App page with deploy history, Roll back, Restart, Redeploy, Destroy, and live Logs. API: the cookie login and `/v1/me`, NDJSON logs, `actor` and `error` on deploys, static serving.
2. ✅ **v2, everyday (built):** Env (Production and Preview), Previews with expiry, People (invite, keys, sessions), Activity. Built later: **Extend** on a preview (`POST /v1/apps/{preview}/extend`), and the "Missing VAR (required by .env.schema)" notice is built: `crabploy deploy` and GitHub pushes send the schema's required names with each deploy (`AppSpec.required_env`, names only), and `GET /v1/apps/{app}/envs` returns `missing` per target.
3. ✅ **v3, the box (built):** the Server screen (metrics ring buffer, backups, update), only if v1 and v2 stay within the size and RAM budget.
4. Each step ships behind the daemon's `ui` switch and must not add idle work to the daemon beyond the metrics sampler in v3.
