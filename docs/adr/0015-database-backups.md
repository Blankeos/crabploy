# 0015. Database backups

- Status: 🟡 Proposed
- Date: 2026-12-17

## Context
Data is the hard part (0008) and backups are required for rebuild (0007). Dokploy gave a schedule + dump + S3 pattern. Carlo uses R2 for blob storage.

## Decision (recommendation)
- 🗓️ Per-database **schedule** in config.
- 📦 Dump (`pg_dump` for Postgres; other engines added as needed), then upload with **rclone to an S3-compatible bucket (R2)**.
- 🔐 Backups go **off the server**, to a bucket on a personal account.
- 🧪 A **restore command** exists and is **tested** (`crabploy restore <app> --from <backup>`). A backup that was never restored is not a backup.
- A **retention** rule (e.g. 7 daily, 4 weekly) so the bucket doesn't grow forever.
- Databases are **protected** (0006).

## Consequences
- ➕ Makes the "rebuild a server from scratch" promise real.
- ➖ Each DB engine needs its own dump/restore recipe.
- ➖ Encryption keys for backups need a recovery plan (see 0011).

## Alternatives considered
- Volume snapshots from the VPS provider: tied to the provider, which is the exact failure in 0007.
- Per-app backup scripts: inconsistent and untested.

## Open for Carlo
Which DBs matter first: Postgres only, or also ClickHouse (Rybbit)?
