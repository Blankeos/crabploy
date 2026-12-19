# 0041. Preview addresses without DNS setup

- Status: ✅ Accepted
- Date: 2026-12-19

## Context
A preview's address is `<label>.<app domain>`, like `pr-3.myapp.example.com` (ADR 0005). That needs a wildcard DNS record, `*.myapp.example.com`, pointing at the server, which a new user has no reason to know about. Without it the link that push-to-deploy posts on the pull request (ADR 0037) is dead. Previews must work out of the box; a nicer address can be something the user opts into, and Crabploy should say how.

## Decision
**On each preview deploy, the server checks DNS and picks a working address.** For each of the preview's own hosts (its `domain` and route hosts), the server asks the system resolver (3 seconds at most) whether the host resolves to its `public_ip`:

- **It does:** the preview keeps its own host, as before.
- **It does not** (no record, a record elsewhere, or a Cloudflare-proxied record, whose addresses are Cloudflare's): the host is swapped for a generated one under the wildcard DNS provider of ADR 0023: `pr-3.myapp.example.com` becomes `pr-3-myapp-example.203-0-113-10.sslip.io`. The host it wanted is kept in the stored spec (`wanted_host`, set only by the server).

The generated name depends only on the host and the IP, so services of one multi-service preview that share a host get the same generated host, and their path routes keep working together. The top-level domain is dropped to keep it short; a double dash never appears (Let's Encrypt refuses `ab--` style labels); a label over 63 characters is cut and ends in a short hash of the host.

**It switches back by itself.** The check runs on every deploy, not on a timer: once the record exists, the next push (or `crabploy deploy --preview`) gives the preview its own host, and the hint disappears.

**One hint, where people already look**, built from `wanted_host` and `public_ip`, the same words everywhere ("Want pr-3.myapp.example.com? Add DNS: *.myapp.example.com A 203.0.113.10 (DNS only, not proxied)"):
- the pull request comment, with a link to the docs;
- the last line of `crabploy deploy --preview` (`dns_hint` in the result);
- `crabploy git connect`, from one lookup of `pr-1.<app domain>` (the wildcard would cover it);
- the app's Previews tab in the dashboard (`dns_hint` in `status`), once for the app, not per preview.

**The wildcard is a second record.** It does not cover the bare name, so every hint says to keep the app's own record and add `*.<domain>` next to it (a real user replaced one with the other and took the app offline).

**The Previews tab always says which addresses previews get** (`GET /v1/apps/{app}/preview-dns`, Status permission), read live from DNS on each request, with nothing stored: a check mark when `*.<domain>` points here, or the record to add and **Check again**.

**"Live" waits for the certificate.** A new preview host serves before its Let's Encrypt certificate exists, so a push-to-deploy comment and commit status say "Securing the address…" until the certificate store has one (at most 3 minutes), then "Live". After 3 minutes they say it is deployed but HTTPS is not ready yet, and why to look in the log.

**Without `public_ip`** nothing changes: there is no generated address to give, so previews keep their own hosts and need the record, as before.

## Facts checked (2026-12-19)
- `sslip.io` is **not on the Public Suffix List** (the whole list, 353,850 bytes, read and searched; nor `nip.io`). Every generated name therefore counts against one shared Let's Encrypt limit for `sslip.io` (ADR 0023: raised for that domain, second-hand). The naming pattern does not change that: any name under `sslip.io` shares it. The user's own record avoids it, which is one more reason the hint exists.
- Cloudflare's free certificate covers one level below a zone (`*.example.com`), so `pr-3.myapp.example.com` must be **DNS only** (grey cloud): the server then gets its own certificate per preview over HTTP-01.

## Consequences
- ➕ A preview link works from the first pull request, with no DNS knowledge.
- ➕ No DNS provider integration and no API token: one record, added once per app.
- ➖ A generated name shows the server's IP and the app name in public certificate logs (ADR 0023's privacy note); the docs say so.
- ➖ A record pointing elsewhere on purpose (a proxy in front) is treated as missing. Such a setup has to serve the preview's own host itself.

## Alternatives considered
- **Always generated addresses for previews:** works, but the nicer address would never come.
- **A Cloudflare (DNS provider) integration that adds the record:** a token with DNS write access on the server for one record a user adds in a minute. Not now; possible later together with a wildcard certificate.
- **Checking with an HTTP request to the host** instead of DNS: would see through proxies, but slower and needs the route in place before the deploy; DNS is enough for the common case.
