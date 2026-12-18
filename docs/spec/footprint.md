# 🪶 Footprint readings (ADR 0020, task Z1)

Method: release build (`opt-level = "z"`, LTO, `panic = "abort"`), static musl, Debian 12 arm64 VM (OrbStack), daemon installed with `install-server.sh`, one small app deployed (`traefik/whoami`), then idle. RSS is read from `/proc/<pid>/status` (`VmRSS`), peak from `VmHWM`. The daemon has 3 threads.

| When | VmRSS | Peak (VmHWM) | Binary |
|---|---|---|---|
| About 2.5 minutes after the deploy (TLS on, no certificate possible: made-up domain) | **1.97 MB** | 3.84 MB | `crabployd` 3.8 MB, `crabploy` 2.1 MB |
| About 3 minutes after the deploy, still idle | **1.95 MB** | 3.84 MB | |
| Right after 2,000 requests through the proxy (20 parallel clients, `curl`) | **3.6 MB** | 3.84 MB | stays at 3.6 MB 5 s later (the allocator keeps what it took) |

What this does and does not tell you:
- It is the **daemon including the proxy**. It does not include the app containers or Docker itself.
- It is mostly **idle**: one deploy done and a short burst of 2,000 requests. A longer or heavier load was not measured.
- ADR 0020's bar is "at or below Haloy's idle footprint". **There is no Haloy number here yet.** That needs one idle reading from the current Haloy install, taken the same way (`ps -o rss` of `haloyd` plus its proxy process, after it has been idle for a while).
- The earlier spike read about 7.5 MB on macOS arm64 with a different accounting (`ps` RSS on macOS); the two numbers are not comparable.

Still to do (see the 2026-12-18 section below for newer readings): a reading after a full 10 minutes idle (these were taken at about 3 minutes), readings with several apps and real certificates, and the Haloy comparison.

## 2026-12-18: idle memory across the features since sign-in with Google

**Why:** a release build on macOS read about 10.4 MB before the dashboard and about 12.5 MB later, which looked like 2 MB of growth. This checks it on Linux, the way a server runs the daemon.

**Method:** `scripts/measure-idle-memory.sh <rev> ...`
- It builds the static musl release binaries (`--profile dist`) for each commit in a container.
- It measures one commit at a time in a plain Linux container (OrbStack, arm64) on the host network.
- Each run starts fresh with `crabployd init --no-tls`.
- It reads `/proc` after 2 minutes idle with no apps, then again 2 minutes after deploying 3 small apps (`traefik/whoami`) with the real client.

**What each column means:**
- **own memory:** `RssAnon`, the daemon's heap and stacks. It is the number that tells you what the daemon itself holds.
- **RSS:** what `ps` and `top` show. It is the own memory plus whichever pages of the program file are resident. Those file pages are shared, read-only and dropped by the kernel when it wants memory, so RSS jumps around between readings (1.5 to 5 MB in this run) without the daemon doing anything.
- **peak:** `VmHWM`, the highest RSS so far.
- **Swap:** 0 in every reading.

| Commit | What it added | Own memory, no apps | Own memory, 3 apps | RSS, 3 apps | Peak | Binary |
|---|---|---|---|---|---|---|
| a4d7f60 | before sign-in with Google | 0.58 MB | 0.65 MB | 2.8 MB | 4.7 MB | 5.2 MB |
| be5433b | sign-in with Google | 0.57 MB | 0.65 MB | 4.1 MB | 4.5 MB | 5.3 MB |
| b0cb386 | security fixes, just before the dashboard | 0.58 MB | 0.64 MB | 4.1 MB | 4.7 MB | 5.3 MB |
| e8bf3ac | dashboard v1 (embedded UI) | 0.58 MB | 0.68 MB | 2.9 MB | 4.7 MB | 6.1 MB |
| e0bace6 | safe upgrades (release check 20 s after start, then every 6 h) | 0.71 MB | 0.73 MB | 4.4 MB | 4.9 MB | 6.3 MB |
| 05fc28a | push to deploy from GitHub | 0.76 MB | 0.79 MB | 4.7 MB | 5.4 MB | 6.6 MB |
| e5cb1ee | just before dashboard v3 | 0.77 MB | 0.82 MB | 3.2 MB | 5.5 MB | 6.6 MB |
| 4d7e7a2 | dashboard v3 (minute metrics sampler) | 0.78 MB | 0.85 MB | 5.0 MB | 5.4 MB | 6.6 MB |
| 91c8b99 | main | 0.76 MB | 0.82 MB | 4.9 MB | 5.4 MB | 6.7 MB |

**What it shows:**
- **No 2 MB growth on Linux.** Across Google sign-in, the dashboard, safe upgrades, GitHub push to deploy and the metrics sampler, the daemon's own memory grew by about 0.18 MB (0.65 → 0.82 MB with 3 apps).
- **Safe upgrades:** about 0.1 MB of that, most likely from the release check. It makes one HTTPS request to GitHub (TLS roots, JSON) 20 s after start, and the allocator keeps part of what it used. This is not isolated further.
- **GitHub and the sampler:** each added a few tens of kB.
- **The embedded dashboard** made the binary 0.8 MB larger. It adds no own memory, because its files are only read when someone opens the dashboard.
- **Nothing here is worth a code change.** The largest single step, about 0.1 MB, is the cost of one TLS client.

**macOS, as a side note:** a release build on an Apple-silicon Mac, both side by side, 2 minutes idle, no apps.

| | `ps` RSS | `footprint` (private memory, what Activity Monitor shows) | Binary |
|---|---|---|---|
| b0cb386 (before the dashboard) | 10.8 MB | 3.7 MB | 4.7 MB |
| 91c8b99 (main) | 12.7 MB | 4.3 MB | 6.0 MB |

Most of the 2 MB jump in `ps` comes from the program file, which is 1.3 MB larger (the dashboard files and the new features' code); macOS counts its resident pages in RSS. The daemon's private memory grew 0.5 MB on macOS. macOS RSS numbers are not comparable with a Linux server's.

**Still to do:** the same reading on the real VPS with TLS and real certificates, after 10 minutes idle, next to Haloy's (see `real-vps-runbook.md`).

## On a real VPS (2026-12-18)

A 2 vCPU / 3.8 GB Debian 12 VPS, measured after moving it from Dokploy, with seven app containers and two test apps.

| What | Memory |
| --- | --- |
| crabployd (API, deploy engine, proxy, TLS, backups, metrics) | RSS 9.1 MB, PSS 9.5 MB (3.0 MB anonymous) |
| Dokploy's control plane on the same box before (panel, Traefik, its Postgres and Redis) | ~756 MB |
| Docker itself: dockerd + containerd + 9 shims | ~248 MB PSS (dockerd was still a Swarm manager) |
| The OS: kernel slab, page tables, journald, sshd, ... | ~350 MB |

Warm redeploy of a tiny app (image already on the server, nothing changed), wall clock from the laptop: built on the server 3.0 s, built on the laptop and uploaded 5.4 s, pulled from a registry 4.5 to 5.1 s (the pull asks the registry each time).

Release binaries: `crabploy` 2.6 MB on macOS arm64 (1.6 MB gzipped), 3.9 MB static Linux x86_64; `crabployd` 8.2 MB static Linux x86_64 (dashboard included).

## 2026-12-19: where the VPS's 9 MB goes, and a smaller idle footprint (experiment)

**Method:** `scripts/measure-server-memory.sh`, which runs the daemon the way the VPS runs it:
- static musl release build, HTTPS on with certificates loaded
- five apps from an image plus one built on the server, an env change, logs, `status`
- 40 HTTPS requests per app through the proxy, one dashboard load
- `MEMLAB_SEED=60000`: 60,000 activity rows, then the activity feed read through the API (what the dashboard does on a server with history)
- 60 s idle, then `/proc/<pid>/status` and `smaps`; arm64 Linux container (OrbStack)

With history, main reads **8.4 to 8.5 MB RSS**, close to the VPS's 9.1 MB (x86_64, longer uptime). Without history it reads about 6.4 MB, which is why the earlier container readings never matched the VPS.

**Where it goes (main, with history):**
- 4.7 to 4.9 MB is the program's own code pages that have been run (shared, read-only, dropped by the kernel under pressure).
- 3.4 MB is the daemon's own memory, and about 1.9 MB of that was **SQLite's page cache**. SQLite keeps up to 2 MB of the pages it has read, by default, and reading the activity feed of a server with history fills it.
- The rest of the own memory is spread over small pieces: the capped cache, buffers, two worker stacks of 36 to 128 KB.

**Levers tried** (same binary each time, with switches in a throwaway build; kB):

| Lever | Run | RSS | Own memory | Note |
| --- | --- | --- | --- | --- |
| baseline | with history, 60 s idle, 2 runs | 8,536 / 8,508 | 3,448 / 3,444 | activity feed read 3 ms |
| SQLite cache 256 KiB | with history, 60 s idle, 2 runs | 6,616 / 6,544 | 1,528 / 1,480 | activity feed read 3 to 4 ms |
| baseline | with history, 120 s idle | 7,164 | 3,452 | |
| SQLite cache 256 KiB | with history, 120 s idle | 5,288 | 1,516 | |
| SQLite cache 512 KiB | with history, 120 s idle | 5,404 | 1,824 | |
| baseline | no history, 120 s idle | 5,352 | 1,396 | |
| tokio thread stacks 256 KiB | no history, 120 s idle | 5,484 | 1,368 | no change: only touched stack pages count |
| `MADV_PAGEOUT` of the code every 60 s | no history, 120 s idle | 6,044 | 1,348 | no help here, and it would slow the first request after idle; dropped |

The code pages move by about ±0.6 MB between runs of the same binary (the VM reclaims them), so only the own-memory column compares cleanly across single runs.

**Shipped on the experiment branch:**
1. SQLite's page cache is capped at 256 KiB. The database file stays in the system's page cache, so reads are as fast. A test reads 40,000 activity rows and checks the cache stays under the cap; without the cap it held 2.1 MB.
2. The dashboard's bundled scripts and stylesheets are embedded only gzipped. A client without gzip gets them unpacked; browsers all ask for gzip. The binary is 0.5 MB smaller (arm64: 6,868 → 6,356 KB).

**Result** (main 0272744 against the branch, 2 runs each, with history):

| | RSS | Own memory | Code pages | Peak | Binary | First request / activity feed |
| --- | --- | --- | --- | --- | --- | --- |
| main | 8,368 / 8,496 | 3,448 / 3,428 | 4,920 / 5,068 | 8,848 / 9,100 | 6,868 | 12 / 3-4 ms |
| branch | 6,628 / 6,664 | 1,492 / 1,524 | 5,136 / 5,140 | 7,272 / 7,148 | 6,356 | 12-13 / 3-4 ms |

Without history: main 6,412, branch 6,104 (the code pages decide that one).

**What is left before 5 MB:** about 5 MB is code pages. The kernel keeps the program's code that has run resident while it has memory to spare, and on a busy server most of the binary has run at some point (deploys, builds, certificates, backups). Getting under 5 MB would mean a smaller program (fewer features, or features in separate processes) or asking the kernel to drop code pages, which makes the next request after idle slower. Neither is worth it for a part of memory the kernel already gives back under pressure. Not measured on the VPS itself yet.
