# 🎮 Game servers and other published ports

Design record: ADR 0027. User-facing page: `docs-site/docs/game-servers.mdx`. Example: `examples/game-server/`.

Not everything speaks HTTP. A game server, a relay, MQTT or SMTP needs a port of its own on the server. Add `publish` to the service and Crabploy opens them, with the same deploys, history, secrets and backups as any app.

```toml
name  = "noray"
image = "ghcr.io/blankeos/noray-go"
port  = 8890
publish = ["8890", "8809/udp", "49152-49351/udp"]
```

```bash
crabploy deploy --tag v1
crabploy status
# noray  healthy  -  ghcr.io/blankeos/noray-go:v1
#   ports 8890, 8809/udp, 49152-49351/udp
```

## 🔌 Writing a port

| Entry | Means |
| --- | --- |
| `"8890"` | Server port 8890 to container port 8890, TCP. |
| `"8809/udp"` | The same for UDP. |
| `"25565:25566"` | Server port 25565 to container port 25566. |
| `"49152-49351/udp"` | A range, the same numbers on both sides. |
| `"40000-40099:50000-50099/udp"` | A range with different numbers (same length). |
| `"127.0.0.1:8891:8891"` | Only reachable from the server itself. |

Ports are always explicit. `${VAR}` works inside an entry.

## 🧭 What Crabploy checks

- **Port 80 and 443** belong to Crabploy's proxy, so they are refused. So are its other listeners.
- **Conflicts** between two services are found **before anything is stopped**. The error says who holds the port: another app, or any other container on the server. The running version is left alone.
- **Health:** a service with `publish` and no domain is checked with `tcp` on `port`. A service that only speaks UDP sets `health = "running"`: it passes when the container stays up for three seconds.
- **`crabploy status`** lists the ports.

## ♻️ Updates are not zero-downtime

A port has one owner, so the old version stops before the new one starts (`strategy = "recreate"`, set for you). Players connected during the update are disconnected.

- The gap is the stop plus the start. For noray-go with 200 relay ports it was **about one second** in a test.
- If the new version cannot start, or never passes its check, it is removed and **the old version starts again**. The error says so.
- `crabploy rollback` works the same way.

## 🧱 Good to know

- **Open the ports in your cloud firewall.** Crabploy does not.
- **Docker bypasses `ufw`.** A published port is open to the internet even if `ufw` says otherwise. Use `"127.0.0.1:PORT:PORT"` for anything private.
- **Big ranges are slow to start.** Docker runs one helper per published port. A container with 2049 UDP ports took about 23 s to start and 29 s to stop in a test, against 1.4 s and 0.6 s for 201 ports. Keep ranges as small as the game needs, or run Docker with `"userland-proxy": false`.
- **Crabploy does not proxy these ports.** Traffic goes straight to the container: no HTTPS, no logs, no rate limits.
- **Preview deployments** of a service run without its `publish`, because the real service owns them.

## 🎮 Example: noray-go

[noray-go](https://github.com/Blankeos/noray-go) relays UDP traffic for multiplayer games. The file above, a short README and notes on the port range are in [`examples/game-server`](https://github.com/Blankeos/crabploy/tree/main/examples/game-server). Players register over TCP 8890, the UDP registrar answers on 8809, and each relayed connection uses one UDP port of the range.
