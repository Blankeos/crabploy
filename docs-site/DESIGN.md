# Landing page design brief

The landing page is `docs-site/docs/index.tsx`. This note records the goals, the copy rules, where the icons come from, what was learned from other pages, and the specification of the hero slot that the animated diagram will fill.

## Goals

- Say what the product is in one line and let terminal text carry the explanation.
- Feel like the maintainer's other projects: warm paper background, one red-orange accent, a friendly crab, plain language.
- Look hand-made. No default "AI landing page" patterns.
- Sell: every section answers "why do I need this?" with a benefit, stated with confidence. Claims are limited to what is built and true. Status, limits and the roadmap live in the docs, not on the landing page.
- Work first on a phone, then on a desktop; light and dark; without JavaScript; with reduced motion.

## What the visitor should feel, in order

1. "It looks simple enough, I get it." A numbered three-step strip near the top: install, `crabploy login`, `crabploy deploy`, each with its real command. The hero command box, the one-file example and the short lists repeat the simplicity.
2. "It's Rust and very light." A callout with the Rust mark: "About 5 MB. Under 5 MB of RAM at idle." The figures come from the measurement pages: `crabployd` is 5.1 MB (static musl, `dist` profile) in `docs/spec/backups-status.md`, and the daemon with its proxy read 1.97 MB idle (peak 3.84 MB) on a Debian 12 VM in `docs/spec/footprint.md`, up to 4.6 MB RSS in the container readings in `docs/spec/backups-status.md`. "Under 5 MB" is the bound that holds for all of them. Update the words if those pages change; never state a number that is not in them.
3. "I can do rolling deploys like Vercel." Rolling deploys with health checks, a failing version that never gets traffic, instant rollback, a preview URL per PR.
4. "It can do multiple machines." One line with a "Coming soon" badge. This is the only roadmap item allowed on the page.
5. "Agents can use it, I can be lazy." Predictable JSON, no prompts, API keys for CI, and a short agent session. The JSON in the session is the real `crabploy deploy --dry-run --json` output.

## Copy rules

- Headline of at most 6 words. One supporting line under 14 words.
- Section titles of 1 to 3 words.
- No paragraph longer than 2 short sentences. Feature items are a title plus at most 8 words.
- No filler adjectives, no "we" voice. The `crabploy.toml` example and the real `--dry-run --json` output do the explaining.
- Lead with outcomes: ship in one command, roll back instantly, bad deploys never go live, a preview for every PR, backups and recovery, 800+ templates, logins and API keys, JSON for agents. Each benefit is a plain headline plus at most 8 words and an icon.
- No hedging, limitations, roadmap or status language on the page, with one exception: the "Coming soon" teaser for multiple machines (no "currently", "not yet", "planned", "coming soon", "in progress", "tested in"). A feature that is not built or not ready is not mentioned. A footprint or speed claim appears only with a measured number; none is on the page today.
- Current count: about 150 words of prose on the page (code, command names, the logo row and the decorative framing pieces excluded). Keep it near 150 or lower when editing.
- The docs pages keep the detail they need.

## What the page does not use

- A serif display headline, gradient blobs, glass panels, a centered hero over three feature cards, emoji as decoration.
- Invented testimonials, logos, statistics or filler. Every number and command on the page comes from the built binary, the docs or the recorded test results.
- Fonts loaded from a third-party host. Both typefaces are self-hosted (`docs/[static]/fonts`, SIL Open Font License, licence files next to them).

## Type and colour

- Headings and body: Rethink Sans (variable, weights 400 to 800 shipped; the headline uses 800 with tight tracking of -0.05em). Code, the command box and terminal text: Fragment Mono (regular only, the one weight the family ships as a static file). Pixelify Sans (variable) is used only for the pixel crab wordmark in the footer. Files: `docs/[static]/fonts/`, Latin subset only, from Fontsource.
- Light: warm paper `#fbf5ec`, brown-black ink, accent `#c2381f`. Dark: warm black `#17110d`, cream ink, accent `#ff7d5b`. Terminals stay dark in both modes.
- The accent is used for large text, short labels, icons and lines, not for body text.

## Icons and logos

One family for the interface: **Lucide** (ISC licence; Lucide Contributors, portions from Feather, MIT). Same 24 px grid, 2 px round stroke, `currentColor`, so light and dark mode work with no extra assets. Each icon is a signpost: section titles, feature rows, the six steps, the install blocks, the "left out" list and the status rows. Only the 18 icons in use are inlined in `index.tsx`; nothing is fetched at run time.

How they were fetched: `iconmate iconify get lucide/<name>` for each icon, then the path data was inlined. (`iconmate add --icon lucide:<name>` returned a 404 in the installed version because it builds the Iconify URL with a colon; `iconify get` works.)

Brand logos in the "Works with" row are the real marks, drawn in one colour (`currentColor`), not redrawn:

| Logo | Source | Licence of the asset file |
|---|---|---|
| GitHub, Cloudflare | `@lobehub/icons-static-svg` 1.107.0 (the LobeHub icon set, `icons/github.svg`, `icons/cloudflare.svg`, mono variants) | MIT |
| Docker, PostgreSQL, Let's Encrypt | Simple Icons, fetched through Iconify (`simple-icons/docker`, `simple-icons/postgresql`, `simple-icons/letsencrypt`). The LobeHub set has no Docker, PostgreSQL or Let's Encrypt marks. | CC0 1.0 |

The logos remain trademarks of their owners. They are used only to say that Crabploy works with those products, and no endorsement is implied. If a trademark owner asks for a mark to be removed, remove it from the `WORKS_WITH` list.

## References and what was learned from them

- **Haloy's "All you need is a Dockerfile and a config" section** (`haloy.dev`). What makes it work: a left-to-right story in three nodes (the framework, the config as a real window with real file contents, the resulting URL); the content in the windows is real text, not a picture of text; a thin progress bar shows that the example is cycling through frameworks; the nodes sit on a quiet dark page with plenty of space. The page uses a single idea per section and a short headline over a short line. Borrowed: real commands and file names inside the frames, a visible sense of progress, one clear end state. Not borrowed: its artwork, layout or code.
- **The maintainer's own sites** (crabcode, gittydocs, crabenv): a warm cream page with an orange accent, a friendly crab, short sentences. Borrowed: the palette family and the crab as the one character.
- **Restrained tool pages** (Kamal, Fly, Zed, Ghostty, Bun, uv): a plain promise, real terminal output instead of dashboard screenshots, ruled lists instead of cards. Borrowed: the order "promise, proof, install, what it leaves out" and the ruled lists.

## Template gallery

The landing page shows 15 well-known apps under "800+ templates" (804 templates are converted from Dokploy's set). Each of the 15 was deployed for real and answered an HTTP request through the proxy: Plausible, Umami, Ghost, WordPress, Directus, n8n, Grafana, Uptime Kuma, Vaultwarden, Metabase, Jellyfin, BookStack, Excalidraw, SearXNG, Adminer. The page does not claim that all 800+ were deployed. The docs page `/templates` lists all 804.

- **Data.** `node docs-site/scripts/gen-templates.mjs --repo <crabploy-templates> --upstream <Dokploy templates checkout> [--logos]` generates everything from the templates repository, nothing is typed by hand: `docs/[static]/templates/templates.json` (all templates, one per line), `docs/_data/templates.ts` (the same data as a module) and `docs/_data/featured.ts` (the landing page's 15). gittydocs copies only pages and private `.ts`/`.tsx` modules (folders starting with `_`) into the build, not `.json` files, which is why the module exists. Names, descriptions and tags come from Dokploy's per-template `meta.json`; the status comes from the templates repository (`DEPLOY-RESULTS.md`, `VALIDATION.md`, each `REPORT.md`).
- **Status.** `deployed` (36): deployed for real and answered HTTP. `validated` (671): passes `crabploy deploy --dry-run`, not deployed. `review` (97): fails the dry run or needs a human decision. The script warns if the counts it parses disagree with the totals written in those files.
- **Categories.** One per template, from its Dokploy tags through a small table in the script (AI, Analytics, Automation, Business, CMS, Database, Dev tools, Media, Messaging, Monitoring, Networking, Productivity, Security, Storage, Other).
- **Logos.** The real marks from Simple Icons (CC0 1.0 asset files) for the 73 templates whose name matches a mark exactly, fetched through Iconify with `--logos` and committed as SVG in `docs/[static]/templates/logos/`. Two name collisions are excluded by hand (`hermes`, `flower`). Every other template gets one neutral package icon. Marks are drawn in one colour with a CSS mask over `currentColor`, so light and dark mode follow the page. They stay trademarks of their owners; they identify the apps and imply no endorsement. Dokploy's blueprint folders also carry logos, but in mixed formats (PNG, JPEG, SVG), which would not give one consistent treatment.
- **Page.** `docs/templates.tsx`: the steps to use a template, the `vars.toml` format, a worked Directus example with real CLI output, the status legend, then the gallery. Without JavaScript the gallery is a plain list of all 804 links (browsers skip rendering off-screen cards with `content-visibility`). With JavaScript it adds search, a category filter, a status filter and a "Show more" button that reveals 60 at a time, deployed templates first. The built HTML is about 470 KB (54 KB gzipped).
- **Landing.** Three columns on phones, five from 640 px. Each tile has the logo, the name and one use-case tag. The button below links to the templates page.

## Hero layout

Centered. The headline, one supporting line, the install command and the buttons sit in one column on the page's center axis; nothing sits in a separate column. The creative pieces frame that column instead of competing with it.

- **Command box (the main call to action).** A dark terminal block directly under the supporting line, with three tabs ("Server", "Laptop", "CI", see below) and a Copy button. The command text is a selectable block (`user-select: all`, so one tap selects it on a phone). The Copy button is hidden until the page hydrates (`.cp--js` on the root). Long lines wrap inside the box. The tabs and button are at least 2.5 rem tall. The base URL is the single placeholder `<release-url>`.
- **Tabs, three places.** The command box has three real tab buttons (`role="tab"`, `aria-selected`, roving `tabindex`, Arrow, Home and End keys): Server (the server one-liner and the login line it prints), Laptop (the client one-liner, `crabploy login`, `crabploy deploy`) and CI (a GitHub Actions snippet that installs the client and runs `crabploy deploy --yes` with the API key from a secret; the server comes from `crabploy.toml`). Without JavaScript all three panels are shown one under the other with a small label each; with JavaScript only the active one is shown, the panels share one grid cell so the box keeps the height of the tallest, and Copy copies the active panel. If the clipboard is blocked the label stays "Copy" and the text is selected.
- **Four-step strip.** Server, Laptop or CI, Log in, Deploy, each with its real command. It matches the tabs: server first, then laptop or CI.
- **Vercel wording.** Plain text only, used twice on the landing page ("push to deploy, like Vercel" in the CI tab and "Preview every PR, like Vercel" as a benefit title) and once on the previews docs page. No logo, no claim of affiliation.
- **Secondary links.** Docs and GitHub are outlined buttons under the command box, after a small "Install guide" link.
- **Framing pieces.** On screens of 1120 px and wider, a terminal fragment floats at the left and three status chips (`v2 live`, `v1 standby`, `pr-42 · 7d`) float at the right, on a faint dotted grid that fades toward the edges. They are decoration (`aria-hidden`) and are static. On narrower screens they are hidden, and the flow section below carries the story.

## Hero flow

The animated deploy flow frames the centered hero. It is `docs/_components/hero-flow.tsx` (the drawing, the timeline and its CSS), used by `docs/index.tsx`.

**Placement.**
- 1160 px and wider: the drawing sits behind and around the hero content (`.cp-flowbg`, a layer in the same grid cell as the text, `viewBox 0 0 1200 720`, up to 1440 px wide). The text column keeps a calm area in the middle; the drawing uses only the left, right, top and bottom edges. The command box is capped at 34 rem and the headline at `clamp(3.4rem, 5.6vw, 5.4rem)` so they never touch the lines.
- Below 1160 px: the hero is the centered text and the command box, and a vertical flow (`viewBox 0 0 360 690`, up to 420 px) sits right under it in the "Deploy flow" section, with the six steps as text below it (highlighted in step with the loop).
- At 1160 px and wider the steps list stays in the page for assistive technology and is visually hidden.

**Layout grid (wide, 1200 by 720).** Laptop at the left (`x 28 to 280, y 252 to 402`). A top rail runs from the laptop up to `y 48` and across to the proxy at `x 760 to 890`. A trunk drops from the proxy to the server frame on the right (`x 930 to 1174`) with three slots 100 high at `y 140, 270, 400`. The pull request node is at the bottom left (`x 28 to 218, y 580 to 640`); its rail runs along the bottom (`y 684`) and up into the third slot. Tall layout: laptop, proxy, server frame with three slots, pull request node at the bottom.

**Beats (14 s loop, 1 % is 0.14 s).**

| Percent | Beat | What moves |
|---|---|---|
| 0-8 | Rest | `v1` live, pulses travel from the proxy to `v1` |
| 8-20 | Deploy | The terminal types `crabploy deploy`; a pulse runs along the top rail to the proxy |
| 20-34 | New version starts | `v2` fades in beside `v1`, amber dot, "starting"; a pulse runs down the stub to it |
| 34-44 | Health check | The dot turns green, a check icon appears, "healthy"; traffic is still on `v1` |
| 44-54 | Switch | The lit rail moves from `v1` to `v2`; `v1` dims to standby; pulses now go to `v2` |
| 54-66 | Rollback | `crabploy rollback`; a rollback marker appears on the trunk; traffic returns to `v1`; `v2` dims to stopped |
| 66-90 | Preview | The pull request node lights; a pulse runs along the bottom rail; `pr-42` appears with an expiry ring that fills, then "removed" and it fades out |
| 91-100 | Rest | Back to the first state |

**Colour roles.** All from the page variables, so light and dark follow: `--line` for rails and outlines, `--accent` for lit traffic, pulses, the rollback marker and the pull request node, `--ok` for healthy dots and the check, `--amber` for starting and the expiry ring, `--card` for nodes, `--term` for the laptop, `--ink` and `--mute` for labels. Labels are one to three words; the terminal uses the page's mono font and the node labels use the page's sans font (`--mono`, `--sans`).

**Motion.** Opacity and stroke-dash keyframes only, with ease-in-out between all states and for the pulses (a pulse is a short dash that travels along a path of `pathLength="100"`, so it follows any rail). No script and no animation library. The animations run only under `prefers-reduced-motion: no-preference`. Hovering the drawing, or tapping it on a phone, pauses the loop.

**Reduced motion.** No animation and no pulses. One complete still: `v1` standby, `v2` live with its check, `pr-42` with a partly filled expiry ring, the rollback marker, the pull request node lit, and `crabploy deploy` in the terminal.

**Accessibility.** The SVG has a title and a description (`role="img"`), and the markup comes after the headline and the command box in the document, so the description is not read first. Only one of the two layouts is displayed at a time, so it is read once. The animated pieces inside are not exposed individually. The same six steps are written as a list, and nothing is only in the animation.

**Icons and logos.** Lucide (laptop base is drawn, the rest are icons for check, rollback, pull request, timer, server and close), fetched with `iconmate iconify get lucide/<name>` and inlined with `currentColor`. The small crab in the proxy node is the same mark as the site logo, drawn with the same stroke. No brand logos are used in the drawing.

**Lessons from the haloy.dev section.** A story told left to right, real text inside the frames, a clear end state, and a visible sense of progress. Here the progress is the lit rail and the pulses, and the story is longer: switch, rollback and preview.

## Files

- `docs/index.tsx`: the page, the inlined icons and the styles.
- `docs/_components/hero-flow.tsx`: the deploy-flow drawing, its timeline and its CSS (private component, a folder starting with `_` is not a page).
- `docs/theme.css`: font faces and the accent colour for the whole docs site.
- `docs/[static]/fonts/`: the two variable fonts and their licences.
