# 0021. Conformance tests from existing proxies

- Status: ✅ Accepted (2026-12-17: reuse of existing proxies' tests was considered, and the licensing question was checked)
- Date: 2026-12-17

## Context
Our own proxy (0012) has to behave correctly in a lot of small ways: drain old connections, reject broken targets, route hosts, handle WebSockets, and so on. kamal-proxy and Haloy already have test suites that encode those behaviors. Reusing their ideas is the cheapest way to avoid rediscovering the same bugs. Whether that is legally safe depends on the licenses, which are checked below.

## Is it dangerous? (short answer: no, if we stay on permissive licenses and keep credit)
Licenses read from the actual repos on 2026-12-17 (not legal advice, just what the files say):

| Project | License | Evidence |
|---|---|---|
| kamal-proxy | **MIT**, Copyright 37signals, LLC | `MIT-LICENSE` file in the repo |
| Haloy | **MIT**, Copyright 2025 Andreas Meistad | `LICENSE` file in the repo |
| Traefik | MIT | GitHub license API |
| Caddy | Apache-2.0 | GitHub license API |
| Pingora | Apache-2.0 | GitHub license API |

- **MIT** allows copying and adapting, as long as the copyright and license notice stays with whatever we copy.
- **Apache-2.0** also allows it, but adds notice rules (keep the license and say what changed). Not needed unless we copy from Caddy or Pingora.
- ⚠️ **The real danger zone** is code under copyleft licenses (GPL, AGPL). We do not copy from those. If we ever look at a project that isn't clearly MIT/Apache/BSD, we check its LICENSE file first.

## Decision
1. **Use the upstream tests as a behavior specification, not as files to paste.** For each behavior worth keeping, we write our **own Rust test** (mostly black-box: start the proxy, send requests, observe). The idea and the scenario come from upstream, the code is ours.
2. **Where we literally adapt a test, fixture or table**, we keep attribution: a `THIRD_PARTY_NOTICES.md` at the repo root lists the upstream project, license and copyright line, plus the full license text. The adapted test also carries a short comment pointing to the upstream test name.
3. **Only MIT/Apache-2.0/BSD-style sources.** Anything else needs the owner's explicit approval first.
4. **Don't inherit upstream design assumptions.** Their tests encode *their* design (for example kamal-proxy's writer-affinity or rollout-percentage features, or Haloy's Docker/API assumptions). We port a behavior only if it matches a decision we made. The table below marks each group *port*, *maybe later* or *skip*.
5. **The checklist below is the slice 1 conformance list** for 0016. A group counts as done when we have our own passing test for it on the real proxy.

## 📋 Behavior checklist (survey of kamal-proxy `3d5e0fb` and Haloy `b73c78e` test suites)
Survey method: test names and groupings only. I did not read every test body, so each row needs a closer read when we port it.

| Group | What must hold | Upstream examples | Plan |
|---|---|---|---|
| **Zero-downtime swap** | New target must become healthy before traffic moves; a failing target is never swapped in; old traffic keeps working | kamal-proxy `TestRouter_DeployService`, `TestRouter_DeploymentsWithErrorsDoNotUpdateService`, `TestRouter_ServiceFailingToBecomeHealthy`, `TestLoadBalancer_WaitUntilHealthy`, `TestTarget_AddedTargetBecomesHealthy` | 🟢 Port (slice 1) |
| **Draining** | In-flight requests finish within a timeout; slow ones are cancelled after it; hijacked connections (WebSocket) close immediately | kamal-proxy `TestTarget_DrainWhenEmpty`, `...RequestsThatCompleteWithinTimeout`, `...RequestsThatNeedToBeCancelled`, `...HijackedConnectionsImmediately`; Haloy `TestShutdown_ForceClosesWebSocketTunnels` | 🟢 Port (slice 1) |
| **Health checks** | Success, retry then success, timeout, error status, connection refused, cancelled context, custom Host header | kamal-proxy `health_check_test.go`; Haloy `checker_test.go` (`...SuccessAfterRetries`, `...AllRetriesFail`, `...Timeout`) | 🟢 Port (slice 1) |
| **Health monitoring over time** | Detect unhealthy, detect recovery, targets can change at runtime | Haloy `monitor_test.go` (`DetectsUnhealthy`, `DetectsRecovery`, `DynamicTargets`) | 🟢 Port (slice 1, simple version) |
| **Host routing** | Multiple hosts on one port, unknown host handled, reusing/changing a host, wildcard subdomains, alias redirects to canonical host | kamal-proxy `TestRouter_RoutingMultipleHosts`, `...DeployServiceUnknownHost`, `...ChangingHostForService`, `...TargetsAllowWildcardSubdomains`, `...CanonicalHostRedirect`; Haloy `TestHTTPSHandler_RedirectsAliasToCanonical` | 🟢 Port the basics (slice 1); wildcards 🟡 later |
| **Path-based routing** | Prefix routing, strip prefix, cleaned path | kamal-proxy `TestRouter_PathBasedRouting*` | 🟡 Maybe later (not needed for milestone 1) |
| **Forwarding correctness** | `X-Forwarded-*` headers, hop-by-hop headers stripped, request body streams through, no unrequested compression, early hints, trailers, `CONNECT` rejected | kamal-proxy `TestTarget_XForwardedHeaders*`, `...PreserveTargetHeader`; Haloy `TestForwardHTTP_*`, `TestProxyToBackend_DoesNotNegotiateCompression`, `...RequestBody` | 🟢 Port (slice 1) |
| **Client cancels** | A cancelled request is handled cleanly (kamal-proxy reports status 499) | kamal-proxy `TestTarget_CancelledRequestsHaveStatus499` | 🟢 Port |
| **WebSockets and SSE** | Upgrade works, streams, disconnects cleanly | kamal-proxy `TestTarget_ServeWebSocket`, `...ServeSSE`; Haloy `websocket_test.go` | 🟢 Port (apps like Chatwoot use them) |
| **Dial failover** | If a backend refuses a connection, try another; body still streams | Haloy `TestProxyToBackend_DialFailover`, `...StreamsBodyAfterDialFailover` | 🟡 Maybe later (we deploy one target per app at first) |
| **TLS: certs** | Load cert from disk, reject bad key, SNI match (exact, alias, wildcard), reject malicious SNI, never serve a cert for an unknown domain | kamal-proxy `cert_test.go`; Haloy `certs_test.go` (`...RejectsMaliciousSNI`, `...DoesNotServePreloadedUnknownCertificate`, `...RejectsEscapingSymlink`) | 🟢 Port (security-relevant) |
| **TLS: redirects and policy** | HTTP redirects to HTTPS, HTTP allowed only when configured, AEAD-only ciphers, TLS 1.2 vs 1.3 policy | kamal-proxy `TestService_RedirectToHTTPSWhenTLSRequired`, `TestServer_HTTPSRejectsCBCCipherSuites`, `TestServer_TLSPolicy` | 🟢 Redirect + modern ciphers; 🟡 policy knobs later |
| **TLS: Let's Encrypt automation** | Issue on demand only for hosts we serve; do not issue for random hostnames | kamal-proxy `tls_on_demand_test.go` | 🟡 Mostly later, but the "only for known hosts" rule is 🟢 |
| **Pause / stop** | Pause holds requests, resume, health check still answers while paused | kamal-proxy `pause_controller_test.go`, `TestService_ReturnSuccessfulHealthCheckWhilePausedOrStopped` | 🔴 Skip for milestone 1 |
| **Buffering and body limits** | Max request/response sizes, buffering to disk | kamal-proxy `TestTarget_EnforceMaxBodySizes`, buffer middleware tests | 🔴 Skip (maybe one simple body-size limit later) |
| **Load balancing, writer affinity, rollouts** | Multi-target balancing, read/write splitting, percentage rollouts | kamal-proxy `load_balancer_test.go`, `rollout_controller_test.go` | 🔴 Skip (not in our design) |
| **State survives restart** | Saved routes restore after a restart | kamal-proxy `TestRouter_RestoreLastSavedState`, `TestService_MarshallingState`; Haloy `TestStartAndShutdown` | 🟢 Port (daemon restart must not drop routes) |
| **Start/stop errors** | Port already bound returns a clear error; clean shutdown | Haloy `TestStart_BindErrorIsReturned`, `TestStartAndShutdown` | 🟢 Port |

## ✅ Conformance sweep for slice 1 (task S1.15, 2026-12-18)
Every 🟢 row now maps to our own passing tests. Names are in `crates/crabploy-proxy/tests/` (proxy, runs anywhere), `crates/crabployd/tests/` (daemon with real Docker, run in Linux: `scripts/test-in-linux.sh`) and `crates/crabploy/tests/` (client). No upstream test code was copied, so nothing needed adding to `THIRD_PARTY_NOTICES.md`.

| Group | Our tests | Notes |
|---|---|---|
| Zero-downtime swap | proxy: `swap_under_continuous_load_has_zero_failed_requests`, `unhealthy_target_is_rejected_and_the_old_one_keeps_serving`, `target_that_becomes_healthy_after_a_few_retries_is_swapped_in`; daemon: `deploy_during_a_curl_loop_has_zero_failures`, `broken_image_is_rejected_and_the_old_version_keeps_serving`, `crashing_image_is_rejected_fast_with_its_last_logs`, `unpullable_image_is_rejected_as_pull_failed` | ✅ with real containers and a real registry |
| Draining | proxy: `drain_lets_an_inflight_request_finish_before_the_swap_returns`, `drain_gives_up_after_the_timeout_and_reports_what_it_abandoned` | ✅. **Differs from kamal-proxy:** a WebSocket is not closed at once on a swap; it keeps its slot until it closes or the drain timeout (30 s) ends |
| Health checks | proxy: `probe_succeeds_on_2xx`, `probe_reports_error_status_refused_connection_and_timeout`, `target_that_becomes_healthy_after_a_few_retries_is_swapped_in`; daemon: `crashing_image_...` (container exit is noticed in one probe interval) | ✅. Cancelled-context and custom-Host-header cases do not apply to our design |
| Health monitoring over time (simple) | daemon: `status_notices_an_app_that_stops_and_one_that_comes_back` | ✅ simple version: `status` probes on request. No background monitor (by design, ADR 0020) |
| Host routing (basics) | proxy: `two_hosts_one_port_reach_two_backends_and_unknown_host_is_a_clean_404`, `sni_picks_the_right_cert_and_routes_by_host`; daemon: every deploy test (re-deploying a host swaps it) | ✅. Wildcards and aliases are later |
| Forwarding correctness | proxy: `forwarding_adds_x_forwarded_strips_hop_by_hop_and_adds_no_compression`, `large_request_body_streams_through_unchanged`, `connect_method_is_rejected`, `bad_gateway_when_the_app_dies_after_it_was_accepted` | ✅. Early hints and trailers are not tested |
| Client cancels | proxy: `client_cancel_releases_the_inflight_slot` | ✅ the slot is freed; we do not report a 499 status |
| WebSockets and SSE | proxy: `upgrade_connections_are_spliced_both_ways`, `server_sent_events_reach_the_client_as_they_are_produced` | ✅ |
| TLS: certs | proxy: `sni_picks_the_right_cert_and_routes_by_host`, `unknown_sni_and_missing_sni_never_get_a_certificate`, `a_renewed_cert_is_served_to_new_connections_without_a_restart`, `certificates_survive_a_restart_and_broken_files_are_skipped`; daemon: `certificates_are_issued_served_redirected_and_reused_after_a_crash` (Pebble) | ✅. Wildcard SNI later |
| TLS: redirects and policy | proxy: `http_redirects_to_https_only_once_a_cert_exists`; daemon (Pebble test) checks the 308 | ✅. AEAD-only ciphers hold **by construction**: rustls does not implement CBC suites, so there is nothing to test |
| TLS: Let's Encrypt, known hosts only | proxy: `acme_challenges_are_answered_only_for_hosts_we_serve`; daemon (Pebble): no certificate for an unknown name; the renewal loop only orders for routed hosts | ✅ against Pebble. 🟡 A real Let's Encrypt order is task P1 |
| State survives restart | daemon: `kill_9_mid_deploy_leaves_the_old_version_serving_and_nothing_orphaned`, `certificates_are_issued_served_redirected_and_reused_after_a_crash` | ✅ with a real `kill -9` |
| Start/stop errors | daemon: `a_port_that_is_already_bound_is_a_clear_error_not_a_hang`, `sigterm_stops_the_daemon_cleanly` | ✅ |

Rows left 🟡 or 🔴 above are unchanged.

## Consequences
- ➕ We start from years of discovered edge cases instead of rediscovering them.
- ➕ Clear, honest attribution, and a license-safe rule: permissive sources only.
- ➖ Porting takes real effort: each row means reading upstream tests and writing a Rust equivalent. It is part of slice 1's cost (see 0016).
- ➖ Table is a survey by test name; some rows will turn out bigger or smaller than they look.

## Alternatives considered
- 📋 **Paste the Go tests and translate line by line.** Possible under MIT with notices, but the tests are tied to Go internals and to upstream's design. Writing our own black-box tests is cleaner and tests our proxy, not theirs.
- 🚫 **Write tests from scratch with no reference.** Misses edge cases others already hit.
- 🔌 **Run upstream's Go tests against our proxy.** Their tests call Go code directly, so that isn't possible for the unit tests. A possible later idea: black-box scenario tests that work against any proxy.
