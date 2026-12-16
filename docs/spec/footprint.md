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
- ADR 0020's bar is "at or below Haloy's idle footprint". **There is no Haloy number here yet.** That needs one idle reading from Carlo's current Haloy install, taken the same way (`ps -o rss` of `haloyd` plus its proxy process, after it has been idle for a while).
- The earlier spike read about 7.5 MB on macOS arm64 with a different accounting (`ps` RSS on macOS); the two numbers are not comparable.

Still to do: a reading after a full 10 minutes idle (these were taken at about 3 minutes), readings with several apps and real certificates, and the Haloy comparison.
