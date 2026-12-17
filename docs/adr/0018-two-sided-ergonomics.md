# 0018. Two-sided ergonomics: server and client

- Status: ✅ Accepted (2026-12-17); revised the same day: **two binaries, two one-paste installers, seamless server install**
- Date: 2026-12-17

## Context
Crabploy has two homes: the **server** (a VPS running the daemon) and the **client** (a laptop or any machine, where the CLI runs). Both must be pleasant, not just one. Requirements: a separate installer for each side, a seamless server installer, and one pasteable command for each.

## Decision

### 📦 Two binaries, two installers
| | Client | Server |
|---|---|---|
| Binary | `crabploy` | `crabployd` (daemon **and** proxy, one process, 0012) |
| Install | one paste, no sudo | one paste, as root |
| Runs on | any laptop or CI box | the VPS |
| Carries | CLI, token storage, prompts | Docker client, proxy, ACME, store, API |

Neither side carries the other's code, so each stays small (fits 0020), and the naming matches the familiar `haloy` / `haloyd` pair. **The client talks to the daemon only over its API.** There are no `crabploy server ...` commands: server lifecycle (install, upgrade, uninstall) belongs to the server installer, and everything routine goes through the API (below).

### 🖥️ Server side: the installer is a first-class feature
**Goal: seamless.** One pasted command on a fresh VPS gives a working daemon with a TLS-ready proxy and the first admin, and hands over the exact line to paste on the laptop.
- **One paste, no config editing, no questions** unless something is truly needed (the API hostname is passed in the pasted line).
- **Sensible defaults** for everything else.
- **Idempotent:** safe to re-run. Re-running is also the **upgrade**.
- **Uninstall** is part of the same installer (`... | sudo sh -s -- uninstall`; keeps data unless `--purge`).
- **Clear failure messages with the next step** (port busy, no Docker, DNS not pointing yet, unsupported OS).
- What it checks and does, in order, is in the milestone-1 spec ("Installers").
- Recovery is a first-class path: a fresh VPS can be rebuilt from git + off-server backups (0007).
- The server shell is for **setup and disaster only**.

### 💻 Client side (any machine)
- **One paste, no sudo:** installs `crabploy` into the user's bin directory, then logs in if the pasted line includes the server details (the server installer prints that line).
- **The CLI can be logged in to any number of servers, and remembers them locally as profiles** (decided 2026-12-18). A small client config file lists the profiles: a name, a server, and the user and role shown by `crabploy profiles`. It holds no secrets; tokens stay in the OS keychain, or an owner-only file where there is none (0010).
- **Logging in is adding.** `crabploy login <host>` (or the one-time setup-code form) creates the profile. There is no separate "add server" step. The name defaults to the host (with the port when there is one) and `--name` overrides it. Logging in to a server that already has a profile updates it.
- **One current profile.** The most recent login becomes current. `crabploy use <name>` switches, `crabploy profiles` (alias `servers`) lists them with `--json`, and `crabploy logout [<name>]` ends that session and removes the profile.
- **Which server a command uses**, first match wins: `--server <host>` or `--profile <name>`; then `CRABPLOY_SERVER` or `CRABPLOY_PROFILE` (for CI and agents; `CRABPLOY_TOKEN` still replaces the saved token, and with a host it needs no profile at all); then the app's `server = "..."` key in `crabploy.toml` (a profile name or a host); then the current profile. A host with no profile stops with the exact `crabploy login <host>` to run, and nothing is sent.
- **Compatibility.** The earlier name was "context". `crabploy context ls|use`, `--context`, `-c` and `CRABPLOY_CONTEXT` still work, and a config file with `[contexts.*]` is read as profiles and rewritten the first time it is loaded, so existing logins keep working.
- Several servers on one machine are independent. Cross-server overviews and nodes are a separate question (0025).
- 🔑 **Routine work never needs SSH into the server**: deploy, logs, status, rollback, previews, users and CI keys all go through the CLI/API.

### 🔓 First admin on a new server
The server installer prints a **one-time setup code**. Pasting the client line uses it: the first login lets you choose the admin username and password, and the code is then spent. (In slice 1, before login exists, the printed line carries a **bootstrap key** instead; it is revoked when slice 2 lands.) A root-only local socket on the server remains for **recovery** (for example, a lost admin password).

### 🟡 Still open (decide later, don't over-design now)
- Where the installer scripts are hosted. A GitHub release asset URL works only if the repo is **public**; otherwise a hosted URL is needed (no domain chosen yet).
- Whether the installer may install Docker itself (default: no, it prints the exact fix; an opt-in flag is possible).
- Secrets on the client (see 0010 token storage).

## Consequences
- ➕ A laptop with only the CLI is enough to run everything day to day.
- ➕ Agents on any machine work the same way.
- ➕ Smaller binaries on each side and no dependency leakage (the client has no Docker or proxy code; the daemon has no keychain code).
- ➖ Two things to release, version and keep compatible (the shared API types crate and a version check on connect mitigate this).
- ➖ Every routine action must be available over the API, so the API surface has to be complete early.
- ➖ `curl | sh` needs trust: see the spec's short note (small readable script, checksum, pinned version).

## Alternatives considered
- One `crabploy` binary with server and client subcommands (the first default): one install, but each side then carries the other's code and the server install is a command rather than a paste.
- SSH-driven deploys (run things on the server over SSH): simple, but ties every client to shell access and breaks per-user access control.
