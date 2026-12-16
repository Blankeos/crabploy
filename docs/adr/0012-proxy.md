# 0012. Proxy

- Status: 🟡 Proposed (now required: 0009 is a full Rust replacement, so we need our own proxy path)
- Date: 2026-12-17

## Context
The proxy does HTTPS, host routing and zero-downtime switching. Haloy ships its own Go proxy (`haloy-proxy`, verified). kamal-proxy is Go, with Let's Encrypt TLS, host-based routing and `GET /up` health checks (from its docs).

## Options
| | Written in | Notes |
|---|---|---|
| kamal-proxy | Go | Proven, small, simple RPC. MIT license (verified 2026-12-17). |
| Caddy | Go | Great TLS, bigger, runs its own config model. |
| Traefik | Go | Heavy for this job. |
| Pingora | Rust | Rust-native, but you build routing, TLS issuing and zero-downtime logic yourself. |

## Footprint (0020)
The proxy runs all day, so its RAM counts toward the footprint goal (idle at or below Haloy's). That weighs against heavier options: **Traefik** and a full **Caddy** setup lose points, **kamal-proxy** is small, and **Pingora** can be lean but costs build time. When we measure at milestone time (0016), proxy RAM is measured separately.

## Recommendation
**kamal-proxy to start**, behind a small Crabploy-owned interface so it can be swapped later. License is MIT (verified), so relying on it is fine.

## Consequences
- ➕ Fast to a working deploy with real zero-downtime.
- ➖ A Go binary in a Rust project.
- ➖ Since 0009 is a full replacement, we cannot lean on Haloy's proxy. This choice is on the critical path.

## Alternatives considered
See table.
