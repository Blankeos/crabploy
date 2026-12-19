#!/usr/bin/env python3
"""Turns the two typefaces into plain outlines, so the logo files need no font.

Writes docs-site/scripts/brand-glyphs.json (read by brand.mjs): the "crabploy" wordmark in Pixelify Sans
(weight 700), and the share image's words: the hero headline and lede in Rethink Sans, the terminal in Fragment Mono. Run it only when the words or the fonts change:

    python3 -m pip install --target /tmp/fontenv fonttools brotli
    PYTHONPATH=/tmp/fontenv python3 docs-site/scripts/brand-glyphs.py

The fonts are SIL Open Font License (docs-site/docs/[static]/fonts), which allows this.
"""
import json
import pathlib

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROOT = pathlib.Path(__file__).resolve().parent.parent
FONTS = ROOT / "docs" / "[static]" / "fonts"


def outline(font_file: str, text: str, weight: int, tracking: float = 0) -> dict:
    """tracking: extra space after each letter, in ems (CSS letter-spacing), e.g. -0.04."""
    font = TTFont(FONTS / font_file)
    if "fvar" in font:
        font = instancer.instantiateVariableFont(font, {"wght": weight})
    upm = font["head"].unitsPerEm
    glyphs = font.getGlyphSet()
    cmap = font.getBestCmap()
    pen = SVGPathPen(glyphs, ntos=lambda v: "%g" % round(v, 2))
    bounds = BoundsPen(glyphs)
    x = 0
    for ch in text:
        name = cmap[ord(ch)]
        # Font units, y pointing down, baseline at y = 0.
        glyphs[name].draw(TransformPen(pen, (1, 0, 0, -1, x, 0)))
        glyphs[name].draw(TransformPen(bounds, (1, 0, 0, -1, x, 0)))
        x += glyphs[name].width + tracking * upm
    return {"d": pen.getCommands(), "bounds": list(bounds.bounds), "text": text, "weight": weight}


SANS = "rethink-sans-latin-wght-normal.woff2"
MONO = "fragment-mono-latin-400-normal.woff2"
# The terminal on the share image. Keep it to what `crabploy deploy` really prints (see hero-slides.tsx DEPLOY_LINES).
TERM = [
    "$ crabploy deploy",
    "-> built the image",
    "-> healthy",
    "-> traffic switched",
    "done: my-app is live",
    "https://my-app.example.com",
]

out = {
    "wordmark": outline("pixelify-sans-latin-wght-normal.woff2", "crabploy", 700),
    # The share image (og.png): the landing hero's headline and lede, and a short `crabploy deploy` in the terminal.
    "og": {
        "head1": outline(SANS, "Deploy to", 800, -0.04),
        "head2": outline(SANS, "your own server.", 800, -0.04),
        "lede1": outline(SANS, "Zero-downtime deploys, rollbacks and", 500),
        "lede2": outline(SANS, "previews from your terminal.", 500),
        "term": [outline(MONO, line, 400) for line in TERM],
    },
}
(ROOT / "scripts" / "brand-glyphs.json").write_text(json.dumps(out, indent=1) + "\n")
print({k: v["bounds"] for k, v in out.items() if "bounds" in v})
print({k: (v["bounds"] if isinstance(v, dict) else [t["bounds"] for t in v]) for k, v in out["og"].items()})
