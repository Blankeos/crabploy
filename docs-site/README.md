# Crabploy docs site

The user documentation, built with [gittydocs](https://github.com/Blankeos/gittydocs). The pages are the `.mdx` files in `docs/`, the navigation is `docs/gittydocs.jsonc`, and the landing page is `docs/index.tsx`.

## Build and preview

```sh
cd <repository root>
just docs-build /tmp/crabploy-docs                          # every page pre-rendered
cd /tmp/crabploy-docs && python3 -m http.server 4173        # then open http://127.0.0.1:4173/
```

The gittydocs version is pinned in `docs-site/scripts/docs-build.mjs` (`GITTYDOCS`, run through `bunx`), so a globally installed gittydocs is not used. To move to a new release, change that one line. `bunx gittydocs@0.0.8 dev docs-site/docs` runs the live dev server instead.

## Logo and favicon

The pixel crab is the logo. `node docs-site/scripts/brand.mjs` generates every logo file from its 13 x 8 pixel grid into `docs-site/docs/[static]/brand/` and `assets/brand/` (usage rules: `assets/brand/README.md`). gittydocs only takes one favicon and one share image, so the rest of the head tags (`favicon.ico`, the Apple touch icon, the web manifest, the theme colour) are added after the build:

```sh
just docs-build /tmp/crabploy-docs
node docs-site/scripts/brand.mjs inject /tmp/crabploy-docs     # tags in every page, icons at the site root
```

`just docs-deploy` does both. The share image address in `gittydocs.jsonc` is absolute (link previews need that); change it when the site gets its own domain.

## The CLI reference is generated

`docs-site/docs/cli.mdx` is written by `crates/crabploy/examples/gen_cli_docs.rs`, which walks the clap definition in `crates/crabploy/src/cli.rs`. Never edit the page by hand. To change it, change the CLI: add a command or a flag in clap **with a doc comment** (`///`) and it shows up in the reference, grouped by the table in the generator (a new top-level command lands under "Other" until you add it to a group).

```sh
just cli-docs        # regenerate docs-site/docs/cli.mdx
```

`just docs-deploy` runs it first. CI (`.github/workflows/ci.yml`) regenerates the page and fails with "run just cli-docs" when the committed page is stale. The page has no timestamp and no commit hash, so it only changes when the CLI does.

## Parallel builds are not safe (use `just docs-build` / `just docs-deploy`)

gittydocs builds inside one shared cache folder per user (`~/Library/Caches/gittydocs/web/<version>`). Two builds at the same time (two worktrees, two agents) mix their output: some pages come from one build and some from the other, and the deployed site then names script files that do not exist. It loads, but its scripts stop working after the first page. So:

- `just docs-build <dir>` and `just docs-deploy` take a lock shared across worktrees (`/tmp/crabploy-docs-build.lock`; they wait up to 10 minutes), build into an empty folder, and run `docs-site/scripts/check-dist.mjs`, which fails when the output mixes builds (a page names a missing script, or pages name different client entries). A bad build is retried, never deployed.
- After a deploy, `docs-site/scripts/smoke.mjs` checks the live site: every script and stylesheet each page names answers 200 with the right type, all pages come from one build, and in a real browser (Chromium; needs `playwright`, set `PLAYWRIGHT_DIR` to a folder with `node_modules/playwright`) the slideshow reacts to a click and a copy button shows "Copied", on the first load, after moving between pages inside the app, and on a second visit. A failure makes `just docs-deploy` exit non-zero.
- Do not run `gittydocs build` directly while others may be building.

## Deploy to Cloudflare

```sh
just docs-deploy        # build, then publish with the personal Cloudflare profile
```

It publishes the folder `docs-site/dist` as Workers static assets (`docs-site/wrangler.jsonc`, Worker `crabploy`) to the personal account, at `https://crabploy.carloantonioct.workers.dev`. It always passes `--profile personal` and never touches another Cloudflare account. First time on a machine: `wrangler auth create personal` (opens a browser), then `wrangler auth activate personal ~/Desktop/projects/crabploy`. Cloudflare Pages is now handled as Workers, so the Pages project command is not used. A custom domain and an automatic deploy from GitHub are not set up yet; the plan is in `docs/spec/docs-hosting.md`.

## A gittydocs dependency note (0.0.7 and 0.0.8)

gittydocs ships a web runtime that pins `vike ^0.4`, while the `vike-solid` it uses needs vike 0.5 or later. On a fresh cache the build fails with "vike-solid requires vike version >=0.5.0" (and every page returns a 500 in the dev server). `just docs-build` fixes this by itself: when the cache holds vike 0.4 it installs vike 0.5 there and retries. By hand (for the dev server):

```sh
cd ~/Library/Caches/gittydocs/web/0.0.8 && bun add vike@^0.5
```

`gittydocs recache` resets the cache, so repeat it after a recache. The proper fix belongs in gittydocs itself (pin `vike ^0.5`).

## What the pages say

Every page states what was run and what was not. The source of truth is `docs/spec/milestone-1-status.md`; when it changes, update `docs/status.mdx` and the "Tested" notes on the other pages.

## Template data

`docs/templates.tsx` and the landing page's template gallery read generated files in `docs/_data/` and `docs/[static]/templates/`. Regenerate them from the templates repository with:

```sh
git clone --depth 1 --filter=blob:none --no-checkout https://github.com/Dokploy/templates <a fresh empty directory>/up
cd <that directory>/up && git sparse-checkout init --no-cone && git sparse-checkout set '/blueprints/*/meta.json' && git checkout
node docs-site/scripts/gen-templates.mjs --repo <crabploy-templates checkout> --upstream <that directory>/up --logos
```

See `DESIGN.md` for what the script reads and writes.

## The slideshow test

`node docs-site/scripts/slideshow-test.mjs [url] [--quick]` drives the landing page slideshow in WebKit with an iPhone's touch screen and in Chromium (`PLAYWRIGHT_DIR` points at a folder with `node_modules/playwright`). It checks that the idle terminal shows its prompt, that the terminal never goes empty while the page scrolls past it and resizes (the way a phone's address bar makes it resize), that autoplay moves on by itself and after a tap, and that the meter fills when the show moves on. `--quick` (WebKit, no meter) is what the smoke test after every deploy runs.

A terminal that follows its newest line (the install wizard) rests on its newest *revealed* row, never on the end of its box: rows that are still to come already take room but are hidden, so the end of the box can be blank.

## Sounds

The landing page answers the visitor's own actions with quiet sounds made by [cuelume](https://github.com/danielwh2/cuelume) (MIT), in `docs/_components/sound.ts`: a copy, a tab, a step of the show, pause and play. The show's own sounds (keystrokes, "Deployed", "That's all") stay silent until the visitor uses the show or turns sound on; nothing plays or loads before the first touch. The speaker button next to the show's pause button turns everything off, and the choice is remembered. Terminal output ticks lightly as it prints (throttled to at most 4 ticks in 700 ms, so a burst streams), a success line plays a warm note and a warning a mallet fifth, and a deploy going live plays a short rising motif, four notes, with a fuller one at the end of the show; the motif is a few soft oscillator notes made in `sound.ts`, since cuelume has no custom notes. On step 7 the "Deployed" toast waits until the step has finished arriving (however it was reached), then pops in with the motif. Reduced motion makes it all quieter and leaves out the keystrokes and the output ticks.

cuelume is vendored, pinned and minified by `node docs-site/scripts/vendor-cuelume.mjs` into `docs-site/vendor/` (8 KB gzipped, fetched on the first press); the docs build copies that folder to `/static/vendor/`, since gittydocs' `[static]` folder only takes media. `node docs-site/scripts/sound-test.mjs [url]` checks it in WebKit (iPhone) and Chromium: silent before a touch, a sound for a copy and a step, the show's typing heard only after the visitor used it, and the speaker button off, remembered and keyboard-operable.

## "Built for agents"

The terminal in that section (`docs/_components/agent-demo.tsx`) plays a short run of real commands, `crabploy ls`, `deploy`, `logs`, `env ls` / `env set` / `restart` and `preview extend`, with the CLI's own output lines, typed by a little agent: the pixel crab wearing a headset, which hops along the window's top edge to each task. It starts when half of it is on screen, holds still off screen or in a hidden tab, keeps one height, and gives screen readers the transcript as text. With reduced motion (or without JavaScript) it shows the finished run, scrollable, with the agent standing still. Keep its lines in step with the CLI when the wording there changes. `node docs-site/scripts/agent-test.mjs [url]` checks all of that in WebKit (iPhone) and Chromium.

