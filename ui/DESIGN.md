# Dashboard layout rules

One page so every screen is spaced and weighted the same. Tokens live in `src/styles/tokens.css`;
`bun run lint:spacing` fails on a raw length, and the e2e's spacing check (`e2e/spacing.mjs`)
fails when two stacked blocks end up too close in a real browser.

## Spacing scale

4 · 8 · 12 · 16 · 24 · 32 · 48 (`--space-1` … `--space-12`). Nothing else.

| Gap | Token | Where |
| --- | --- | --- |
| 4 | `--label-gap` | the lines of one row: a name, its address, its meta line |
| 8 | `--inline-gap` | icon to text, chip to chip, button to button; a figure's parts |
| 12 | `--block-gap` | inside a section: its label to its content, a list to the note under it |
| 16 | `--stack-gap` | between blocks of a screen: a banner, the buttons, a section; a section's buttons under its content |
| 24 / 32 | `--section-gap` | between sections (phone / desktop) |

Margins between siblings are never set by hand: the container's `gap` spaces its children.

## Primitives (`src/components/ui-kit.tsx`)

- **Page** (`.page`, `.page-flow`): a screen's column, children `--stack-gap` apart.
- **Section** (`<Section id title note>`): every titled part of a screen. The label, then its
  blocks `--block-gap` apart. A quiet note goes at the label's end (`note`), not under it.
- **Facts** (`<Facts rows>`): label and value pairs (Details, Backups, your account).
- **Row** (`.list > li > .row`): one thing per line in a list: dot, the lines (`.row-main`), and
  what is at its end (`.row-trail`). A text or icon button at the end lines up with the page edge.
- **Figure** (`<Figure label value note>`): a measure. Its number large with the unit small, then
  what draws it (a meter, a sparkline), then one quiet line. Figures sit in `.tiles` (two
  across; `wide` takes the row).
- **Note** (`.note`): one quiet sentence, at most two lines, under what it explains.

## Type

| Role | Size / weight |
| --- | --- |
| Screen title | 28 / 650 |
| Sheet title | 22 / 650 |
| Figure value | 28 / 650, unit 15 / 500 |
| Row name | 15 / 600 |
| Body, buttons | 15 |
| Facts, row address | 13 (address and values in mono) |
| Section label | 12 / 600 uppercase |
| Note, meta, caption | 12, ink-3 |

## Copy

Fewer words. People scan a dashboard; they do not read it.

- **Titles: 1 to 3 words.** "HTTPS domain", not "Server domain with HTTPS".
- **States: 1 to 3 words.** "On", "Not set", "Connected as Blankeos".
- **Buttons: 1 or 2 word verbs.** "Restart", "Add variable", "Copy".
- **At most one helper line per section**, and only when it adds something the label does not
  say. Never a sentence that restates the label.
- **Numbers, not sentences.** "0.4%", not "0.4% of the machine"; the section note says the
  period ("last 24 hours").
- **Details behind a tap or in the docs.** A row shows its state; the why, the command and the
  link appear when it is opened.
- **Red means it takes something away.** `<Button tone="ghost" danger>` opens it, `tone="danger"`
  confirms it, and both name what goes ("Delete variable"). Never a color class on a button.

## Checking a change

Screenshot every screen you touched at iPhone width, light and dark, and look at it: gaps,
lines touching, numbers that do not read first, words that could go. Then run the e2e, which
fails on fields under 16px, anything off the screen, a cut-off focus ring, and blocks too close.
