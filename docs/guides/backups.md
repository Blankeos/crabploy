# Backups and rebuilding a server

The server is the source of truth for what runs on it (ADR 0003). To survive losing it, the daemon backs up its own state and your databases to a bucket, encrypted, and a fresh server is rebuilt from that bucket (ADR 0026). There is no registry file to keep in sync.

## What is backed up

| What | How | Object in the bucket |
| --- | --- | --- |
| **Server state**: accounts, API-key hashes, app definitions and deploy history (with environment), server envs and the `master.key` that seals them, shipped files, audit log, certificates and the ACME account, `server.toml` | A consistent SQLite copy, packed as a tar | `<prefix>state/<UTC stamp>.tar.age` |
| **A service's data**, declared in its `crabploy.toml` | `pg_dump` (Postgres) or a tar of one named volume | `<prefix>data/<app>/<UTC stamp>.postgres.tar.age` or `.volume.tar.age` |

Everything is encrypted with [age](https://age-encryption.org) before it leaves the server. The server holds only the **public** key, so it can write backups and cannot read them. Previews are never backed up.

## Set it up (once)

1. Make a bucket (Cloudflare R2, or any S3-compatible storage) and a key that can list, write and delete objects in it. For R2 the endpoint is `https://<account id>.r2.cloudflarestorage.com`. For Backblaze B2 it is `https://s3.<region>.backblazeb2.com` with `--region <region>`; set the bucket's lifecycle to "Keep only the last version", or retention frees no space (`backup init` warns when a bucket keeps every version).
2. Mark what to back up in the app's `crabploy.toml`:

   ```toml
   [backup]
   engine = "postgres"      # or "volume"
   # database = "app"       # default: POSTGRES_DB, else the user name
   # user = "app"           # default: POSTGRES_USER, else postgres
   ```

   In a multi-service file the table is `[services.<name>.backup]`. `volume` takes `volume = "<name>"` (default: the first volume) and is crash-consistent only, so use `postgres` for a database. Deploy again so the server learns about it.
3. Run, as an admin, from your machine:

   ```sh
   export CRABPLOY_BACKUP_ACCESS_KEY=...   CRABPLOY_BACKUP_SECRET_KEY=...
   crabploy backup init --endpoint https://<account>.r2.cloudflarestorage.com --bucket my-backups
   ```

   This makes a key pair **on your machine**, writes the secret half to `crabploy-backup-identity.txt` (mode 0600), sends only the public half and the storage settings to the server (after proving they work), and runs the first backup.

> **Keep three things safe, away from the server.** Without them a lost server cannot be rebuilt.
> 1. The identity file `crabploy-backup-identity.txt` (a password manager is a good home). It also works with the plain `age` tool: `age -d -i crabploy-backup-identity.txt <object>`.
> 2. The storage keys (access key and secret key).
> 3. The prefix (`crabploy/<server host>/` by default; `crabploy backup ls` shows it).

## Day to day

```sh
crabploy backup ls                                  # settings, last run, every backup in the bucket
crabploy backup now [--state-only|--data-only] [--app NAME]
crabploy backup verify -i crabploy-backup-identity.txt
```

- **Schedule:** the daemon's own timer runs everything every 24 hours by default (`--interval-hours`). After a failed run it tries again in an hour. A restart never skips or doubles a run.
- **Retention:** the newest 7 daily and 4 weekly backups of each kind are kept (`--keep-daily`, `--keep-weekly`), and the newest backup is never deleted. Only objects Crabploy made under its prefix are ever deleted.
- **Verify** downloads the newest backup of each kind and checks that it decrypts completely and has the right shape (a state archive with its database, a dump that starts like a `pg_dump`). The identity is sent to the server for that one job and kept in memory only.

## Restore one service

```sh
crabploy restore <app> -i crabploy-backup-identity.txt --yes [--key <object key from backup ls>]
```

- **Postgres:** the dump is checked first, then the database is dropped and created again and the dump loaded, so it ends up exactly as it was at backup time. Sessions are ended.
- **Volume:** the service is stopped, the backup's files are written into the volume, and the service is started again. Files created after the backup stay; restore onto a fresh volume for an exact copy.

## Rebuild a lost server

On a new VPS (same host name, DNS pointing at it):

```sh
# 1. install the server the usual way (one paste), then stop it
sudo systemctl stop crabployd

# 2. put the state back from the bucket (the newest state backup; --prefix picks one server if the bucket has several)
export CRABPLOY_BACKUP_ACCESS_KEY=... CRABPLOY_BACKUP_SECRET_KEY=...
sudo -E crabployd restore --endpoint https://<account>.r2.cloudflarestorage.com --bucket my-backups \
  --identity ./crabploy-backup-identity.txt

# 3. start it
sudo systemctl start crabployd
```

Your accounts, API keys and app definitions are back (the new server keeps its own `server.toml`; the old one is saved as `restored-server.toml`). Nothing is running yet. From your machine:

```sh
crabploy login https://<server> -u <your user>        # or an API key from before
crabploy restore --all -i crabploy-backup-identity.txt --yes
```

`--all` starts every service that has a backup (databases) from its stored definition, restores each one's data, and then starts everything else. A service that could not start is listed with the reason.

### Things to know

- **Private registries:** the server does not store registry logins. Apps from a private registry are listed as failed by `restore --all`; run `crabploy deploy` for them from your machine, which supplies the login.
- **Generated domains** (`domain = "auto"`) contain the old server's IP. Redeploy those apps to get names for the new IP.
- **Data in volumes without a `[backup]` section is not backed up.** After a rebuild such a volume is empty.
- **Size:** one object is one signed request, so a single backup is limited to about 5 GB. Multipart upload is not built yet.
- **Storage keys** are stored in the server's database (inside the encrypted state backups too). A fresh server learns them from the bucket you restore from.
- **Keys:** keys are classic age x25519 keys, which every age tool can read. Post-quantum age keys are a later option (ADR 0026).

## 🔑 Server envs and the master key

Environment values on the server (server envs, and the environment each deploy ran with) are sealed in the database with a key kept in `master.key` in the data folder. The state backup carries that key **inside the age-encrypted archive**, so `crabployd restore` on a fresh server brings the key back with the database and every value opens. That also means **whoever can open the backup (the age identity) can read the values**: protect the identity like a password. A restore moves any `master.key` the new server had made aside before it unpacks the archive's. A backup made before server envs existed has no key; the new server makes its own.
