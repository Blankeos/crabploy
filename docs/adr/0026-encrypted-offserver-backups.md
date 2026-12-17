# 0026. Encrypted off-server backups: server state and application data

- Status: ✅ Accepted
- Date: 2026-12-18

## Context
The server is the source of truth (0003), so losing the server means losing the daemon's state and the data of the apps. A past outage lasted about five days (0007). Recovery must work on a fresh VPS from material kept off the server. Idle RAM is a goal (0020).

## Decision
**What is backed up**
- 🧾 **Server state snapshot:** a consistent copy of the daemon's SQLite store (apps, deploy history with specs and environment, shipped files, accounts, password and token hashes, audit log, settings), the ACME account and the issued certificates, and `server.toml`. One archive. (ADR 0029 adds `master.key`, the key that seals environment values, to this archive.)
- 🗄️ **Application data backups:** per service, declared in the app's `crabploy.toml` (`[services.<name>.backup]`). Postgres first (`pg_dump`, custom format). Named volumes can be backed up as a tar of the volume. Other engines add a recipe later.

**How**
- 🔐 **Encryption: [age](https://age-encryption.org) with a public recipient.** The server holds only the **public** recipient and can encrypt but not decrypt. The operator holds the secret identity (`AGE-SECRET-KEY-…`), generated on the client by `crabploy backup init` and shown once. A stolen server or a stolen bucket does not expose the backups, and losing the server does not lose the key. Several recipients are allowed (for example a second key kept elsewhere).
- ☁️ **Storage:** any S3-compatible bucket (Cloudflare R2 is the target; MinIO is used in tests), addressed path-style with signed requests built by a small in-daemon client. No `rclone` binary or image is needed on the server and no always-on process exists besides the daemon's own timer.
- 🧰 **Dumps run in short-lived containers** that are removed afterwards: the database's own image runs `pg_dump` against the running service on the app's network (so the client version always matches), and a small helper image tars a volume. The result is read through the Docker API, encrypted while it is written to a temporary file in the data directory, uploaded, and the temporary file is deleted.
- ⏰ **Schedule:** the daemon's own timer, default daily for everything. The interval is configurable. Last-run times are kept in the store, so a restart does not skip or double-run a backup.
- 🗓️ **Retention:** keep the newest *N* daily and *M* weekly backups per kind (defaults 7 and 4). Pruning only deletes objects the daemon created under its own prefix.
- 🧪 **Restore is a first-class command and is tested.** `crabploy backup verify` downloads the newest backup and checks that it decrypts (needs the identity, supplied on the command line and never stored on the server). `crabployd restore` rebuilds a fresh server from storage; `crabploy restore <app>` restores one app's database.
- 🔒 Backups never include the contents of the secret identity or the storage credentials in plain text. The storage credentials are kept in the daemon's store and travel inside the (encrypted) snapshot; the operator must keep a copy of them too, because they are needed to fetch the first snapshot onto a fresh server.

**Object layout** (under a configurable prefix, default `crabploy/<server-host>/`)
- `state/<UTC timestamp>.tar.age`
- `data/<app>/<service>/<UTC timestamp>.<engine>.age`

## Relation to other ADRs
- 0003, 0007 and 0013: the server is the source of truth, recovery rebuilds from these backups, and there is no registry file.
- 0025 (proposed, several machines): each daemon would back up its own state under its own prefix in the same storage, which the object layout already allows. Nothing here depends on it.

## Consequences
- ➕ A fresh VPS can be rebuilt from storage, the identity and the storage credentials alone.
- ➕ No new always-on component. Idle cost is one timer.
- ➕ The server cannot read its own backups, which limits what a break-in can leak.
- ➖ The operator must keep the identity and the storage credentials safe. Losing the identity means the backups cannot be read.
- ➖ A single signed `PUT` per object limits one object to about 5 GB (the S3 single-request limit); multipart upload is a later addition. Very large volumes are out of scope until then.
- ➖ Volume tars of a running database are crash-consistent at best. Use the engine's own dump where one exists.

## Alternatives considered
- 🅐 `rclone` as a container or binary: familiar, but needs an extra image on a fresh server, host bind mounts, and a second configuration surface.
- 🅑 A symmetric key kept on the server: simpler, but a compromised server could read every backup and a lost server would lose the key unless copied elsewhere.
- 🅒 Provider volume snapshots: tied to the provider, which is the failure in 0007.
- 🅓 `restic` or `borg`: strong deduplication, but a large extra tool and its own repository format, for data volumes that are small here.
