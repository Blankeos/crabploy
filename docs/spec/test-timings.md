# Test timings

One run of every test (`cargo test --workspace`, with per-test times), in the Linux container with real Docker (`just test-full`), on the Mac mini (OrbStack). Times are wall clock per test as libtest reports them; tests inside one file run in parallel, files run one after the other.

- Before the test audit (main at 641ccf9): 336 tests, all passing; the test files add up to 910 s, about 17 minutes with the build.
- After: the same 336 tests (none removed, see the audit below); 335 passed and the known flaky one failed (see the end); the test files add up to 831 s.

## Per file, slowest first

| File | Tier | Tests | Before (s) | After (s) |
| --- | --- | ---: | ---: | ---: |
| `crabployd tests/envs_e2e.rs` | full | 1 | 250.98 | 236.22 |
| `crabployd tests/build.rs` | full | 1 | 156.7 | 141.04 |
| `crabployd tests/ls_e2e.rs` | full | 1 | 101.88 | 101.21 |
| `crabployd tests/ports.rs` | full | 9 | 73.63 | 72.83 |
| `crabployd tests/engine.rs` | full | 17 | 60.29 | 60.88 |
| `crabployd tests/local_build.rs` | full | 3 | 79.46 | 42.15 |
| `crabployd tests/previews.rs` | full | 4 | 36.98 | 34.98 |
| `crabployd tests/e2e.rs` | full | 1 | 32.91 | 32.81 |
| `crabployd tests/previews_cli.rs` | full | 1 | 28.77 | 28.59 |
| `crabployd tests/restart.rs` | full | 1 | 22.29 | 22.2 |
| `crabployd tests/tls_pebble.rs` | full | 1 | 18.78 | 18.23 |
| `crabploy-proxy tests/behavior.rs` | fast | 13 | 6.11 | 6.1 |
| `crabployd tests/profiles_e2e.rs` | full | 1 | 5.28 | 5.2 |
| `crabployd tests/sessions_e2e.rs` | fast | 1 | 6.1 | 4.78 |
| `crabployd tests/docker.rs` | full | 3 | 3.97 | 4.37 |
| `crabploy-proxy tests/http2.rs` | fast | 7 | 3.09 | 3.11 |
| `crabployd tests/sessions_keys.rs` | fast | 7 | 2.71 | 2.73 |
| `crabployd tests/accounts.rs` | fast | 11 | 2.19 | 2.05 |
| `crabployd tests/roles.rs` | fast | 11 | 2.28 | 1.97 |
| `crabployd tests/roles_cli.rs` | fast | 1 | 2.11 | 1.91 |
| `crabployd tests/secrets_never_stored.rs` | fast | 1 | 1.36 | 1.31 |
| `crabploy-proxy tests/conformance.rs` | fast | 4 | 1.22 | 1.22 |
| `crabployd tests/envs_api.rs` | fast | 9 | 1.3 | 1.17 |
| `crabployd tests/e2e_accounts.rs` | fast | 1 | 1.63 | 1.14 |
| `crabployd (unit tests)` | fast | 50 | 0.0 | 0.7 |
| `crabployd tests/backups_api.rs` | fast | 3 | 0.61 | 0.56 |
| `crabploy-proxy tests/hardening.rs` | fast | 10 | 0.46 | 0.46 |
| `crabploy-proxy tests/routes.rs` | fast | 10 | 0.96 | 0.44 |
| `crabploy-proxy tests/tls.rs` | fast | 7 | 0.87 | 0.23 |
| `crabploy (unit tests)` | fast | 61 | 0.0 | 0.23 |
| `crabploy-types (unit tests)` | fast | 38 | 0.13 | 0.12 |
| `crabploy tests/golden.rs` | fast | 21 | 0.12 | 0.12 |
| `crabployd tests/lifecycle.rs` | fast | 2 | - | 0.11 |
| `crabploy-proxy (unit tests)` | fast | 4 | 0.06 | 0.05 |
| `crabployd tests/api_skeleton.rs` | fast | 4 | 0.05 | 0.02 |
| `crabployd tests/templates_smoke.rs` | full | 1 | 0.0 | 0.0 |
| `crabployd tests/lifecycle.rs` | fast | 1 | - | 0.0 |
| `crabployd tests/backups_s3.rs` | full | 6 | 0.0 | 0.0 |
| `crabployd tests/backups_e2e.rs` | full | 2 | 0.0 | 0.0 |
| `crabploy-types tests/app_names.rs` | fast | 2 | 0.0 | 0.0 |
| `crabploy-proxy tests/acme_renewal.rs` | fast | 4 | 0.01 | 0.0 |

## The 10 slowest tests

| Test | File | Time (s) |
| --- | --- | ---: |
| `server_envs_end_to_end` | `crabployd tests/envs_e2e.rs` | 236.217 |
| `building_on_the_server_works_end_to_end` | `crabployd tests/build.rs` | 141.043 |
| `ls_lists_apps_previews_failures_and_every_server` | `crabployd tests/ls_e2e.rs` | 101.208 |
| `rollback_works_for_a_service_with_ports` | `crabployd tests/ports.rs` | 72.827 |
| `an_internal_app_with_a_volume_is_reachable_by_name_and_keeps_its_data` | `crabployd tests/engine.rs` | 60.88 |
| `rollback_under_a_curl_loop_has_zero_failures` | `crabployd tests/engine.rs` | 46.011 |
| `a_broken_redeploy_starts_the_previous_version_again` | `crabployd tests/ports.rs` | 44.598 |
| `a_udp_only_service_passes_the_running_check_and_a_crash_is_rejected` | `crabployd tests/ports.rs` | 42.456 |
| `an_image_built_here_is_uploaded_loaded_and_swapped_in` | `crabployd tests/local_build.rs` | 42.152 |
| `a_redeploy_replaces_the_service_with_a_short_gap` | `crabployd tests/ports.rs` | 40.541 |

## Why the slow ones are slow

All of the slowest tests are end-to-end stories with real Docker. Each deploy in them starts a real container, waits for its health check, swaps traffic and drains the old one (several seconds each), and the stories run many deploys on purpose:

- `server_envs_end_to_end` (about 20 deploys and restarts, a server-side build, a backup and a restore on a fresh server), `building_on_the_server_works_end_to_end` (real BuildKit builds, two builds queued, a build cancelled, one stopped at a 25 s time limit), `ls_lists_apps_previews_failures_and_every_server` (two daemons, several apps and previews) and `an_image_built_here_is_uploaded_loaded_and_swapped_in` (local buildx builds and uploads).
- The `ports.rs` tests deploy services with raw TCP/UDP ports, which are replaced stop-then-start (two containers cannot hold the same host port) and checked over raw TCP and UDP; nine such stories, several with failures on purpose.
- `engine.rs` has 17 tests that run in parallel; the file takes as long as its slowest test (a database with a volume).

They prove what only a real daemon with real containers can (zero failed requests across a swap, a rollback without a rebuild, data surviving a restore), so they stay in the full tier, which runs once per piece of work, on pull requests and nightly, not on every change.

## The flaky test, fixed

`status_notices_an_app_that_stops_and_one_that_comes_back` (engine.rs) used to pass alone and sometimes fail in the full run. Two causes, both in the product: `status` and the proxy kept a container's address from its deploy while Docker can give a restarted container a new one (fixed in de6436a, "engine: follow containers that come back on a new IP"), and a daemon's start-up sweep removed leftover containers of any Crabploy daemon on the Docker host, including another test run's (now each daemon only sweeps its own, labelled with its `server_id`). With both, the full run passed: 340 tests, 0 failed, 860 s of tests (1057 s with a cold build).

## The audit (test-audit skill)

- **Fixed sleeps:** 31 pauses in the Rust tests that waited a guessed time were replaced with bounded waits on the real state (shared helpers `wait_until`, `Deadline`, `Loop::wait_for_more`, `Loop::wait_for_body`, `next_second`), one redundant pause was removed, and 10 fixed pauses in the browser checks became condition waits. Sleeps that are part of a scenario (a slow app, a gap in an event stream, a version that turns healthy late) stay, marked in a comment; the ACME renewal tests run on tokio's paused clock; one negative check keeps a 3 s window, with the reason written next to it.
- **Duplicates and test-only seams:** none removed. The overlapping-looking pairs prove different boundaries: the API in-process (`roles.rs`, `envs_api.rs`, `sessions_keys.rs`, `previews.rs`) and the same feature through the real binaries (`roles_cli.rs`, `envs_e2e.rs`, `sessions_e2e.rs`, `previews_cli.rs`); the proxy's swap with stand-in apps (`behavior.rs`) and the engine's swap with real containers (`engine.rs`). Two production hooks used by tests were kept on purpose: the daemon's clock offset (`State::advance_clock`, the injectable clock for expiry) and `Router::inflight`, the in-flight count the drain is built on.
- **Clean-up on failure:** a `Leftovers` guard removes an app's containers even when a test fails before its own clean-up.
