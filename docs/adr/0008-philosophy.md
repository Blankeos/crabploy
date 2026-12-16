# 0008. Philosophy

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
There's a pull toward building an orchestrator. The project takes the opposite approach, in the spirit of DHH and Kamal.

## Decision
- 🪶 **Keep deploys simple.** Prefer recovery that is **manual but fast** over a complex orchestration system.
- 🟢 **Stateless apps are the easy case.**
- 💾 **Data persistence is the hard part.** It needs explicit backup and restore (0015), never "it'll be fine".
- When a feature adds a moving part, it must earn it.

## Consequences
- ➕ A small tool one person can understand end to end.
- ➖ Some things other platforms do for you (auto-scaling, auto-healing) are out of scope.

## Alternatives considered
- Feature parity with Dokploy/Coolify: that is the weight the project moved away from.
