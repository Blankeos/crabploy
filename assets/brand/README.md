# 🦀 Crabploy logo

The crab is a 13 × 8 pixel grid. Every file here is generated from it:

```sh
node docs-site/scripts/brand.mjs     # rewrites this folder and docs-site/docs/[static]/brand/ (needs rsvg-convert)
```

| File | Use it for |
|---|---|
| `crabploy-mark-red.svg` / `-black.svg` / `-white.svg` | The crab alone, on a transparent background. White is for dark backgrounds. |
| `crabploy-mark-red-dark.svg` | The crab in the lighter red the site uses on dark pages. |
| `crabploy-mark.svg` | The crab in `currentColor`: it takes the text colour around it. |
| `crabploy-lockup-horizontal.svg` (`-dark`, `-mono`) | Crab and the `crabploy` wordmark side by side. The default for headers and READMEs. |
| `crabploy-lockup-stacked.svg` (`-dark`, `-mono`) | Crab above the wordmark, for square spaces. |
| `crabploy-icon-red-on-cream.svg`, `crabploy-icon-white-on-black.svg` | Rounded app icons. |
| `favicon.svg`, `favicon.ico`, `favicon-16/32/48.png` | Browser tab icons. The SVG switches to a lighter red on a dark tab. |
| `apple-touch-icon.png`, `android-chrome-192/512.png`, `site.webmanifest` | Home-screen icons. |
| `og.png` (`og.svg`) | The 1200 × 630 link-preview image: the landing hero with a short `crabploy deploy`. |

The wordmark is outlines, not text: no file needs a font.

## Rules

- **Colours.** Red `#c2381f` on light, `#ff7d5b` on dark, black `#17110d`, white, or one colour of your own for the mono files. Do not use other colours, gradients or outlines.
- **Clear space.** Keep at least one crab-pixel of empty space on every side (one eighth of the crab's height).
- **Smallest size.** The crab alone: 16 px wide is the floor, and it looks best at 13, 26, 39 px (whole pixels). The lockups: 120 px wide.
- **Do not** stretch, rotate, recolour, add a shadow, redraw the crab, or set the wordmark in a font. Scale it as a whole.
- **Pixels stay sharp.** The files use `shape-rendering="crispEdges"`. In HTML, show an SVG at a size that is a multiple of 13 px wide when you can.
