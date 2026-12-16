# 0005. Preview deployments

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
Each PR should be able to get a preview app. Previews that depend on CI to clean up get orphaned when CI breaks or disappears.

## Decision
- 🔖 Previews are **first-class**. Each gets a **label** (it is a preview) and an **expiry time** when created.
- 🏠 The **daemon owns expiry**, not CI.
- 🔁 Every push to the PR **resets the expiry** (default ~7 days).
- ⏰ A **daemon timer** deletes expired previews.
- 🧹 `crabploy cleanup` runs the same cleanup by hand; `--dry-run` shows what would go.
- CI calling `destroy` is **optional**: it just tidies up sooner.
- ✅ **Only items labeled as previews can ever expire.** Production apps and databases never do.

## Confirmed details (2026-12-17)
- ⏳ Default expiry **7 days**, reset on every push to the same preview.
- 🌐 Each preview gets its **own subdomain** of the app's domain (`<label>.<domain>`, for example `pr-42.myapp.example.com`). The exact naming rule is in the milestone-1 spec.
- ⚠️ One TLS certificate per preview host can run into Let's Encrypt rate limits if many PRs are open. The spec treats this as a known risk (limits unverified, check the current Let's Encrypt docs).

## Consequences
- ➕ No orphaned previews eating RAM on a 10 GB box.
- ➕ Safe by construction: no label, no expiry.
- ➖ The daemon needs a small scheduler and a label store.

## Alternatives considered
- CI-only cleanup (`on: pull_request closed`): breaks silently when CI misses an event.
- Manual cleanup: gets forgotten.

## Note
Since 0009 (full Rust replacement), the daemon owning expiry is straightforward: it is our daemon.

Haloy's README lists "Preview environments", but no expiry code was found in its source (see README fact log). Docs site not checked.
