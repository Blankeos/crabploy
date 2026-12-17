# Hosting the docs site

Status: deployed by hand on 2026-12-17 to `https://crabploy-docs.carloantonioct.workers.dev` (Workers static assets, personal account, `just docs-deploy`). No custom domain and no GitHub auto-deploy yet.

The docs site is static: `gittydocs build docs-site/docs --out <dir>` writes pre-rendered HTML, JS and CSS (see `docs-site/README.md`). Any static host works. This note compares the two methods the maintainer already uses in other personal projects and proposes one.

## What the other projects do

| Project | Method | Notes |
|---|---|---|
| `Blankeos/cobblepedia`, `Blankeos/vike-deploy-examples` | Cloudflare Workers, deployed with `wrangler` | `wrangler.jsonc` at the project root (`name`, `compatibility_date`, `main`, `compatibility_flags`). No GitHub Actions workflow in the repo, so deploys are run by hand with `wrangler deploy`. |
| `Blankeos/chirport` (its gittydocs site) | GitHub Pages from a workflow (`docs.yml`) | Builds `docs-site/`, fails on broken links, publishes through `actions/deploy-pages`. No secrets. |

Pure static sites do not need a Worker script. Workers static assets serve a directory directly, so the Cloudflare route is a three-line config rather than an application.

## Proposal: Cloudflare Workers static assets

This matches the Cloudflare projects above and keeps docs on the personal Cloudflare account.

### 1. Config file

`docs-site/wrangler.jsonc`:

```jsonc
{
  "$schema": "node_modules/wrangler/config-schema.json",
  "name": "crabploy-docs",
  // Use the date of the first deploy.
  "compatibility_date": "YYYY-MM-DD",
  "assets": {
    "directory": "./dist",
    // gittydocs writes <page>/index.html, which is the default folder-index behaviour.
    "html_handling": "auto-trailing-slash",
    "not_found_handling": "404-page"
  }
}
```

`html_handling` defaults to `auto-trailing-slash` (files without a trailing slash, folder index files with one), which suits the gittydocs output. `not_found_handling = "404-page"` serves the nearest `404.html` if the build produces one, otherwise a plain 404. These option names are taken from the current Cloudflare Workers static assets documentation; check them again when the file is added.

### 2. Manual deploy (same as the other projects)

```sh
gittydocs build docs-site/docs --out docs-site/dist
cd docs-site && bunx wrangler@latest deploy
```

First use needs `bunx wrangler login` once, in a browser, on the machine that deploys.

### 3. Optional: deploy from GitHub Actions

Only if automatic deploys are wanted. It needs a repository secret named `CLOUDFLARE_API_TOKEN` (an API token with the "Edit Cloudflare Workers" permission, scoped to the personal account) and `CLOUDFLARE_ACCOUNT_ID`. Sketch:

```yaml
name: docs
on:
  push:
    branches: [main]
    paths: ["docs-site/**", "docs/spec/milestone-1-status.md"]
  workflow_dispatch:
permissions:
  contents: read
jobs:
  deploy:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: oven-sh/setup-bun@v2
      - run: bun add -g gittydocs
      # gittydocs 0.0.7 needs the vike 0.5 pin described in docs-site/README.md until it is fixed upstream.
      - run: gittydocs build docs-site/docs --out docs-site/dist
      - run: bunx wrangler@latest deploy
        working-directory: docs-site
        env:
          CLOUDFLARE_API_TOKEN: ${{ secrets.CLOUDFLARE_API_TOKEN }}
          CLOUDFLARE_ACCOUNT_ID: ${{ secrets.CLOUDFLARE_ACCOUNT_ID }}
```

Pin the action versions the way the other workflows in the repository do before adding this.

### 4. Domain

A Workers deployment is reachable at `crabploy-docs.<account-subdomain>.workers.dev`. A custom domain is added in the Cloudflare dashboard (Workers, Settings, Domains) or with a `routes` entry with `custom_domain: true` in `wrangler.jsonc`. The domain is a placeholder: `docs.<domain>`.

## Alternative: GitHub Pages

The `chirport` workflow can be copied with minimal change. It needs no secrets, but a private repository can only publish Pages on a paid GitHub plan, and the one-paste install lines on the site point to release assets that also need a decision on repository visibility.

## What needs the maintainer

- A Cloudflare login on the deploying machine (`wrangler login`), or the two repository secrets for Actions.
- A choice of project name and, if wanted, a custom domain.
- The decision on repository visibility and the release URL placeholder used by the install pages.
