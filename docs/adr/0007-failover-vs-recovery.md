# 0007. Failover vs. recovery

- Status: ✅ Accepted; revised 2026-12-18 (rebuild from backups; no registry repository)
- Date: 2026-12-17

## Context
A past VPS outage lasted about **5 days** with no way to move off it. The lesson: being able to *rebuild* matters more than being able to *fail over*.

## Decision
- 🔁 **Automatic failover:** optional, **not a goal for v1**.
- 🧱 **Rebuild is required.** You must be able to rebuild a whole server on a **fresh VPS** from **off-server, encrypted backups** (the server state snapshot and the application data backups, 0026).
- Recovery may be manual, but it must be **fast and documented**.

## Consequences
- ➕ Drives real requirements: backups (0015, 0026) and secrets recoverable through the encrypted state snapshot (0011).
- ➕ The rebuild is testable: spin up a blank VPS and do it.
- ➖ Downtime during a disaster is minutes to hours, not zero.

## Alternatives considered
- Hot standby with automatic failover: expensive and complex for one person.
- Nothing (hope the provider stays up): what caused the past outage to hurt so much.
