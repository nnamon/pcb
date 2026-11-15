"""Where KiCad draws a designator, against the rule in `src/check.rs` (`text_points`): for footprints set to mixed
sides, turns, text angles, justifications and keep upright, the distance from the rule's middle of the text to the
centre of pcbnew's text box. The rule below is a copy of the Rust; change both together.

Usage, in the test image: python3 tests/bench/text_middle.py BOARD OUT.kicad_pcb [SEED]
BOARD is any board with footprints (a fixture's finished layout); each footprint takes one combination, so one run
samples as many combinations as the board has parts. Prints, per side, keep upright and vertical justification, the
number of designators and the worst distance in mm. Seven seeds on paddle-keyer v1.0.0's 56 parts (392 designators,
0.6 mm text) gave 0.253 mm at worst (15 Nov 2026); review 26 measured 0.244 mm at 1 mm text and 0.366 mm at 1.5 mm.
"""
import pcbnew, sys, re, math, itertools
import os
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'lib'))
import kisexp
b = pcbnew.LoadBoard(sys.argv[1])
fps = [f for f in b.GetFootprints()]
V = {"top": pcbnew.GR_TEXT_V_ALIGN_TOP, "bottom": pcbnew.GR_TEXT_V_ALIGN_BOTTOM, "center": pcbnew.GR_TEXT_V_ALIGN_CENTER}
H = {"left": pcbnew.GR_TEXT_H_ALIGN_LEFT, "right": pcbnew.GR_TEXT_H_ALIGN_RIGHT, "center": pcbnew.GR_TEXT_H_ALIGN_CENTER}
combos = list(itertools.product(["front", "back"], [0, 90, 30, 200], [0, 90, 45, 180, 200, 270], ["top", "bottom", "center"], [True, False], ["left", "center", "right"]))
import random
random.seed(int(sys.argv[3]) if len(sys.argv) > 3 else 1); random.shuffle(combos)
cases = {}
for fp, c in zip(fps, combos):
    side, rot, ang, v, up, h = c
    if (fp.GetLayer() == pcbnew.B_Cu) != (side == "back"):
        fp.Flip(fp.GetPosition(), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
    fp.SetOrientationDegrees(rot)
    t = fp.Reference()
    t.SetVisible(True); t.SetVertJustify(V[v]); t.SetHorizJustify(H[h]); t.SetKeepUpright(up); t.SetTextAngleDegrees(ang)
    cases[fp.GetReference()] = c
b.Save(sys.argv[2])
b = pcbnew.LoadBoard(sys.argv[2])
root = kisexp.parse(open(sys.argv[2]).read())
def rotate(x, y, deg):
    a = math.radians(deg); return (x * math.cos(a) + y * math.sin(a), -x * math.sin(a) + y * math.cos(a))
worst = {}
for f in root.find_all("footprint"):
    pr = next(p for p in f.find_all("property") if p.arg(1) == "Reference")
    ref = pr.arg(2)
    if ref not in cases: continue
    fa = f.nums("at"); fx, fy, frot = fa[0], fa[1], (fa[2] if len(fa) > 2 else 0)
    a = pr.nums("at"); ang = a[2] if len(a) > 2 else 0
    dx, dy = rotate(a[0], a[1], frot)
    at = (fx + dx, fy + dy)
    font = pr.find("effects").find("font"); size = font.nums("size")
    j = pr.find("effects").find("justify"); just = [x for x in j.items[1:]] if j else []
    unlocked = pr.find("unlocked") is not None
    width = len(ref) * size[1]; height = size[0]
    # --- the rule under test
    aa = ang % 360
    if not unlocked:
        aa = ang % 180
        if aa > 90: aa -= 180
    ux, uy = math.cos(math.radians(aa)), -math.sin(math.radians(aa))
    side = (1 if "left" in just else -1 if "right" in just else 0) * (-1 if "mirror" in just else 1)
    vert = 1 if "top" in just else -1 if "bottom" in just else 0
    mid = (at[0] + side * ux * width / 2 + vert * 0.622 * height * -uy, at[1] + side * uy * width / 2 + vert * 0.622 * height * ux)
    t = b.FindFootprintByReference(ref).Reference()
    c = t.GetBoundingBox().Centre()
    # the true middle: the text box turned about the text position is not axis-aligned, so take the bbox centre
    err = math.hypot(pcbnew.ToMM(c.x) - mid[0], pcbnew.ToMM(c.y) - mid[1])
    key = (cases[ref][0], "upright" if cases[ref][4] else "free", cases[ref][3])
    worst.setdefault(key, []).append((round(err, 3), cases[ref], just, ang, frot))
for k in sorted(worst):
    v = sorted(worst[k])
    print(k, len(v), 'max', v[-1][0], v[-1][1:] if v[-1][0] > 0.1 else '')
