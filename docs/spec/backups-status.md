# 💾 Backups and rebuild: status (ADR 0025)

Decision: the server is the source of truth, there is no registry file, and recovery is done with encrypted off-server backups ([0003](../adr/0003-source-of-truth.md), [0013](../adr/0013-registry-location.md), [0015](../adr/0015-database-backups.md), [0025](../adr/0025-encrypted-offserver-backups.md)). The operator guide is [guides/backups.md](../guides/backups.md).

✅ = run, and how is stated · 🟡 = built, not verified (what is missing) · 🧑 = needs a real server or real storage

## What was run

All of it in Linux with real Docker (`scripts/test-in-linux.sh`), the real `crabploy` and `crabployd` binaries, a real Postgres 17, and a real S3 server (Versity S3 Gateway, the server `rusty-s3` is itself tested against). The tests are `crates/crabployd/tests/backups_s3.rs`, `backups_e2e.rs` and `backups_api.rs`, plus unit tests in `backup.rs`, `crypto.rs` and `crabploy-types/src/backup.rs`. They need `CRABPLOY_TEST_REAL_IMAGES=1` because they pull the S3 server and Postgres from Docker Hub.

| Item | Status |
| --- | --- |
| S3 client: signed `PUT`, `GET`, `DELETE` and `list` (24 MB streamed up and down unchanged; listing across a page boundary with 1,010 keys; missing object, wrong key, missing bucket and unreachable endpoint give clear errors) | ✅ real S3 server |
| age encryption: round trip, a wrong identity fails, a flipped byte and a truncated file are detected, the bucket holds no plaintext (no dump marker, no password) | ✅ |
| `crabploy backup init`: the key pair is made on the client, the secret half never reaches the server or its output, the identity file is mode 0600, the storage settings are proven (list, write, read back, delete) before they are saved | ✅ |
| State snapshot (consistent database copy, certificates, ACME account, config) | ✅ |
| Postgres backup (`pg_dump` in a short-lived container of the service's own image, on the app's network) and `crabploy restore <app>` (dump checked, database replaced; rows added after the backup are gone, and so is a table created after it) | ✅ real Postgres |
| Volume backup and restore (the service is stopped, files written, the service started again) | ✅ real volume |
| `crabploy backup verify` (newest backup of each kind decrypts completely and has the right shape; a wrong identity fails) | ✅ |
| Timer: runs when due and not before; after a failed run the next try is within the hour; a restart does not double-run (the last run time is stored) | ✅ real S3 server |
| Retention: keeps the newest 7 daily and 4 weekly, never the newest, never deletes a file Crabploy did not make or another prefix | ✅ (real S3 server and unit tests on the rule) |
| **Rebuild of a deleted server**: process killed, containers, volume and data directory deleted; `crabployd restore` from the bucket with the identity and storage keys alone (the right prefix found by itself); an API key made before the loss works again; `crabploy restore --all` starts the database from its stored definition and restores its rows | ✅ |
| `crabployd restore` refuses a wrong identity; an archive that tries to leave the data directory is refused; the previous state is moved aside, not deleted | ✅ |
| Admin only: every backup route returns 403 to a member and 401 without a login; bad settings are refused before anything is stored; the identity is never in a job status or the audit log | ✅ |
| Static musl release builds of both binaries with the new dependencies | ✅ (`scripts/release-build.sh`) |

## Memory and size

Release build (`dist` profile), static musl, Debian 12 arm64 container under OrbStack, daemon only (no apps, TLS off), `VmRSS` and `VmHWM` read from `/proc`. One container per row, started together.

| Daemon | RSS at 60 s | Peak (`VmHWM`) | Later reading |
| --- | --- | --- | --- |
| Before backups (main at `aaf440c`) | 3.5 MB | 3.5 MB | 0.4 MB |
| With backups, not configured | 3.6 MB | 4.0 MB | 0.4 to 0.6 MB |
| With backups configured and one backup run | 4.6 MB | 4.6 MB | 0.5 MB |

Binary sizes (same build, before and after): `crabployd` 4.0 MB → 5.1 MB (the `age` crate, `rusty-s3`, a TLS client and `tar`), `crabploy` 2.4 MB → 2.6 MB (`age`).

What this says and does not say:
- **Idle cost is a parked timer**: no backup is running between runs, and nothing polls. The peak while a state backup runs is about 1 MB higher than before.
- **The later readings are not a real VPS number.** In these containers the kernel reclaims idle pages, so RSS falls to about 0.5 MB after a couple of minutes, for all three. The earlier reading in `footprint.md` (about 2 MB) was taken on a Debian VM after a deploy. Take the idle reading on the real VPS (see the checklist) before comparing with Haloy.
- A `pg_dump` runs in a helper container, outside the daemon's memory.

## Not verified

| Item | Why | What to run |
| --- | --- | --- |
| 🧑 **Cloudflare R2** | Only a local S3 server was used. The protocol is the same signed-request S3 API and the client sends path-style requests, which R2 accepts, but nobody has run it against R2. | Checklist step 1 |
| 🧑 **A fresh real VPS** with the one-paste installer, real DNS and real certificates after a restore | No VPS. The restore keeps the certificates and the ACME account, and the daemon would renew or reissue as usual. | Checklist steps 2 to 4 |
| 🟡 **Objects over about 5 GB** | One signed `PUT` per object. Multipart upload is not built (`rusty-s3` has the actions). | |
| 🟡 **Private-registry images on restore** | The server stores no registry logins, so `restore --all` lists them as failed and says to run `crabploy deploy`. The message is built; no test pulls from a private registry. | |
| 🟡 **Generated domains after a restore on a new IP** | They are tied to the old IP. Redeploy those apps. | |
| 🟡 **Volume restore is additive** | Files created after the backup remain. An exact copy needs a fresh volume (the rebuild case). | |
| 🟡 **MySQL, MariaDB, ClickHouse** | Only `postgres` and `volume` engines exist. The `engine` field is a list, so more can be added. | |
| 🟡 **Post-quantum age keys** | Classic x25519 keys are used, so every age tool can read a backup. Hybrid keys are a later option. | |

## ✅ Checklist for a real server (the first four steps are the ones that matter)

1. **R2.** Create a bucket and an R2 API token with object read, write and delete. Then:
   ```sh
   export CRABPLOY_BACKUP_ACCESS_KEY=<key id>  CRABPLOY_BACKUP_SECRET_KEY=<secret>
   crabploy backup init --endpoint https://<account id>.r2.cloudflarestorage.com --bucket <bucket>
   crabploy backup ls
   crabploy backup verify -i crabploy-backup-identity.txt
   ```
   Expect: "Backups are set up", a first backup, one `state` object listed, and `verify` printing `ok`. If R2 rejects the request, the error shows the S3 code (`SignatureDoesNotMatch` means the region or the keys are wrong; use `--region auto`).
2. **Store the three things away from the server**: the identity file, the two storage keys, and the prefix that `backup ls` prints.
3. **Back up a real database**: add `[backup] engine = "postgres"` to its `crabploy.toml`, deploy again, run `crabploy backup now`, and check that a `data` object appears.
4. **Rebuild**: on a second VPS, run the server installer with the same host name (or a test host name), then follow "Rebuild a lost server" in [guides/backups.md](../guides/backups.md). Check `crabploy status`, that the database has its rows, and that HTTPS works for the apps.
5. **Idle memory**: on the server, `grep -E 'VmRSS|VmHWM' /proc/$(pidof crabployd)/status` after 10 minutes idle, with backups configured. Compare with the same reading from `haloyd` and its proxy.
