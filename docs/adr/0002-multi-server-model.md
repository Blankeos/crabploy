# 0002. Multi-server model

- Status: ✅ Accepted
- Note (2026-12-18): the "lightweight registry" in this decision is replaced in proposal 0025 by a primary that knows its nodes; "no clustering" stays.
- Date: 2026-12-17

## Context
The current setup is one VPS, and several should become manageable without cluster complexity.

## Decision
- 🖧 **Every server runs its own independent daemon.**
- 🗂️ No registry file. The CLI holds several **server contexts** and can ask each one (a read-only overview, see 0013, which was dropped).
- 🚫 **No clustering:** no Swarm-style setup, no Raft, no leader election.

## Consequences
- ➕ A dead server never blocks the others.
- ➕ Each daemon stays simple and testable alone.
- ➖ No automatic cross-server scheduling. You pick the server yourself.

## Alternatives considered
- Swarm / Kubernetes style cluster: far too heavy for a 10 GB VPS.
- Central control plane that must be up for deploys: single point of failure.
