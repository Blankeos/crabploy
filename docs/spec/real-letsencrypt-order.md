# Real Let's Encrypt order (task P1)

Status: **built, not verified.** The ACME code is verified against Pebble (Let's Encrypt's test server). This page is the checklist for the one thing that needs a public machine: a real order, first against Let's Encrypt **staging**, then production.

## What you need

- A server with a public IPv4 address, ports 80 and 443 open to the internet, and the Crabploy server installed (see the install guide).
- A DNS name you control, with an `A` record pointing to that server. Or a generated name (`domain = "auto"`), which is `<app>.<ip-with-dashes>.sslip.io`; the shared rate limit applies to it (ADR 0023).

## Steps (staging first)

1. Point the DNS name at the server and wait until it resolves:
   `dig +short app.example.com` prints the server address.
2. Run the daemon against the staging directory, with a real contact address:
   `crabployd run --acme-directory https://acme-staging-v02.api.letsencrypt.org/directory --email you@yourdomain.com`
   (or set `acme_directory` and `acme_email` in `server.toml`).
3. Deploy a small app with `domain = "app.example.com"` in `crabploy.toml`.
4. Check issuance in the daemon log: a line `acme: app.example.com: certificate serial ... installed`.
5. Check what is served:
   `echo | openssl s_client -connect app.example.com:443 -servername app.example.com 2>/dev/null | openssl x509 -noout -issuer -dates -serial`
   The issuer names a staging CA ("(STAGING)"). Browsers will not trust it; use `curl -k`.
6. Check the redirect: `curl -sI http://app.example.com/` answers `308` with a `location` starting with `https://`.
7. Check that an unknown name gets no certificate:
   `echo | openssl s_client -connect <server-ip>:443 -servername not-served.example.com 2>&1 | head` shows a handshake failure, not a certificate.
8. Restart the daemon (`systemctl restart crabployd`), then repeat step 5: the same certificate is served at once, and `acme-account.json` in the data directory is unchanged.
9. Renewal: staging certificates last 90 days and renew with a third of the lifetime left. To see a renewal without waiting, delete nothing; instead check the log for the planned renewal time, or run the Pebble proof (`crates/crabploy-proxy/scripts/prove-acme.sh`), which uses short-lived certificates.
10. Rate limits: do not repeat the order many times against production. Staging has much higher limits. Record any `rateLimited` error and how long the daemon waited before retrying (it waits at least an hour after a rate limit).

## Switch to production

Remove the `--acme-directory` override (the default is production), restart, and repeat steps 4 to 8 with `curl` (no `-k`): the issuer is "Let's Encrypt" and browsers trust it.

## What to record

The date, the server address, the DNS name, the issuer line from step 5, and any error line from the log. If an order fails, the daemon prints the failure kind and a hint (DNS record, port 80, rate limit); fix the proxy if the cause is on our side.
