#!/usr/bin/env python3
"""Turns the two typefaces into plain outlines, so the logo files need no font.

Writes docs-site/scripts/brand-glyphs.json (read by brand.mjs): the "crabploy" wordmark in Pixelify Sans
(weight 700) and the tagline in Rethink Sans (weight 700). Run it only when the words or the fonts change:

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


def outline(font_file: str, text: str, weight: int) -> dict:
    font = instancer.instantiateVariableFont(TTFont(FONTS / font_file), {"wght": weight})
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
        x += glyphs[name].width
    return {"d": pen.getCommands(), "bounds": list(bounds.bounds), "text": text, "weight": weight}


out = {
    "wordmark": outline("pixelify-sans-latin-wght-normal.woff2", "crabploy", 700),
    "tagline": outline("rethink-sans-latin-wght-normal.woff2", "Deploy to your own server.", 700),
}
(ROOT / "scripts" / "brand-glyphs.json").write_text(json.dumps(out, indent=1) + "\n")
print({k: v["bounds"] for k, v in out.items()})
