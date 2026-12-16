# 0012. Proxy

- Status: ✅ Accepted (Carlo, 2026-12-17: option B, our own Rust proxy; kamal-proxy is the fallback)
- Date: 2026-12-17

## Context
The proxy does HTTPS, host routing and zero-downtime switching. Haloy ships its own Go proxy (`haloy-proxy`, verified). kamal-proxy is Go, with Let's Encrypt TLS, host-based routing and `GET /up` health checks. Since 0009 is a full Rust replacement, we cannot lean on Haloy's proxy, so this choice is on the critical path for slice 1 of 0016.

## Decision
🅑 **Our own proxy, inside the daemon, in Rust.**

- One process: the daemon *is* the proxy. No second binary to ship or keep in RAM (0020).
- Built on the usual Rust building blocks (an HTTP library such as `hyper`, `rustls` for TLS, an ACME client crate for Let's Encrypt). The exact crates are **not chosen yet and not verified**: the spike below picks them.
- Everything proxy-related sits behind **one small Crabploy-owned interface** (route table in, "swap to new target when healthy" out). That keeps a swap to kamal-proxy cheap if we ever need it.

### 🧪 Step zero: a short spike, before we commit
A throwaway prototype in a scratch folder (not the main crate) that must prove, on a real VPS or a realistic local setup:

1. **TLS issuing and renewal.** An ACME crate gets a real Let's Encrypt cert (staging first) for a host, serves it, and renews without restart.
2. **Host routing.** Two hosts on one port reach two different backends; unknown hosts get a clean error.
3. **Zero-downtime swap.** Health-check the new target; once healthy, switch routing; **drain** the old target (in-flight requests finish, new ones go to the new target). A `curl` loop during the swap shows **zero failed requests**.
4. **A broken target is never swapped in.** A failing health check keeps the old target serving.
5. **Idle RAM** of the spike is in the right ballpark for the 0020 target (rough reading only; the real measurement happens at milestone time).

**Fallback trigger:** if after the spike (time-boxed; suggested about two focused days) any of 1, 3 or 4 is not working, or needs a lot of custom code we don't want to own, we use 🅐 **kamal-proxy as a helper process** for slice 1, behind the same interface, and revisit our own proxy later. The result and the decision get written into this ADR.

## 🧪 Spike result (2026-12-17): ✅ continue with our own proxy
Code and evidence: `spike/proxy/` (PR "Crabploy: proxy spike"). Verdict per proof:

| # | Proof | Verdict | Evidence |
|---|---|---|---|
| 1 | TLS issuing + renewal | 🟡 **Proved against Pebble, not against real Let's Encrypt** | Full ACME flow (account, order, HTTP-01, finalize, certificate) and two renewals with hot-swap, no restart, 0 failed requests in a loop; unknown/no SNI gets no cert. **Not proved:** a real Let's Encrypt (staging) order, which needs a public host and DNS name; restart reusing the saved account; behavior when Let's Encrypt rate limits us. |
| 2 | Host routing | ✅ Proved | Local tests. |
| 3 | Zero-downtime swap with drain | ✅ Proved locally | 16 workers under load, old backend killed the moment `swap()` returns, 0 failed requests. **Not proved:** with real Docker containers (S1.6), under TLS, or with HTTP/2 (the spike is HTTP/1.1 only). |
| 4 | Broken target never swapped in | ✅ Proved | 503 target and dead port rejected; old version served with 0 failures. |
| 5 | Idle RAM | ✅ Rough reading is small | **About 7.5 MB RSS** idle (HTTP only, 2 routes) and **about 7.7 MB** with HTTPS + ACME + 2 certs, release build, 1.9 MB binary. Measured on macOS arm64, not Linux; `ps` RSS after 60 s idle. The spike has no Docker client, store, API or auth, so the finished daemon will be larger. No Haloy figure was available to compare; that comparison is task Z1. |

**Decision:** the fallback trigger (proofs 1, 3 or 4 failing, or needing lots of custom code) did **not** fire. Proof 1 stays 🟡 until a real Let's Encrypt staging order passes on a public host (needs Carlo: a VPS and a DNS name). If that fails for a reason we can't fix in a day or two, kamal-proxy remains the fallback for slice 1.

**Crates picked:** `hyper` 1 + `hyper-util` (small, no framework, upgrades supported), `tokio-rustls` on `rustls` 0.23 with `ring`, `instant-acme` 0.8.6 with `ring` + `rcgen` (we answer HTTP-01 ourselves on the port-80 listener we need anyway), `x509-parser` (read notAfter), `arc-swap` (lock-free route and cert tables). `rustls-acme` was considered (TLS-ALPN-01 by default, wraps the accept loop) but we want per-host issuance driven by our route table; not tested. **Doc gap found:** the Context7 docs for `instant-acme` describe a newer API than the published 0.8.6 (`Account::builder(http, provider)` does not exist there); we followed the crate's own source.

## Footprint (0020)
The proxy runs all day, so its RAM counts toward the footprint goal (idle at or below Haloy's). In one process there is no second runtime and no extra binary. Proxy RAM is still measured separately at milestone time (0016).

## Consequences
- ➕ Smallest footprint and one binary. Fits "our own Rust, immediately" (0009).
- ➕ We control the behavior exactly (previews, expiry, labels) with no second tool to configure.
- ➖ We own TLS issuing, routing and the zero-downtime swap. Slice 1 takes longest because of this.
- ➖ Security-sensitive code (TLS, request parsing) is ours to get right. Mitigation: lean on mature crates, and port the conformance behaviors from 0021.
- ↩️ Mitigation for all of the above: the interface plus the kamal-proxy fallback.

## Alternatives considered
| | Written in | Verdict |
|---|---|---|
| 🅑 **Own proxy in Rust** | Rust | ✅ **Chosen** |
| 🅐 kamal-proxy as a helper process | Go (MIT) | 🔁 **Fallback.** Proven and quickest to slice 1, but a second process (more RAM) and not our own Rust. |
| 🅒 Pingora | Rust (Apache-2.0) | ❌ Rejected. A big framework to learn, you still build routing, TLS issuing and the swap yourself, and it likely costs more RAM than a lean hyper-based proxy. (The RAM point is an expectation, not measured.) |
| Caddy | Go (Apache-2.0) | ❌ Great TLS, but heavier and has its own config model. |
| Traefik | Go (MIT) | ❌ Too heavy for this job. |

Licenses checked from GitHub's license API on 2026-12-17.
