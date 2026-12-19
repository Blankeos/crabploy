# ✅ Milestone 1 status

Where each part of milestone 1 stands, and what is left to check on a real server. Written 2026-12-18 against `main`.

**Legend:** ✅ verified (it was run, and how is stated) · 🟡 built, not verified (what is missing is stated) · 🧑 needs a real server or a decision.

## How things were verified

- **Linux with real Docker:** `scripts/test-in-linux.sh` runs the workspace tests inside a Linux container that shares the OrbStack Docker engine and a local image registry. Reproduce: `CRABPLOY_TEST_REAL_IMAGES=1 scripts/test-in-linux.sh --workspace --no-fail-fast`.
- **Last full run:** 190 tests passed, 0 failed, from a clean checkout of `main` on a machine with no other test runs. The same suite showed failures when other test runs shared the Docker engine at the same time (rejected image pulls, containers removed by another daemon's start-up clean-up, which removes every Crabploy container that its own database does not know). Run one test suite at a time. This sharing problem exists only when several daemons run on one Docker engine, which is a test setup, not a server.
- **Debian VM with systemd (OrbStack):** the one-paste server installer, upgrade by re-run, uninstall and purge, a deploy of a public image, restart and `kill -9` (tasks S1.12 and S1.13; `scripts/test-installers.sh`).
- **Not run anywhere:** anything that needs a public host, a real DNS name or a real Let's Encrypt certificate.

## Slice 1: the engine

| Item | Status | How |
|---|---|---|
| Zero-downtime deploy, health check, broken image rejected, old version keeps serving | ✅ | Engine tests: 0 failed requests in a curl loop across a deploy and across a rejected deploy; real containers (`tests/engine.rs`) |
| Rollback | ✅ | Same tests: rollback under a curl loop, 0 failed requests, old env restored |
| `status`, `logs`, `destroy`, protected apps | ✅ | Engine and CLI tests; protected apps refuse without `--force-protected` |
| Restart safety | ✅ | A real `kill -9` of the daemon mid-deploy: old version serves again, half-deployed container removed, deploy marked interrupted |
| Never another app while a container is down | ✅ in Linux Docker | While an app's container is stopped and not back, Docker may give its address to another container. Its routes are marked down on Docker's stop events (and by a check every 15 s), so visitors get `503` "this app is restarting" with `Retry-After`, never a forward; traffic returns after the app answers its health check at its (possibly new) address. ADR 0034. Tests: `tests/wrong_app.rs` (another container takes the address, while the daemon runs and across a daemon restart), the proxy test `a_backend_marked_down_is_never_forwarded_to_even_when_its_address_answers`. 🧑 A real VPS is item 14 of the checklist below |
| Containers that come back on a new IP | ✅ in Linux Docker | Docker can give a restarted container a new IP (crash and restart policy, Docker restart, host reboot). The daemon follows Docker's container-start events (and re-checks every 15 seconds, and when the event stream reconnects), so routes and `status` move to the new address; on start-up it reads every live container's address before serving. Tests: `tests/address_refresh.rs` (a container forced onto a new IP while the daemon runs, and while it is down). 🧑 A real VPS reboot is item 13 of the checklist below |
| Proxy: routing, forwarding, WebSockets, limits, HTTP/2, several routes per host | ✅ | Proxy crate tests, including h2 and path routes |
| TLS and ACME, certificates saved and reused after a crash | ✅ against Pebble (Let's Encrypt's test server) | `tests/tls_pebble.rs` |
| A real Let's Encrypt order | 🧑 | Steps: `docs/spec/real-letsencrypt-order.md` |
| Generated domains (`domain = "auto"`, `--host auto`) over HTTP | ✅ | Real containers and the systemd VM |
| HTTPS on generated domains | 🟡 | Shared rate limit with every user of the provider; unverified (task N9) |
| Multi-service apps, shipped files, generated secrets | ✅ | Real deploys of directus (app, Postgres, Redis) and plausible (app, Postgres, ClickHouse) |
| Whole-app rollback of a multi-service app | 🟡 | No dedicated test |
| Templates deployed and answering HTTP | ✅ adminer (200), nginx (200), directus (302), plausible (302) | `tests/templates_smoke.rs`; every other converted template is not deployed |
| Server and client installers | ✅ on Debian 12 arm64 | 🟡 not on amd64 or Ubuntu (N5); not against a public VPS |
| Upgrades (`crabploy upgrade`, `sudo crabployd upgrade`, `crabploy server upgrade`, the dashboard API) | ✅ in Linux Docker (restart: daemon back in 0.4 s, app unanswered ~0.1 s) | One mechanism (ADR 0036): checksum, backup of store, key, config and binary, deploys paused, binary swap, migration, health check, automatic rollback. A store made by an older build (27eb2d3) is a test fixture. ✅ Real systemd on a real VPS, from the server and from the laptop: item 15 below. 🧑 A published release |
| Idle RAM of daemon plus proxy | ✅ a reading exists | `docs/spec/footprint.md` (Debian VM, release build). 🧑 No Haloy reading yet, so the comparison is not made |

## Slice 2: login and API keys

| Item | Status | How |
|---|---|---|
| Accounts, Argon2id, lockout, first admin from a setup code | ✅ | API tests and the real binaries |
| Session tokens, API keys, roles (admin and member), revoke | ✅ | API tests and real binaries: a member gets 403 on users, keys, audit and destroying real apps; a revoked token fails on its next call; expired and logged-out sessions fail |
| Login from a second machine | ✅ | A second config directory with the real binary, then `status` |
| Audit log | ✅ | No secrets in the log |
| macOS keychain storage of the token | 🟡 | Built, not covered by tests (tests use the file store) |
| Installers printing and using the setup code | 🟡 | Script syntax and the installer test expectations; not re-run on a fresh VM after the last change |

## Slice 3: previews

| Item | Status | How |
|---|---|---|
| `deploy --preview <label> [--ttl]`: separate copy with its own name, host `<label>.<domain>`, volumes and network | ✅ | Real Docker: production untouched, 2 versions served side by side |
| Expiry set by the daemon; a new push moves it | ✅ | Real Docker test; default lifetime 7 days |
| The daemon deletes expired previews by itself | ✅ | The real `crabployd run`, a preview with a 6-second lifetime disappeared on its own (`tests/previews_cli.rs`) |
| `cleanup` and `cleanup --dry-run` use the timer's code | ✅ | A dry run listed exactly what the real run removed; with the clock set far into the future production was still never touched |
| Only previews can expire; a name cannot switch between preview and ordinary app; previews are never protected | ✅ | Unit tests and a 409 test |
| `status` shows the preview and its expiry | ✅ | Through the real CLI |
| Members may destroy previews, never real apps | ✅ for the role check (403 for a real app, allowed through for a preview) | `tests/accounts.rs`. 🟡 A member actually destroying a live preview end to end was not run |
| GitHub Actions workflow (`examples/ci/preview.yml`) | 🟡 | Written, never run on GitHub |
| Preview TLS | 🟡 | Preview hosts are ordinary hosts to the proxy; not tested against real Let's Encrypt. If issuing is blocked, HTTP keeps working (see `docs/guides/previews.md`) |

## Not done

- ⏳ A start-up failure of the rybbit template (task T6 notes).
- 🧑 Haloy idle-RAM reading, to compare with ours.
- 🧑 Decision: a public repository or a domain for the installer URLs (task Z2), and a licence (N6).
- Added after milestone 1: session listing and revocation, key rolling with a grace period, bulk key revoke, a stated and tested no-usable-secret invariant, and a dependency policy (see docs/spec/milestone-1-tasks.md, "Session management, key rolling and supply-chain hygiene").
- Out of milestone 1 by design: a web UI (ADR 0024 describes an optional one), automatic failover, and an overview across servers. Backups and restore were built right after the milestone: see backups-status.md.

## ✅ First real server (2026-12-18)

A small VPS (Debian 12, 2 vCPU, 3.8 GB RAM) that ran Dokploy was moved to Crabploy: Dokploy scaled to 0 (kept for a rollback), crabployd installed from a locally built release, four apps moved (two from their existing images, one built on the server from its folder, one three-service app with its database volume copied across), and a host firewall that leaves only 22, 80 and 443 open. Results against the checklist below:

| # | Result |
| --- | --- |
| 1 | ✅ Installer with a real domain: real Let's Encrypt certificate within the installer's wait. |
| 2 | ✅ Owner created by the installer (`--admin`, password from stdin). |
| 3 | ✅ Four real apps healthy, three of them behind Cloudflare's proxy (orange cloud): HTTP-01 works through it. The first request to a new proxied host can get Cloudflare's 525 for ~20 s, until its certificate is in. |
| 4 | ✅ Redeploy with a request loop running: only 200s. |
| 5 | ✅ A version that cannot start, and one that starts but never gets healthy: exit 4 both times, the old version kept serving (74 of 74 requests 200). |
| 6 | ✅ Rollback with the loop running: only 200s. |
| 7 | ✅ A three-service app (app, Postgres, Redis) with its existing database volume copied in: its data was there. |
| 8 | ✅ A Developer can list but not destroy; a CI key works, and fails right after `key revoke`; `audit` shows it all. |
| 9 | ✅ A `--ttl 90s` preview removed itself on time, production untouched. |
| 10 | ✅ Production Let's Encrypt for the server domain and every app host. |
| 11 | ✅ `domain = "auto"` (sslip.io) got a real certificate too. |
| 12 | ✅ crabployd 9.2 MB RSS (2.8 MB anonymous) with 7 containers, against ~756 MB for Dokploy's control plane (panel, Traefik, its Postgres and Redis) on the same box. |
| 13 | ✅ `reboot`: SSH back in ~25 s, every site 200 again with no command, firewall still in place. |
| 14 | ✅ `docker kill`: 503 "this app is restarting", 200 once started again. |
| 15 | ✅ A real upgrade to a newer build (email sign-in, store schema 11 → 12), from a release served by a local stand-in for GitHub's API (the repository is private, so there is no published release yet): `sudo crabployd upgrade` and then `crabploy server upgrade` from the laptop through the API. Each time: checksum checked, store, key, config and binary backed up, deploys paused, binary swapped, migration run, daemon answering 0.4 s after it stopped. A request loop to an app and to the API every ~0.6 s during both upgrades: 1 refused API request in 409, 0 failed app requests. The old account without an email still signed in and was asked to add one, in the dashboard and in the CLI. Earlier the same day, a release whose binary fails rolled back by itself with the store as it was. A second real upgrade a day later (b7ea0e6: email-only accounts, GitHub sign-in, `server.env`, store schema 12 → 14) with `sudo crabployd upgrade`: daemon answering 0.4 s after it stopped, 0 failed app requests in 60 (two apps), 1 refused API request in 30, the existing session still valid, and `crabployd auth ls` reporting the missing `server.env` cleanly. crabployd after 6 minutes idle: 10.0 MB RSS, of which 3.6 MB anonymous and 6.4 MB the mapped binary. Not run yet: a real published release, and the dashboard's Upgrade button. |

Found and fixed on the way:
- An image that exists only on the server (built there by another tool) could not be deployed: a normal deploy always pulls, and the pull is refused. It now runs from the local copy, but only for a plain name that no registry has; a registry host or a credentials error still fails.
- Building on the server uploaded local `.env` files with the folder, so `COPY . .` put them in the image. They now stay on the laptop unless `.dockerignore` puts them back.

Backups on the same server, to **Backblaze B2** (the first real S3 provider): `backup init`, a run (state, two Postgres databases, a volume), `ls`, `verify` (every object signed by this server and decrypting), a restore of a Postgres database and of a volume (the data written after the backup was gone again), and three refusals: an object planted in the bucket, a real backup copied under a new name together with its signature, and a real backup with one byte changed. B2 differs from the test S3 server in one way: a bucket keeps every old version by default, so retention's deletes only hide objects. `backup init` now says so.

Still to do on a real server: Google sign-in, a GitHub push, an upgrade from a published release, and the dashboard's Upgrade and Back up now buttons from a phone.

## 🧑 Verification checklist for a real VPS

Do these in order on a fresh Debian or Ubuntu VPS with Docker access, a DNS name pointing at it, and a laptop with `crabploy` installed. `<release-url>` is the base URL from `docs/guides/install.md`.

1. **Install the server** (and watch the failure paths if you want: busy port 80, no Docker).
   `curl -fsSL <release-url>/install-server.sh | sudo sh -s -- --host deploy.example.com --email you@yourdomain.com --install-docker`
   Expect: a running service, a laptop line with a one-time setup code. Re-run the same command: a clean upgrade, data kept.
2. **First admin from the laptop.** Paste the printed line. Choose a username and a password of at least 10 characters. `crabploy whoami` prints `admin`.
3. **Deploy ledger** (the guide has the exact files): `docs/guides/deploy-ledger.md`. `crabploy status` shows it healthy.
4. **Zero-downtime during a deploy.** In one terminal: `while true; do curl -s -o /dev/null -w "%{http_code}\n" https://app.example.com/; sleep 0.2; done`. In another: `crabploy deploy --tag <next-tag>`. Expect only 200s.
5. **A deliberately broken deploy.** Deploy a tag that does not start. Expect exit code 4, the curl loop unaffected, `status` still on the old version.
6. **Rollback.** `crabploy rollback <app>`. Expect 0 failed requests.
7. **A multi-service template.** `crabploy env init -f <template>/crabploy.toml --set DOMAIN=cms.example.com`, then `crabploy deploy -f <template>/crabploy.toml`; open the host.
8. **A second machine and CI.** `crabploy user add dev --role member`, `crabploy key add --label github-ci --expires 90d`; on another machine `crabploy login https://deploy.example.com --username dev`, then `crabploy status` works and `crabploy destroy <app> --yes` is refused. `CRABPLOY_SERVER=... CRABPLOY_TOKEN=<key> crabploy status` works; after `crabploy key revoke <id>` it fails. `crabploy audit --since 1h` shows it all. (Full steps: slice 2 section in `docs/spec/milestone-1-tasks.md`.)
9. **A preview that expires.** `crabploy deploy --preview pr-1 --ttl 90s`; open `https://pr-1.app.example.com`; `crabploy status` shows the expiry; `crabploy cleanup --dry-run` lists nothing, then after 90 seconds the preview is gone without any command and the production app never stopped.
10. **Real Let's Encrypt.** Follow `docs/spec/real-letsencrypt-order.md` (staging first, then production). Check the certificate for the app host and for the preview host from step 9.
11. **A generated domain** (no DNS needed): an app with `domain = "auto"`; open it over HTTP, then check whether HTTPS is issued (task N9).
12. **Idle RAM against Haloy.** On the same VPS, after at least 10 minutes idle with one small app: `grep -E 'VmRSS|VmHWM' /proc/$(pidof crabployd)/status`, and the same for Haloy's daemon and proxy before you switch (`ps -o rss= -p <pid>`). The bar is at or below Haloy's number (ADR 0020).
13. **Reboot the server.** With the app from step 3 and the preview from step 9 still up, run `sudo reboot`. When the VPS is back (no command from you): `crabploy status` shows them healthy and `curl https://app.example.com/` returns 200. Docker may give the containers new IP addresses; the proxy must follow them.
14. **Crash a container.** With the curl loop from step 4 running against the app, run `docker kill <the app's container>` on the server (find it with `docker ps --filter label=crabploy.app=<app>`), then `docker start` it. Expect `503` "this app is restarting" while it is down, never another app's page, then 200 again once it is back. With a restart policy Docker may restart it by itself; the result must be the same.
15. **Upgrade the server** (ADR 0036). With the curl loop from step 4 running: `crabploy server upgrade --force` against the stand-in release described in `docs/spec/real-vps-runbook.md` (phase 6), then a release whose migration fails. Expect `upgraded ...`, then `rolled_back` with the previous version answering; apps never stop, only the proxy pauses for the restart (record how long). The whole move from Haloy is scripted in `docs/spec/real-vps-runbook.md`.
