# 🛠️ Milestone 1: task breakdown

Companion to [`milestone-1.md`](milestone-1.md). Ordered. Each task is small and has a **done check** you can run or see. Do them top to bottom; a slice is only "done" when its real-VPS test passes.

**Legend:** 🧑 = needs the owner (a VPS, a DNS name, or a decision) · 🦀 = pure code

## 🧱 Foundation

| # | Task | Done when |
|---|---|---|
| **F1** | 🦀 **Proxy spike** (ADR 0012). Throwaway prototype in `spike/proxy/`, not the main crate. Prove: (1) real Let's Encrypt cert (staging first) issued and renewed without restart, (2) two hosts on one port reach two backends, unknown host gets a clean error, (3) health-checked swap with drain and a `curl` loop showing **zero failed requests**, (4) a failing target is never swapped in, (5) a rough idle RAM reading. Time-box: about two focused days. | The 5 proofs are observed and the result is written into ADR 0012. ✅ **Done 2026-12-17 against Pebble** (own proxy confirmed; see ADR 0012 "Spike result"). 🧑 **Still open:** one real Let's Encrypt *staging* order on a public host + DNS name to close proof 1. |
| **F2** | 🦀 **Cargo workspace skeleton.** Crates: `crabploy` (client CLI binary), `crabployd` (daemon + proxy binary), `crabploy-proxy` (used by the daemon), `crabploy-types` (API types shared by both). The client crate must not depend on Docker, proxy, ACME or store crates; the daemon must not depend on keychain or prompt crates. Release profile tuned for size. CI: fmt, clippy, test. | ✅ **Done 2026-12-18** (CI workflow added; first CI run to be checked). `cargo test` is green locally and in CI; `crabploy --version` and `crabployd --version` work; a dependency check shows the two binaries don't carry each other's code. (Pushing a CI workflow file may need the `workflow` scope on Blankeos's token.) |
| **F3** | 🦀 **Verify the outside facts** the spec leans on, and write them in `docs/spec/verified.md`: varlock's `.env.schema` syntax; current Let's Encrypt rate limits; the Docker API crate, the ACME crate and the keychain crate (maintained, license, size, async or not). | Each fact has a source link and a date. Spec items marked 🟡/unverified are updated. ✅ **Done 2026-12-18** in `docs/spec/verified.md` (keychain crate deliberately deferred to slice 2). |

## 1️⃣ Slice 1: the engine

| # | Task | Done when |
|---|---|---|
| **S1.1** | 🦀 **Store.** Embedded SQLite with migrations: apps, deploys (last 5 kept), env, routes. | Unit tests: create, read, prune to 5, migrate from empty. ✅ **Done 2026-12-18** (`crates/crabployd/src/store.rs`, 10 tests). Deviation: no separate `routes` table; the live route is derived from the live deploy. |
| **S1.2** | 🦀 **Docker client.** Ensure network `crabploy`; pull; create/start/stop/remove; inspect container IP; stream logs; labels (`crabploy.app`, `crabploy.deploy`, `crabploy.kind`). | Integration test against local Docker starts, inspects, logs and removes a container. ✅ **Done 2026-12-18** (`docker.rs`; integration test against real Docker; raw hyper client, no Docker crate). |
| **S1.3** | 🦀 **Daemon skeleton.** Load `server.toml`, one listener, `GET /v1/health`, bearer-token middleware with the hashed bootstrap key, the JSON error shape. | Calls with a good token succeed; a bad or missing one returns `401` in the agreed shape. ✅ **Done 2026-12-18** (`config.rs`, `auth.rs`, `api.rs`; `crabployd init` and `run`). |
| **S1.4** | 🦀 **Proxy core.** Host routing, forwarding correctness (`X-Forwarded-*`, hop-by-hop headers, body streaming, no unrequested compression), WebSockets/SSE, client cancel. | Our own Rust tests for the ADR 0021 🟢 rows *Host routing, Forwarding, Client cancels, WebSockets/SSE* pass. ✅ **Done** (proxy crate; rows mapped to tests in ADR 0021 'Conformance sweep'). |
| **S1.5** | 🦀 **TLS and ACME.** Certs on disk, HTTP to HTTPS redirect, issue **only for hosts we serve**, renewal without restart, safe SNI handling. | Rows *TLS: certs / redirects / Let's Encrypt* of ADR 0021 pass; a staging cert is issued for a real host. ✅ **Done against Pebble 2026-12-18** (certificates saved to disk and reused after `kill -9`; HTTP to HTTPS redirect; no certificate for unknown names). 🟡 A real Let's Encrypt order is still P1. |
| **S1.6** | 🦀 **Deploy engine.** Pull, start new, health check (2 consecutive 2xx, 60 s timeout), atomic swap, drain (30 s), stop old; one deploy per app at a time; streamed events. | Local test: curl loop during a deploy shows **0 failures**; a broken image is rejected and the old version keeps serving; rows *Zero-downtime swap, Draining, Health checks* pass. ✅ **Done 2026-12-18** (`engine.rs`). 0 failed requests in a curl loop across a deploy and a rejected deploy, with real containers and a local registry, run in Linux (`scripts/test-in-linux.sh`) and on GitHub's Linux CI. |
| **S1.7** | 🦀 **Rollback.** Re-run the deploy flow with an older deploy record (image, config, stored env). | Rollback to the previous version has 0 failed curl requests. ✅ **Done 2026-12-18** (rollback re-runs the same flow; 0 failed requests; the old env comes back with it). |
| **S1.8** | 🦀 **`status`, `logs`, `destroy`** (+ `protected`). | Protected app refuses destroy without `--force-protected`; `status --json` matches the spec. ✅ **Done 2026-12-18** (`status`, `logs`, `destroy`; protected apps refuse without `--force-protected`). |
| **S1.9** | 🦀 **Restart safety.** Routes restored on start; leftover containers from an interrupted deploy removed (by label); deploy marked `interrupted`. | `kill -9` the daemon mid-deploy and mid-traffic: after restart, old version still serves and nothing is orphaned. ✅ **Done 2026-12-18** with a real `kill -9` of `crabployd` mid-deploy: old version serves again, the half-deployed container is removed, the deploy is marked `interrupted`. |
| **S1.10** | 🦀 **CLI.** Client config and contexts, `login <url> --token` (slice 1), `context ls/use`, global flags, exit codes 0 to 5, JSON event stream, commands `deploy status rollback logs destroy`. | Golden-file tests of `--json` output for success and for each failure in the spec's table. ✅ **Done 2026-12-18** (golden `--json` tests for success and each failure; exit codes 0 to 5; real-binary end-to-end test). |
| **S1.11** | 🦀 **Env forwarding** (spec Choice 2, needs F3). `deploy` sends the chosen names from its environment. | `varlock run -- crabploy deploy` delivers the right variables to the container and nothing else. ✅ **Done 2026-12-18** (names from `crabploy.toml` `env` and a schema file; only those variables are sent; `varlock` itself was not installed here, so the test provides the variables the way `varlock run` would). |
| **S1.12** | 🧑 **Server installer** `install-server.sh` (spec "Installers"). Does the 8 steps in order: OS and root check, Docker, ports 80/443, DNS warning, checksum-verified download of `crabployd`, user/dirs/network/`server.toml`/systemd (+ `ufw` only if active), start and wait for health and the API cert, print the laptop line. Flags: `--host --email --version --install-docker`. | On a **fresh VPS** one pasted command leaves a running daemon with a valid cert and prints the client line. Each failure (no Docker, port busy, unsupported OS) prints a clear next step. Needs a public VPS and a DNS name. ✅ **Done on a fresh Debian 12 arm64 VM with systemd (OrbStack) 2026-12-18**: one command installed Docker (`--install-docker`), the daemon and the unit, deployed a real public image, survived restart and `kill -9`. 🟡 Not yet on a public VPS with real DNS and a real Let's Encrypt certificate, and not on amd64. |
| **S1.13** | 🧑 **Installer lifecycle.** Idempotent re-run (= upgrade; `--host` optional the second time; data kept), `uninstall` (keeps data), `--purge` (with confirmation), setup code/bootstrap key printed only when needed. | Re-run on a running server is a clean upgrade; uninstall then install restores service with data intact; `--purge` leaves nothing behind. ✅ **Done on the same VM**: re-run (upgrade no-op), `uninstall` keeps data and containers, reinstall restores the service with the same key, `--new-key`, `uninstall --purge --yes` removes everything. |
| **S1.14** | 🦀 **Client installer** `install-client.sh`: installs `crabploy` to `~/.local/bin` (macOS and Linux, no sudo), checksum-verified, `PATH` hint, optional `--server`/`--token` to log in, `uninstall`. | On a clean laptop one paste gives a working `crabploy` and (with the server line) a saved context. ✅ **Done 2026-12-18** on macOS arm64 (install, upgrade no-op, checksum mismatch refuses, `--code` says it is not available, uninstall) and on the Linux VM. Not tested on Intel macOS. |
| **S1.15** | 🦀 **Conformance sweep.** Every 🟢 row in ADR 0021 maps to a passing test; adapted material is credited in `THIRD_PARTY_NOTICES.md`. | The checklist table has a test name next to each 🟢 row. ✅ **Done 2026-12-18** (ADR 0021 now lists a test for every 🟢 row). |
| **S1.16** | 🧑 **Slice 1 real-VPS test.** Spec "done test" items 1 to 3. | All pass on a real VPS. Slice 1 is now a usable deploy tool. 🎉 |
| **S1.17** | 🧑 **"First 5 minutes" rehearsal.** Fresh VPS to first deployed app from a clean laptop, following the spec's table, timed. | It works as written in about 5 minutes; anything that needed a second step is fixed in the installer, not the docs. |

## 2️⃣ Slice 2: login and API keys

| # | Task | Done when |
|---|---|---|
| **S2.1** | 🦀 **Users.** Table, Argon2id hashing, per-account and per-IP rate limiting. | Tests: right/wrong password, lockout window. |
| **S2.2** | 🦀 **Tokens and roles.** Hash-only storage, session tokens (30 d sliding), revoke, role check (admin, member) in the middleware. | A member gets `403` on user/key/destroy; a revoked token fails on its next call. |
| **S2.3** | 🦀 **`login`, `logout`, `whoami`** and client token storage (keychain, else `0600` file; says which). | Login from a second machine, then `status` works. |
| **S2.4** | 🦀 **First admin and user/key commands.** One-time setup code printed by the installer and spent by the first `login --code`; `user add/ls/rm/passwd` and `key add/ls/revoke` through the API; root-only `admin.sock` for recovery (`crabployd reset-admin`); retire the bootstrap key once an admin exists. | A new server gets its first admin from the pasted client line alone; the bootstrap key then stops working; a lost admin password is recoverable on the server. |
| **S2.5** | 🦀 **Audit log.** Every write recorded (who, what, when, result); `audit` command. | Deploy, key creation and a failed login all show up. |
| **S2.6** | 🧑 **Slice 2 real-VPS test.** Spec "done test" item 4. | Passes from a different machine with a CI-style API key. |

## 3️⃣ Slice 3: previews

| # | Task | Done when |
|---|---|---|
| **S3.1** | 🦀 **Preview model.** Label rule, `preview` kind, expiry column, host `<label>.<domain>`, never protected. | Unit tests; production apps can't carry an expiry. |
| **S3.2** | 🦀 **`deploy --preview <label> [--ttl]`**; redeploying the label resets the expiry. | A second push moves the expiry forward. |
| **S3.3** | 🦀 **Expiry scheduler.** Sleep until the earliest expiry, re-arm on change; deletes container, route, records. | With a 2-minute test expiry the preview disappears on its own; no polling loop. |
| **S3.4** | 🦀 **`cleanup` and `--dry-run`** through the **same code path** as the timer. | Dry-run output equals what the timer then deletes. |
| **S3.5** | 🦀 **Preview TLS.** Cert per preview host; check real Let's Encrypt limits (from F3) and document the behavior when blocked. | A preview gets HTTPS; the blocked case gives a clear error. |
| **S3.6** | 🧑 **Slice 3 real-VPS test.** Spec "done test" item 5. | Passes on the real VPS. |

## 🏁 Finish

| # | Task | Done when |
|---|---|---|
| **Z1** | 🧑 **Footprint measurement** (ADR 0020). Take **one idle reading from the current Haloy install**, then measure ours the same way (daemon + proxy, ~10 min idle, one small app; proxy separately). | Numbers in `docs/spec/footprint.md`; bar met or the gap is explained. 🟡 Ours: **about 3.9 MB RSS** for the daemon (with proxy) idle with one deployed app, Debian 12 arm64, release build, right after the deploy; a 10-minute reading is in `docs/spec/footprint.md`. Still needed: one idle reading of the current Haloy install. |
| **Z2** | 🧑 **Release builds and hosting.** Static Linux (musl, amd64 and arm64) and macOS binaries, a checksums file, and the two installer scripts published as release assets. | Both one-liners work on clean machines. **Needs the repo public or another URL** (no domain chosen yet); the placeholder install lines in the docs PR #1 then get the real URLs. 🟡 `scripts/release-build.sh` builds static Linux binaries for this machine's Docker architecture plus the macOS client, `checksums.txt`, and copies the installers into `dist/`. Still open: a CI matrix for amd64 and Intel macOS, publishing, and the decision between a public repo and a domain for the installer URLs. |
| **Z3** | 🦀 **Docs.** Replace the "Planned" markers in the gittydocs site (PR #1) with real commands; remove the placeholder install lines. | Every command shown in the docs runs. |
| **P1** | 🧑 **Real Let's Encrypt staging order** (closes ADR 0012 proof 1). Issue and renew a cert on a public host with a DNS name; restart the daemon and check it reuses the saved ACME account; note behavior under rate limits. | Cert issued by Let's Encrypt staging, served, renewed; restart reuses the account. **Needs a cheap VPS and a DNS name.** If it fails, we fix our proxy. ⏳ Waiting for a public VPS and a DNS name. |
| **P2** | 🦀 **HTTP/2.** The spike is HTTP/1.1 only. Add h2 for clients (ALPN) and proxy to backends as needed. | Browser/`curl --http2` works through the proxy; the 0021 forwarding tests pass on both versions. ⏳ Not started: the proxy is HTTP/1.1 only. |
| **P3** | 🦀 **TLS during a swap, under load.** Repeat the zero-downtime swap test over HTTPS. | 0 failed requests in a `curl` loop over TLS across a swap and a drain. ✅ **Done 2026-12-18** in the proxy (`swap_over_https_under_load_has_zero_failures`: full TLS handshakes in a loop across a swap and the old backend being killed). Not repeated through the whole daemon with Pebble. |
| **P4** | 🦀 **Swap with real Docker containers** (with S1.6). The spike swapped local test backends only. | Same zero-failure result with real containers, including a deliberately broken new image. ✅ **Done 2026-12-18**: the engine tests deploy real Docker containers (HTTP/1.1, plain HTTP), including a broken image. |

## 🚀 Priority track: real apps (set 2026-12-18)
Order: (1) slice 1 engine end to end, (2) `crabploy.toml` expressive enough for real apps (a database next to an app, volumes, env, internal networking), (3) login/API keys and previews. A Haloy importer is not planned ([ADR 0022](../adr/0022-native-templates-no-haloy-importer.md)); templates are native.

| # | Task | Status |
|---|---|---|
| **T1** | Internal apps, `tcp` health, `command`/`entrypoint`, named volumes, `recreate` for anything with a volume, `${VAR}` interpolation, `[env]` table, `deploy --dry-run` | ✅ **Done 2026-12-18**, tested with real Docker and a real Postgres |
| **T2** | Native `crabploy.toml` for ledger (app + Postgres) and a minimal example | ✅ Written (`examples/`), dry-run checked. 🟡 Not deployed: needs the image in a registry and a real server |
| **T3** | **Multi-service apps** (G1), per-app network with service-name DNS (G2), `depends_on` ordering (G11) | ⏳ Next. Design: one Docker network per app, service names as aliases, the deploy record holds every service's spec, status/rollback/destroy act on the whole app |
| **T4** | Files shipped with the app (G4) and input/secret generators (G6) | ⏳ After T3 |
| **T5** | Several routes per service and path routing (G8, G9) | ⏳ After T4 |
| **T6** | Converter outputs (adminer, directus, nginx, plausible, rybbit) as the first multi-service test targets | ⏳ With T3 |
| **T8** | Generated domains: `domain = "auto"` gives `<app>.<ip-with-dashes>.sslip.io`, `--host auto` for the API, `public_ip` detection ([ADR 0023](../adr/0023-generated-domains-wildcard-dns.md)) | ✅ **Done 2026-12-18** for HTTP routing: tested with real containers and on a systemd VM. 🟡 HTTPS on these names is not verified: see N9 |
| **T7** | Deploy ledger on a real server | 🧑 Needs a VPS, two DNS names, a registry login and the release assets: see [`../guides/deploy-ledger.md`](../guides/deploy-ledger.md) |

## 🔎 Tasks found while building (not in the original plan)
| # | Task | Why |
|---|---|---|
| **N1** | 🦀 **Refresh a container's address if Docker gives it a new one** (after a crash restart by `unless-stopped`). Today the route keeps the address from deploy time; it only refreshes when the daemon starts. | A crashed app that Docker restarts could come back on a new IP and stay unreachable until a daemon restart. The status test saw the same IP after a manual stop/start, but that is not guaranteed. |
| **N2** | 🦀 **Keychain storage for the client token** (slice 2, ADR 0010). Slice 1 keeps it in `tokens.toml` with 0600. | Planned, now explicit. |
| **N3** | 🦀 **`--code` login** in the client installer and CLI (slice 2). | Planned. The installer says it is not available yet. |
| **N4** | 🦀 **Reject a bad ACME contact email early.** With a made-up address (`ci@example.com`) Let's Encrypt refuses the account and the daemon only logs "issuing failed" every 15 minutes. | Seen on the Debian VM. The installer should check the address shape, and the daemon should retry without a contact or say what to fix in `status`. |
| **N5** | 🧑 **Run the server installer on amd64** and on Ubuntu. Only Debian 12 arm64 has been tested. | The release build only produced arm64 here. |
| **N6** | 🧑 **Pick a license** for the repo. Cargo manifests have no `license` yet because none was chosen. | Needed before making the repo public. |
| **N7** | 🦀 **`crabploy` shows cert status in `status`** (issued, pending, failing and why). | With TLS on, "why is my site not on HTTPS yet" is the most likely first question. |
| **N9** | 🧑 **Real Let's Encrypt certificate for a generated name.** On a public VPS: install with `--host auto`, deploy an app with `domain = "auto"`, and check that `https://deploy.<ip>.sslip.io` and the app's name get valid certificates. Also read sslip.io's own page (the fetch only returned a redirect) and check Let's Encrypt IP-address certificates as an alternative. | ADR 0023: nothing about real issuance for these names is verified yet, and they share one rate limit with all of the provider's users. This is the quickest test on a bare VPS with no domain. |
| **N8** | 🦀 **CI: also run the Pebble and installer tests.** CI already runs the Docker tests on GitHub's Linux; the Pebble test needs the `ghcr.io/letsencrypt/pebble` image and port 5002. | Keep the TLS path from rotting. |

## 🧑 What is needed from the owner, and when
- **Before P1 (closes F1 proof 1):** a public machine (a cheap VPS is fine) and a DNS name pointing to it.
- **Before S1.16 / S1.17:** the VPS to install on and the API hostname (the installers and the whole flow already work on a Debian VM here; what is missing is a public machine with real DNS and a real certificate).
- **Before Z1:** one idle RAM reading from the current Haloy install.
- **Two small choices** (spec, Choice 1 and 2). Defaults are recommended; the build starts with F1 to F3, which don't depend on them.
