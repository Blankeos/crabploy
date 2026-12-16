# 0019. User docs use gittydocs

- Status: ✅ Accepted (2026-12-17)
- Date: 2026-12-17

## Context
Crabploy needs real user-facing docs and a landing page. The owner already has a docs tool, **gittydocs**, published on npm.

## Decision
- 📖 User docs are built with **gittydocs**.
- 🌐 The landing page is a fresh take (an earlier landing page exists elsewhere and was not available).
- 🌿 The docs site is built in a separate piece of work from these ADRs, in its own branch/PR.
- Docs describe only **decided** behavior; undecided parts are marked "coming".

## Consequences
- ➕ Dogfoods the owner's own project.
- ➖ If gittydocs lacks something, we improve gittydocs or work around it.

## Alternatives considered
- Other docs generators: not needed; using the owner's own tool is the point.
