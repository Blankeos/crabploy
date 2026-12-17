# 0017. Product principle: Dokploy feel, CLI-first, no bloat

- Status: ✅ Accepted (2026-12-17)
- Date: 2026-12-17

## Context
Dokploy is a good model for how a deploy tool should feel, but not for its weight. Agents should be able to drive deploys with predictable output, and the tool should stay simple with good developer UX.

## Decision
🎯 **It should feel like Dokploy, but CLI-first.**
- 🤖 Agent-friendly by default: predictable output, `--json` everywhere, non-interactive flags, clear exit codes and errors that say what to do next.
- ✨ Few commands, good defaults, short output. One obvious way to do each thing.
- 🖥️ A **dashboard/UI is not a v1 goal.** If it ever comes, it stays thin and sits on the same API as the CLI (nothing the UI can do that the CLI can't). The shape is recorded in [ADR 0024](0024-optional-web-dashboard-static-spa.md).

### 🚫 What we will NOT build
- Platform-as-a-product extras: teams/orgs billing, marketplaces, usage analytics, "insights" dashboards.
- A heavy web UI, drag-and-drop builders, visual pipelines.
- Built-in everything: no bundled CI, no git-hosting, no template store in core (templates, if any, live outside).
- Orchestration: no clustering, no auto-scaling, no reconcile engine (0002, 0004).
- Feature toggles and paid tiers. One way for everyone.

## Consequences
- ➕ A small surface that is easy to document, test and keep correct.
- ➕ Agents and people can use it without learning a UI.
- ➖ People who want a clicky dashboard won't get one in v1.
- ➖ Saying no will keep being necessary. New features must beat this list.

## Alternatives considered
- A full Dokploy-style web app: rejected (bloat, RAM, more to secure).
- CLI only forever: not decided. The door stays open for a thin UI later.
