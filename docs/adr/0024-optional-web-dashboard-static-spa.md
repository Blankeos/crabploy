# 0024. Optional web dashboard: a static client-side SPA on the existing API

- Status: ✅ Accepted (2026-12-17). The four-screen cap and the stack are superseded by [ADR 0035](0035-web-dashboard-scope-stack-and-cost.md) (2026-12-18); the rest stands.
- Date: 2026-12-17

## Context
Teammates and clients who do not use a terminal need a way to see what is running and to roll back or read logs. [ADR 0017](0017-product-principle.md) rules a UI out of v1 and says that if one comes it stays thin and sits on the same API as the CLI. [ADR 0020](0020-resource-footprint.md) makes idle RAM a first-class goal, so anything that runs all day must be cheap or optional. The daemon already exposes a JSON API under `/v1/` that the CLI uses as an ordinary client.

## Decision

### 🧱 Shape
- 🗂️ The daemon serves **static files only**: one `index.html` plus hashed JS and CSS assets. There is no server-side rendering, no extra process and no Node runtime on the server.
- 🔌 The SPA talks only to the existing JSON API. It can do nothing the CLI cannot do (ADR 0017).
- 📁 The UI lives in its own top-level folder (`ui/`) with its own toolchain. It builds to plain static files that the release pipeline can embed in the `crabployd` binary or ship next to it. The Rust workspace does not depend on the UI toolchain to build or test.
- 🎛️ Serving the UI is optional: a `ui` setting in the daemon config turns it off, and an install without UI files simply serves none. Default for the first UI release: on for the API host only.
- 🚦 It is **out of milestone 1** (ADR 0016, ADR 0017). Nothing in this ADR changes slice 1 to 3.

### 🔐 Where the browser keeps the token
The session token is held in an **`HttpOnly`, `Secure`, `SameSite=Strict` cookie**, not in JavaScript-readable storage.

- It is the **same session token kind** as the CLI's (ADR 0010: one token kind, hashed on the server, expiring, revocable). A browser login is one more way to mint it, labelled as a browser session. The `Authorization: Bearer` path used by the CLI and by CI keys is unchanged.
- **XSS:** a script injected into the page cannot read the token or send it elsewhere. It can still make requests while the page is open, so the page also ships a strict Content-Security-Policy (`default-src 'self'`, no inline scripts, no third-party scripts or fonts) and the build keeps runtime dependencies minimal.
- **CSRF:** `SameSite=Strict` plus a server-side check that state-changing requests carry a JSON content type and an `Origin` matching the API host. The API sends no CORS headers, so cross-origin pages cannot call it from a browser.
- **Cost:** a small daemon addition (login that sets the cookie, logout that clears it, a `GET /v1/me` that returns the current user and role, the cookie accepted as an alternative to the bearer header). A bearer token in `sessionStorage` would need no daemon change but leaves the token readable by any script on the page, which is the weaker choice for a tool that controls servers.
- Failed browser logins share the login rate limiting from ADR 0010.

### 📦 Static serving rules
- The UI is served only on the API hostname (for example the host used by `crabploy login`), never on application domains, and the API stays under `/v1/`. Unknown non-`/v1/` paths on that host fall back to `index.html` so client-side routes work.
- Hashed assets are sent with long-lived immutable caching. `index.html` is sent with `no-cache`.
- Assets are precompressed at build time (gzip and brotli) and sent as-is, so the daemon does no compression work.
- **Memory and CPU budget: static files only.** Embedded assets are expected to stay in the low hundreds of kilobytes. No background work is added to the daemon for the UI.

### 🎯 Scope: a hard limit, not a starting point
The UI is capped at **four screens**:
1. **Apps list:** every app with status, health, domain and running version.
2. **App page:** one app's deploy history with rollback, and its live logs.
3. **Previews:** active previews with their expiry.
4. **Admin:** accounts, login sessions and API keys (admins only), plus the login screen. Its actions map to API endpoints that already exist (no UI is built): list, revoke and sign-out-everywhere for sessions (`GET /v1/sessions`, `DELETE /v1/sessions/{id}`, `DELETE /v1/users/{name}/sessions`); list, create, revoke, roll and bulk revoke for keys (`GET /v1/keys`, `POST /v1/keys`, `DELETE /v1/keys/{id}`, `POST /v1/keys/{id}/roll`, `POST /v1/keys/revoke`); list, add, remove and reset password for accounts (`/v1/users`). A member's own screen shows only their sessions.

This list is a limit. A fifth screen needs a new ADR that supersedes this one.

### 🚫 What the UI will not do
- Create or deploy apps. That needs the app config and an image and stays with the CLI and CI.
- A settings maze, theming systems, per-feature toggles or preferences pages.
- Built-in monitoring dashboards, charts or metrics collectors. Monitoring stays as decided in ADR 0014.
- A template marketplace or template browser.
- Onboarding wizards, guided setup flows or in-app tutorials.
- Team, organisation or billing features, usage analytics and "insights" pages.
- Anything beyond what the CLI does (ADR 0017).

### 📏 Rule: CLI-only stays CLI-only
If a capability does not fit the four screens above, it stays a CLI-only feature. It does not get a new screen, tab, modal or settings page. The UI is allowed to be incomplete; it is not allowed to grow in order to catch up with the CLI.

### 🧰 UI stack
The stack is intentionally left to the maintainer. Selection criteria, in order: small built size and no runtime dependencies beyond the framework; static output with no server runtime; strong CSP compatibility (no inline script, no `eval`); a mature ecosystem for tables, forms and log views; tests that run without a browser farm; and low upgrade churn.

- 🎨 **Design prototype (2026-12-18):** a phone-first clickable prototype and design note are in [`../design/dashboard.md`](../design/dashboard.md). It explores the phone-only use case and goes beyond this ADR's four-screen cap (Env, Activity, a Server screen, restart and redeploy); those extras need a superseding ADR before any of them is built.

## Consequences
- ➕ Teammates and clients get a window into the server without any server-side cost: no extra process, no render work, almost no RAM.
- ➕ The CLI and the UI stay equal clients of one API, so the API has to be good, which also helps agents.
- ➕ The UI can be built, replaced or dropped without touching the Rust code.
- ➖ The daemon gains cookie handling, an Origin check and static file serving, which is new security surface that needs tests.
- ➖ The API needs a few additions before a UI is practical (see [`../spec/ui-api-readiness.md`](../spec/ui-api-readiness.md)).
- ➖ One more build toolchain and release artifact to maintain once the UI is built.

## Alternatives considered
- **Server-rendered UI inside the daemon:** rejected. It spends daemon RAM and CPU and mixes presentation into the Rust code.
- **A separate UI service or container:** rejected. A second process to run, secure and keep in sync.
- **Bearer token in `sessionStorage` or memory:** rejected as the default because any script on the page can read it. It stays a fallback if the cookie approach proves awkward for a deployment shape (for example a reverse proxy in front of the API host).
- **Third-party hosted dashboard:** rejected. Credentials and server control would leave the user's own infrastructure.
- **No UI ever:** not chosen. The door ADR 0017 left open is used, in the thin form above.
