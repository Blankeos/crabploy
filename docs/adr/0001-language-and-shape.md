# 0001. Language and shape

- Status: ✅ Accepted
- Date: 2026-12-17

## Context
The goal is a self-hosted deploy tool as simple as Haloy. The sister project, crabcode, is written in Rust. Agents will drive this tool a lot.

## Decision
- 🦀 **Rust.**
- 🖥️ **CLI first**, as simple as Haloy to use.
- 🤖 **Agent-friendly:** predictable output, a `--json` flag on every command, and non-interactive flags (no prompts you can't skip).
- Naming and style follow crabcode.

## Consequences
- ➕ One language across the owner's tools. Small, fast binaries.
- ➕ Scripts and agents can parse output safely.
- ➖ Haloy's Go code can't be reused directly. It is a reference, not a dependency (0009).
- ➖ We build the engine ourselves, no wrapper (0009).

## Alternatives considered
- Go, like Haloy: easier to borrow code, but not the direction of the project.
- Shell scripts around Docker: too fragile for the multi-server features.
