# Redirect from the old address

The site used to live at `crabploy-docs.carloantonioct.workers.dev`. This tiny Worker answers on that
address with a 301 to `crabploy.carloantonioct.workers.dev`, same path and query, so old links keep working.

Deploy (personal Cloudflare profile only): `cd docs-site/redirect-worker && wrangler deploy --profile personal`.
It does not depend on `just docs-deploy`.

Remove it when the old links no longer matter: `wrangler delete --name crabploy-docs --profile personal`.
