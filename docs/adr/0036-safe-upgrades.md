# 0036. Safe upgrades: one mechanism in the daemon, for the server CLI, the API and the dashboard

- Status: ✅ Accepted
- Date: 2026-12-18
- Amends [ADR 0018](0018-two-sided-ergonomics.md): the client gets `crabploy server ...` commands for the server's own version and upgrade, through the API.

## Context
There was no upgrade story. Re-running the server installer replaced the binary and restarted the service, with no copy of the store, no check that the new version starts, and no way back. The client had no update command at all. The web dashboard's Server screen is designed with an "update available" banner and an upgrade button, so the same actions must exist in the CLIs, and nobody should need SSH for a routine upgrade.

Two facts shape the design:
- The daemon runs as the unprivileged `crabploy` user, under `ProtectSystem=strict`, with write access only to its data directory. It cannot replace its own binary or restart itself.
- Releases are GitHub releases made by cargo-dist (`<app>-<target>.tar.gz` plus `.sha256`). While the repository is private, finding and downloading one needs a GitHub token.

## Decision
**One mechanism: `crabployd upgrade`, run as root.** Three ways in, one code path:
1. `sudo crabployd upgrade` on the server.
2. `POST /v1/server/upgrade` (Owner only, audited), used by `crabploy server upgrade` and the dashboard. The daemon checks the request, then writes `upgrade/request.json` in its data directory. A systemd path unit (`crabployd-upgrade.path`) sees the file and starts `crabployd-upgrade.service`, a root oneshot that runs `crabployd upgrade --from-request`. No sudo rules, polkit or socket between the daemon and root: a file in a directory only the daemon's user and root can write.
3. Re-running the server installer on an installed server hands over to `crabployd upgrade` when the installed binary has it.

**The steps.**
1. Find the release (newest, or `--version TAG`).
2. Download it and check its SHA-256 against the release's `.sha256`.
3. Check that the new binary runs and reports the expected version.
4. Back up into `upgrade/backups/<stamp>-<old version>/` (directory 0700, files 0600, the three newest kept): a consistent copy of the store (`VACUUM INTO`, taken while the daemon runs), the master key, `server.toml` and the current binary.
5. Write the marker `upgrade/in-progress`. From then on the daemon refuses deploys, rollbacks, restarts, uploads, destroys, backup runs and restores with `503 upgrading`.
6. `systemctl stop crabployd`. The daemon finishes the deploys and builds in progress first, for up to 80 s, below systemd's default stop timeout.
7. Swap the binary by a rename in the same directory.
8. Run the store migrations with the new binary (`crabployd migrate`) as the daemon's user.
9. Start the daemon and wait until `/v1/health` reports the new version (90 s).

If step 7, 8 or 9 fails, the previous binary, the copied store (the WAL files of the newer one removed) and the key are put back and started, and the outcome is `rolled_back`. If even that fails, the outcome is `failed`, and the message names the backup directory and the exact manual steps.

Root never opens the store. SQLite would leave `-wal`/`-shm` files the daemon's user cannot write. Every store operation the upgrade needs (the copy, the migrations, reading the stored token) runs as the owner of the data directory through `setpriv`.

**Progress and outcome.** The upgrade writes `upgrade/status.json`: the state (`requested`, `running`, `succeeded`, `up_to_date`, `rolled_back`, `failed`), the steps so far, from, to, who asked, and the backup directory. `GET /v1/server/upgrade` returns it. The CLI follows it through the restart. The daemon that starts afterwards (new, or old after a rollback) writes the outcome into the audit log once.

**Store migrations** stay as they were: append-only, numbered by `PRAGMA user_version`, each in its own transaction, and a store from a newer build is refused instead of being opened. A test keeps a store made by an older build (commit 27eb2d3, before Google sign-in) as a fixture and checks that the current build opens it with everything intact.

**Releases and versions.** A small shared crate, `crabploy-release`, does the lookup (`GET /repos/{repo}/releases/latest`), the downloads and the checksum, for both binaries. With a token, assets are fetched through the API. The token is sent only to the API host, never along the redirect to the download host. Without a token, the public download address is used, so nothing changes when the repository becomes public except that the token is no longer needed.
- The client reads the token from `CRABPLOY_DOWNLOAD_TOKEN`, the same name the installer uses.
- The server reads it from that variable, or from the token stored with `crabploy server github-token set` (or `crabployd upgrade token set`), sealed with the master key like server envs.
- The daemon checks for a newer release 20 s after it starts and every 6 hours. `GET /v1/server/version` (any signed-in account) reports the version, the store schema, the newest release, whether an update is available, whether a token is stored and whether the upgrade service is installed.

**Compatibility rule.** A client and a server work together when their major and minor versions are the same (0.3.1 with 0.3.4). Anything else is a warning from `crabploy version`, never a refusal, naming which side to update.

**Client.**
- `crabploy upgrade` replaces its own binary: download, checksum, check the new binary's `--version`, then a rename in the same folder. cargo-dist's own updater (axoupdater) was not used: the client and the server share one lookup and checksum path, and the private-repository token works the same way for both.
- `crabploy version` shows both sides and the warning.
- `crabploy server version | upgrade | github-token` are the API calls above.

**The proxy during the restart.** The proxy runs inside the daemon, so while it restarts no new connection is accepted. Apps keep running (they are separate containers); only routing pauses. The gap is the stop (in-flight deploys first) plus the start (Docker reconcile, then the listeners), then each app answers `503` "restarting" until it has been checked again (ADR 0034). Measured by the upgrade test (Linux, one app): the daemon answered 0.4 s after it stopped, and the app went unanswered for about 0.1 s. Handing the listening sockets over (systemd socket activation or `SO_REUSEPORT`) was left out for now: it would remove the refused connections but adds a second unit and fd passing to every install.

## Consequences
- ➕ One upgrade path, testable as one program. The dashboard button, the laptop command and SSH all give the same backups and rollback.
- ➕ A failed upgrade puts the previous version back by itself, with the store as it was.
- ➕ No new privilege for the daemon: it can only ask, and only the Owner can make it ask.
- ➖ Visitors see refused connections for the length of the restart (about half a second with one app in the test; more with many apps). Possible later work: socket handover.
- ➖ Rollback restores the store as it was before the upgrade. Anything written between the backup and the failure (seconds, with deploys refused) is lost.
- ➖ Until there is a public release, the server needs a stored GitHub token to see updates.
