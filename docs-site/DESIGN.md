# Landing page design brief

The landing page is `docs-site/docs/index.tsx`. This note records the goals, what was borrowed from other pages and why, and the rules the page follows.

## Goals

- Explain the product in one sentence and show it working before anything else.
- Feel like the maintainer's other projects: warm paper background, one red-orange accent, a friendly crab, plain language.
- Look hand-made. No default "AI landing page" patterns.
- Be honest: the status line and the last section say what has and has not been run.
- Work first on a phone, then on a desktop; light and dark; without JavaScript; with reduced motion.

## What the page does not use

- An editorial serif display headline, or any serif.
- Gradient blobs, glass panels, a centered hero over three feature cards, emoji as decoration.
- Invented testimonials, logos, statistics or marketing filler. Every number and command on the page comes from the built binary, the docs or the recorded test results.
- Web fonts loaded from a third-party host. Both typefaces are self-hosted (`docs/[static]/fonts`, SIL Open Font License, licence files alongside).

## Type and colour

- Headings and text: Bricolage Grotesque (variable weight). It has the friendliness of the crab character without being childish, and it is not one of the faces that the usual generated pages use.
- Code and terminal text: Geist Mono (variable weight).
- Light: warm paper (`#fbf5ec`), near-black brown ink, one accent (`#c2381f`). Dark: warm black (`#17110d`), cream ink, a lighter accent (`#ff7d5b`). Terminals stay dark in both modes so the code blocks look the same everywhere.
- Contrast is checked against the text sizes used; the accent is only used for large text, short labels and lines.

## References and what was learned from them

- **Haloy's "All you need is a Dockerfile and a config" section** (`haloy.dev`). What makes it work: three nodes read left to right (input, the config as a real window with real file contents, the resulting URL); a quiet progress bar shows that the example is cycling; the content inside the windows is real, not a picture of text. Borrowed: the idea of a loop whose frames are real commands and real file names, and a small status mark on the resulting node. Not borrowed: its artwork, layout or code. Crabploy's diagram tells a different story (a new version beside the old one, a switch, a rollback, a preview that expires) and is drawn from scratch.
- **The maintainer's own sites** (crabcode, gittydocs, crabenv): a warm cream page with an orange accent, a friendly crab, short sentences. Borrowed: the palette family and the crab as the one character.
- **Restrained tool pages** (Kamal, Fly, Zed, Ghostty, Bun, uv): a plain one-line promise, real terminal output instead of screenshots of dashboards, lists separated by thin rules instead of cards. Borrowed: the structure of "promise, proof, install, what it leaves out", and the ruled lists.

## The hero diagram

An inline SVG, drawn in two layouts: a row on wide screens and a column on narrow ones. It is a 20 second loop made of CSS keyframes only (no script, no canvas, no video):

1. A server runs version 1 and the proxy sends it traffic.
2. `crabploy deploy`: version 2 starts beside version 1.
3. Its health check passes; traffic switches; version 1 drains and becomes standby.
4. `crabploy rollback`: traffic goes back to version 1.
5. `crabploy deploy --preview pr-42`: a third copy starts on its own host, with an expiry bar that runs out and the preview is removed.

Details that matter: the packets travel along the connecting lines with an ease-in-out curve (SMIL `animateMotion`); every state change fades with ease-in-out; the slots are always drawn, as empty dashed places, so nothing jumps; the crab sits inside the proxy node as the doorman.

Accessibility and fallbacks:

- The SVG has a title and description, and the four steps are also written as an ordered list under it. The list highlights the current step during the loop. Nothing is only in the animation.
- With `prefers-reduced-motion: reduce` the animation and the moving packets are off and the diagram shows one readable end state (version 2 live, version 1 on standby, a preview present).
- Without JavaScript the page is complete; the animation is CSS and SMIL.
- Colours come from the same variables as the page, so the diagram follows light and dark mode.

## Files

- `docs/index.tsx`: the page, the diagram and the styles for both.
- `docs/theme.css`: font faces and the accent colour for the whole docs site, so the docs pages use the same typefaces.
- `docs/[static]/fonts/`: the two variable fonts and their licences.
