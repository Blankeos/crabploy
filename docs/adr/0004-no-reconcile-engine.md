# 0004. No reconcile engine

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
Tools like Terraform use `plan`/`apply` to make reality match a file. That is powerful and easy to get wrong: a typo can delete real things.

## Decision
- 🚫 **No `plan`/`apply`**, and no automatic fixing of differences, for now.
- 🗑️ Things are removed **only** by an explicit `destroy`.
- 🎯 The tool **only acts on targets it is named on.** Nothing is touched by "everything else".

## Consequences
- ➕ It can't surprise-delete a database.
- ➕ Much smaller to build and reason about.
- ➖ Drift is shown, never auto-healed. A human or agent acts on it.

## Alternatives considered
- Full reconcile loop (Kubernetes style): too much machinery and too much risk.
- `plan` only, no `apply`: might come later; not needed for v1.
