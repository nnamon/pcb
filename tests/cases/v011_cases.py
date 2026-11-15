"""Cases for pcb 0.11.0, on small synthetic projects (tests/lib/m4_synth.py): `[[edge]] from = "body"`, the
decoupling loop of an IC with several supply pins, the copper graph on a four-layer board, `pcb place --suggest`
keeping pads and designators apart, `pcb place` with a cut-out in the outline, and `pcb symbol` on a real part of
two units (NE5532DR, C7426, fetched 15 Nov 2026).

Usage: python3 v011_cases.py pcb-binary workdir
"""
import glob
import json
import os
import shutil
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402
import kisexp  # noqa: E402
from m4_synth import PRE, eda, project, smd  # noqa: E402

pcb, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
fails = []


def run(*args):
    r = subprocess.run([pcb, "--json", *[str(a) for a in args]], capture_output=True, text=True)
    d, problems = check(r.stdout, r.returncode)
    if problems:
        fails.append(f"contract {args[:1]}: {problems}")
    return d or {"outcome": "?", "data": {}}


def pcbnew_run(path, code, *args, save=True):
    """pcbnew code on a board (b), then a save unless save=False; the last line of its output that is JSON (pcbnew
    prints leak notes after it when the code removed items)."""
    o = subprocess.run([sys.executable, "-c", PRE + code + ("\npcbnew.SaveBoard(sys.argv[1], b)\n" if save else ""), path, *[str(a) for a in args]], capture_output=True, text=True)
    if o.returncode:
        raise RuntimeError(f"pcbnew on {path}: {o.stderr[-1500:]}")
    for line in reversed(o.stdout.splitlines()):
        try:
            return json.loads(line)
        except json.JSONDecodeError:
            continue
    return None


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:900]}"))
    if not ok:
        fails.append(name)


def err(r):
    return (r.get("error") or {}).get("code")


def findings(d, w, kind):
    c = run("check", "--project", d, "--work", os.path.join(d, w))
    return [x for x in (c.get("data") or {}).get("findings") or [] if x["check"] == kind], c


def toml_sub(d, old, new):
    p = os.path.join(d, "pcb.toml")
    t = open(p).read()
    assert old in t, old
    open(p, "w").write(t.replace(old, new, 1))


def two(a, b):
    return eda([smd("1", 4000, 3000), smd("2", 4010, 3000)], [("1", a), ("2", b)])


TWO = {"C9500001": two("VDD", "GND"), "C11": two("1", "2")}
BOARD = "board.kicad_pcb"
# the outline's middle, and a part's reach from its origin: the farthest of its pads and courtyard lines
GEO = """
bb = b.GetBoardEdgesBoundingBox()
f = fp(sys.argv[2])
x = f.GetPosition().x
r = max(p.GetBoundingBox().GetRight() for p in f.Pads())
l = min(p.GetBoundingBox().GetLeft() for p in f.Pads())
for g in f.GraphicalItems():
    if g.GetLayer() in (pcbnew.F_CrtYd, pcbnew.B_CrtYd):
        r = max(r, g.GetStart().x, g.GetEnd().x); l = min(l, g.GetStart().x, g.GetEnd().x)
print(json.dumps({"cx": mm(bb.Centre().x), "cy": mm(bb.Centre().y), "right": mm(bb.GetRight()), "x": mm(x), "reach": mm(r - x), "back": mm(x - l)}))
"""

# ---- [[edge]] from = "body"
# source: review 21, 4 and README's known limits: [[edge]] measured from the footprint's origin, so a large part
# flush with the edge read as far from it
EDGE = '[[edge]]\nside = "right"\nparts = ["J1"]\nmax_mm = 4\nwhy = "the plug"\n'
d = project(os.path.join(work, "edge"), [("J1", "conn", "", "C9500001"), ("R1", "10k", "", "C11")],
            {"A": [("J1", "1", "VDD"), ("R1", "1", "")], "GND": [("J1", "2", "GND"), ("R1", "2", "")]}, TWO,
            place=[("J1", 10, 0, 0, "top"), ("R1", -5, 0, 0, "top")], extra=EDGE)
s1 = run("sync", "--project", d, "--work", os.path.join(d, "w"))
s2 = run("place", "--project", d, "--work", os.path.join(d, "wp"))
geo = pcbnew_run(os.path.join(d, BOARD), GEO, "J1", save=False)
f, _ = findings(d, "c1", "edge")
want("edge: from the origin, a part 5 mm in is over a 4 mm limit", s1["outcome"] == "done" and s2["outcome"] == "done" and len(f) == 1 and "J1 is 5.00 mm from the right edge, over 4 mm" in f[0]["message"], (s1, s2, f))
toml_sub(d, 'why = "the plug"', 'from = "body"\nwhy = "the plug"')
f, _ = findings(d, "c2", "edge")
want("edge: from the body, the same part is within 4 mm", f == [] and 0.5 < geo["reach"] < 4, (f, geo))
body = 5 - geo["reach"]
toml_sub(d, "max_mm = 4", f"max_mm = {body - 0.1:.3f}")
f, _ = findings(d, "c3", "edge")
want("edge: the body's distance is the origin's less the body's reach, as pcbnew measures the pads and courtyard", len(f) == 1 and f"J1's body is {body:.2f} mm from the right edge" in f[0]["message"], (f, geo))
# the origin 0.3 mm past the edge, the body still on the board: at the edge from the body, outside from the origin
pcbnew_run(os.path.join(d, BOARD), "f = fp('J1'); p = f.GetPosition(); f.SetPosition(pcbnew.VECTOR2I(p.x + FM(5.3), p.y))")
f, _ = findings(d, "c4", "edge")
want("edge: a body that overhangs the edge with its origin past it is at the edge", f == [] and geo["back"] > 0.3, (f, geo))
toml_sub(d, 'from = "body"\n', "")
f, _ = findings(d, "c5", "edge")
want("edge: from the origin that part is outside", len(f) == 1 and "J1 is 0.30 mm outside the right edge" in f[0]["message"], f)
toml_sub(d, 'why = "the plug"', 'from = "body"\nwhy = "the plug"')
pcbnew_run(os.path.join(d, BOARD), "f = fp('J1'); p = f.GetPosition(); f.SetPosition(pcbnew.VECTOR2I(p.x + FM(5), p.y))")
f, _ = findings(d, "c6", "edge")
want("edge: a body wholly past the edge is outside", len(f) == 1 and "J1 is 5.30 mm outside the right edge" in f[0]["message"], f)
# review 27, 10: the other three sides, with the part turned 90 degrees, against pcbnew's pads and courtyard
toml_sub(d, "at = [10, 0]", "at = [1, -2]")
toml_sub(d, "rot_deg = 0", "rot_deg = 90")
toml_sub(d, EDGE.replace('why = "the plug"', 'from = "body"\nwhy = "the plug"').replace("max_mm = 4", f"max_mm = {body - 0.1:.3f}"), "".join(f'[[edge]]\nside = "{s_}"\nparts = ["J1"]\nmax_mm = 1\nfrom = "body"\nwhy = "probe"\n' for s_ in ("left", "top", "bottom")))
run("place", "--project", d, "--work", os.path.join(d, "wp8"))
BOX = """
# the outline by its lines' ends: pcbnew's box of the edges is half a line width wider
ex = [q for g in b.GetDrawings() if g.GetLayer() == pcbnew.Edge_Cuts for q in (g.GetStart().x, g.GetEnd().x)]
ey = [q for g in b.GetDrawings() if g.GetLayer() == pcbnew.Edge_Cuts for q in (g.GetStart().y, g.GetEnd().y)]
f = fp('J1')
xs, ys = [], []
for p in f.Pads():
    r = p.GetBoundingBox(); xs += [r.GetLeft(), r.GetRight()]; ys += [r.GetTop(), r.GetBottom()]
for g in f.GraphicalItems():
    if g.GetLayer() == pcbnew.F_CrtYd:
        xs += [g.GetStart().x, g.GetEnd().x]; ys += [g.GetStart().y, g.GetEnd().y]
print(json.dumps({"left": mm(min(xs) - min(ex)), "top": mm(min(ys) - min(ey)), "bottom": mm(max(ey) - max(ys))}))
"""
gb = pcbnew_run(os.path.join(d, BOARD), BOX, save=False)
f, _ = findings(d, "c8", "edge")
msgs = " ".join(x["message"] for x in f)
want("edge: a part turned 90 degrees is measured from its body to the left, top and bottom edges as pcbnew measures them", len(f) == 3 and all(f"J1's body is {gb[s_]:.2f} mm from the {s_} edge" in msgs for s_ in ("left", "top", "bottom")), (f, gb))
toml_sub(d, 'from = "body"', 'from = "middle"')
c = run("check", "--project", d, "--work", os.path.join(d, "c7"))
want("edge: from is origin or body", err(c) == "config" and 'from is "origin" or "body"' in c["error"]["message"], c)

# ---- the decoupling loop of an IC with a supply pin on each side; a four-layer board in the copper graph
# source: README's known limits (0.7.0): the loop was measured to the nearest supply pin of all, so an IC with one
# capacitor beside one of its supply pins passed whatever the way to the others; review 23 left a four-layer
# stack and an IC of several supply pins untested on a board
IC3 = eda([smd("1", 3990, 3000), smd("2", 4000, 3000), smd("3", 4010, 3000)], [("1", "VDD"), ("2", "GND"), ("3", "VDD")])
COPPER = """
link = {"B": pcbnew.B_Cu, "In1": pcbnew.In1_Cu, "In2": pcbnew.In2_Cu}[sys.argv[2]]
def pad(r, n):
    q = [p for p in fp(r).Pads() if p.GetNumber() == n][0].GetPosition()
    return mm(q.x), mm(q.y)
def trk(a, c, layer, net):
    t = pcbnew.PCB_TRACK(b); t.SetStart(V(*a)); t.SetEnd(V(*c)); t.SetWidth(FM(0.3)); t.SetLayer(layer); t.SetNet(b.FindNet(net)); b.Add(t)
def via(at, net, blind):
    v = pcbnew.PCB_VIA(b); v.SetPosition(V(*at)); v.SetWidth(pcbnew.F_Cu, FM(0.6)); v.SetDrill(FM(0.3)); v.SetNet(b.FindNet(net))
    if blind:
        v.SetViaType(getattr(pcbnew, "VIATYPE_BLIND", None) or pcbnew.VIATYPE_BLIND_BURIED); v.SetLayerPair(pcbnew.F_Cu, pcbnew.In1_Cu)
    b.Add(v)
(x1, y), (x2, _), (x3, _), (c1, cy), (c2, _) = pad("U1", "1"), pad("U1", "2"), pad("U1", "3"), pad("C1", "1"), pad("C1", "2")
for t in list(b.GetTracks()):
    b.Remove(t)
# +3V3: C1.1 up 2 mm, across and down to U1.1; U1.1 down 2 mm to a via, across on the link layer, a via, up to U1.3
trk((c1, cy), (c1, cy - 2), pcbnew.F_Cu, "+3V3"); trk((c1, cy - 2), (x1, y - 2), pcbnew.F_Cu, "+3V3"); trk((x1, y - 2), (x1, y), pcbnew.F_Cu, "+3V3")
blind = len(sys.argv) > 3
trk((x1, y), (x1, y + 2), pcbnew.F_Cu, "+3V3"); via((x1, y + 2), "+3V3", blind); trk((x1, y + 2), (x3, y + 2), link, "+3V3"); via((x3, y + 2), "+3V3", blind); trk((x3, y + 2), (x3, y), pcbnew.F_Cu, "+3V3")
# GND: C1.2 down 4 mm, across and up to U1.2
trk((c2, cy), (c2, cy + 4), pcbnew.F_Cu, "GND"); trk((c2, cy + 4), (x2, y + 4), pcbnew.F_Cu, "GND"); trk((x2, y + 4), (x2, y), pcbnew.F_Cu, "GND")
print(json.dumps({"near": 4 + abs(c1 - x1), "far": 4 + abs(x3 - x1) + 3.2, "back": 8 + abs(c2 - x2)}))
"""


def loop_project(name, layers):
    d = project(os.path.join(work, name), [("U1", "ic", "", "C9500003"), ("C1", "100n", "", "C11")],
                {"+3V3": [("U1", "1", "VDD"), ("U1", "3", "VDD"), ("C1", "1", "")], "GND": [("U1", "2", "GND"), ("C1", "2", "")]}, {"C9500003": IC3, "C11": two("1", "2")},
                place=[("U1", -8, 0, 0, "top"), ("C1", 4, 0, 0, "top")], extra="[quality]\nmax_decap_loop_mm = 5\n")
    if layers == 4:
        toml_sub(d, "layers = 2", "layers = 4")
        toml_sub(d, "jlcpcb-2layer-1.6mm", "jlcpcb-4layer-1.6mm")
    a = run("sync", "--project", d, "--work", os.path.join(d, "w"))
    c = run("place", "--project", d, "--work", os.path.join(d, "wp"))
    return d, a["outcome"] == "done" and c["outcome"] == "done", (a, c)


def loop_of(d, w):
    f, c = findings(d, w, "quality")
    return [x for x in f if x["item"] == "decap-loop U1 +3V3"], c


def says(f, mm_):
    return len(f) == 1 and f"a loop of {mm_:.2f}".rstrip("0").rstrip(".") + " mm" in f[0]["message"]


d, ok, why = loop_project("loop2", 2)
g = pcbnew_run(os.path.join(d, BOARD), COPPER, "B")
f, c = loop_of(d, "c1")
want("decap loop: an IC with two supply pins is measured from the one farther from the capacitor, and the finding names it", ok and says(f, g["near"] + g["far"] + g["back"]) and "U1 pin 3's nearest decoupling capacitor on +3V3 is C1" in f[0]["message"], (why, f, g))
toml_sub(d, "max_decap_loop_mm = 5", f"max_decap_loop_mm = {g['near'] + g['back'] + 1:.2f}")
f, c = loop_of(d, "c2")
want("decap loop: a limit the near pin is within and the far pin is over is still a finding", says(f, g["near"] + g["far"] + g["back"]), (f, g))
d, ok, why = loop_project("loop4", 4)
layers = pcbnew_run(os.path.join(d, BOARD), "print(json.dumps(b.GetCopperLayerCount()))", save=False)
g = pcbnew_run(os.path.join(d, BOARD), COPPER, "In1")
f, c = loop_of(d, "c1")
want("copper graph: on a four-layer board a track on an inner layer between two vias carries the path", ok and layers == 4 and says(f, g["near"] + g["far"] + g["back"]) and "U1 pin 3's" in f[0]["message"], (why, layers, f, g))
g = pcbnew_run(os.path.join(d, BOARD), COPPER, "In2", "blind")
vias = [v.find("layers").items[1:] for v in kisexp.parse(open(os.path.join(d, BOARD)).read()).find_all("via")]
f, c = loop_of(d, "c2")
want("copper graph: vias that stop at In1 do not join a track on In2, so only the joined pin is measured, and named", vias == [["F.Cu", "In1.Cu"]] * 2 and says(f, g["near"] + g["back"]) and "U1 pin 1's nearest" in f[0]["message"], (vias, f, g))

# ---- pcb place --suggest and the silkscreen
# source: review 26 and README's known limits (0.10.0): a suggested part's pad could land under a neighbour's
# designator, which pcb check then reported
SHOW = """
ref, x, y, size = sys.argv[2], float(sys.argv[3]), float(sys.argv[4]), float(sys.argv[5])
for f in b.GetFootprints():
    f.Reference().SetVisible(False)
t = fp(ref).Reference()
if size > 0:
    t.SetVisible(True); t.SetLayer(pcbnew.F_SilkS); t.SetTextSize(pcbnew.VECTOR2I(FM(size), FM(size))); t.SetTextThickness(FM(0.15 * size))
    t.SetHorizJustify(pcbnew.GR_TEXT_H_ALIGN_CENTER); t.SetVertJustify(pcbnew.GR_TEXT_V_ALIGN_CENTER); t.SetPosition(V(x, y)); t.SetTextAngleDegrees(0)
"""
OVER = """
t = fp(sys.argv[2]).Reference().GetBoundingBox()
hit = [p.GetNumber() for p in fp(sys.argv[3]).Pads() if p.GetBoundingBox().Intersects(t)]
bb = b.GetBoardEdgesBoundingBox()
at = fp(sys.argv[3]).GetPosition()
print(json.dumps({"hit": hit, "at": [round(mm(at.x - bb.Centre().x), 3), round(mm(bb.Centre().y - at.y), 3)]}))
"""
d = project(os.path.join(work, "silk"), [("R1", "10k", "", "C11"), ("R2", "10k", "", "C11")],
            {"A": [("R1", "1", ""), ("R2", "1", "")], "B": [("R1", "2", "")], "C": [("R2", "2", "")]}, {"C11": two("1", "2")},
            place=[("R1", 0, 0, 0, "top")])
s1 = run("sync", "--project", d, "--work", os.path.join(d, "w"))
s2 = run("place", "--project", d, "--work", os.path.join(d, "wp"))
geo = pcbnew_run(os.path.join(d, BOARD), GEO, "R1", save=False)
pcbnew_run(os.path.join(d, BOARD), SHOW, "R1", 0, 0, 0)
r0 = run("place", "--project", d, "--suggest")
a0 = (r0["data"].get("suggested") or [{}])[0]
want("suggest: with no designator showing, R2 is put beside R1", s1["outcome"] == "done" and s2["outcome"] == "done" and a0.get("reference") == "R2" and a0.get("over_silk") is False and a0["basis"] == "near R1.1", (s1, s2, r0))
# R1's designator, 1 mm high, laid where R2 was put
ax, ay = geo["cx"] + a0["at"][0], geo["cy"] - a0["at"][1]
pcbnew_run(os.path.join(d, BOARD), SHOW, "R1", ax, ay, 1)
r1 = run("place", "--project", d, "--suggest")
a1 = (r1["data"].get("suggested") or [{}])[0]
want("suggest: with R1's designator there, R2 is put somewhere else and not over silkscreen", a1.get("reference") == "R2" and a1["at"] != a0["at"] and a1.get("over_silk") is False, (a0, a1))
base = open(os.path.join(d, "pcb.toml")).read()
open(os.path.join(d, "pcb.toml"), "w").write(base + "\n" + r1["data"].get("toml", ""))
p1 = run("place", "--project", d, "--work", os.path.join(d, "wp1"))
o = pcbnew_run(os.path.join(d, BOARD), OVER, "R1", "R2", save=False)
want("suggest: placed there, none of R2's pads is under R1's designator (pcbnew's text box)", p1["outcome"] == "done" and o["hit"] == [] and o["at"] == a1["at"], (p1.get("outcome"), p1.get("error"), o, a1))
# the same entry without the silkscreen rule's place: R2 where it was first put lies under the designator
open(os.path.join(d, "pcb.toml"), "w").write(base + f'\n[[place]]\nref = "R2"\nat = [{a0["at"][0]}, {a0["at"][1]}]\nrot_deg = {a0["rot_deg"]}\nside = "top"\n')
p0 = run("place", "--project", d, "--work", os.path.join(d, "wp0"))
o = pcbnew_run(os.path.join(d, BOARD), OVER, "R1", "R2", save=False)
want("suggest: the place it would have had without the designator does lie under it (the case can fail)", p0["outcome"] in ("done", "rejected") and (p0["outcome"] == "rejected" or o["hit"] != []), (p0.get("outcome"), o))
# a designator 14 mm high over everything near R1: a clear place is too far to be worth it, and the entry says so
d = project(os.path.join(work, "silk_big"), [("R1", "10k", "", "C11"), ("R2", "10k", "", "C11")],
            {"A": [("R1", "1", ""), ("R2", "1", "")], "B": [("R1", "2", "")], "C": [("R2", "2", "")]}, {"C11": two("1", "2")},
            place=[("R1", 0, 0, 0, "top")])
run("sync", "--project", d, "--work", os.path.join(d, "w"))
run("place", "--project", d, "--work", os.path.join(d, "wp"))
geo = pcbnew_run(os.path.join(d, BOARD), GEO, "R1", save=False)
pcbnew_run(os.path.join(d, BOARD), SHOW, "R1", geo["cx"], geo["cy"], 14)
r2 = run("place", "--project", d, "--suggest")
a2 = (r2["data"].get("suggested") or [{}])[0]
want("suggest: where every place near its pads is under silkscreen, the nearest is given, marked and warned of", a2.get("over_silk") is True and a2["basis"].endswith("over silkscreen: move a designator") and a2["at"] == a0["at"] and "# near R1.1; over silkscreen" in r2["data"].get("toml", "")
     and [w["code"] for w in r2.get("warnings", [])] == ["over-silk"], (a0, a2, r2.get("warnings")))
# review 27, 2: pcb place rejects such an entry until the designator is moved, as the warning says
open(os.path.join(d, "pcb.toml"), "a").write("\n" + r2["data"].get("toml", ""))
p2 = run("place", "--project", d, "--work", os.path.join(d, "wp2"))
want("suggest: pcb place rejects an entry marked over silkscreen, for silkscreen over copper", p2["outcome"] == "rejected" and any(x.startswith("silk_over_copper") for x in p2["data"].get("regressions", [])), (p2.get("outcome"), p2["data"].get("regressions")))
pcbnew_run(os.path.join(d, BOARD), SHOW, "R1", 0, 0, 0)
p3 = run("place", "--project", d, "--work", os.path.join(d, "wp3"))
want("suggest: with the designator out of the way the same entry is placed", p3["outcome"] == "done" and p3["data"].get("moved") == ["R2"], (p3.get("outcome"), p3.get("error"), p3["data"].get("regressions")))

# ---- pcb place and a cut-out in the outline
# source: review 26, 11 (a cut-out drawn first in the file was taken for the board; only --suggest had a case) and
# 0.11.0: a pad placed in a cut-out was taken as on the board
d = project(os.path.join(work, "cutout"), [("R1", "10k", "", "C11"), ("R2", "10k", "", "C11")],
            {"A": [("R1", "1", ""), ("R2", "1", "")], "B": [("R1", "2", "")], "C": [("R2", "2", "")]}, {"C11": two("1", "2")},
            place=[("R1", 0, 0, 0, "top"), ("R2", 5, 5, 0, "top")])
run("sync", "--project", d, "--work", os.path.join(d, "w"))
geo = pcbnew_run(os.path.join(d, BOARD), GEO, "R1", save=False)
# a 6 mm square window about (-8, -8) in the centred frame, written before every other outline line
bp = os.path.join(d, BOARD)
t = open(bp).read()
first = min(i for i in (t.find("\n\t(gr_line"), t.find("\n\t(gr_rect"), t.find("\n  (gr_line"), t.find("\n  (gr_rect")) if i >= 0)
wx, wy = geo["cx"] - 8, geo["cy"] + 8
sq = [(wx - 3, wy - 3), (wx + 3, wy - 3), (wx + 3, wy + 3), (wx - 3, wy + 3)]
cut = "".join(f'\n\t(gr_line (start {a[0]:.4f} {a[1]:.4f}) (end {c[0]:.4f} {c[1]:.4f}) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))' for a, c in zip(sq, sq[1:] + sq[:1]))
open(bp, "w").write(t[:first] + cut + t[first:])
edges = [g for g in kisexp.parse(open(bp).read()).items if isinstance(g, kisexp.Node) and g.head in ("gr_line", "gr_rect") and g.find("layer") and g.find("layer").arg(1) == "Edge.Cuts"]
r = run("place", "--project", d, "--work", os.path.join(d, "wp"))
want("place: with a cut-out drawn before the outline, parts on the board are placed", r["outcome"] == "done" and sorted(r["data"].get("moved", [])) == ["R1", "R2"] and edges and abs(edges[0].nums("start")[0] - sq[0][0]) < 1e-3, (r.get("outcome"), r.get("error"), len(edges)))
toml_sub(d, "at = [5, 5]", "at = [-8, -8]")
r = run("place", "--project", d, "--work", os.path.join(d, "wp2"))
want("place: a part put in the cut-out is refused as off the board", err(r) == "off-board" and "is in a cut-out of the outline" in r["error"]["message"], r)
r = run("place", "--project", d, "--suggest", "--ref", "R2")
toml_sub(d, "at = [-8, -8]", "at = [5, 5]")

# ---- pcb symbol on a real part of two units
# source: review 26's untested list: a part of several units was tested on a made-up record only. NE5532DR's record
# (C7426) holds no drawing of its own and two subparts; pins 4 and 8, the supply, are in the first
SYM = os.path.join(here, "..", "lib", "symbol")
d = project(os.path.join(work, "units"), [("U1", "NE5532", "", "C7426")], {f"N{i}": [("U1", str(i), "")] for i in range(1, 9)},
            {"C7426": json.load(open(os.path.join(SYM, "C7426.easyeda.json")))}, records={"C7426": json.load(open(os.path.join(SYM, "C7426.jlc.json")))})
lib = os.path.join(d, "u.kicad_sym")
r = run("symbol", "C7426", "--project", d, "--out", lib)
made = (r["data"].get("symbols") or [{}])[0]
want("symbol: the NE5532 is two units and eight pins", r["outcome"] == "done" and (made.get("units"), made.get("pins"), made.get("name")) == (2, 8, "NE5532DR_C7426"), r)
text = open(lib).read() if os.path.exists(lib) else "(kicad_symbol_lib)"
top = kisexp.parse(text).find_all("symbol")[0] if "(symbol" in text else None
units = {}
for u_ in (top.find_all("symbol") if top else []):
    units[u_.arg(1)] = {q.find("number").arg(1): (q.find("name").arg(1), q.nums("at")) for q in u_.find_all("pin")}
names = {k: {n: v[0] for n, v in u_.items()} for k, u_ in units.items()}
want("symbol: each unit holds its own pins, named as JLCPCB names them", names == {"NE5532DR_C7426_1_1": {"1": "OUT1", "2": "IN1-", "3": "IN1+", "8": "VCC+", "4": "VCC-/GND"}, "NE5532DR_C7426_2_1": {"5": "IN2+", "6": "IN2-", "7": "OUT2"}}, names)
svg = os.path.join(d, "svg")
os.makedirs(svg)
k = subprocess.run(["kicad-cli", "sym", "export", "svg", "-o", svg, lib], capture_output=True, text=True)
want("symbol: KiCad loads the library and draws both units", k.returncode == 0 and len(glob.glob(os.path.join(svg, "*.svg"))) == 2, (k.returncode, k.stderr[-300:], glob.glob(os.path.join(svg, "*"))))
# the oracle: a schematic with both units of U1 placed, a label at each pin's end. KiCad must read one part of
# eight pins from it, each on its label's net and with JLCPCB's name, and pcb sync must take it
uid = [0]


def u():
    uid[0] += 1
    return f"00000000-0000-4000-8000-{uid[0]:012d}"


def esc(x):
    return '"' + x.replace("\\", "\\\\").replace('"', '\\"') + '"'


rootid = u()
body = text[top.span[0]:top.span[1]].replace('(symbol "NE5532DR_C7426"', '(symbol "jlc:NE5532DR_C7426"', 1) if top else ""
insts, labels = [], []
for k_, (uname, pins_) in enumerate(sorted(units.items())):
    x, y = 101.6 * (1 + k_), 101.6
    props = [f'(property "Reference" "U1" (at {x:.2f} {y - 30:.2f} 0) (effects (font (size 1.27 1.27))))', f'(property "Value" "NE5532" (at {x:.2f} {y - 32:.2f} 0) (effects (font (size 1.27 1.27))))',
             f'(property "LCSC" "C7426" (at {x:.2f} {y:.2f} 0) (effects (font (size 1.27 1.27)) (hide yes)))']
    insts.append(f'(symbol (lib_id "jlc:NE5532DR_C7426") (at {x:.2f} {y:.2f} 0) (unit {k_ + 1}) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid {u()}) ' + " ".join(props) + " "
                 + " ".join(f"(pin {esc(n)} (uuid {u()}))" for n in pins_) + f' (instances (project "units" (path "/{rootid}" (reference "U1") (unit {k_ + 1})))))')
    for n, (_, at) in pins_.items():
        labels.append(f'(global_label "N{n}" (shape passive) (at {x + at[0]:.2f} {y - at[1]:.2f} 0) (effects (font (size 1.27 1.27))) (uuid {u()}))')
sch = os.path.join(d, "units.kicad_sch")
open(sch, "w").write(f'(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid {rootid}) (paper "A3")\n(lib_symbols\n{body}\n)\n' + "\n".join(labels) + "\n" + "\n".join(insts) + '\n(sheet_instances (path "/" (page "1")))\n)\n')
net = os.path.join(d, "units.net")
k = subprocess.run(["kicad-cli", "sch", "export", "netlist", "--format", "kicadsexpr", "-o", net, sch], capture_output=True, text=True)
got, comps = {}, []
if os.path.exists(net):
    root = kisexp.parse(open(net).read())
    comps = [c_.find("ref").arg(1) for c_ in root.find("components").find_all("comp")]
    for n_ in root.find("nets").find_all("net"):
        for node in n_.find_all("node"):
            got[node.find("pin").arg(1)] = (n_.find("name").arg(1).lstrip("/"), node.find("pinfunction").arg(1) if node.find("pinfunction") else "")
# KiCad 10 writes a pin's function as NAME_NUMBER for a part of several units, which pcb sync reads as NAME
expect = {n: (f"N{n}", f"{nm}_{n}") for u_ in names.values() for n, nm in u_.items()}
want("symbol: a schematic with both units gives KiCad one part, its eight pins on their nets with their names", comps == ["U1"] and got == expect and len(got) == 8, (k.stderr[-300:], comps, got))
toml_sub(d, 'netlist = "n.net"', 'netlist = "units.kicad_sch"')
rs = run("sync", "--project", d, "--work", os.path.join(d, "w"))
pads = sorted({p.arg(1) for fpn in kisexp.parse(open(os.path.join(d, BOARD)).read()).find_all("footprint") for p in fpn.find_all("pad")}) if os.path.exists(os.path.join(d, BOARD)) else []
want("symbol: pcb sync takes that schematic, all eight pin names checked against JLCPCB's", rs["outcome"] == "done" and rs["data"].get("pins_checked") == 8 and pads == [str(i) for i in range(1, 9)], (rs.get("outcome"), rs.get("error"), rs["data"].get("pins_checked"), pads))

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
