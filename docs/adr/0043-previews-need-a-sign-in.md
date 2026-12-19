# 0043. Previews need a sign-in by default

- Status: ✅ Accepted and built (2026-12-19).
- Date: 2026-12-19
- Extends [ADR 0012](0012-proxy.md) (the proxy), [ADR 0035](0035-web-dashboard-scope-stack-and-cost.md) (the dashboard's cookie session) and [ADR 0037](0037-push-to-deploy-from-github.md) (a preview for every pull request).

## Context
A preview runs unreleased code, often with test data, at an address anyone can guess (`pr-<n>.<app domain>`) and that GitHub posts on the pull request. Vercel puts previews behind a sign-in by default for the same reason. Teams expect the same here.

Previews live on other hosts than the dashboard (another subdomain, or a generated address on another domain entirely), so the dashboard's session cookie is never sent to them. The dashboard's cookie is also `SameSite=Strict`, so a browser coming from a link on GitHub does not send it on the first request either.

## Decision
1. **The proxy checks every request to a preview host**, and only preview hosts: the hosts of every service whose app is a preview. Production hosts, the dashboard and the API are never checked. The daemon gives the proxy the table of preview hosts when it starts, adds a preview's hosts before its route goes live (so the first request is already checked), and reloads the table when a preview is removed.
2. **A browser signs in with a short hop through the dashboard.**
   - A page load without access (`GET` or `HEAD` asking for HTML) is sent to `https://<dashboard>/preview-access?to=<the preview URL>`.
   - The dashboard accepts only a URL on a preview host it serves. Signed in (any role), it sends the browser straight back to `<preview>/_crabploy/auth?token=…&to=<path>`. The token is an HMAC over the host, an expiry 60 seconds out and a random nonce; it works on that host only, and only once.
   - The proxy trades the token for its own cookie, `__crabploy_preview`: host-only, `HttpOnly`, `Secure` over HTTPS, `SameSite=Lax`, for 12 hours (an HMAC over the host and its expiry, with another label than the token's). Then it sends the browser to the path it asked for.
   - Signed out, the dashboard first loads itself once more (a `meta refresh`): a navigation the dashboard's own page starts is same-site, so the `Strict` session cookie comes along when the browser has one. Still signed out, it shows the dashboard's sign-in, which comes back to the hop afterwards (`/?next=/preview-access?…`; the dashboard follows only that path). That works for email, Google and GitHub sign-in.
3. **Nothing new is stored.** The HMAC key is derived from the server's master key, so tokens and cookies survive a restart and a restore, and need no table. The list of used tokens is kept in memory until they expire.
4. **The app never sees Crabploy's sign-in.** The proxy removes its cookie from the `Cookie` header and removes the bypass header before forwarding. `/_crabploy/auth` is reserved on preview hosts only.
5. **Automation sends a per-app bypass secret** in `x-crabploy-preview-bypass`: CI end-to-end tests, webhooks. `crabploy preview bypass <app>` shows it and makes it on first use; `--roll` replaces it, and the old one stops at once. It is sealed with the master key in the `meta` table (like the backup settings' secret key), so no schema change. Any role that manages previews (`Previews`) can read and roll it, and both are in the activity log. A wrong secret gets `401`, never a redirect.
6. **Anything else without access gets `401`** with a short text (a script, `fetch`, a form post), and a browser that asks for HTML gets the proxy's "Sign-in required" page. Never a redirect loop.
7. **One switch, in server.toml:** `[previews] protect = true` by default; `false` makes previews public again. It is read when the daemon starts, like every server.toml key. There is no per-app override for now: one source of truth. A per-app `public = true` in `crabploy.toml` could come later if teams ask.
8. **It says where people look:** `access` (`sign-in` or `public`) on each preview in `GET /v1/status`, shown by `crabploy ls --previews`, the app's Previews tab and the pull request comment.

## Consequences
- Previews made before this change are behind a sign-in from the first start of the new version. Servers that want them public set `protect = false`.
- A preview's access lasts 12 hours in a browser even if the person's session ends sooner (signing out of the dashboard does not reach other hosts). Rolling the master key ends all of them.
- Webhooks that call a preview (payments, chat bots) need the bypass header, or `protect = false`.
- Each new preview address costs one extra hop per browser; the next 12 hours go straight through.
