"""Four-layer boards for the length, return-path and tune cases (0.13.0), written as KiCad 10 text with a stackup, so
via barrels have known heights, and a .kicad_pro with 0.1 mm rules beside each.

Stackup (mm): F.Cu 0.035, prepreg 0.2, In1.Cu 0.0175, core 1.065, In2.Cu 0.0175, prepreg 0.2, B.Cu 0.035. Copper
heights, from the top of F.Cu to each layer's middle: Z below. A via from F.Cu to In2.Cu is 1.30875 mm of barrel.

Parts: U1 at x 5 and U2 at x 35, one pad per net at the rows ROW gives; nets are routed per variant.

Usage: python3 length_board.py VARIANT OUT.kicad_pcb    (VARIANTS below)
"""
import json
import os
import sys

Z = {"F.Cu": 0.0175, "In1.Cu": 0.035 + 0.2 + 0.00875, "In2.Cu": 0.035 + 0.2 + 0.0175 + 1.065 + 0.00875, "B.Cu": 0.035 + 0.2 + 0.0175 + 1.065 + 0.0175 + 0.2 + 0.0175}
ROW = {"R": 10.0, "S": 20.0, "T": 30.0, "P": 40.0, "N": 40.4, "X": 50.0}
VARIANTS = ["barrel", "plane", "long", "excursion", "short", "pair", "reroute", "locked"]

HEAD = """(kicad_pcb (version 20260206) (generator "pcb") (generator_version "10.0")
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (4 "In1.Cu" signal)
    (6 "In2.Cu" signal)
    (2 "B.Cu" signal)
    (13 "F.Paste" user)
    (15 "B.Paste" user)
    (5 "F.SilkS" user "F.Silkscreen")
    (7 "B.SilkS" user "B.Silkscreen")
    (1 "F.Mask" user)
    (3 "B.Mask" user)
    (25 "Edge.Cuts" user)
    (31 "F.CrtYd" user "F.Courtyard")
    (29 "B.CrtYd" user "B.Courtyard")
    (35 "F.Fab" user)
    (33 "B.Fab" user)
  )
  (setup
    (stackup
      (layer "F.SilkS" (type "Top Silk Screen"))
      (layer "F.Mask" (type "Top Solder Mask") (thickness 0.01))
      (layer "F.Cu" (type "copper") (thickness 0.035))
      (layer "dielectric 1" (type "prepreg") (thickness 0.2) (material "FR4") (epsilon_r 4.5) (loss_tangent 0.02))
      (layer "In1.Cu" (type "copper") (thickness 0.0175))
      (layer "dielectric 2" (type "core") (thickness 1.065) (material "FR4") (epsilon_r 4.5) (loss_tangent 0.02))
      (layer "In2.Cu" (type "copper") (thickness 0.0175))
      (layer "dielectric 3" (type "prepreg") (thickness 0.2) (material "FR4") (epsilon_r 4.5) (loss_tangent 0.02))
      (layer "B.Cu" (type "copper") (thickness 0.035))
      (layer "B.Mask" (type "Bottom Solder Mask") (thickness 0.01))
      (layer "B.SilkS" (type "Bottom Silk Screen"))
    )
    (pad_to_mask_clearance 0)
  )
"""

PRO = {
    "board": {"design_settings": {"rules": {"min_clearance": 0.1, "min_copper_edge_clearance": 0.3, "min_hole_clearance": 0.2, "min_hole_to_hole": 0.5, "min_track_width": 0.1, "min_via_annular_width": 0.09, "min_via_diameter": 0.4, "min_through_hole_diameter": 0.2}}},
    "meta": {"filename": "board.kicad_pro", "version": 3},
    "net_settings": {"classes": [{"name": "Default", "clearance": 0.1, "track_width": 0.1, "via_diameter": 0.4, "via_drill": 0.2, "diff_pair_gap": 0.2, "diff_pair_width": 0.1, "microvia_diameter": 0.3, "microvia_drill": 0.1, "bus_width": 12, "line_style": 0, "wire_width": 6, "pcb_color": "rgba(0, 0, 0, 0.000)", "schematic_color": "rgba(0, 0, 0, 0.000)", "diff_pair_via_gap": 0.25}], "meta": {"version": 4}},
}


def n(v):
    s = f"{v:.6f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def part(ref, x, pads):
    """A part at (x, 0) with a 0.5 mm square pad per (net, y) on F.Cu."""
    body = "".join(f'\n    (pad "{i + 1}" smd rect (at 0 {n(y)}) (size 0.5 0.5) (layers "F.Cu" "F.Paste" "F.Mask") (net "{net}"))' for i, (net, y) in enumerate(pads))
    return f'''  (footprint "test:{ref}" (layer "F.Cu") (at {n(x)} 0)
    (attr smd)
    (property "Reference" "{ref}" (at 0 -2) (layer "F.SilkS") (hide yes) (effects (font (size 0.6 0.6) (thickness 0.1))))
    (property "Value" "{ref}" (at 0 -2) (layer "F.Fab") (hide yes) (effects (font (size 0.6 0.6) (thickness 0.1)))){body}
  )
'''


def seg(a, b, net, layer="F.Cu", w=0.1, locked=False):
    return f'  (segment (start {n(a[0])} {n(a[1])}) (end {n(b[0])} {n(b[1])}) (width {n(w)}){" (locked yes)" if locked else ""} (layer "{layer}") (net "{net}"))\n'


def chain(pts, net, layer="F.Cu", w=0.1, locked=False):
    return "".join(seg(pts[i], pts[i + 1], net, layer, w, locked) for i in range(len(pts) - 1))


def via(p, net, locked=False):
    return f'  (via (at {n(p[0])} {n(p[1])}) (size 0.4) (drill 0.2){" (locked yes)" if locked else ""} (layers "F.Cu" "B.Cu") (net "{net}"))\n'


def zone(net, layer, rect, fill=True):
    x0, y0, x1, y1 = rect
    pts = f"(pts (xy {n(x0)} {n(y0)}) (xy {n(x1)} {n(y0)}) (xy {n(x1)} {n(y1)}) (xy {n(x0)} {n(y1)}))"
    filled = f'\n    (filled_polygon (layer "{layer}") {pts})' if fill else ""
    return f'''  (zone (net "{net}") (layer "{layer}") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill{" yes" if fill else ""} (thermal_gap 0.3) (thermal_bridge_width 0.3))
    (polygon {pts}){filled}
  )
'''


def outline(x0, y0, x1, y1):
    c = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    return "".join(f'  (gr_line (start {n(c[i][0])} {n(c[i][1])}) (end {n(c[(i + 1) % 4][0])} {n(c[(i + 1) % 4][1])}) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))\n' for i in range(4))


def straight(net, x0=5.0, x1=35.0):
    y = ROW[net]
    return seg((x0, y), (x1, y), net)


def bumpy(net, h, at=18.0, width=2.0, locked=False):
    """U1 to U2 on F.Cu with one square bump of height h (up, toward smaller y) starting at x `at`."""
    y = ROW[net]
    return chain([(5, y), (at, y), (at, y - h), (at + width, y - h), (at + width, y), (35, y)], net, locked=locked)


def build(variant):
    nets = ["R", "S", "T", "P", "N", "X"]
    body = outline(0, 0, 40, 56)
    body += part("U1", 5, [(k, ROW[k]) for k in nets])
    body += part("U2", 35, [(k, ROW[k]) for k in nets])
    # R: the reference in every variant, 30 mm straight on F.Cu
    body += straight("R")
    if variant == "barrel":
        # S: as long as R on the plane, plus two barrels F.Cu to In2.Cu; T: two tracks 3 um apart at x 20, ends a
        # router leaves (am3356-sbc has 54.2 against 54.200096), which count as joined up to 5 um
        y = ROW["S"]
        body += seg((5, y), (12, y), "S") + via((12, y), "S") + seg((12, y), (28, y), "S", "In2.Cu") + via((28, y), "S") + seg((28, y), (35, y), "S")
        y = ROW["T"]
        body += seg((5, y), (20, y), "T") + seg((20.003, y), (35, y), "T")
    elif variant == "plane":
        # S on F.Cu over a GND fill on In1.Cu with a 1 mm gap at x 20 to 21; T over two fills of different nets
        body += straight("S") + straight("T")
        body += zone("GND", "In1.Cu", (1, 15, 20, 25)) + zone("GND", "In1.Cu", (21, 15, 39, 25))
        body += zone("GND", "In1.Cu", (1, 26, 20, 34)) + zone("V1", "In1.Cu", (20.2, 26, 39, 34))
        body += zone("GND", "In1.Cu", (1, 6, 39, 14))
    elif variant in ("long", "locked"):
        # S: 3 mm longer than R by one 1.5 mm bump; an X track lies 0.5 mm above the bump's top
        body += bumpy("S", 1.5, locked=variant == "locked")
        body += chain([(5, ROW["T"]), (35, ROW["T"])], "T")
        body += seg((17, 18.0), (21, 18.0), "X", w=0.1)
    elif variant == "excursion":
        # S: F.Cu to 10, down to B.Cu, a detour of 1 mm out and back, up at 22, F.Cu on: 2 mm plus two full barrels
        # longer than R. A straight F.Cu line from 10 to 22 is free
        y = ROW["S"]
        body += seg((5, y), (10, y), "S") + via((10, y), "S") + chain([(10, y), (11, y + 1), (21, y + 1), (22, y)], "S", "B.Cu") + via((22, y), "S") + seg((22, y), (35, y), "S")
    elif variant == "short":
        # S: 2 mm shorter than R (U2's pad is reached by a straight track from x 5 to 35; R detours 2 mm)
        body = body.replace(straight("R"), bumpy("R", 1.0, at=10))
        body += straight("S")
    elif variant == "pair":
        # R detours 2 mm; P and N run straight 0.4 mm apart, a pair 2 mm short of R
        body = body.replace(straight("R"), bumpy("R", 1.0, at=10))
        body += straight("P") + straight("N")
    elif variant == "reroute":
        # S leaves U1 down 6 mm and comes back up (a 10.7 mm detour); an X track across the straight line from
        # y 17.5 to 22.5 blocks every shortcut that would land in the window, but a route round X's end is short enough
        y = ROW["S"]
        body += chain([(5, y), (5, y + 6), (28, y + 6), (28, y + 1.5), (35, y)], "S")
        body += seg((20, y - 2.5), (20, y + 2.5), "X", w=0.3)
        body += part("U3", 20, [("X", y - 2.5)])
    else:
        raise SystemExit(f"unknown variant {variant}")
    return HEAD + body + ")\n"


if __name__ == "__main__":
    variant, out = sys.argv[1:3]
    open(out, "w").write(build(variant))
    with open(os.path.splitext(out)[0] + ".kicad_pro", "w") as f:
        json.dump(PRO, f, indent=2)
