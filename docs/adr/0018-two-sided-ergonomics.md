# 0018. Two-sided ergonomics: server and client

- Status: ✅ Accepted (Carlo, 2026-12-17); details marked 🟡 are open
- Date: 2026-12-17

## Context
Crabploy has two homes: the **server** (a VPS running the daemon) and the **client** (Carlo's laptop or any machine, where the CLI runs). Both must be pleasant, not just one.

## Decision
Design both sides on purpose.

### 🖥️ Server side (install, upgrade, recovery)
- One-line install of the daemon on a fresh VPS; one-line upgrade.
- Recovery is a first-class path: a fresh VPS can be rebuilt from git + off-server backups (0007).
- The server shell is for **setup and disaster only**.

### 💻 Client side (any machine)
- One-line install of the CLI; then `crabploy login` (0010) and deploy.
- A small **client config file** lists the servers (contexts) you can talk to; pick one by name or a flag.
- **Multiple servers/contexts** work from one machine (0002).
- 🔑 **Routine work never needs SSH into the server**: deploy, logs, status, rollback, previews, create CI keys all go through the CLI/API.

### 🟡 Open (decide later, don't over-design now)
- ✅ ~~One binary or two?~~ **One `crabploy` binary** with server and client subcommands (Carlo, 2026-12-17). One install, one thing to upgrade.
- Where the client config lives and its format.
- ~~How the very first login to a brand-new server is bootstrapped (first admin).~~ ✅ Proposed in the milestone-1 spec: `server install` prints a one-time **bootstrap key** (slice 1); in slice 2 the first admin account is created on the server over a root-only local socket, and the bootstrap key is revoked.
- Secrets on the client (see 0010 token storage).

## Consequences
- ➕ A laptop with only the CLI is enough to run everything day to day.
- ➕ Agents on any machine work the same way.
- ➖ Every routine action must be available over the API, so the API surface has to be complete early.

## Alternatives considered
- SSH-driven deploys (run things on the server over SSH): simple, but ties every client to shell access and breaks per-user access control.
