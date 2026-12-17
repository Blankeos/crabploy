# 🧭 API readiness for a UI

Companion to [ADR 0024](../adr/0024-optional-web-dashboard-static-spa.md), which caps the UI at four screens (apps list, app page, previews, admin) and keeps everything else CLI-only. This note lists what that thin dashboard would need from the daemon API that is missing or awkward today. **Nothing here is implemented**, and none of it is part of milestone 1.

Read against: `crates/crabployd/src/api.rs` (routes), `routes.rs` (handlers) and `crates/crabploy-types` as of 2026-12-17. Routes today, all under `/v1/`, authenticated with `Authorization: Bearer`:

| Route | What it does |
|---|---|
| `GET /health` | liveness and version |
| `GET /status` | every app with health, image, domain, `since` (multi-service apps carry `group` and `service`) |
| `GET /apps/{app}/deploys` | deploy history (`deploy_id`, `image`, `status`, `created_at`) |
| `POST /apps/{app}/deploys` | deploy, streams NDJSON progress and a result line |
| `POST /apps/{app}/rollback` | rollback, streams NDJSON |
| `GET /apps/{app}/logs?lines=&follow=` | logs as a plain-text stream (lines capped at 10 000) |
| `DELETE /apps/{app}` | destroy |

Errors already have one stable shape: `{ "error": { code, message, hint?, last_logs? } }`. That works as is for a UI.

## ✅ Already fine for a UI
- One call lists every app with status and health (`GET /status`), so the main screen needs one request.
- Streaming deploy and rollback output is newline-delimited JSON, which a browser can read with `fetch` and a stream reader.
- The error shape is stable and carries a `hint`.

## 🔧 Gaps, in priority order

| # | Gap | Why a UI needs it | Recommended change |
|---|---|---|---|
| 1 | **No browser auth path.** Only the `Authorization` header is read. | A cookie session is the chosen browser model (ADR 0024). | `POST /v1/session` (password in, sets the cookie), `DELETE /v1/session` (logout) and `GET /v1/me` (user, role) so the UI can hide admin screens. The cookie carries the same session token kind as the CLI. Add an `Origin` check on state-changing requests. |
| 2 | **No static serving.** Unknown paths return the API's not-found error. | The SPA must be served from the API host. | On the API host, serve `index.html` and hashed assets for non-`/v1/` paths with SPA fallback, `no-cache` on the index, immutable caching on hashed assets, precompressed files as stored, and a CSP header. A `ui` config switch to turn it off. |
| 3 | **Logs are plain text with no metadata.** | A log view needs timestamps and stdout/stderr, and a multi-service app needs per-service logs. Today it follows only the live container of the one service the app name refers to. | Offer an NDJSON form (`{ts, stream, service, line}`) next to the text form, with a `service` filter for multi-service apps. Keep the 10 000 line cap and add a clean end on client disconnect. |
| 4 | **Deploy history is thin.** Only id, image, status and `created_at`. | A history screen should show who deployed, when it finished and why a deploy failed. | Add `finished_at`, `actor` (from the audit log once slice 2 lands) and a short `error` for failed deploys. No pagination is needed while history is pruned to a handful of entries per app. If the cap grows, add `limit` and a `before` cursor. |
| 5 | **No audit log read.** | Admin screen, and the answer to "who changed this". | `GET /v1/audit?limit=&before=` with cursor pagination, admin only, JSON items with `ts`, `actor`, `action`, `target`, `result`. |
| 6 | ✅ **Accounts, sessions and API keys have JSON admin endpoints (built).** See the table below. | Admin screens. | Nothing left to build for the admin screen's actions. A new key's secret is returned once, at creation or roll, and never again. List responses carry labels, role, created, last used and expiry only. |
| 7 | **Previews are not listed with their expiry.** | The previews screen needs to show what will expire and when. | In `GET /status` (or a filtered `?kind=preview`), add `label` and `expires_at` for previews once slice 3 lands. |
| 8 | **Status probes health on every call.** Each call fans out one probe per app with a 2 s timeout. | A dashboard polls. At a personal scale this is fine, but every open tab multiplies the probes. | Cache the last health result for a few seconds in the daemon, and let the UI poll gently (an interval of 10 s or more). Consider a streamed status later only if polling proves too costly. |
| 9 | **Streaming from the browser.** `EventSource` cannot send an `Authorization` header, and a streamed `fetch` is awkward to reconnect. | Live logs and deploy progress. | With the cookie session, `EventSource` and same-origin `fetch` both work. Prefer SSE framing as an alternative to NDJSON for logs only if the UI needs automatic reconnect. |
| 10 | **Version skew.** The daemon and a UI build can differ. | Avoid confusing failures after upgrades. | Use the version already in `GET /health`. The UI shows a banner when its own version and the daemon's major version differ. Document that API changes inside `/v1/` stay additive. |
| 11 | **No CORS and none wanted.** | The UI is same-origin. | Keep it that way: send no CORS headers, and reject state-changing requests whose `Origin` does not match the API host. |

## 🔑 The admin screen's actions, and the endpoints behind them (built)

| Action in the UI | Endpoint | Who |
|---|---|---|
| See sessions (mine, or anyone's) | `GET /v1/sessions[?user=NAME][&all=1]` | member: own only; admin: any |
| End one session | `DELETE /v1/sessions/{id}` | member: own; admin: any |
| Sign a user out everywhere | `DELETE /v1/users/{name}/sessions[?keep_current=1]` | member: self; admin: any |
| List, add, remove accounts; reset a password | `GET/POST /v1/users`, `DELETE /v1/users/{name}[?revoke_keys=1]`, `PUT /v1/users/{name}/password` | admin (own password: member) |
| List keys | `GET /v1/keys[?all=1]` | admin |
| Create a key (secret shown once) | `POST /v1/keys` | admin |
| Roll a key (new secret shown once; optional grace for the old one) | `POST /v1/keys/{id}/roll` with `{grace_secs?, expires_in_days?}` | admin |
| Revoke a key, or all of a user's or a label's keys | `DELETE /v1/keys/{id}`, `POST /v1/keys/revoke` with `{user?, label?}` | admin |
| Read the audit log | `GET /v1/audit` | admin |

Every list is secret-free: a session or key secret appears only in the answer to the request that created it. The UI must show a new secret once, in a copy box, and never store it.

## 🙅 Deliberately not needed
- Creating or deploying an app from the UI. A deploy needs the app config and an image, which belong to the CLI and CI. The UI shows, rolls back, reads logs and administers access.
- WebSockets. Plain streamed responses cover logs and progress.
- A metrics API. Monitoring stays as in ADR 0014.

## 📏 Rough size of the work
Items 1, 2 and 11 are the security-relevant core and are the first things to build, with tests (cookie flags, `Origin` rejection, SPA fallback, CSP header). Items 3 to 7 are small additive changes. Items 8 to 10 are hygiene. None of it changes the current CLI behaviour.
