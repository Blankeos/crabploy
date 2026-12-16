# 0019. User docs use gittydocs

- Status: ✅ Accepted (Carlo, 2026-12-17)
- Date: 2026-12-17

## Context
Carlo wants real user-facing docs for Crabploy, plus a landing page. He already has his own docs tool, **gittydocs**, published on npm.

## Decision
- 📖 User docs are built with **gittydocs**.
- 🌐 The landing page is a fresh take (Carlo's original lives on a laptop we can't reach).
- 🌿 The docs site is built in a separate piece of work from these ADRs, in its own branch/PR.
- Docs describe only **decided** behavior; undecided parts are marked "coming".

## Consequences
- ➕ Dogfoods Carlo's own project.
- ➖ If gittydocs lacks something, we improve gittydocs or work around it.

## Alternatives considered
- Other docs generators: not needed, Carlo's own tool is the point.
