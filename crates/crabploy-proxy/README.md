# 🦀 crabploy-proxy (ADR 0012; started as the F1 spike)

The proxy library used by the daemon: TLS + ACME, host routing, health-checked zero-downtime swap with draining. It began as the F1 spike (answer: yes, our own proxy works) and is now a workspace crate. `examples/demo` is the old spike binary, kept for the Pebble and RAM scripts.

About 1,200 lines of Rust: `hyper` 1 + `hyper-util` (HTTP/1.1 server and client), `tokio-rustls` 0.26 on `rustls` 0.23 (`ring`), `instant-acme` 0.8.6 (ACME, HTTP-01), `x509-parser`, `arc-swap`.

## Run it
```bash
cd crates/crabploy-proxy
cargo test                      # 19 tests: routing, forwarding, swap, drain, broken target, TLS rules
./scripts/prove-acme.sh         # real ACME order + renewal against Pebble (needs docker, curl, python3, openssl)
./scripts/measure-ram.sh 60     # idle RSS of a release build
```

## What each proof rests on
| ADR 0012 proof | Evidence | Where |
|---|---|---|
| 1. TLS issue + renewal | A real ACME conversation (account, order, HTTP-01, finalize) with Pebble, certs served over TLS, renewed twice **without restarting** the process while a request loop ran (0 failures) | `scripts/prove-acme.sh`, `src/acme.rs` |
| 1. never issue / serve for unknown names | Unknown or missing SNI gets no certificate; HTTP-01 answered only for routed hosts; redirect to HTTPS only once a cert exists | `tests/tls.rs` |
| 2. Host routing | Two hosts on one port reach two backends, unknown host is a clean 404, case/port normalized | `tests/behavior.rs` |
| 3. Zero-downtime swap + drain | 16 concurrent workers (2 sending 1.5 s requests) during a swap, then the old backend is killed the instant `swap()` returns: 0 failed requests, in-flight requests finish on the old version | `tests/behavior.rs` |
| 4. Broken target never swapped in | A 503 target and a dead port are both rejected, old version serves with 0 failures throughout, broken target got 0 real requests | `tests/behavior.rs` |
| 5. Idle RAM | See the result in ADR 0012 | `scripts/measure-ram.sh` |

The tests were mutation-checked: removing the health check, removing the drain wait, and removing the "draining target refuses new slots" rule each makes at least one test fail.

## What the spike deliberately does not do
HTTP/2, request-body limits, cancelling requests that outlive the drain timeout (it reports them), persistence of routes across restarts, WebSocket close at drain timeout, wildcard hosts, real Docker, auth. Those are product tasks (S1.x), listed in the ADR 0021 checklist.

## Attribution
Test scenarios were inspired by behaviors named in kamal-proxy's and Haloy's test suites (test names are cited in comments). Nothing was copied, so no entry was needed in `THIRD_PARTY_NOTICES.md`.
