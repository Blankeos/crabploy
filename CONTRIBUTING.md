# Contributing

## Tests

### Two tiers

| Tier | Command | What runs | Time |
| --- | --- | --- | --- |
| Fast | `just test-fast` | Unit tests, the CLI against a stand-in server, the daemon API in-process, the proxy with stand-in apps. No Docker. | About 40 s warm |
| Full | `just test-full` | Everything, with real Docker, in a Linux container like a VPS (`scripts/test-in-linux.sh`). | About 15 minutes |

Run the fast tier on every change and the full tier once before you push a piece of work. CI runs the fast tier on every push and pull request, and the full tier on pull requests, every night and by hand (`.github/workflows/ci.yml`).

The full tier builds in the shared Docker volume `crabploy-linux-target`. Do not give runs volumes of their own (`CRABPLOY_LINUX_TARGET_VOLUME`) on a machine short of disk: each is several GB.

The volume is shared by every worktree so third-party crates build once, but Cargo cannot tell this repository's own crates apart between worktrees: a worktree whose files are older than another worktree's last build would reuse that build and test code that is not in the worktree. So the volume remembers which worktree built last (`/target/.crabploy-worktree`), and when a different worktree runs, `scripts/test-in-linux.sh` cleans this repository's crates (`cargo clean -p` for each crate in `crates/`) and rebuilds them from that worktree. Switching worktrees costs one rebuild of our own crates; repeated runs in the same worktree stay fast. Linux runs also set `CARGO_INCREMENTAL=0`: incremental files take gigabytes and don't speed up one-off test runs.

**One real-Docker run at a time per Docker host.** Two runs on one Docker engine (two Linux runs, or a Linux run and `cargo test` on the Mac host) start and stop containers next to each other and make each other fail. So:

- run the real-Docker tests only through `just test-full` / `just test-linux`: `scripts/test-in-linux.sh` takes a lock (`/tmp/crabploy-test-docker.lock`) and waits while another run holds it (up to `CRABPLOY_TEST_LOCK_WAIT` minutes, default 60);
- every daemon a test starts has its own `server_id`, and the daemon labels the containers it makes with it (`crabploy.server`); its start-up sweep of leftover containers only touches its own, so one run's daemon never removes another run's containers;
- clean up by your own labels and names (`Leftovers`, `cleanup`), never with a global clean-up by name pattern.

The fast tier's list of daemon test files is in `scripts/test-fast.sh`. A new test file that needs no Docker goes on that list; one that needs Docker stays off it (the fast tier points the daemon's Docker client at nothing, so a test that needs Docker fails there instead of quietly getting slow).

Per-test times of the last full run are in `docs/spec/test-timings.md`.

Give each worktree its own Cargo build folder (the default `target/` inside it). Two worktrees of this repository that share one `CARGO_TARGET_DIR` can reuse each other's compiled crates (Cargo sees them as the same crate) and build or test code that is not in your worktree.

### Where tests live

- `crates/*/src/**` `#[cfg(test)]`: unit tests of one module.
- `crates/crabploy-appfile/tests/env_spec.rs`: our `.env.schema` reader against varlock's own (see below).
- `crates/crabploy/tests/golden.rs`: the CLI binary against a stand-in server (output, exit codes, what is sent).
- `crates/crabploy-proxy/tests/`: the proxy with stand-in backends (swaps, drains, limits, TLS, HTTP/2).
- `crates/crabployd/tests/`: the daemon. Files without Docker use the API in-process; the others run real containers, and the `*_e2e.rs` stories run the real binaries end to end.
- `crates/crabployd/tests/common/mod.rs` and `crates/crabploy-proxy/tests/common/mod.rs`: shared fixtures.

### Our `.env.schema` reader against varlock's

Crabploy reads varlock's `.env.schema` in Rust (names, `@internal`, which names are required, which have a plain value), because the CLI must not need Node. To catch drift from varlock, varlock's own loader decides the same things for each fixture in `crates/crabploy-appfile/tests/env-spec/<case>/.env.schema` and writes them to `crates/crabploy-appfile/tests/env-spec/varlock.json`. `env_spec.rs` compares our reader with that file, so the fast tier needs no Node.

- `just env-spec-check` (needs Node): installs the pinned varlock (`scripts/env-spec-check/package.json` and its lockfile), lets it rewrite `varlock.json`, then runs the comparison. CI does the same and fails when the committed file differs from what varlock says.
- **New case:** add a folder with a `.env.schema` (varlock must accept the file: the script refuses one varlock reports errors for), run `just env-spec-check`, commit both.
- **Newer varlock:** `npm install --prefix scripts/env-spec-check --save-exact varlock@<version>`, run `just env-spec-check`, read the `varlock.json` diff, fix our reader if the comparison fails, and commit the package files with the JSON. The script uses varlock's internal loader (`internal.loadEnvGraph`), which is not a public API: if a new version moves it, fix `scripts/env-spec-check/varlock-oracle.mjs`.

### Rules

- **Run the `test-audit` skill when you add or change tests** (and again before you push). It asks what behaviour the test protects, which regression would make it fail, and why existing proof misses it, and it rejects duplicate proof, implementation-coupled assertions and test-only hooks in production code.
- **No fixed sleeps.** Never pause for a guessed time ("give it time"). Wait on the real condition with a bounded poll:
  - daemon tests: `Deadline::new("what", timeout)` with `while !condition { wait.tick().await }`, `Loop::wait_for_more`, `Loop::wait_for_body`, `next_second`;
  - proxy tests: `wait_until("what", timeout, || condition)`;
  - time-based logic: tokio's paused clock (`#[tokio::test(start_paused = true)]`) or the daemon's clock offset.

  A delay that is part of the scenario (an app that answers slowly, a stream with a gap) is not a wait: say so in a comment next to it.
- A test that creates containers cleans up even when it fails: `let _leftovers = Leftovers(app.clone());` (daemon tests).
- One behaviour per test, and a name that says it. Prefer the cheapest test that crosses the boundary that matters; keep slow real-Docker stories for what only they can prove.
- Browser checks in `docs-site/scripts/` wait for conditions too (`waitForFunction`, polling). Checks that measure time on purpose (autoplay, pacing) keep their timing, with a tolerance and a comment.
