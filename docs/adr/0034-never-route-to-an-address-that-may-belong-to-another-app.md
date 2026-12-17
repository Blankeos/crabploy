# 0034. Never send a visitor to an address that may belong to another app

- Status: ✅ Accepted
- Date: 2026-12-18
- Follows the address-following change (commit de6436a, "engine: follow containers that come back on a new IP")

## Context
The proxy forwards each host to the IP address of the app's container on a Docker bridge network. When a container stops (a crash, a restart, a host reboot) Docker frees its address, and the next container that joins the network can get it. Until the stopped container is back, the proxy could forward the first app's visitors to that other container: they would see another app's pages, and another app would receive their requests, cookies and form data.

## Decision
**A route whose container is not confirmed running at that address answers 503 "restarting" and is never forwarded.**

- Each route target has a down flag. A down target answers `503` with `Retry-After: 5` and `Cache-Control: no-store`, without opening a connection.
- The daemon follows Docker's container events. When an app's live container dies, is killed, stops or runs out of memory, its routes are marked down at once.
- When the container starts again, the daemon reads its address (it may be new), points the routes there, and lets traffic in only after the app answers its health check at that address and a fresh inspect confirms the same container is running there.
- As a safety net every live app is checked every 15 seconds and whenever the event stream reconnects: a container that is not running has its routes marked down. At daemon start every route starts down and is let in after its health check.
- Deploys are unchanged: a deploy switches traffic to a new target that has already passed its health check, and the old version stays in service until then. A stopped old container after a deploy is not the live one and changes nothing. Raw published ports (game servers) do not go through the proxy and are unaffected.

## Alternatives considered
- **Docker's embedded DNS (container names on the app's network).** The proxy runs on the host, not in a container on the app's network, so it cannot use Docker's DNS.
- **One network per app.** Addresses could then only be reused by the same app's containers, but apps reach each other by name on the shared network (`<name>:<port>` for internal apps), which this would break.
- **Inspect the container before every request.** Exact, but a Docker API call per request is far too slow; events plus the health check give the same guarantee at no cost per request.

## Consequences
- ➕ A visitor never reaches another app because of address reuse; they see a short "restarting" page instead.
- ➕ After a daemon restart, an app that is still booting answers "restarting" rather than a gateway error.
- ➖ The window between Docker stopping a container and the daemon receiving the event (milliseconds) remains; an address is only reused after the stop, by a container that is started after it.
- ➖ After a container comes back there is a short "restarting" period until its health check passes.
