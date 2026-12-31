# 🎮 A game server on Crabploy: noray-go

[noray-go](https://github.com/Blankeos/noray-go) is a connection orchestrator and relay for online multiplayer games (a Go port of Noray). Players connect over TCP (8890), a UDP registrar listens on 8809, and every relayed connection gets its own UDP port from a range.

```sh
crabploy deploy --tag v1
crabploy status        # noray  healthy  -  ghcr.io/blankeos/noray-go:v1
                       #   ports 8890, 8809/udp, 49152-49351/udp
```

The image comes from a registry, like any app: build it from the noray-go repository (`docker build`, push to GHCR or Docker Hub) and put its name in `image`.

## What to know
- **Open the ports in your cloud firewall** (TCP 8890, UDP 8809, UDP 49152-49351). Crabploy does not touch the firewall.
- **Keep the relay range small.** The default range of noray-go is 2049 UDP ports. Docker starts one helper process per published port: on the test machine a container with 2049 UDP ports took about 23 s to start and 29 s to stop, against 1.4 s and 0.6 s for 201 ports. This example uses 200 and sets `NORAY_UDP_RELAY_PORTS` to match. Each relayed connection uses one port, so 200 is 200 relayed connections at the same time. With `network = "host"` in the file there are no helpers at all: read [what that means](https://crabploy.carloantonioct.workers.dev/game-servers#-host-networking) first.
- **An update is not zero-downtime.** The old version stops, the new one starts: about 1 s for this service on the test machine. A version that fails its check is removed and the old one starts again.
- The metrics port (8891) is not published. Other apps on the server reach it at `noray:8891`.
