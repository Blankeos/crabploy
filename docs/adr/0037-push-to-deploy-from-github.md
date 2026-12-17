# 0037. Push to deploy from GitHub, through the server's own GitHub App

- Status: ✅ Accepted
- Date: 2026-12-18
- Builds on [ADR 0028](0028-build-on-the-server.md) (the server builds from a context), [ADR 0029](0029-environment-variables-two-ways.md) (server envs with production and preview targets) and [ADR 0033](0033-crabploy-toml-cleanup-and-build-modes.md) (the app file)

## Context
Until now a deploy was always started by someone running `crabploy deploy`: on a laptop, or in a CI job (the GitHub Action samples). Vercel and Dokploy offer one more way that needs no CI at all: connect a repository once, then every push to its main branch deploys, and every pull request gets a preview deployment with its address posted on the pull request. Crabploy already has the pieces on the server side: builds from a context (ADR 0028), previews with a lifetime, server envs per target. What was missing is a way for GitHub to tell the server about pushes, and for the server to read the code.

Two ways were weighed:
1. **A deploy key and a webhook per repository**, pasted into GitHub's settings by hand. No GitHub App, but two copy-paste steps per repository, a long-lived SSH key per repository on the server, a webhook secret to paste, and no way to report back on GitHub (statuses, comments) without also storing a personal access token.
2. **A GitHub App owned by the server**, registered from a manifest in one click. Dokploy does the same. The app is installed on the repositories the person picks; GitHub delivers their events to one webhook URL; the server reads code with short-lived installation tokens and has the permissions to post commit statuses and pull request comments.

## Decision
**One way: a private GitHub App per server, registered from a manifest.**

**Setup (`crabploy git setup`, the Owner, once).** The CLI asks the server for a one-time link (`POST /v1/github/setup`, valid 30 minutes) and opens it. The page posts a pre-filled manifest to GitHub (`/settings/apps/new`, or `/organizations/<org>/settings/apps/new` with `--org`) with an unguessable `state`:
- name `Crabploy <server host>` (at most 34 characters; GitHub's form lets the person change it if it is taken);
- `public: false`;
- webhook `https://<server>/hooks/github`, `redirect_url` `https://<server>/github/setup/callback`, `setup_url` `https://<server>/github/installed`;
- permissions: contents read, metadata read, pull requests write, commit statuses write; events: push, pull_request.

The person presses **Create GitHub App**; GitHub sends them back with a code (valid an hour), and the server exchanges it (`POST /app-manifests/{code}/conversions`) for the app id, slug, client id and secret, webhook secret and private key. The secrets and the key are sealed with the server's master key, like server envs (and travel in the encrypted state backup). The person is then sent to the app's install page to pick repositories. The server needs its own domain with HTTPS (GitHub must reach the webhook, and the redirect must be HTTPS); an IP address, a generated sslip-style name or plain HTTP is refused unless `--force`. `crabploy git setup --remove` deletes the credentials and prints the app's settings page on GitHub to delete it there too.

**Connecting an app (`crabploy git connect <app> --repo owner/name [--branch main] [--path .] [--allow-forks]`, Admin or Owner).** The server checks that the app can reach the repository (`GET /repos/{repo}/installation`), resolves the branch (default: the repository's default branch), fetches its head, and reads the crabploy.toml at `--path` the way a push will: it must name this app and have at least one service with `build`. An `image`-only app is refused: a push cannot build it, and its CI already deploys it. `crabploy git repos` lists what the app can reach, live from GitHub; `git status` shows the link and the last deliveries; `git disconnect` removes the link. A new `GitConnect` permission (Admin) covers repos, connect and disconnect; reading the link is `Status`; setup is `ServerAdmin`.

**Webhooks (`POST /hooks/github`).** Every delivery is verified before anything else: `X-Hub-Signature-256` is an HMAC-SHA256 of the body with the app's webhook secret, compared in constant time; a missing or wrong signature is 401 and an audit line. A verified delivery's `X-GitHub-Delivery` id is accepted once (a replay is 409). Deliveries are capped at 5 MB and 120 a minute. The answer is 202 right away; the work runs in the background:
- `push` to the connected branch: deploy that commit to production.
- `pull_request` opened, synchronize or reopened: deploy the head commit as the preview `pr-<number>` with the preview-target envs; every push moves its expiry (the default 7 days). Closed: remove the preview.
- **Pull requests from forks are ignored** unless the connection was made with `--allow-forks` (with a warning): a fork's code would run with the preview envs.
- `ping`, installation events and anything else are recorded and otherwise ignored.

The audit log says `deploy` `triggered by GitHub push abc1234 by <login>`. The delivery log keeps the newest 1000 (id, event, time, repository, outcome; never the payload) and backs both the replay check and `git status`.

**One line of work per app and environment.** Work for `app#production` and for each `app#pr-<n>` runs one at a time. While one runs, at most one more waits, and a newer delivery replaces it: pushes A, B and C during A's deploy deploy A, then C; B is skipped (and audited as such). A close replaces a waiting preview deploy. Builds still take the server's single build slot in turn.

**The deploy.** The server keeps one checkout per app (`<data>/git/<app>`). For each job it asks GitHub for an installation token (a JWT signed RS256 with the app's key, `iss` = client id, valid at most ten minutes, exchanged for an hour-long token), fetches exactly the commit (`git fetch --depth=1 <url> <sha>`), checks it out, reads crabploy.toml at the connected path and plans it with the same code as the CLI (the parser now lives in the `crabploy-appfile` crate, shared by both). The token reaches git only through the git process's environment as an `http.extraHeader`: never on the command line, in the remote URL or in `.git/config`, and it is never stored or logged. Values for `${VAR}` come from the app's server envs of the target: a push has no laptop shell or `.env`. A name with no server env stops the deploy with the `crabploy env set` to run. Each service with `build` is packed (`.dockerignore` honoured) into the same place an uploaded context goes and built by the usual build path; `image` services are pulled; `image` next to `build` is not pushed anywhere (the server builds). From there it is an ordinary deploy: health check, swap, and the old version keeps serving on any failure. The deploy record keeps the commit (sha, repository, first line of the message, who pushed), shown by `crabploy ls` as `git abc1234` and in the deploy list and `status` API for the dashboard.

**Reporting back.** A commit status (`crabploy/production` or `crabploy/preview`): pending when the work starts, then success with the address or failure with a short reason. For a pull request, one comment, created once and updated on every push: building, live at the preview address, failed and why, removed when closed.

## Consequences
- ➕ Push to deploy and pull request previews with no CI, no registry and no token to create: one `git setup`, one click on GitHub, one `git connect`.
- ➕ No long-lived credential per repository: installation tokens last an hour and are never written down; the app's own key is sealed with the master key.
- ➕ Status and preview links show up on GitHub, like Vercel.
- ➖ The server needs its own domain with HTTPS and must be reachable from GitHub.
- ➖ The server builds every push (its CPU and memory, ADR 0028). Teams that build in CI keep using `crabploy deploy` from CI.
- ➖ Values must live in server envs: `${VAR}` cannot come from a laptop for these deploys.
- ➖ Git submodules and Git LFS files are not fetched.
- Not done: GitHub Enterprise Server (only github.com), a repository picker in the dashboard (the API is ready: `GET /v1/github/repos`, `GET|PUT|DELETE /v1/apps/{app}/git`), deploys from other forges.
