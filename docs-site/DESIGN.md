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

- Text and headings: Bricolage Grotesque (variable weight). Code and terminal text: Geist Mono (variable weight).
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

- **Command box (the main call to action).** A dark terminal block directly under the supporting line, with two tabs, "Server" and "Laptop", for the two installers, and a Copy button. The tabs are radio inputs styled with CSS, so they work without JavaScript, and the command text is a selectable block (`user-select: all`, so one tap selects it on a phone). The Copy button is hidden until the page hydrates (`.cp--js` on the root) and then copies the visible panel with `navigator.clipboard`, falling back to selecting the text. Long lines wrap inside the box. The tabs and button are at least 2.5 rem tall. The base URL is the single placeholder `<release-url>`.
- **Secondary links.** Docs and GitHub are outlined buttons under the command box, after a small "Install guide" link.
- **Framing pieces.** On screens of 1120 px and wider, a terminal fragment floats at the left and three status chips (`v2 live`, `v1 standby`, `pr-42 · 7d`) float at the right, on a faint dotted grid that fades toward the edges. They are decoration (`aria-hidden`) and are static. On narrower screens they are hidden, and the flow section below carries the story.

## Hero slot

A first animated diagram was built and replaced. It is in the git history (commit `e5d046e`, `docs-site: redesign the landing page (animated deploy diagram, ...)`) and can be used as a reference for the keyframe approach (a 20 second loop of CSS keyframes, SMIL packets along the lines, a highlighted step list, a static fallback for reduced motion). The page now ships a static placeholder in its place.

**Where.** `docs-site/docs/index.tsx`, the `<section id="hero-flow" class="cp-slot">` element, directly under the centered hero. The framing pieces (`.cp-art` inside `.cp-hero`) are static placeholders too: if the animation is better as part of the hero background or the sides, build it there (an absolutely positioned layer behind or beside the centered column, as `.cp-art` is) and keep this section for the text steps, or keep both. Either way the centered column must stay uncluttered and legible. Inside it:

- `<div class="cp-slot__stage">` holds the diagram. It is a panel (paper background, 1 px border, 28 px radius).
- Two sibling `<svg>` placeholders: `.cp-slot__svg--wide` and `.cp-slot__svg--tall`. Replace both. Only one is displayed at a time.
- `<ol class="cp-steps">` under the stage is the text equivalent of the diagram. Keep it; it carries the information for people who cannot see or play the animation.

**Dimensions.**

| Breakpoint | Layout | `viewBox` | Width |
|---|---|---|---|
| 820 px and wider | Horizontal: laptop, proxy, server | `0 0 1000 430` | Fills the panel, up to 1100 px |
| Below 820 px | Vertical: laptop above proxy above server | `0 0 360 710` | Fills the panel, up to 420 px, centered |

Slots for the placeholder positions, if the new diagram keeps the same anatomy: wide layout has the laptop window at `x 20 to 290`, the proxy at `x 350 to 480`, the server frame at `x 540 to 980` with three version slots 84 px high at `y 70, 174, 278`. Tall layout has the laptop at `y 10 to 150`, the proxy at `y 196 to 266`, the server frame at `y 304 to 684` with three slots 96 px high at `y 350, 460, 570`.

**What the animation must show, in this order.**

1. Deploy from the laptop: `crabploy deploy` runs in a terminal and the request reaches the server.
2. The new version starts beside the old one (two versions side by side).
3. The health check passes on the new version.
4. Traffic switches to the new version with zero downtime (no dropped requests; the old version drains).
5. Rollback: one command sends traffic back to the previous version.
6. A pull request preview starts on its own host (`pr-42.<domain>`), then expires on its own and is removed.

**Requirements.** Inline SVG or CSS only (no canvas, video or heavy library). Crisp at any size. Vertical flow on narrow screens and horizontal on wide ones. No script needed. `prefers-reduced-motion: reduce` shows one readable static state. Easing is ease-out or ease-in-out, never linear; springs only subtle. Title and description on the SVG (`role="img"`). Colours come from the page's CSS variables (`--accent`, `--ok`, `--line`, `--card`, `--term`, ...) so light and dark mode follow. Friendly but not childish: one stroke style, small details such as pulses along lines and status dots, no mascot overload; the crab may appear once, for example inside the proxy node.

## Files

- `docs/index.tsx`: the page, the inlined icons and the styles.
- `docs/theme.css`: font faces and the accent colour for the whole docs site.
- `docs/[static]/fonts/`: the two variable fonts and their licences.
