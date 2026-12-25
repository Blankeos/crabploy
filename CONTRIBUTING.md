# Contributing

Never put real server details (IP addresses, domains, hostnames, bucket or app names) in code, commits, pull requests or issues. Use example values like `deploy.example.com` and `myapp`.

## Tests

### Two tiers

| Tier | Command | What runs | Time |
| --- | --- | --- | --- |
| Fast | `just test-fast` | Unit tests, the CLI against a stand-in server, the daemon API in-process, the proxy with stand-in apps. No Docker. | About 20 s warm |
| Full | `just test-full` | Everything, with real Docker, in a Linux container like a VPS (`scripts/test-in-linux.sh`). | About 2 minutes warm |
| Dashboard | `just e2e` | The dashboard in Chromium and WebKit (iPhone) against a real daemon in the Linux container (`scripts/dashboard-e2e.sh`). | About 45 s |

**Before every push, run `just check`**: formatting, lints, the generated CLI pages, and that the committed dashboard build is up to date and within its size budget. These are the checks CI starts with; `just cli-docs` and `just ui-build` fix the two that are generated.

Run the fast tier on every change and the full tier once before you push a piece of work. CI runs the fast tier on every push and pull request that changes code, and the full tier on pull requests, every Monday and by hand (`.github/workflows/ci.yml`). To keep CI quick, a change to only docs, the docs site, Markdown or the dashboard source skips the Rust workflow, the dashboard has its own (`ui.yml`, with the full browser test below), and the dependency checks run when the dependencies change. Check the docs site yourself with `just docs-deploy`. After changing a page Crabploy renders on the server side (`crates/crabploy-proxy/src/page.rs`, `crates/crabployd/src/pages.rs` and the pages that use them), run `just server-pages-check`: it renders them again into `crates/crabployd/tests/server-pages/` (commit those) and checks their layout on a phone.

The full tier builds in the shared Docker volume `crabploy-linux-target`. Do not give runs volumes of their own (`CRABPLOY_LINUX_TARGET_VOLUME`) on a machine short of disk: each is several GB.

The volume is shared by every worktree so third-party crates build once, but Cargo cannot tell this repository's own crates apart between worktrees: a worktree whose files are older than another worktree's last build would reuse that build and test code that is not in the worktree. So the volume remembers which worktree built last (`/target/.crabploy-worktree`), and when a different worktree runs, `scripts/test-in-linux.sh` cleans this repository's crates (`cargo clean -p` for each crate in `crates/`) and rebuilds them from that worktree. Switching worktrees costs one rebuild of our own crates; repeated runs in the same worktree stay fast. Linux runs also set `CARGO_INCREMENTAL=0`: incremental files take gigabytes and don't speed up one-off test runs.

**One real-Docker run at a time per Docker host.** Two runs on one Docker engine (two Linux runs, or a Linux run and `cargo test` on the Mac host) start and stop containers next to each other and make each other fail. So:

- run the real-Docker tests only through `just test-full` / `just test-linux`: `scripts/test-in-linux.sh` takes a lock (`/tmp/crabploy-test-docker.lock`) and waits while another run holds it (up to `CRABPLOY_TEST_LOCK_WAIT` minutes, default 60);
- every daemon a test starts has its own `server_id`, and the daemon labels the containers it makes with it (`crabploy.server`); its start-up sweep of leftover containers only touches its own, so one run's daemon never removes another run's containers;
- clean up by your own labels and names (`Leftovers`, `cleanup`), never with a global clean-up by name pattern.

The fast tier's list of daemon test files is in `scripts/test-fast.sh`. A new test file that needs no Docker goes on that list; one that needs Docker stays off it (the fast tier points the daemon's Docker client at nothing, so a test that needs Docker fails there instead of quietly getting slow).

Per-test times of the last full run are in `docs/spec/test-timings.md`.

### The dashboard in real browsers

`just e2e` (`scripts/dashboard-e2e.sh`) starts a daemon in the Linux test container, deploys a few test apps through its API and drives the dashboard it serves in Chromium (desktop) and WebKit (an iPhone), both at once. `just ui-e2e` runs it and then the Google and GitHub sign-in flows.

- **Changed only the dashboard?** Run `just ui-build`, then `just e2e --only 'logs|Server'` (a regex over the check names) or `just e2e --browser webkit`. The full run is the gate before you push.
- **The daemon binary is cached** per source (a hash of `crates/`, the built dashboard included, `Cargo.toml` and `Cargo.lock`) in the shared build volume, so a run on unchanged source starts it at once and a changed one rebuilds only our own crates, in seconds.
- **On GitHub** Playwright runs in its own Docker image (`scripts/playwright-node.sh`), so no job waits for Ubuntu's package mirror.
- **Screenshots** only when asked for: `CRABPLOY_E2E_SHOTS=/tmp/shots just e2e`. Nothing compares them.
- `DASH_E2E_KEEP=1` leaves the daemon running afterwards (port 18991).

### Fast tests

A test that waits for real time costs every run. So:

- **Wait for a condition, not a duration.** Poll and return the moment it holds (`Deadline`, `wait_until`, Playwright's `waitFor`), with a ceiling only as a timeout. For time-based behaviour, move a clock instead: `#[tokio::test(start_paused = true)]`, or the daemon's `State::advance_clock`.
- **`scripts/check-test-sleeps.sh`** (run by the fast tier) fails on a fixed pause over 50 ms in test code. A pause that is part of the scenario (an app that answers slowly, a stream with a gap) says so with `sleep-ok: <why>`.
- **Test daemons probe health every 50 ms** (`health_interval_ms = 50`) instead of the production 2 s, and give up on a never-healthy version after 10 s. Tests that run `crabployd init` call `fast_health_probes(&config)`.
- **Test images stop at once** (`STOPSIGNAL SIGKILL`): their process runs as PID 1 with no signal handler and would ignore Docker's SIGTERM, so every stop waited the whole grace period (10 s per swap, 30 s per recreate).
- **One owner per contract.** A behaviour is proven once, at its strongest boundary: the API's rules in Rust, what a person sees in the browser test. The browser test finds things by role and visible text, not by class names.

### Docker leftovers

Everything a test run makes on Docker is swept up by `scripts/sweep-test-docker.sh` at the start and the end of every real-Docker run (`scripts/test-in-linux.sh` and `scripts/dashboard-e2e.sh`, which hold the Docker test lock), whether the run passes, fails or is stopped. It removes containers whose `crabploy.server` label starts with `test-` (every test daemon's server id does) or is `dash-e2e`, containers named `crabploy-test-*` (but not the shared image registry) or labelled `crabploy.test=1`, and the networks and named volumes they used. A helper container a test starts itself gets `--label crabploy.test=1` or a `crabploy-test-` name.

Give each worktree its own Cargo build folder (the default `target/` inside it). Two worktrees of this repository that share one `CARGO_TARGET_DIR` can reuse each other's compiled crates (Cargo sees them as the same crate) and build or test code that is not in your worktree.

### Where tests live

- `crates/*/src/**` `#[cfg(test)]`: unit tests of one module.
- `crates/crabploy-appfile/tests/env_spec.rs`: our `.env.schema` reader against varlock's own (see below).
- `crates/crabploy/tests/golden.rs`: the CLI binary against a stand-in server (output, exit codes, what is sent).
- `crates/crabploy-proxy/tests/`: the proxy with stand-in backends (swaps, drains, limits, TLS, HTTP/2).
- `crates/crabployd/tests/`: the daemon. Files without Docker use the API in-process; the others run real containers, and the `*_e2e.rs` stories run the real binaries end to end.
- `crates/crabployd/tests/common/mod.rs` and `crates/crabploy-proxy/tests/common/mod.rs`: shared fixtures.

Each file in a crate's `tests/` is a **module of one test binary**, not a binary of its own (`autotests = false`; see "Disk and build time" below):

| Crate | Binary | Root file | What it holds |
|---|---|---|---|
| crabployd | `fast` | `tests/fast.rs` | the suites that need no Docker (the fast tier runs it) |
| crabployd | `docker` | `tests/docker.rs` | the suites against a real Docker engine (the full tier) |
| crabployd | `wrong_app` | `tests/wrong_app.rs` | alone: it reuses a freed container address, which parallel tests would take |
| crabploy-proxy | `proxy` | `tests/proxy.rs` | every proxy suite |
| crabploy | `cli` | `tests/cli.rs` | `golden.rs`, `self_upgrade.rs` |

- **New test file:** add `mod <file>;` to the right root file. A test in each root fails while a file in `tests/` belongs to no binary.
- **One suite:** filter by its module, `cargo test -p crabployd --test fast accounts::`, or in Linux `just test-linux -p crabployd --test docker engine::`.
- Shared helpers are `crate::common::...` (declared once, in the root file).

### Disk and build time

Measured on the Mac mini (2026-12-19): one worktree, `cargo clean`, then `just test-fast`; then every test binary (`cargo test --workspace --no-run`). The Linux volume is a clean `scripts/test-in-linux.sh --workspace --no-run`.

| | Before | After |
|---|---|---|
| Worktree after a clean `just test-fast` | 5.7 GB, 115 s | **1.8 GB**, 62 s |
| Worktree with every test binary built | 8.4 GB | **2.2 GB** |
| Linux volume (`scripts/test-in-linux.sh`), every test binary | 10.2 GB, 196 s | **1.5 GB**, 25 s (1.7 GB after a full run) |

Step by step (worktree, clean fast tier / every test binary): full debug info 5.7 / 8.4 GB, 115 s; line tables 3.7 / 5.8 GB, 104 s; one test binary per crate group 2.8 / 3.3 GB, 81 s; no incremental cache 1.8 / 2.2 GB, 62 s. A rebuild of the daemon's tests after a one-line edit: 2 s with the incremental cache, 5 s without.

What made the difference, each measured on top of the one before:
1. **Line tables instead of full debug info** (`[profile.dev] debug = "line-tables-only"`, and none for dependencies). Panics and backtraces still name the file and line; stepping through dependencies in a debugger does not work.
2. **One test binary per crate group** instead of one per file. Every binary linked all of the daemon's dependencies again: 39 links for the daemon alone.
3. **No incremental cache** (`incremental = false`). A rebuild after a small edit takes a few seconds longer.

Not adopted: a shared `CARGO_TARGET_DIR` (it lets worktrees test each other's code, see above). Optional on your machine: [sccache](https://github.com/mozilla/sccache) (`brew install sccache`, then `export RUSTC_WRAPPER=sccache`) caches compiled dependencies by content, so a new worktree's first build is faster without sharing a target folder. It does not shrink a worktree's own build folder. A faster linker (lld or mold in the Linux container) was not tried: with 14 test binaries instead of 60, linking is a small part of a build.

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
- **Other tests run at the same time.** Look only at your own app's containers, processes and images, never at a count for the whole machine. For a server you start as a process, take its port from `free_port()`. Docker gives a stopped container's address to the next one that starts, so an answer at an address does not say who answered.
- A test that creates containers cleans up even when it fails: `let _leftovers = Leftovers(app.clone());` (daemon tests).
- One behaviour per test, and a name that says it. Prefer the cheapest test that crosses the boundary that matters; keep slow real-Docker stories for what only they can prove.
- Browser checks in `docs-site/scripts/` wait for conditions too (`waitForFunction`, polling). Checks that measure time on purpose (autoplay, pacing) keep their timing, with a tolerance and a comment.

## The CLI reference

The CLI reference pages are generated: `docs-site/docs/crabploy-cli.mdx` from the clap definition in `crates/crabploy/src/cli.rs`, and `docs-site/docs/crabployd-cli.mdx` from `crates/crabployd/src/cli_help.rs`. Add a command or a flag there and run `just cli-docs`; CI fails if a committed page is stale.
