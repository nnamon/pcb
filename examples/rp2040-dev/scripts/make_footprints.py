#!/usr/bin/env python3
"""Writes the footprints JLCPCB has no part for, into footprints/: 2.54 mm pin-header rows fitted by hand and a
1.5 mm test pad. Run it from the project folder: python3 scripts/make_footprints.py
"""
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HEAD = '(footprint "{name}" (version 20260206) (generator "pcb") (layer "F.Cu")\n    (attr {attr})\n'
TEXT = ('    (property "Reference" "REF**" (at 0 0 0) (layer "F.SilkS") (hide yes) (effects (font (size 0.8 0.8) (thickness 0.15))))\n'
        '    (property "Value" "{name}" (at 0 0 0) (layer "F.Fab") (hide yes) (effects (font (size 0.6 0.6) (thickness 0.1))))\n')


def header(n):
    """A vertical row of n pins on a 2.54 mm pitch, pin 1 at the top, the origin at the row's middle."""
    name = f"PinHeader_1x{n:02d}_P2.54mm"
    top = -(n - 1) * 2.54 / 2
    o = HEAD.format(name=name, attr="through_hole exclude_from_pos_files") + TEXT.format(name=name)
    x, y = 1.27, -top + 1.27
    for layer, grow, width in (("F.SilkS", 0.06, 0.15), ("F.Fab", 0.0, 0.1)):
        a, b = x + grow, y + grow
        for p, q in (((-a, -b), (a, -b)), ((a, -b), (a, b)), ((a, b), (-a, b)), ((-a, b), (-a, -b))):
            o += f'    (fp_line (start {p[0]:.3f} {p[1]:.3f}) (end {q[0]:.3f} {q[1]:.3f}) (stroke (width {width}) (type solid)) (layer "{layer}"))\n'
    # pin 1: a line across the row under it
    o += f'    (fp_line (start {-x - 0.06:.3f} {top + 1.27:.3f}) (end {x + 0.06:.3f} {top + 1.27:.3f}) (stroke (width 0.15) (type solid)) (layer "F.SilkS"))\n'
    o += f'    (fp_rect (start {-x - 0.5:.3f} {-y - 0.5:.3f}) (end {x + 0.5:.3f} {y + 0.5:.3f}) (stroke (width 0.05) (type solid)) (fill none) (layer "F.CrtYd"))\n'
    for i in range(n):
        shape = "rect" if i == 0 else "circle"
        o += f'    (pad "{i + 1}" thru_hole {shape} (at 0 {top + i * 2.54:.3f}) (size 1.7 1.7) (drill 1.0) (layers "*.Cu" "*.Mask"))\n'
    return name, o + ")\n"


def testpad(d):
    name = f"TestPad_D{d}mm"
    o = HEAD.format(name=name, attr="smd exclude_from_pos_files exclude_from_bom") + TEXT.format(name=name)
    o += f'    (fp_circle (center 0 0) (end {d / 2 + 0.25} 0) (stroke (width 0.05) (type solid)) (fill none) (layer "F.CrtYd"))\n'
    o += f'    (pad "1" smd circle (at 0 0 0) (size {d} {d}) (layers "F.Cu" "F.Mask"))\n'
    return name, o + ")\n"


for name, text in (header(12), header(3), testpad(1.5)):
    open(os.path.join(ROOT, "footprints", name + ".kicad_mod"), "w").write(text)
    print("wrote footprints/" + name + ".kicad_mod")
