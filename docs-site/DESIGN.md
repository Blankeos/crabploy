# Landing page design brief

The landing page is `docs-site/docs/index.tsx`. This note records the goals, the copy rules, where the icons come from, what was learned from other pages, and the specification of the hero slot that the animated diagram will fill.

## Goals

- Say what the product is in one line and let terminal text carry the explanation.
- Feel like the maintainer's other projects: warm paper background, one red-orange accent, a friendly crab, plain language.
- Look hand-made. No default "AI landing page" patterns.
- Sell: every section answers "why do I need this?" with a benefit, stated with confidence. Claims are limited to what is built and true. Status, limits and the roadmap live in the docs, not on the landing page.
- Work first on a phone, then on a desktop; light and dark; without JavaScript; with reduced motion.

## What the visitor should feel, in order

1. "It looks simple enough, I get it." The "Get started" section: install on server, install on laptop, `crabploy login`, `crabploy deploy`, each with its real command. The hero command box, the one-file example and the short lists repeat the simplicity.
2. "It runs on a cheap VPS." The "Why Crabploy" section is eight equal cards, outcomes first (no downtime, push to deploy, four lines, cheap VPS, templates, one CLI for all servers, backups, nodes). Rust is only a small proof line under the cards ("One Rust binary. Under 5 MB of RAM at idle."), not a lead card. "One CLI, all your servers" is true today (a profile per server); "Nodes" is "Coming soon" and makes no failover claim. Earlier version: a callout with the Rust mark: "About 5 MB. Under 5 MB of RAM at idle." The figures come from the measurement pages: `crabployd` is 5.1 MB (static musl, `dist` profile) in `docs/spec/backups-status.md`, and the daemon with its proxy read 1.97 MB idle (peak 3.84 MB) on a Debian 12 VM in `docs/spec/footprint.md`, up to 4.6 MB RSS in the container readings in `docs/spec/backups-status.md`. "Under 5 MB" is the bound that holds for all of them. Update the words if those pages change; never state a number that is not in them.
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

The landing page shows 15 well-known apps under "800+ templates" (805 in all: 804 generated from the MIT-licensed Dokploy templates, credited in `THIRD_PARTY_NOTICES.md`, plus hand-written ones such as `noray-go`). Each of the 15 was deployed for real and answered an HTTP request through the proxy: Plausible, Umami, Ghost, WordPress, Directus, n8n, Grafana, Uptime Kuma, Vaultwarden, Metabase, Jellyfin, BookStack, Excalidraw, SearXNG, Adminer. The page does not claim that all 800+ were deployed. The docs page `/templates` lists all 805. A hand-written template is a folder whose `meta.json` has `"source": { "handWritten": true }` plus its own name, description, tags and category; `gen-templates.mjs` takes those from the folder instead of from `--upstream`, its deploy result from the "Hand-written templates" table in DEPLOY-RESULTS.md, and its logo (a Lucide controller icon for `noray-go`) from `logos/<slug>.svg`.

- **Data.** `node docs-site/scripts/gen-templates.mjs --repo <crabploy-templates> --upstream <Dokploy templates checkout> [--logos]` generates everything from the templates repository, nothing is typed by hand: `docs/[static]/templates/templates.json` (all templates, one per line), `docs/_data/templates.ts` (the same data as a module) and `docs/_data/featured.ts` (the landing page's 15). gittydocs copies only pages and private `.ts`/`.tsx` modules (folders starting with `_`) into the build, not `.json` files, which is why the module exists. Names, descriptions and tags come from Dokploy's per-template `meta.json`; the status comes from the templates repository (`DEPLOY-RESULTS.md`, `VALIDATION.md`, each `REPORT.md`).
- **Status.** `deployed` (36): deployed for real and answered HTTP. `validated` (671): passes `crabploy deploy --dry-run`, not deployed. `review` (97): fails the dry run or needs a human decision. The script warns if the counts it parses disagree with the totals written in those files.
- **Categories.** One per template, from its Dokploy tags through a small table in the script (AI, Analytics, Automation, Business, CMS, Database, Dev tools, Media, Messaging, Monitoring, Networking, Productivity, Security, Storage, Other).
- **Logos.** The real marks from Simple Icons (CC0 1.0 asset files) for the 73 templates whose name matches a mark exactly, fetched through Iconify with `--logos` and committed as SVG in `docs/[static]/templates/logos/`. Two name collisions are excluded by hand (`hermes`, `flower`). Every other template gets one neutral package icon. Marks are drawn in one colour with a CSS mask over `currentColor`, so light and dark mode follow the page. They stay trademarks of their owners; they identify the apps and imply no endorsement. Dokploy's blueprint folders also carry logos, but in mixed formats (PNG, JPEG, SVG), which would not give one consistent treatment.
- **Page.** `docs/templates.tsx`: the steps to use a template, the `vars.toml` format, a worked Directus example with real CLI output, the status legend, then the gallery. Without JavaScript the gallery is a plain list of all 804 links (browsers skip rendering off-screen cards with `content-visibility`). With JavaScript it adds search, a category filter, a status filter and a "Show more" button that reveals 60 at a time, deployed templates first. The built HTML is about 470 KB (54 KB gzipped).
- **Landing.** Three columns on phones, five from 640 px. Each tile has the logo, the name and one use-case tag. The button below links to the templates page.

## Hero layout

Centered. The headline, one supporting line, the install command and the buttons sit in one column on the page's center axis; nothing sits in a separate column. The creative pieces frame that column instead of competing with it.

- **Command box (the main call to action).** A dark terminal block directly under the supporting line, with three tabs ("Server", "Laptop", "CI", see below) and a Copy button. The command is not pre-selected. The tabs and the Copy button are in the server-rendered HTML in their final shape (Server selected), so nothing changes when the page hydrates; clicking the command text copies it too. Long lines wrap inside the box. The tabs and button are at least 2.5 rem tall. The base URL is the real release URL (see "Install URLs" below).
- **Tabs, three places.** The command box has three real tab buttons (`role="tab"`, `aria-selected`, roving `tabindex`, Arrow, Home and End keys): Server (the server one-liner and the login line it prints), Laptop (the client one-liner, `crabploy login`, `crabploy deploy`) and CI (a GitHub Actions snippet that installs the client and runs `crabploy deploy --yes` with the API key from a secret; the server comes from `crabploy.toml`). Without JavaScript a `<noscript>` style shows all three panels one under the other with a small label each; otherwise only the active one is shown, the panels share one grid cell so the box keeps the height of the tallest, and Copy copies the active panel.
- **Four-step strip.** Server, Laptop or CI, Log in, Deploy, each with its real command. It matches the tabs: server first, then laptop or CI.
- **Vercel wording.** Plain text only, used twice on the landing page ("push to deploy, like Vercel" in the CI tab and "Preview every PR, like Vercel" as a benefit title) and once on the previews docs page. No logo, no claim of affiliation.
- **Secondary links.** Docs and GitHub are outlined buttons under the command box, after a small "Install guide" link.
- **Framing pieces.** On screens of 1120 px and wider, a terminal fragment floats at the left and three status chips (`v2 live`, `v1 standby`, `pr-42 · 7d`) float at the right, on a faint dotted grid that fades toward the edges. They are decoration (`aria-hidden`) and are static. On narrower screens they are hidden, and the flow section below carries the story.

## How it works (the slideshow)

`docs/_components/hero-slides.tsx`, used by `docs/index.tsx` right under the hero. It replaces the earlier animated deploy-flow drawing (too slow to show a result, and a box labelled "Proxy" meant nothing to a newcomer).

**What it shows.** Seven steps, in the order a person does them: Install, Clone, Enter, Config, Deploy, Live, Preview. Each step is a short caption plus a frame: a terminal (a command, then the CLI's output), the `crabploy.toml` file in an editor window, or a browser window with the deployed site. The deploy and preview output lines are the real wording of `crabploy deploy` (`crates/crabploy/src/output.rs`). The example app is `hello` on `hello.example.com`.

**Behaviour.**
- Each command types in under a second with a block cursor, then the output lines appear about 100 ms apart, and the step settles on its finished state (an idle prompt with a blinking cursor). Result steps (the file, the browser) show their content line by line, fast.
- Arrow buttons, numbered dots with labels (labels from 760 px up), Left and Right keys, swipe on phones, and a tap on the frame to skip the typing and show the finished step. Pressing next, previous or a dot while a step is still typing skips the typing too: the step you land on shows finished. The last step loops back to the first.
- Autoplay: it runs only while the slideshow is on screen, about 3.5 s a step, and stops for good on the first touch, click, key or focus. With `prefers-reduced-motion` there is no typing and no autoplay; every step shows finished.
- Each command has a copy button (the shared one, below), and clicking the command row copies it.

**No flash, no layout shift.** The server renders every step in its finished state and the first step is the visible one. Steps share one grid cell, so the box is as tall as the tallest step and never resizes. The script only adds typing, the controls and autoplay. Without JavaScript a `<noscript>` style shows every step in a column. Fonts are preloaded (`<link rel="preload">` for Rethink Sans and Fragment Mono), and a throttled reload (slow 3G, 4x CPU) measured a layout shift score of 0.000.

**Copy button (one component, `_components/copy.tsx`).** A clipboard icon with the word "Copy" next to it; after a successful copy the icon becomes a check and the word "Copied" for 2 s (`aria-live`). It uses the async clipboard API where the page allows it, and a hidden-textarea `execCommand("copy")` fallback otherwise (the plain-http preview, older iOS Safari), written the iOS-safe way. It never leaves the visible command selected; if both methods fail the button says "Hold to copy". The command text is not pre-selected. Used by the hero install tabs, the four-step strip and the slideshow.

**Install URLs.** The commands on this page use the real release URL, `https://github.com/Blankeos/crabploy/releases/latest/download/...` (the same one `docs/guides/install.md` uses). The docs pages (`.mdx`) still write `<release-url>`.

**Lessons from the haloy.dev section.** A story told left to right, real text inside the frames, a clear end state, and a visible sense of progress (here: the numbered dots).

## Polish pass (Dec 2026)

- **Why Crabploy** is a ruled grid (hairline rows, the icon inline in the accent colour), not eight bordered cards with tinted icon tiles.
- **Template gallery** is one ruled grid with shared hairlines instead of 15 separate bordered tiles; phones show three rows (nine apps) and the "All templates" button.
- **Get started** is a 2 x 2 grid from 760 px up (number + title, no extra icon); commands wrap at slashes and pipes (`<wbr>`), never in the middle of a word.
- **One file** shows the same four-line `build = "."` file as the slideshow, and the agent session is the real `crabploy deploy --dry-run --json` output of that file (it wraps at commas and colons).
- **Hero:** the "Install guide" link sits in the command box's footer row, not as an orphan line under it.
- **Works with** lists only products Crabploy works with (Rust is the language, shown in the proof line) and has its own plug icon.
- **The page ends** on a short call to action ("Deploy your first app tonight." + the server command + Quickstart and GitHub) and a footer with Docs, Templates, Compare and GitHub. The footer makes no licence claim until the repository has one.

## Files

- `docs/index.tsx`: the page, the inlined icons and the styles.
- `docs/_components/hero-slides.tsx`: the "How it works" slideshow, its script and its CSS. `docs/_components/copy.tsx`: the copy button. `docs/_components/icons.tsx`: the inlined Lucide icons. (Private components: a folder starting with `_` is not a page.)
- `docs/theme.css`: font faces and the accent colour for the whole docs site.
- `docs/[static]/fonts/`: the two variable fonts and their licences.

## Logo

The pixel crab (13 x 8 pixels) is the mark; the wordmark is "crabploy" in Pixelify Sans. Both live in `scripts/brand.mjs` (grid) and `scripts/brand-glyphs.json` (outlines), which generates the favicon, app icons, lockups and the share image. The nav shows the crab at 2 px a pixel (26 x 16) with the pixel wordmark; the dark theme swaps to the lighter red (`#ff7d5b`). Rules: `assets/brand/README.md`.
