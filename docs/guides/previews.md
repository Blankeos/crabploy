# 🔖 Preview deployments

A preview is a temporary copy of an app, for one pull request. It has its own containers, volumes and host, and it deletes itself.

```sh
crabploy deploy --preview pr-42            # lives 7 days after its last deploy
crabploy deploy --preview pr-42 --ttl 12h  # 90s, 30m, 12h or 7d; between 5 seconds and 30 days
crabploy status                            # shows each preview and when it expires
crabploy cleanup --dry-run                 # what the server would delete right now
crabploy cleanup                           # delete the expired ones now
crabploy destroy myapp --preview pr-42     # remove one at once
```

## What a preview is
- **Name:** `myapp--pr-42`. A multi-service app becomes its own group (`shop--pr-42`) with its own private network.
- **Host:** the label as a subdomain, `pr-42.myapp.example.com`. An app with `domain = "auto"` gets a generated host that already contains the preview's name. An internal service stays internal.
- **Volumes:** named after the preview's own name, so a preview never touches the real app's data. A preview of an app with a database gets its own, empty database. To point a preview at an existing test database instead, set that in the environment of the deploy call.
- **Never protected:** previews expire, databases included.
- **Label rule:** lowercase letters, digits and dashes, 1 to 30 characters, not starting or ending with a dash.

## Expiry
- The server owns it. Every deploy of a preview sets its expiry to "now + lifetime", so a new push moves it forward.
- The server sleeps until the earliest expiry, deletes what is due (containers, route, volumes and records), and sleeps again. With no previews it does nothing.
- `cleanup` runs the same code as the timer. `--dry-run` lists exactly what the timer would delete at that moment.
- Only previews can expire. An app that is not a preview is never removed by cleanup, and a name belongs either to a preview or to an ordinary app: deploying with `--preview` over a production app's name is refused.
- A failed first deploy of a preview still gets an expiry, so it cannot be left behind.

## From CI
`examples/ci/preview.yml` is a GitHub Actions workflow: deploy on open and on every push, destroy when the pull request closes. It needs a server URL and an API key as secrets. The destroy step only tidies up sooner; the server would delete the preview at its expiry anyway.

## Certificates
Each preview host gets its own certificate. Let's Encrypt allows 50 new certificates per registered domain per 7 days (checked 2026-12-18, see `docs/spec/verified.md`), so many open pull requests on one domain can hit that limit. When issuing is blocked, the preview keeps working over plain HTTP and the proxy retries later; it does not fall back to a self-signed certificate. A wildcard certificate (DNS-01) would remove the limit and is not part of milestone 1. HTTPS for previews has been tested against a local ACME test server for ordinary hosts, not against the real Let's Encrypt.
