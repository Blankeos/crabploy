# 0039. Sign in with GitHub; sign-in clients live in server.env

- Status: ✅ Accepted and built (2026-12-19).
- Date: 2026-12-19
- Extends [ADR 0032](0032-sign-in-with-google-oidc.md) (Google sign-in) and [ADR 0038](0038-sign-in-with-email.md) (accounts are emails). Changes where 0032 kept Google's client (the database), and replaces `crabployd auth google set|show|remove`. Leaves the push-to-deploy GitHub App of [ADR 0037](0037-push-to-deploy-from-github.md) untouched.

## Context
Most people who deploy with Crabploy have a GitHub account, and many teams sign in to their tools with it. ADR 0032 built Google sign-in with a client the Owner brings. GitHub sign-in should feel the same to set up and to use.

ADR 0032 also kept Google's client ID and secret in the database, set by a Google-only command. A second provider would mean a second set of commands and flags. Tools like Better Auth solved this long ago: each provider is a client ID and secret, set as two environment-style values with well-known names.

## Decision

### 1. Google and GitHub are the same thing to the Owner
Each provider is an OAuth client the Owner creates in their own account, given to the server as two values with Better Auth's names:

| Provider | Values | Where the Owner makes the client |
|---|---|---|
| Google | `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | Google Cloud Console, an OAuth client of type "Web application" |
| GitHub | `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET` | GitHub > Settings > Developer settings > OAuth Apps |

GitHub uses a classic **OAuth App** with the `user:email` scope. Considered and not chosen:
- **Reusing the push-to-deploy GitHub App.** Sign-in would then depend on push-to-deploy being set up, and its consent screen would carry repository permissions.
- **A separate sign-in-only GitHub App made by the manifest flow.** One click less, but a second mechanism next to Google's, a GitHub-specific setup page, and installation semantics that sign-in does not need.

An OAuth App is two values like Google's, needs no installation, and asks for email only.

### 2. One file: server.env
The values live in `/etc/crabploy/server.env`, next to `server.toml`, owned by the service user, mode 600. It reads like an app's `.env`:

```bash
GOOGLE_CLIENT_ID=1234-abc.apps.googleusercontent.com
GOOGLE_CLIENT_SECRET=...
GITHUB_CLIENT_ID=Ov23li...
GITHUB_CLIENT_SECRET=...
```

- **The daemon reads it at start, and again whenever the file changes** (it checks the file's time and size when a sign-in needs it). A hand edit takes effect without a restart.
- **`sudo crabployd auth set KEY=VALUE ...` is only a helper for that file.** A key without `=VALUE` is asked for, secrets without echo. A client ID given alone asks for its secret too. It keeps mode 600 and prints the exact callback URL to register. `auth ls` shows which keys are set (secrets never shown) and each callback URL. `auth unset KEY ...` removes a provider: its ID and secret go together. A hand edit and the command never disagree, because there is nothing else to disagree with.
- **Mistakes are said plainly.** An unknown key or half a client (an ID without its secret) is refused by `auth set` and reported by the daemon at start, with the line. The daemon then keeps the providers it read before (none, at start) instead of stopping: apps and password sign-in keep working.
- **Callback URLs:** `https://<server>/auth/oidc/google/callback` and `https://<server>/auth/oidc/github/callback`. Google refuses a server without its own domain and HTTPS; `auth set` warns about that, and GitHub accepts any.
- Later, other server secrets can live in the same file the same way.

**Upgrading:** a Google client stored in the database by an older build moves into `server.env` the first time the daemon starts (or `sudo crabployd auth ...` runs), and the database copy is removed. A file that already names Google wins. If the daemon cannot write the file (an older install where `/etc/crabploy` belongs to root), the database copy keeps working until a `sudo crabployd auth` command moves it. New installs create an empty `server.env` owned by the service user.

**Backups:** `server.env` travels inside the age-encrypted server backup, like `server.toml`. A restore puts it next to the data as `restored-server.env`, for reference, never live: the new server keeps its own, the same as `restored-server.toml`. The upgrade backup copies it too.

### 3. Who signs in
- **By verified email only, and only an account that exists.** Google: the ID token's `email` with `email_verified` (ADR 0032). GitHub: the **primary** address from `GET /user/emails`, only if GitHub marks it `verified`. Another verified address is not used: it may belong to an old job, and the primary is the one the person chose.
- **No account is ever made by a sign-in.** It finds an account an Admin added (`crabploy user add <email>`); an unknown email is refused with the command to ask for.
- **Linked after the first time.** The first sign-in links the provider's id for the person (Google's `sub`, GitHub's numeric user id); later sign-ins find the account by that id. So a new primary address at GitHub is still the same person. Someone who later holds an old address at the provider cannot take the account. Changing an account's email (ADR 0038) unlinks both, so the new address links on its next sign-in. `crabployd reset-admin` unlinks both.
- **Tokens:** GitHub's user token is used for the two reads (`/user`, `/user/emails`) and dropped; it is never stored or logged. GitHub's flow uses `state` and PKCE (S256), which GitHub supports for OAuth Apps, and `allow_signup=false`.

### 4. What people see
- **Dashboard:** "Continue with Google" and "Continue with GitHub" under the password form, each only when it is on.
- **CLI:** `crabploy login` uses Crabploy's own approval page for both providers (ADR 0032): it prints a link and a code; the page shows the code and a button per provider; the button runs the provider's normal web sign-in in the browser. GitHub's own device flow is not needed. Without a flag, the page offers every provider that is on, and the person picks: the CLI does not guess. `--google` or `--github` offers only that one. `--password` (or `p` while waiting) uses the email and password.
- **Invites:** with any provider on, `crabploy user add <email>` and the dashboard's Invite make an account with no password: the person signs in with Google or GitHub using that email.

## Consequences
- One way to configure both providers, the same names people know from Better Auth, and one file to back up and to check.
- The secrets sit in a mode-600 file instead of sealed in the database. Root on the server could read either way: the database's master key sits next to it.
- A third provider is two more names and a small identify step; the approval page, sessions, invites and linking are shared.
