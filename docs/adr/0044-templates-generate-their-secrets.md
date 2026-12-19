# 0044. Templates generate their secrets

- Status: ✅ Accepted (2026-12-21)
- Date: 2026-12-21

## Context
Templates are converted from upstream compose files ([ADR 0022](0022-native-templates-no-haloy-importer.md)). Many of those files carry sample values for passwords and keys (`POSTGRES_PASSWORD: postgres`, a demo JWT secret and the tokens signed with it, an encryption key from a README). Every copy of a template would share them. `vars.toml` already had `[generate]`: `crabploy env init` creates each value once and keeps it in `.env`.

## Decision
- **No template ships a fixed secret.** The converter turns sample passwords and keys into `[generate]` values, keeping the shape the app expects (a hex key stays hex and the same length, a Laravel `APP_KEY` keeps its `base64:` prefix). Connection URLs that embed the same password follow it.
- **Keys for outside services** (an OpenAI or Stripe key, SMTP) can't be generated. They become optional inputs.
- **Two new generators** in `crabploy env init`:
  - `base64url:N`: N random bytes, URL-safe base64 (Fernet keys).
  - `jwt:SECRET:{payload}`: an HS256 token over the JSON payload, signed with SECRET from the same `vars.toml`. `iat` is the time of signing and `exp` ten years later unless the payload sets them. A token is signed again only when its secret is new or set with `--set`, so the two always match.
- The templates' `validate` step fails when a fixed secret value would ship. Reviewed exceptions (a vendor's public telemetry key, a name that only looks like a secret) are listed with their reason in the converter.

## Consequences
- ➕ Each deploy of a template has its own database passwords, keys and signed tokens, with no extra steps.
- ➕ Templates that needed signed tokens (Supabase) work without hand-made keys.
- ➖ The secret-name heuristic can miss a value under an unusual name, or catch one that is not a secret; the validation check and the exception list are where that is corrected.

## Alternatives considered
- Flagging sample values in each template's report and leaving them: every install would share them.
- Generating at deploy time on the server: `env init` already owns generated values and keeps them across deploys; a second place would split the source of truth.
