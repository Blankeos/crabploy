# ✅ Verified outside facts (task F3)

Each fact has a source and the date it was checked. "Not verified" means exactly that.

## varlock `.env.schema` syntax (checked 2026-12-18)
Source: varlock docs via Context7 (`varlock.dev/guides/schema`, `varlock.dev/env-spec/reference`).
- Config items are plain dotenv lines: `NAME=value` (the value may be empty or a default).
- Comments start with `#`. A comment line that **starts with `@`** carries decorators (`# @required @sensitive`). They attach to the item right below them. A blank line or a divider (`# ---`) detaches a comment block.
- A commented-out item (`# KEY=value`) is a regular comment, **not** an item.
- The header (before the first item) may hold root decorators such as `@currentEnv`, ended by a blank line or `# ---`.
- **What this means for us (spec Choice 2, option B):** reading the names from `.env.schema` is a line scan: skip blank and `#` lines, and for every other line take the text before the first `=` (allowing an optional `export ` prefix) if it looks like `[A-Za-z_][A-Za-z0-9_]*`. Values always come from the process environment that `varlock run` fills. We do **not** parse decorators.
- Not verified: multi-line values (an unclosed quote continuing onto the next line). A scan could mistake a continuation line for an item. Mitigation: only accept lines that match the name pattern followed by `=`.

## Let's Encrypt production rate limits (checked 2026-12-18)
Source: https://letsencrypt.org/docs/rate-limits/ (page says "Last updated: August 5, 2026").

| Limit | Value |
|---|---|
| New orders per account | 300 per 3 hours |
| New certificates per registered domain | 50 per 7 days (global, overrides available) |
| New certificates per exact set of identifiers (the duplicate limit) | 5 per 7 days (no overrides) |
| Authorization failures per identifier per account | 5 per hour |
| Consecutive authorization failures per identifier per account | 1,152 (refills 1 per day) |
| New accounts per IP | 10 per 3 hours |

- Renewals coordinated through ARI are exempt from all rate limits.
- Staging has "significantly higher" limits; the numbers are on a separate page that was **not** fetched.
- **What this means for us:** one HTTP-01 cert per app host is fine for a normal server. Previews (slice 3) use **50 certs per registered domain per 7 days**, so a busy repo opening many PR previews can hit the limit. The wildcard-cert follow-up (DNS-01) is therefore a real need for previews, not a nicety. Also: the daemon must never retry a failing host in a tight loop (the 5 failures per hour rule); the spike already waits between retries.

## Crate choices
- **ACME:** `instant-acme` 0.8.6, verified in the proxy spike (ADR 0012): the Context7 docs describe a newer API than the published 0.8.6; we follow the crate's source.
- **Docker API:** we talk to the Docker Engine HTTP API over its unix socket with `hyper`, which is already in the tree for the proxy. We write about 300 lines of client instead of adding `bollard`. This is a deliberate choice to keep dependencies and idle RAM small (ADR 0020). `bollard` was **not evaluated** in detail (size, license, maintenance); revisit if our client grows painful.
- **SQLite:** `rusqlite` with the `bundled` feature (docs checked via Context7 on 2026-12-18; the current README shows version 0.43). `bundled` compiles SQLite into the binary, so there is no system dependency.
- **CLI parsing (client only):** `clap` with the derive API (docs checked via Context7 on 2026-12-18). The daemon does not use `clap`; it has a tiny hand-written argument parser to stay small.
- **Keychain (slice 2, not slice 1):** `keyring` (keyring-rs, "keyring" on crates.io) is the likely choice; **not verified** (maintenance, license, and whether it needs a Secret Service on a headless Linux box). Slice 1 stores the token in an owner-only file, as ADR 0010 allows. The keychain moves to slice 2 and gets verified then.

## Wildcard DNS providers and Let's Encrypt (checked 2026-12-18)
Sources: nip.io home page, letsencrypt.org/docs/rate-limits ("Last updated: August 5, 2026"), the Public Suffix List. Full table and caveats in [ADR 0023](../adr/0023-generated-domains-wildcard-dns.md).
- `<name>.<ip-with-dashes>.nip.io` and `.sslip.io` resolve to the embedded IP; the two are documented as interchangeable.
- HTTP-01 certificates for single names are documented as working; wildcard certificates are not.
- Let's Encrypt counts certificates per registered domain, found with the Public Suffix List. Neither provider domain was found on that list in the parts read, so all their users share one limit (raised to 250,000 per the nip.io page; that figure is second-hand).
- Not verified: a real issuance through Crabploy, the sslip.io page itself (the fetch returned a redirect), `traefik.me`, and Let's Encrypt IP-address certificates.
