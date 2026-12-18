# 0032. Sign in with Google (OpenID Connect, bring your own client)

- Status: ✅ Accepted and built (2026-12-18). Decisions recorded below; the open questions are answered. **Update 2026-12-19 ([ADR 0039](0039-sign-in-with-github-and-server-env.md)):** the client now lives in `server.env` (`GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`), set with `sudo crabployd auth set`; `auth google set|show|remove` and `--issuer` are gone. Section 3 below describes the first version.
- Date: 2026-12-18
- Extends [ADR 0010](0010-access-and-login.md) (one token kind, many ways to get one) and [ADR 0030](0030-roles-owner-admin-developer.md) (roles). Uses the server master key from [ADR 0029](0029-environment-variables-two-ways.md).

## Context
Today every person signs in with a username and a password ([ADR 0010](0010-access-and-login.md)). The first account is made on the server by the install wizard; later accounts are invited with `crabploy user add`, which asks for a password. For a small team or a client this means inventing, sharing and resetting passwords.

Most people who would use a Crabploy server already have a Google account. "Sign in with Google" removes passwords for them: the server never stores one, nothing has to be shared, and losing a laptop does not leak a reusable secret.

ADR 0010 already allows more login methods: every method only mints the same session token, so the CLI, the API, roles and the audit log do not change. It also anticipated the one cost: a tiny approval page served by the daemon.

Crabploy is self-hosted, so there is no shared "Crabploy" Google app. Each Owner creates an OAuth client in their own Google Cloud project and gives the server its client ID and secret ("bring your own client").

## Decision

### 1. Easy and passwordless
The goal is that signing in is **easy, and passwordless if you want it**:
- An invited person types `crabploy login https://deploy.example.com`, a browser opens, they pick their Google account, and they are signed in. No password is ever set, asked for or stored for them.
- A password stays possible: anyone can add one later with `crabploy user passwd`, and password-only accounts keep working exactly as today.
- The Owner may also go passwordless. Recovery does not depend on a password (section 6).

### 2. Mechanism: generic OpenID Connect, Google as the preset
- The daemon is an OpenID Connect **relying party** using the **authorization code flow** as a confidential **Web application** client (Google: "For [server-side] web apps use the Web application application type").
- Every request carries a random `state` (CSRF) and a random `nonce` (replay), both single-use and bound to the pending sign-in. PKCE (S256) is sent as well: Google's discovery document advertises `S256`, but Google documents PKCE only for desktop apps, so whether a Web application client accepts it is confirmed when building; if it does not, `state` + `nonce` + the client secret remain the protection, as Google documents for server flows.
- The ID token from the token endpoint is **always validated locally**: RS256 signature against the provider's JWKS (cached, refetched on an unknown `kid`), `iss` (Google: `https://accounts.google.com` or `accounts.google.com`), `aud` = our client ID, `exp` not passed (allowing 60 s of clock skew), `nonce` = ours, `email_verified` = true.
- The stable identity is the provider's **`sub`** claim, not the email (Google: "Use `sub` within your application as the unique-identifier key for the user"). The email is only used once, to match an invitation (section 4).
- Only the scopes `openid email profile` are requested. No refresh tokens are kept: the ID token is used once at sign-in, then the server mints its own session token (ADR 0010) and forgets the provider tokens.
- The same code covers any OpenID Connect provider by issuer URL (Microsoft Entra, Authentik, Keycloak, ...). Only Google is offered and documented at first; the command names a provider (`crabployd auth google ...`) so others can be added without changing the design. GitHub sign-in (OAuth without OpenID Connect) is out of scope.

### 3. Setup: after install, on the server, by the Owner
```bash
sudo crabployd auth google set --client-id <id>   # prints the redirect URI, asks for the secret (no echo)
sudo crabployd auth google show                   # client ID and redirect URI (never the secret)
sudo crabployd auth google remove [--yes]
```
`auth google set` prints the exact redirect URI to register in the Google Cloud Console, `https://deploy.example.com/auth/oidc/google/callback` (built from the server's own `host`), then asks for the **client secret** without echo, or reads it with `--client-secret-stdin` or `--client-secret-file FILE`. The secret never appears in a command line, shell history, a log or `show`. It is stored encrypted at rest with the server master key ([ADR 0029](0029-environment-variables-two-ways.md)) and travels inside the encrypted backups ([ADR 0026](0026-encrypted-offserver-backups.md)). Setting it again rotates it. `--issuer URL` points it at another OpenID Connect provider (the default is Google); the issuer must use HTTPS, except a provider on `127.0.0.1`.

This changed from the first draft (configuring it from the laptop with `crabploy auth google set`): the Owner configures it **on the server**, like `create-owner` and `reset-admin`. The secret then never travels over the API, and the command can check the server's own address. When the server's address is one Google would refuse (an IP address, a generated `sslip.io` name, or no HTTPS), the command explains why and refuses unless `--force` is given.

It is **not** part of the install wizard: the HTTPS redirect URL must already work, and creating the Google client takes a few minutes in the Google Cloud Console. The wizard's final screen only adds one hint line: `Optional: Google sign-in -> sudo crabployd auth google set`. A later dashboard ([ADR 0024](0024-optional-web-dashboard-static-spa.md)) can show the same setting.

What Google requires (from Google's documentation, read 2026-12-18; sources below):
- Application type **Web application**; the redirect URI must match exactly (scheme, case and trailing slash), use HTTPS, not be a raw IP address, contain no wildcard, fragment or userinfo, and its top-level domain must be on the public suffix list. So Google sign-in needs the server to have a real domain; whether a generated address ([ADR 0023](0023-generated-domains-wildcard-dns.md)) is accepted is to be checked when building, and the docs will say to use your own domain.
- Requesting only `openid email profile` (non-sensitive scopes) needs **no Google app verification**. In the **Testing** publishing status Google normally limits an app to 100 listed test users and expires grants after 7 days, but sign-in-only apps are exempt: users "do not need to be in the trusted user list" and their authorizations "will not expire after 7 days". The docs will recommend leaving the app in Testing or publishing it; both work for sign-in.

### 4. Accounts stay invite-only
- `crabploy user add dev@example.com --role developer` invites an email address. Nothing is sent and no password is asked for. The account exists with no password and no linked Google identity yet.
- On the first Google sign-in, the server looks for an invited account whose email equals the ID token's **verified** email (case-insensitive). If one exists and has no linked identity, the provider's `sub` is linked to it; from then on the account is found by `sub` only, so a later email change at Google does not lock the person out, and a different Google account that later takes over that email address cannot take over the Crabploy account.
- An existing password account (for example the Owner made by the wizard) links Google the same way once it has an email: `crabploy user email <name> <email>` (your own account, or one your role manages). Changing an account's email unlinks its Google identity, so the new address links on its next sign-in.
- **No open sign-up.** A Google account with no matching invitation is refused with a plain message ("ask the Owner or an Admin to invite you").
- **Allowed domain (later, not in the first version):** a future `--allow-domain example.com` would let anyone whose ID token has `hd = example.com` sign in and creates a **Developer** account on first sign-in. It checks the `hd` claim, not the email's domain (Google: "You also can't rely on the domain of the email claim ... use the hd claim instead"). Developers made this way can be promoted by an Admin or the Owner as usual.
- Roles and the permission matrix ([ADR 0030](0030-roles-owner-admin-developer.md)) do not change. Removing or demoting an account in Crabploy applies on the next request, whatever Google says.

### 5. Signing in from the laptop
- When Google is configured, `crabploy login https://deploy.example.com` in a terminal **defaults to Google**: it opens the browser at once and prints the link and the code, and `p` then Enter switches to the password prompt. `--password` skips Google; `--google` asks for it explicitly (also in scripts, which otherwise need a password or an API key); `--no-browser` only prints the link. When Google is not configured, it asks for a username and password as today.
- **One flow for every machine: a device-style approval served by the daemon.** The CLI asks the server for a short sign-in code and an approval URL (`https://deploy.example.com/login/device?code=...`), opens the browser there when it can, and otherwise prints the URL and the code to open on any other device (an SSH session, a headless box). The approval page shows the code and the CLI's host label and asks the person to confirm it matches, then sends them to Google. After the callback validates the ID token and finds the account, the pending code is approved; the CLI, which polls with the code, receives the session token. Codes last 10 minutes, are single use and are rate limited.
- This was chosen over a loopback redirect to `127.0.0.1` (the `gh auth login` / `gcloud` style). Loopback needs either a second Google client of the Desktop app type, whose secret Google treats as public, or the server redirecting to `127.0.0.1` with a one-time code; both add a second path. The device-style approval is one path that works locally and over SSH, and it is the "tiny approval page" ADR 0010 already allowed.
- The session that results is the same session token as a password login: 30 days sliding, listed by `crabploy session ls`, revoked by `crabploy session revoke`. The audit log records the sign-in method (`login.google` / `login.password`) and the provider `sub` (never a token).
- Agents and CI keep using API keys (`CRABPLOY_TOKEN`), unchanged.

### 6. Recovery without a password
- The break-glass path is the server itself: SSH to the server and run `crabployd reset-admin --username NAME` ([ADR 0010](0010-access-and-login.md) item 7). It sets a new random password for that account, makes it the Owner and works on the data directory directly, so it restores access even when Google is down, the client secret is wrong or the Google project was deleted. Whoever has root on the server can always get back in; that is the same trust level as today.
- So the Owner does not have to keep a password. The docs state the recovery path on the Google sign-in page and on the access page.
- `crabployd auth google remove` checks whether removing Google would leave **every Owner with no password** (no way to sign in except reset-admin). If so it refuses, prints the reset-admin command and says to set a password first with `crabploy user passwd`, unless `--yes` is given.
- If Google is unreachable, people with a password can still sign in with `p`; passwordless people wait or are helped through reset-admin or by an Admin setting them a password.

### 7. Security notes
- `state`, `nonce` and PKCE (if accepted) are random 256-bit values, single use, and expire with the pending sign-in after 10 minutes.
- The redirect URI is fixed by the server (built from its own domain), never taken from a request, so there is no open redirect. The callback accepts only `code` and `state`.
- ID tokens are validated locally (signature, `iss`, `aud`, `exp` with 60 s skew, `nonce`, `email_verified`); the tokeninfo endpoint is not used.
- Calls to Google use the daemon's existing HTTPS client (rustls, webpki roots). JWKS responses are cached by their `Cache-Control` lifetime and refetched on an unknown key id, at most once a minute.
- The client secret and provider tokens are never logged or returned; the ADR 0010 invariant (no usable secret on the server except encrypted ones it needs) is extended to say the Google client secret is stored encrypted, and the existing `secrets_never_stored` test grows to search for it.
- The callback and the device endpoints are rate limited per address like password logins; failed sign-ins are recorded in the audit log.
- Device-code phishing (someone sending a victim a code) is limited by showing the code, the address and program that started the sign-in (the label is shown as "the device name it gave"), a plain warning, short expiry and single use. Only the approval page's own form (a POST carrying a token that must match a `SameSite=Strict` cookie the page set) continues to Google; a bare link to `/auth/oidc/google/start` lands on the approval page instead.

### 8. Footprint
No authentication framework ([ADR 0010](0010-access-and-login.md) item 14). Two ways to build it:
- **Hand-rolled on what is already compiled in (recommended):** the daemon already has an HTTPS client (`hyper-rustls`), `ring` (which verifies RS256 signatures), `serde_json`, `base64`, `sha2` and `url`. The flow is a few hundred lines: build the authorization URL, exchange the code, fetch and cache the JWKS, verify the signature and claims. Expected cost: tens of KB of binary and no measurable idle RAM.
- **The `openidconnect` crate (4.1):** a complete, well-known implementation, but it pulls in `oauth2`, `chrono`, `rsa`, `p256`, `p384`, `ed25519-dalek`, `hmac`, `serde_with` and more. `rsa` carries a known advisory (RUSTSEC-2023-0071) that `cargo audit --deny warnings` would flag, and the extra dependencies cut against [ADR 0020](0020-resource-footprint.md).
**Built hand-rolled** (`crates/crabployd/src/oidc.rs`, about 900 lines with the pages): RS256 with `ring`, the HTTPS client, `serde_json` and `sha2` the daemon already links. No new crate entered `Cargo.lock`. Either way the code is tested against fixed test vectors (a local fake provider with its own keys) for every validation failure.

### 9. Documentation
The "Roles and access" page has a "Sign in with Google" section: the Google Cloud Console steps (create a Web application client, paste the redirect URL), `sudo crabployd auth google set`, inviting by email, the login flow and the recovery path.

## Consequences
- ➕ Signing in is easy, and passwordless for anyone who wants it: invited people never create or share a password, and the server stores none for them.
- ➕ The rest of the system does not change: same session token, same roles, same audit log, same API keys for CI.
- ➕ One OpenID Connect implementation can serve other providers later.
- ➕ Recovery never depends on Google: SSH plus `crabployd reset-admin` always works.
- ➖ The daemon serves a small approval page and talks to Google over HTTPS; it is a new outbound dependency for sign-in (not for deploys or serving apps).
- ➖ Each Owner must create a Google Cloud OAuth client; the docs must make this a few clear steps.
- ➖ Google sign-in needs the server on a real domain (Google's redirect URI rules).
- ➖ A passwordless Owner who loses access to Google depends on SSH access to the server to recover.

## Alternatives considered
- **An authentication framework** (an identity server or a full auth library): rejected for the reasons in ADR 0010 item 14 (weight, supply chain, constrains the single-token design).
- **Google-only OAuth 2.0 without OpenID Connect** (call the userinfo endpoint with an access token): weaker identity guarantees, no signed ID token, and no reuse for other providers.
- **Configuring Google in the install wizard:** the redirect URL must already work over HTTPS, and creating the Google client takes minutes. The wizard only shows a hint.
- **Open sign-up for any Google account:** anyone could reach the server. Invitations, with an explicit allowed-domain opt-in, keep access deliberate.
- **Loopback redirect to `127.0.0.1` as the main CLI flow:** needs a second client type or a second path, and does not work over SSH; see section 5.
- **Magic links by email:** needs outgoing email (an SMTP account and deliverability), which Crabploy does not otherwise need.
- **Keeping a mandatory password for the Owner:** simpler to explain, but defeats "passwordless if you want it"; reset-admin on the server is a stronger recovery path anyway.

## Decisions on the open questions (2026-12-18)
1. **Allowed domain:** invitations only in the first version. The design stays ready for an opt-in `--allow-domain` later.
2. **Login default:** Google whenever it is configured, with one keypress (`p`) for a password.
3. **Generated addresses:** "Google sign-in needs your own domain" is accepted. `auth google set` refuses a generated or IP address unless `--force`.
4. **Order:** built now, before the real-server verification.

## How it is built
- **Server command:** `crabployd auth google set|show|remove` (section 3), writing the setting to the server's database.
- **CLI flow:** `POST /v1/login/device` and `POST /v1/login/device/poll` (no token), the approval page `GET /login/device?code=...`, its form `POST /auth/oidc/google/start` (a `GET` there redirects to the approval page) and the callback `GET /auth/oidc/google/callback`. Pending sign-ins live in memory for 10 minutes; a daemon restart only cancels sign-ins in progress.
- **Accounts:** the `users` table gains `email` and `oidc_sub` (unique). An account may have no password (Google only); `crabploy user add <email>` makes one, with a username from the part before the `@`.
- **Tests:** ID token checks against fixed keys, the whole flow through the API against a fake provider (invitation, linking by subject id, an uninvited or unverified email refused, a replayed callback refused, key rotation), the real binaries end to end (`auth google set|show|remove`, `crabploy login --google`), and the client secret added to the "no secret in the store, a snapshot or the backup archive" test. Not tested here: a real Google client and a real domain.

## Sources (read 2026-12-18)
- Google, OpenID Connect: <https://developers.google.com/identity/openid-connect/openid-connect> (discovery document, `iss` values, scopes, `state`/`nonce`, ID token validation, `sub`, `email_verified`, `hd`).
- Google discovery document: <https://accounts.google.com/.well-known/openid-configuration> (`jwks_uri`, RS256, `code_challenge_methods_supported`).
- Google, OAuth 2.0 for web server applications: <https://developers.google.com/identity/protocols/oauth2/web-server> (redirect URI exact match and validation rules).
- Google, Manage App Audience: <https://support.google.com/cloud/answer/15549945> (Testing status, 100 test users, the sign-in-only exemption).
- Google, OAuth App Verification Help Center: <https://support.google.com/cloud/answer/13463073> (non-sensitive scopes need no verification).
- Google, OAuth 2.0 overview: <https://developers.google.com/identity/protocols/oauth2> (Web application client type; refresh token limits).
- Google, OAuth for desktop apps: <https://developers.google.com/identity/protocols/oauth2/native-app> (Desktop app clients are public clients; PKCE).
- crates.io, `openidconnect` 4.1.0 dependency list (read 2026-12-18).
