# 0040. Your account page: your password and your sign-in providers

- Status: ✅ Accepted and built (2026-12-19).
- Date: 2026-12-19
- Extends [ADR 0035](0035-web-dashboard-scope-stack-and-cost.md) (the dashboard), [ADR 0038](0038-sign-in-with-email.md) (accounts are emails) and [ADR 0039](0039-sign-in-with-github-and-server-env.md) (Google and GitHub from server.env).

## Context
A person could change their password only with the CLI (`crabploy user passwd`), and could not see or change which providers sign them in. People who use Crabploy from a phone have no terminal at hand.

Google and GitHub link to an account by its verified email on the first sign-in (ADR 0032, 0039). Unlinking alone would not stop a provider: the next sign-in would link it again by email.

## Decision
1. **One page, `/account`, for the signed-in person.** It shows the email, the role and how they sign in, and has three actions: change (or set) the password, link or remove each provider the server has set up, and sign out of this device. It is reached from the apps list (an account button, where Sign out was) and from the sidebar. Admins managing other people stay on People.
2. **Changing your own password from a session keeps that session** and signs out every other session of the account. The current password is required when there is one, and wrong guesses are rate limited per account like sign-ins. An account without a password (invited for Google or GitHub) sets its first one with its session, as before. Changing someone else's password, and `crabployd reset-admin`, still sign everyone out.
3. **Removing a provider turns it off for that account**, stored per account (`signin_off`). Off, it is unlinked, it does not sign the person in, and it does not link again by email. **Link** turns it on again and starts that provider's sign-in, which ties it to the account. Sessions already open stay open.
4. **You always keep a way in.** Turning a provider off is refused when the account has no password and no other provider linked and on. The page says "set a password first".
5. **Only a person's own session changes sign-in methods.** API keys and the bootstrap key get no account page and cannot turn providers on or off. Every change is in the activity log (`user.passwd`, `account.signin-off`, `account.signin-on`).

## Consequences
- Store schema 15 adds `users.signin_off`. The safe upgrade (ADR 0036) migrates it; older versions refuse a newer store as before.
- `crabploy user passwd` for your own account now keeps the CLI's session and says so.
- The dashboard's code budget is 180 KB (the page is a 2.5 KB chunk loaded only when opened).
