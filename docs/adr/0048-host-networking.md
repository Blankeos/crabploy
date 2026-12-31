# 0048. Host networking for services with very many ports

- Status: ✅ Accepted (2027-01-01)
- Date: 2027-01-01

## Context
Docker starts a `docker-proxy` program for every published port, once for IPv4 and once for IPv6. [ADR 0027](0027-published-ports-for-game-servers.md) noted that a range of 200 ports starts slowly. The memory breakdown of [ADR 0047](0047-clean-up-old-images-and-build-cache.md) then showed the bigger cost: 400 helpers, over 1 GB on a small server, for a relay that does nothing. (In a test, fresh helpers held about 1.3 MB each: 0.5 GB for 200 ports.)

Docker's `"userland-proxy": false` removes them too, but it is a setting of the whole Docker daemon, needs a restart of it, and is not ours to change.

## Decision
**One key per service: `network = "host"`.** Docker then publishes nothing and starts no helpers. Off unless written, and every app without it is unchanged. `"host"` is the only value.

**`publish` stays, and says which ports the app itself opens.** Docker ignores published ports on the host network, so combining them would otherwise be a silent lie. Keeping the list means switching is one line, `crabploy status` still shows the ports, and conflicts can be found. A mapping or an address in an entry is refused, because nothing maps. `port` and the port of every route count as held too.

**Taken ports are found before the old version stops.** The checks of ADR 0027 compare with other apps and containers. For a host-network service Crabploy also tries to open each port, which finds SSH and any other program. Ports of the running version are skipped, then looked at again once it has stopped. If one is taken at that point, the old version starts again. When the running version is on the host network already, this second look is the only one: a taken port may be its own, one that `publish` forgot, and Crabploy cannot tell who holds it.

**Deploys stop, then start** (`recreate`, set by itself; `bluegreen` is refused). A failed version is removed and the old one starts again, as in ADR 0027. Rollback crosses over in both directions.

**The proxy and health checks use `127.0.0.1:<port>`.** Two services behind one domain can now share an address, so the router marks a backend as down by address and port.

**Owner and Admins turn it on** (`HostNetwork` in [ADR 0030](0030-roles-owner-admin-developer.md)'s matrix). When the live version is on the host network, Developers and GitHub pushes deploy the next one. A push that asks for it first is refused, because anyone who can push to a repository is not an Admin of the server.

**Refused:** databases (they would be open to the internet, and backups reach them by private name) and previews (the ports belong to the real app). A preview of such an app runs on a private network.

## Consequences
- ➕ No helpers and no Docker between the players and the app. `ufw` rules apply, which they do not for published ports.
- ➖ No isolation of the network: the app reaches what listens on the server's `localhost`, and other containers. Crabploy's own local API still asks for a key there.
- ➖ A port the app opens but `publish` leaves out is open on the server and unknown to Crabploy.
- ➖ No private names in either direction.
- ➖ Linux lends ports from 32768 to 60999 to outgoing connections, so a relay range in there can lose one for a moment. The docs show how to reserve it. The check waits two seconds before it calls a port taken.

## Alternatives considered
- **`"userland-proxy": false` for the whole server**: changes every container, and restarts Docker.
- **macvlan or ipvlan**: needs addresses most VPS providers do not give.
- **Our own forwarding rules**: a firewall to maintain, for the same result.
- **Making it the default for large ranges**: gives up isolation without being asked. `crabploy deploy` prints a hint instead.
