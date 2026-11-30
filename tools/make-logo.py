#!/usr/bin/env python3
"""Generate the DABforge logo files. Text is converted to outlines, so the SVGs need no fonts to display.

Usage: make-logo.py FONT_EXTRABOLD FONT_MEDIUM OUT_DIR
       (Montserrat ExtraBold + Medium, SIL OFL)
Needs: fontTools (Debian: python3-fonttools). PNG previews: rsvg-convert.
"""
import math
import os
import subprocess
import sys

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

EMBER = ('#FFC93C', '#FF8A1F', '#FF4D1A')  # arcs, inner to outer
DAB_COLOUR = '#FF7A1A'
STEEL_ON_DARK = '#DCE1E8'
STEEL_ON_LIGHT = '#23272E'
DARK_BG = '#14171C'

# Anvil, side view, horn to the left, in a 120x120 box.
ANVIL = ('M 30 62 L 104 62 L 104 71 Q 104 76 98 77 L 91 78 Q 84 80 83 88 L 85 97 Q 87 101 95 102 '
         'L 97 102 L 97 108 L 29 108 L 29 102 L 31 102 Q 39 101 41 97 L 43 88 Q 42 80 34 78 '
         'Q 19 75 9 68 Q 5 65 8 63 Q 18 62 30 62 Z')
STRIKE = (67, 56)  # point on the face where the "signal" is forged


def arcs(stroke_w=6.0, half_angle=55):
    cx, cy = STRIKE
    out = []
    for r, colour in zip((12, 24, 36), EMBER):
        a = math.radians(half_angle)
        x1, x2 = cx - r * math.sin(a), cx + r * math.sin(a)
        y = cy - r * math.cos(a)
        out.append('<path d="M %.2f %.2f A %d %d 0 0 1 %.2f %.2f" fill="none" stroke="%s" '
                   'stroke-width="%.1f" stroke-linecap="round"/>' % (x1, y, r, r, x2, y, colour, stroke_w))
    out.append('<circle cx="%d" cy="%d" r="4.2" fill="%s"/>' % (cx, cy, EMBER[0]))
    return '\n'.join(out)


def mark(steel):
    return '<path d="%s" fill="%s"/>\n%s' % (ANVIL, steel, arcs())


class Font:
    def __init__(self, path):
        self.tt = TTFont(path)
        self.glyphs = self.tt.getGlyphSet()
        self.cmap = self.tt.getBestCmap()
        self.upem = self.tt['head'].unitsPerEm
        self.hmtx = self.tt['hmtx']
        self.kern = self._pair_kerning()

    def _pair_kerning(self):
        """First-match pair adjustments from the GPOS 'kern' feature (PairPos format 1 and 2)."""
        table = {}
        if 'GPOS' not in self.tt:
            return table
        gpos = self.tt['GPOS'].table
        idx = set()
        for fr in gpos.FeatureList.FeatureRecord:
            if fr.FeatureTag == 'kern':
                idx.update(fr.Feature.LookupListIndex)
        self._pair_lookups = []
        for i in sorted(idx):
            lk = gpos.LookupList.Lookup[i]
            for st in lk.SubTable:
                if lk.LookupType == 9:
                    st = st.ExtSubTable
                if getattr(st, 'Format', None) in (1, 2) and hasattr(st, 'Coverage'):
                    self._pair_lookups.append(st)
        return table

    def kerning(self, left, right):
        for st in self._pair_lookups:
            cov = st.Coverage.glyphs
            if left not in cov:
                continue
            if st.Format == 1:
                ps = st.PairSet[cov.index(left)]
                for pvr in ps.PairValueRecord:
                    if pvr.SecondGlyph == right:
                        v = getattr(pvr.Value1, 'XAdvance', 0) if pvr.Value1 else 0
                        return v or 0
            else:
                c1 = st.ClassDef1.classDefs.get(left, 0)
                c2 = st.ClassDef2.classDefs.get(right, 0)
                rec = st.Class1Record[c1].Class2Record[c2]
                v = getattr(rec.Value1, 'XAdvance', 0) if rec.Value1 else 0
                if v:
                    return v
        return 0

    def path(self, text, size, x, baseline, tracking=0.0):
        """SVG path data for text starting at x on the baseline; returns (d, end_x)."""
        s = size / self.upem
        names = [self.cmap[ord(ch)] for ch in text]
        parts, pen_x = [], x
        for i, name in enumerate(names):
            sp = SVGPathPen(self.glyphs)
            self.glyphs[name].draw(TransformPen(sp, (s, 0, 0, -s, pen_x, baseline)))
            parts.append(sp.getCommands())
            adv = self.hmtx[name][0]
            if i + 1 < len(names):
                adv += self.kerning(name, names[i + 1])
            pen_x += adv * s + (tracking if i + 1 < len(names) else 0)
        return ' '.join(parts), pen_x


def svg(w, h, body, bg=None):
    rect = '<rect width="%d" height="%d" fill="%s"/>\n' % (w, h, bg) if bg else ''
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="%d" height="%d">\n%s%s\n</svg>\n'
            % (w, h, w, h, rect, body))


def wordmark(bold, medium, steel, x0=130, baseline=86, size=56):
    d1, x1 = bold.path('DAB', size, x0, baseline, tracking=1.0)
    d2, x2 = medium.path('forge', size, x1 + 2, baseline, tracking=0.5)
    body = '<path d="%s" fill="%s"/>\n<path d="%s" fill="%s"/>' % (d1, DAB_COLOUR, d2, steel)
    return body, x2


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    bold, medium, out = Font(sys.argv[1]), Font(sys.argv[2]), sys.argv[3]
    os.makedirs(out, exist_ok=True)
    files = {}
    for variant, steel in (('dark', STEEL_ON_DARK), ('light', STEEL_ON_LIGHT)):
        text, end = wordmark(bold, medium, steel)
        w = math.ceil(end + 10)
        files['dabforge-logo-%s.svg' % variant] = svg(w, 120, mark(steel) + '\n' + text)
        files['dabforge-mark-%s.svg' % variant] = svg(120, 120, mark(steel))
    icon = ('<rect width="120" height="120" rx="26" fill="%s"/>\n<g transform="translate(6 2) scale(0.9)">%s</g>'
            % (DARK_BG, mark(STEEL_ON_DARK)))
    files['dabforge-icon.svg'] = svg(120, 120, icon)
    for name, content in files.items():
        with open(os.path.join(out, name), 'w') as f:
            f.write(content)
    # previews on their intended backgrounds
    prev = os.path.join(out, 'preview')
    os.makedirs(prev, exist_ok=True)
    for name in files:
        src = os.path.join(out, name)
        png = os.path.join(prev, name[:-4] + '.png')
        bg = '#FFFFFF' if 'light' in name else DARK_BG
        subprocess.run(['rsvg-convert', '-z', '4', '-b', bg, '-o', png, src], check=True)
    print('\n'.join(sorted(files)))


if __name__ == '__main__':
    main()
