# 0002. Multi-server model

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
Carlo runs one VPS today and wants to manage several. He doesn't want cluster complexity.

## Decision
- 🖧 **Every server runs its own independent daemon.**
- 🗂️ A **lightweight registry** ties servers together (where it lives is open: see 0013).
- 🚫 **No clustering:** no Swarm-style setup, no Raft, no leader election.

## Consequences
- ➕ A dead server never blocks the others.
- ➕ Each daemon stays simple and testable alone.
- ➖ No automatic cross-server scheduling. You pick the server yourself.

## Alternatives considered
- Swarm / Kubernetes style cluster: far too heavy for a 10 GB VPS.
- Central control plane that must be up for deploys: single point of failure.
