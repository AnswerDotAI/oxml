"""WordprocessingML unit conversions to integer twips, half-points, eighth-points, and EMUs.

```{python}
assert twips(inch=1) == 1440 and half_points(11) == 22
assert eighth_points(0.5) == 4 and emu(inch=1) == 914400
```
"""
# - order: 17
# - title: Units
__all__ = ['twips', 'half_points', 'eighth_points', 'emu']

def twips(pt=0, inch=0, cm=0, mm=0, px=0):
    "Convert lengths to twips (twentieths of a point), used for indents, spacing, and table widths."
    return round(pt * 20 + inch * 1440 + cm * 1440 / 2.54 + mm * 1440 / 25.4 + px * 15)

def half_points(pt):
    "Convert points to half-points, used for font sizes (`w:sz` in run properties)."
    return round(pt * 2)

def eighth_points(pt):
    "Convert points to eighth-points, used for border widths (`w:sz`)."
    return round(pt * 8)

def emu(inch=0, cm=0, mm=0, pt=0, px=0, dpi=96):
    "Convert lengths to English metric units (EMUs), used for drawing and image extents."
    return round(inch * 914400 + cm * 360000 + mm * 36000 + pt * 12700 + px * 914400 / dpi)
