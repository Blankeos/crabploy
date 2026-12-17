# Crabploy docs site

The user documentation, built with [gittydocs](https://github.com/Blankeos/gittydocs). The pages are the `.mdx` files in `docs/`, the navigation is `docs/gittydocs.jsonc`, and the landing page is `docs/index.tsx`.

## Build and preview

```sh
cd <repository root>
gittydocs build docs-site/docs --out /tmp/crabploy-docs     # 16 pages pre-rendered
cd /tmp/crabploy-docs && python3 -m http.server 4173        # then open http://127.0.0.1:4173/
```

`gittydocs dev docs-site/docs` runs the live dev server instead.

## A gittydocs 0.0.7 dependency note

gittydocs 0.0.7 ships a web runtime that pins `vike ^0.4`, while the `vike-solid` it uses needs vike 0.5 or later. On a fresh cache every page returns a 500 in the dev server. The fix is to install vike 0.5 in the cache folder once:

```sh
cd ~/Library/Caches/gittydocs/web/0.0.7 && bun add vike@^0.5
```

`gittydocs recache` resets the cache, so repeat it after a recache. The proper fix belongs in gittydocs itself.

## What the pages say

Every page states what was run and what was not. The source of truth is `docs/spec/milestone-1-status.md`; when it changes, update `docs/status.mdx` and the "Tested" notes on the other pages.
