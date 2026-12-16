# 0015. Database backups

- Status: ✅ Accepted (Carlo, 2026-12-17: "go with your recommendations"); built **right after** milestone 1
- Date: 2026-12-17

## Context
Data is the hard part (0008) and backups are required for rebuild (0007). Dokploy gave a schedule + dump + S3 pattern. Carlo uses R2 for blob storage.

## Decision
- 🗓️ Per-database **schedule** in config.
- 📦 Dump (`pg_dump` for Postgres), then upload with **rclone to an S3-compatible bucket (R2)**.
- 🔐 Backups go **off the server**, to a bucket on a personal account (never a Bilby one).
- 🧪 A **restore command** exists and is **tested** (`crabploy restore <app> --from <backup>`). A backup that was never restored is not a backup.
- A **retention** rule (for example 7 daily, 4 weekly) so the bucket doesn't grow forever.
- Databases are **protected** (0006).
- 🐘 **Postgres first.** ClickHouse (Rybbit) comes later; each engine needs its own dump/restore recipe.
- ⏭️ **Timing:** immediately after milestone 1 (0016), because rebuild-from-scratch (0007) needs it.

## Consequences
- ➕ Makes the "rebuild a server from scratch" promise real.
- ➖ Each DB engine needs its own recipe.
- ➖ Encryption keys for backups need a recovery plan (see 0011, disaster-recovery key location is still open).

## Alternatives considered
- Volume snapshots from the VPS provider: tied to the provider, which is the exact failure in 0007.
- Per-app backup scripts: inconsistent and untested.
