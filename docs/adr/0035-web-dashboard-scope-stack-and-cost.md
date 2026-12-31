# 0035. The web dashboard: phone-first scope, React on accessible primitives, cost

- Status: ✅ Accepted
- Date: 2026-12-18
- Supersedes: the four-screen cap and the "UI stack" section of [ADR 0024](0024-optional-web-dashboard-static-spa.md). Everything else in ADR 0024 stands (static files in the daemon, the cookie session, the API as the only backend, nothing the CLI cannot do).

## Context
ADR 0024 allowed a thin dashboard capped at four screens and left the stack open. Since then a concrete use case has driven the design: the operator is away from a laptop, with only a phone, no SSH and no CLI, and an app needs them. A clickable prototype and a design canvas were made for it ([`../design/dashboard.md`](../design/dashboard.md), https://doop.design/c/xqri8q8WUN) and accepted by the maintainer, including screens beyond the cap.

## Decision

### 📱 Scope
The dashboard may have these screens, and no others without a new ADR:
1. **Sign in** (password; Google once [ADR 0032](0032-sign-in-with-google-oidc.md) is built).
2. **Apps**: every app with its state, address or ports, who deployed it and when, search, filters and a "needs you" banner.
3. **App page** with tabs: **Overview** (deploy history with roll back, Restart, Redeploy, details, Destroy), **Logs** (live), **Env** (production and preview), **Previews**.
4. **Activity**: the audit log in plain words.
5. **People**: accounts and roles, API keys, sign-in sessions.
6. **Server**: box health, memory by app, backups, updates. Small CPU and memory sparklines are allowed here and on the Apps list; they are built last, from a fixed one-minute ring buffer in the daemon (no time-series database, no collector).

The rules of ADR 0024 still hold: no creating or deploying apps from the browser, no settings maze, no charts beyond those sparklines, nothing the CLI cannot do.

**Built in stages.** v1 (this ADR's first release): Sign in, Apps, the App page's Overview and Logs. v2: Env, Previews, People, Activity. v3: Server and the sparklines, only if v1 and v2 stay inside the cost below.

**Decisions recorded with this ADR:**
- The extra screens above are accepted.
- **Developers may read the Activity feed**, read-only. The permission table (`crabploy_types::Action::ReadAudit`) now allows every role; for Developers the daemon leaves out the IP addresses and token ids of the entries. Admins and the Owner see the full log.
- The sparklines stay, built last (v3).

### ✅ Honest failure messages
A failed deploy shows only what Crabploy knows for sure: which version failed, Crabploy's own reason (for example "the health check GET /up returned 500 for 60 s", "the container exited with code 1", "the build failed"), and that the previous version kept serving. Next to it, the app's own last output lines are quoted **verbatim**, labelled as the app's words ("Your app said: ..."). The primary action is **View logs**, the secondary **Redeploy**, and Roll back stays in the history. The dashboard never parses app output into suggested fixes such as "Add STRIPE_KEY": Crabploy cannot know what arbitrary text means. An "Add a variable" action is allowed (v2, Env) only when declared data backs it: a variable the app's varlock `.env.schema` (or another explicit required list) marks as required that has no value for the target, found by a check before the deploy, never by reading logs. To support this, the daemon keeps a failed deploy's last 20 output lines (`deploys.last_logs`) and returns them in the deploy history. (Built later: `crabploy deploy` and GitHub pushes send the `.env.schema`'s required names with each deploy, names only, and the server compares them with what that deploy sent and its server envs. The check is on the server after the deploy rather than before it, so a value added later clears the notice without a new deploy.)

### 🧱 Stack
- **React + TypeScript + Vite**, client-only (no SSR), in `ui/`. The maintainer chose React for its accessible component ecosystem.
- **Fluid Functionalism** (MIT, a shadcn registry by Micka Touillaud; components on Base UI or Radix) for behaviour and motion, in its **Base UI** flavour: the tabs' sliding indicator and hover, the springs and the fluid-hover hook. Its source is copied into `ui/src/components/ui/`, `ui/src/lib/` and `ui/src/hooks/` by the shadcn CLI and restyled with our tokens.
- **vaul** (Emil Kowalski, on Radix Dialog) for bottom sheets, because Fluid Functionalism has no sheet: drag handle, finger-tracking drag, velocity fling, damped snap, a backdrop that fades with the drag, focus trap, `aria-modal`, Esc, labelled title, focus returned on close, and scrolling content that does not fight the drag. A text field in a sheet is focused only after the sheet settles.
- **The look is ours**, from the doop canvas: Rethink Sans and Fragment Mono, the canvas's colour tokens for light and dark, the flat hairline style. All motion is ease-out or ease-in-out, springs are critically damped, and `prefers-reduced-motion` turns animation off (Motion's `reducedMotion="user"`, and the sheet opens and closes at once).
- **One spacing scale.** Every margin, padding, gap and size comes from tokens in `ui/src/styles/tokens.css`: spacing 4, 8, 12, 16, 24, 32, 48 px; page padding 16 on phones and 24 on desktops; 16 between the blocks at the top of a screen (12 from a search field to its filter row); 24 between sections on phones, 32 on desktops; list rows 12 top and bottom, 16 left and right, divided by hairlines; 8 from an icon to its text and between chips and buttons; 44 px touch targets; a 64 px top bar and bottom bar. The type scale is 12, 13, 15, 17, 22 and 28 px; radii 6, 10, 16 and full. `ui/scripts/check-spacing.mjs` fails the build in CI on a raw length outside the tokens. The pages Crabploy renders on the server side share one layout built from the same tokens, light and dark (`crates/crabploy-proxy/src/page.rs`): the daemon's (GitHub setup, the CLI's sign-in approval page and the pages around them, `crates/crabployd/src/pages.rs`, which add the dashboard's fonts) and the proxy's own answers to a browser (nothing deployed on a host, an app restarting or not answering, a certificate on its way: same status codes, a page only when the request accepts `text/html`, the short text otherwise, and nothing about the server on them). One gap between blocks, buttons a section's gap below the text that explains them, 16 px fields; a command is a block of its own with a Copy button (a hashed inline script, the only one these pages run; it selects the command where the clipboard is out of reach), code inside a sentence a small chip. The test `server_pages` keeps a copy of each page and `ui/scripts/check-server-pages.mjs` checks them at phone width in CI (`ui.yml`): at least 8 px between blocks and 16 px between a button and text, fields of 16 px or more, commands that wrap inside their block and copy, nothing wider than the screen.

Alternatives for the primitives, briefly: **React Aria Components** (Adobe) is the most thorough accessible base and stays the fallback for any primitive the two above lack (menus, comboboxes); **Radix** alone has no motion system; **Ark UI** fits less well with the shadcn-style registry Fluid Functionalism ships. Fluid Functionalism was chosen for its motion, with accessible primitives underneath.

### 📦 Serving and safety
- The built files are committed to `crates/crabployd/ui-dist/` (by `just ui-build`) and embedded in the binary by `crates/crabployd/build.rs`, so building the daemon from source needs no Node. CI (the `ui` job) runs the spacing lint and checks that the committed files match a fresh build and stay within the budget.
- Served on the API host for every path outside `/v1/`, with a fallback to `index.html`; hashed assets cached for a year, `index.html` never; a precompressed `.gz` sent to browsers that accept gzip (gzip only for now; ADR 0024 also mentioned brotli, which can come later without other changes). A `ui = false` setting in `server.toml` removes it.
- Content-Security-Policy: `default-src 'self'`, `script-src 'self'` with no inline scripts and no `eval`, `frame-ancestors 'none'`, and `style-src 'self'` plus the SHA-256 hashes of the one stylesheet vaul inserts at run time (the build records them in `csp-style-hashes.txt`); no `unsafe-inline` anywhere.
- The browser session is the cookie of ADR 0024: `POST /v1/session` (the same login code, rate limits and audit as `POST /v1/login`, labelled `browser`), `HttpOnly`, `SameSite=Strict`, `Secure` over HTTPS, the token never in a response body; `DELETE /v1/session` signs out and clears it; `GET /v1/me` says who is signed in. A cookie request that changes anything must carry an `Origin` equal to the host and, when the browser sends it, `Sec-Fetch-Site: same-origin`; cross-site requests are refused, including a cross-site login. This Origin check takes the place of the JSON content-type check ADR 0024 mentioned, since requests such as `DELETE` carry no body.

### 📈 The metrics sampler (v3)
- Once a minute (`metrics_interval_secs`, 60 by default) the daemon reads `/proc/stat`, `/proc/meminfo`, `/proc/self/status`, `statvfs` of the data folder, and each running app container's cgroup v2 `cpu.stat`, `memory.current` and `memory.stat` (Docker's one-shot stats API only where those files cannot be read). CPU is a share of the whole machine between two samples; app memory is counted like `docker stats` (minus the page cache that can be dropped).
- The samples go into fixed rings of 1,440 `u16` values (24 hours at a minute each): about 5.6 KB per series pair, allocated once. Nothing is written to disk; a restart starts empty. An app that stops gets gaps and is forgotten after 24 hours with no data.
- `GET /v1/metrics[?step=<minutes>][&apps=0]` (every role, like `status`): the host's and each app's arrays, averaged to one point per `step` minutes, `null` for gaps.
- Off with `metrics = false`, and always off with `ui = false`.

### 🔌 API added for v1
- `POST /v1/apps/{app}/redeploy`: run the running version's definition again, pulling its image tag afresh (a server-built or uploaded image is reused as is). Same permission and audit as a deploy.
- `GET /v1/apps/{app}/logs?format=ndjson`: one `{ts, stream, line}` object per line with Docker's timestamp and `stdout`/`stderr`; the plain-text form for the CLI is unchanged.
- The deploy history (`GET /v1/apps/{app}/deploys`) gains `created_by`, `live_since`, `error` and, for failed deploys, `last_logs`.

### 💸 Cost
- **Code, gzipped: at most 190 KB** in all (JS, CSS, HTML), checked by the UI build (175 KB until the account page of ADR 0040, a 2.5 KB chunk that loads only when opened; 180 KB until stacks, the full-screen logs and the sign-in providers' logos brought it to 180.1 KB; the email pages of ADR 0042 are a 2 KB chunk that loads only from an emailed link; 185 KB until the clean-up of ADR 0047, 2.2 KB in the Server screen's chunk). ADR 0024 hoped for "low hundreds of kilobytes" in total; with React, accessible primitives and a motion library the measured v1 is **153 KB** of code: about 106 KB loads for the Apps list, and the app page (history, logs, sheets) loads on first visit as a separate 44 KB chunk. The two self-hosted fonts add about 60 KB and are cached. The budget was raised from an initial 150 KB target on purpose: accessibility out of the box was preferred over a smaller custom toolkit.
- **Server side:** the files live in the binary (about 0.6 MB raw including the precompressed copies) and are served from memory with no per-request work beyond a lookup. No background work is added; idle RAM is unchanged.

## Consequences
- ➕ A phone is enough to see what broke, read logs, roll back, restart, redeploy and destroy.
- ➕ Accessibility (focus management, keyboard, screen reader roles) comes from mature primitives instead of hand-rolled widgets.
- ➖ A Node toolchain for the UI and a committed build output to keep in sync (CI checks it).
- ➖ React and motion make the bundle bigger than a hand-written page would be; the budget is watched by the build.
- ➖ The cookie session, the Origin check and static serving are security surface; each has tests (`crates/crabployd/tests/dashboard.rs`, `scripts/dashboard-e2e.sh`).

## Alternatives considered
- **Stay at four screens**: rejected for the phone-only use case.
- **Preact or vanilla TS** for a much smaller bundle: rejected by the maintainer in favour of React's accessible components.
- **Parsing app logs into fix-it actions**: rejected (see Honest failure messages).
- **Allowing `'unsafe-inline'` styles** for the sheet library: rejected; its fixed stylesheet is allowed by hash instead.
