# 0023. Generated domains (wildcard DNS)

- Status: ✅ Accepted for plain HTTP routing; 🟡 TLS for these names is built the normal way but **not yet verified against real Let's Encrypt** (task N9)
- Date: 2026-12-18

## Context
Testing on a bare VPS should not require owning a domain. Dokploy solves this with `traefik.me`, a wildcard DNS name that resolves to the IP written inside the hostname. `sslip.io` and `nip.io` do the same thing.

## Decision
- **`domain = "auto"`** in `crabploy.toml` asks the server for a generated hostname: `<app>.<ip-with-dashes>.<provider>`, for example `ledger.203-0-113-10.sslip.io`. It is routed by our proxy like any other domain and gets a certificate through the normal ACME path.
- An **empty or missing `domain` keeps its meaning: an internal app** (a database, a worker), with no route. Generated domains are opt-in on purpose, so a database is never exposed by accident.
- The server needs its **public IPv4 address**: `public_ip` in `server.toml`. The installer detects it (the source address of the default route) and refuses private, loopback, link-local and carrier-grade-NAT addresses; `--public-ip` overrides it. Without `public_ip`, `domain = "auto"` is a clear error and nothing is created.
- The installer accepts **`--host auto`**, which names the API itself `deploy.<ip-with-dashes>.<provider>`, so a first test needs no DNS at all.
- The **provider is one constant** (`PROVIDER` in `crates/crabployd/src/wildcard_dns.rs`), currently `sslip.io`. The installer asks the binary for the name (`crabployd generated-host`), so the provider is not repeated in shell.
- **IPv4 only** for now. IPv6 names exist at the provider but have extra rules (dashes only, no trailing dash); not needed yet.

## What was verified (2026-12-18) and what was not
| Fact | Source | Status |
|---|---|---|
| A name with the IP embedded, with dashes or dots, and any prefix before it (`app.1-2-3-4.nip.io`), resolves to that IP; `nip.io` and `sslip.io` are documented as interchangeable | nip.io home page | ✅ read |
| Let's Encrypt certificates for individual names under these domains work with the **HTTP-01** challenge; **wildcard certificates are not available** | nip.io home page | ✅ read, not tried against Let's Encrypt |
| The shared limit was raised from 50 to 250,000 certificates (a request for 500,000 was declined), and the page itself suggests `sslip.io`, an IP-address certificate, or another service when a request is rate limited | nip.io home page | ✅ read (second-hand: not confirmed on a Let's Encrypt page) |
| Let's Encrypt limits **50 new certificates per registered domain per 7 days**, across all accounts, and finds the registered domain with the **Public Suffix List**; overrides are per registered domain and take weeks | letsencrypt.org/docs/rate-limits, "Last updated: August 5, 2026" | ✅ read |
| **Neither `sslip.io` nor `nip.io` is on the Public Suffix List** | publicsuffix.org list, read in parts | ✅ not found in the parts read; about 190 KB of the 351 KB file was not read verbatim, and those parts are unlikely to hold these names |
| Operators and terms: run by two individuals, no usage policy, no availability promise; abuse reports to a stated address; nameservers in Singapore, the USA and Poland; source on GitHub, license not stated | nip.io home page | ✅ read |
| The `sslip.io` home page itself | sslip.io | ❌ the fetch only returned a redirect to nip.io, so its own statements were not read |
| A real certificate for a generated name from Let's Encrypt, end to end through our daemon | needs a public VPS | ❌ **not done** (task N9) |
| Let's Encrypt IP-address certificates as an alternative that avoids the shared limit | linked from the nip.io page | ❌ not checked |

## What the shared limit means
Because the provider's domain is not on the Public Suffix List, **every user of that provider counts against one registered domain**. The provider got a very large override, but it is a shared resource: when it is exhausted, issuance fails for everyone until it refills, and nothing in Crabploy can fix that. The duplicate-certificate limit (5 per week for the exact same name) is not an issue for redeploys, because a redeploy keeps the same hostname and certificate.

## Failure mode
- **No certificate yet or issuing fails: the app keeps serving over plain HTTP** on its generated hostname. The proxy only redirects HTTP to HTTPS for a host that already has a certificate, so a failed order never breaks the site. There is **no self-signed fallback**: it would train people to click through browser warnings and would break clients that verify certificates.
- The daemon waits 15 minutes before asking again for the same host (Let's Encrypt allows 5 failed validations per host per hour). The reason is in the daemon log. Showing certificate status in `crabploy status` is task N7.
- If the provider's DNS is down or rate limited, apps still run and can be reached by IP with a `Host` header; DNS-dependent steps (certificates, browsers) wait for it. For anything that matters, use a real domain: a generated domain is for testing and for apps that do not need their own name.

## Privacy note
The generated name contains the server's IP and the app name, and Let's Encrypt publishes issued certificates in public Certificate Transparency logs. Anyone can see that name. Do not use a generated domain for something whose existence should stay private.

## Consequences
- ➕ A first deploy on a bare VPS works with no DNS, one paste, and `domain = "auto"`.
- ➖ A third-party DNS service becomes part of the path for these names, with no promise of availability.
- ➖ The certificate part is unproven until N9, so treat HTTPS on generated names as unverified.

## Alternatives considered
- **A self-signed certificate fallback:** rejected, see above.
- **Running our own wildcard DNS:** more control and no shared limit, but it needs a domain, nameservers and operations. Not for now.
- **Generated names for every app without a `domain`:** rejected; it would expose internal apps.
- **A different provider (`nip.io`, `traefik.me`):** one-line change of `PROVIDER`; the facts above would need to be re-read for it (`traefik.me` was not checked at all).
