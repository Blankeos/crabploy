# 0012. Proxy

- Status: 🟡 Proposed (only matters if 0009 is A or C)
- Date: 2026-12-17

## Context
The proxy does HTTPS, host routing and zero-downtime switching. Haloy ships its own Go proxy (`haloy-proxy`, verified). kamal-proxy is Go, with Let's Encrypt TLS, host-based routing and `GET /up` health checks (from its docs).

## Options
| | Written in | Notes |
|---|---|---|
| kamal-proxy | Go | Proven, small, simple RPC. License not yet checked. |
| Caddy | Go | Great TLS, bigger, runs its own config model. |
| Traefik | Go | Heavy for this job. |
| Pingora | Rust | Rust-native, but you build routing, TLS issuing and zero-downtime logic yourself. |

## Recommendation
**kamal-proxy to start**, behind a small Crabploy-owned interface so it can be swapped later. Check its license before relying on it.

## Consequences
- ➕ Fast to a working deploy with real zero-downtime.
- ➖ A Go binary in a Rust project.
- ➖ If 0009 is B, this ADR is moot (Haloy's proxy stays).

## Alternatives considered
See table.
