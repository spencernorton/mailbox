#!/usr/bin/env python3
"""Draws the Norvi build's wordmark the way the upstream one is drawn.

    scripts/norvi-wordmark.py <Manrope[wght].ttf> [name]

The upstream "Penguin Mail" lettering in domain/src/wordmark.svg and
app/data/band/idle.svg is Manrope Bold at 100 units to the em, kerned, with
-1.2 units of tracking between letters; this script reproduces that path
exactly when given "Penguin Mail". Given the Norvi name (Mailbox by default)
it writes two files under app/data/norvi/:

- wordmark.svg, for the page the browser shows when sign-in hands back;
- band-idle.svg, the first-run band's idle pose: the upstream envelope with
  the new lettering beside it, the pair centred on the band as upstream's is.

Manrope is the variable font from github.com/google/fonts (ofl/manrope). It
is not bundled: the outputs are outlines and need no font at run time.
Needs fontTools.
"""
import re
import sys
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.boundsPen import BoundsPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parent.parent
TRACK = -1.2
# Where upstream's idle pose puts its lettering: scale, baseline and the gap
# after the envelope, which spans x 20 to 144 on a 440-wide band.
BAND_W, ICON_LEFT, ICON_RIGHT = 440.0, 20.0, 144.0
SCALE, BASELINE_Y, GAP = 0.42, 95.78 + 0.42 * 72, 26.76


def ntos(v):
    v = round(v + 0.0, 1)
    return str(int(v)) if v == int(v) else f"{v:.1f}"


def kerning(font):
    pairs = {}
    for lookup in font["GPOS"].table.LookupList.Lookup:
        subs = lookup.SubTable
        if lookup.LookupType == 9:
            subs = [s.ExtSubTable for s in subs]
        elif lookup.LookupType != 2:
            continue
        for st in subs:
            if st.LookupType != 2:
                continue
            if st.Format == 1:
                for i, first in enumerate(st.Coverage.glyphs):
                    for pvr in st.PairSet[i].PairValueRecord:
                        pairs.setdefault((first, pvr.SecondGlyph), getattr(pvr.Value1, "XAdvance", 0) or 0)
            elif st.Format == 2:
                c1, c2 = st.ClassDef1.classDefs, st.ClassDef2.classDefs
                for first in st.Coverage.glyphs:
                    row = st.Class1Record[c1.get(first, 0)].Class2Record
                    for second, k2 in c2.items():
                        v = getattr(row[k2].Value1, "XAdvance", 0) or 0
                        if v:
                            pairs.setdefault((first, second), v)
    return lambda a, b: pairs.get((a, b), 0)


def outline(font_path, text, dy=0.0):
    """The path for `text`, y down, baseline at `dy`, and its x extent."""
    font = instantiateVariableFont(TTFont(font_path), {"wght": 700}, inplace=False)
    scale = 100 / font["head"].unitsPerEm
    glyphs, cmap, kern = font.getGlyphSet(), font.getBestCmap(), kerning(font)
    names = [cmap[ord(ch)] for ch in text]
    pen, bounds = SVGPathPen(glyphs, ntos=ntos), BoundsPen(glyphs)
    x = 0.0
    for i, name in enumerate(names):
        matrix = (scale, 0, 0, -scale, x * scale, dy)
        glyphs[name].draw(TransformPen(pen, matrix))
        glyphs[name].draw(TransformPen(bounds, matrix))
        x += glyphs[name].width
        if i + 1 < len(names):
            x += kern(name, names[i + 1]) + TRACK / scale
    xmin, _, xmax, _ = bounds.bounds
    return pen.getCommands(), xmin, xmax


def main():
    font = sys.argv[1]
    name = sys.argv[2] if len(sys.argv) > 2 else "Mailbox"
    out = ROOT / "app/data/norvi"
    out.mkdir(parents=True, exist_ok=True)

    path, xmin, xmax = outline(font, name)
    left, width = int(xmin) - 1, int(round(xmax - xmin)) + 2
    (out / "wordmark.svg").write_text(
        f'<svg class="wordmark" viewBox="{left} -74 {width} 101" aria-hidden="true">'
        f'<path d="{path}"/></svg>\n'
    )

    # The band: upstream's idle pose without its lettering, the envelope
    # moved so the envelope and the new lettering sit centred as before.
    idle = (ROOT / "app/data/band/idle.svg").read_text()
    upstream_word = re.search(r'<path d="M225\.7[^"]*"[^>]*/>', idle).group(0)
    art = idle.replace(upstream_word, "")
    head, body = art.split("</defs>", 1)
    body = body.replace("</svg>", "")
    total = (ICON_RIGHT - ICON_LEFT) + GAP + SCALE * (xmax - xmin)
    shift = (BAND_W - total) / 2 - ICON_LEFT
    word_x = ICON_RIGHT + shift + GAP - SCALE * xmin
    path, _, _ = outline(font, name)
    (out / "band-idle.svg").write_text(
        f'{head}</defs><g transform="translate({shift:.2f} 0)">{body}</g>'
        f'<path d="{path}" fill="#fbf7f0" '
        f'transform="translate({word_x:.2f} {BASELINE_Y:.2f}) scale({SCALE})"/></svg>\n'
    )


if __name__ == "__main__":
    main()
