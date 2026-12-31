# 0027. Published TCP and UDP ports (game servers and other non-HTTP services)

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
Crabploy's proxy routes HTTP and HTTPS by hostname. A game server, a relay (STUN, TURN, a NAT punch-through relay such as noray), MQTT, SMTP or a database that outside clients connect to speaks TCP or UDP on a port of its own, and no hostname is involved. The first test case is `noray-go`: one TCP port (8890), one UDP registrar port (8809) and a UDP range for relays (49152-51200).

The same request was made to Haloy (issue 24, closed, implemented in pull request 25 by the same author). Its design is a `ports` list with Docker's `-p` syntax, explicit host ports, a reserved list, a conflict check between targets, and a stop-then-start deploy (`replace`) because one host port has one owner. This ADR keeps the shape of that design and records where Crabploy differs.

## Decision
**Schema.** A service gets an optional `ports` list in `crabploy.toml`:

```toml
name = "noray"
image = "ghcr.io/blankeos/noray-go"
port = 8890
ports = ["8890", "8809/udp", "49152-51200/udp"]
```

Each entry is `[IP:]HOST[-END][:CONTAINER[-END]][/tcp|udp]`. TCP is the default. A bare number uses the same port on both sides. Ranges on both sides must have the same length. An optional IPv4 address limits the listener to one address of the server (`127.0.0.1:8891:8891`). `${VAR}` works in entries like everywhere else in the file. A host port is always explicit (no random port).

**Rules.**
- Host TCP ports 80 and 443 are never allowed, nor are the daemon's configured listeners (proxy and API ports).
- Two entries of one service cannot want the same host port. Two services on one server cannot either: the daemon checks the other apps' ports and every running container's published ports before it stops anything, and the refusal names who holds the port (deploy error `start_failed`, exit 4, the running version untouched).
- The service has no web route unless it also sets `domain` or `routes`; the proxy is not in the data path of a published port.

**Health.** Without a web address, `health` defaults to `tcp` (the container's `port` accepts a connection). A new value `health = "running"` is for a service that only speaks UDP: it passes once the container has stayed up for about three seconds.

**Deploy strategy.** A service with `ports` uses `strategy = "recreate"` (the client sets it; the daemon refuses anything else): the old version stops, the new one starts, and a health check decides. This is **not zero-downtime**. The gap is the old container's stop time plus the new one's start and health check. In addition, the old container is not removed when it stops. If the new version cannot be created, cannot start, or never becomes healthy, it is removed and **the old container is started again**, and the error says so. This is also what `crabploy rollback` uses.

**Status.** `crabploy status` and the JSON output list the ports of a service.

**Previews.** A preview deployment of a service runs without its `ports` (the host ports belong to one copy). The client drops them when it builds the preview.

**Firewall.** Crabploy does not open ports in a cloud firewall or `ufw`. Docker publishes ports through its own iptables rules, which bypass `ufw`; use `127.0.0.1:` entries for anything private.

## Consequences
- ➕ A game server or relay deploys with the same file, commands, secrets, backups and history as any app, and keeps Docker's isolation (no `network_mode: host`).
- ➕ A failed update does not leave a game server down: the previous version is started again.
- ➕ Port conflicts are found before anything is stopped, with the holder named.
- ➖ No zero-downtime updates for a published port: players connected during an update are disconnected.
- ➖ A large range (noray-go's 2049 UDP ports) makes Docker start one userland proxy process per port unless the Docker daemon runs with `"userland-proxy": false`. The docs say so.
- ➖ The cloud firewall is the operator's job.
- ➖ UDP and raw TCP traffic is not proxied, rate limited or logged by Crabploy.

## Alternatives considered
- 🅐 **`network_mode: host`** (Haloy's earlier workaround). Simple, but gives up isolation, hides the ports from Crabploy (conflicts show up as bind errors inside the app) and takes the service off the app's private network. Added later as an option, with checks for those conflicts ([ADR 0048](0048-host-networking.md)).
- 🅑 **Proxy TCP and UDP in Crabploy's own proxy.** A real option for TCP with TLS passthrough and SNI routing, much more work for UDP, and the proxy would sit in the data path of latency-sensitive game traffic. Not needed for the use case.
- 🅒 **Start the new version first on other host ports and swap.** Impossible for a fixed public port without a forwarding layer.
- 🅓 **Remove the old container immediately** (what `recreate` does for databases). Simpler, but a bad update would leave the service down. Keeping the stopped container for the duration of the deploy costs nothing and gives a real rollback.
