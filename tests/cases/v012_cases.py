"""Cases for pcb 0.12.0, on small synthetic projects (tests/lib/m4_synth.py). Each came from laying out
examples/usb-buck (16 Nov 2026): a part's body outline in its courtyard, `[nets.<NET>] carries`, `pcb edit
--project`, a regulator's `VIN` and `VSENSE` pins, and what `pcb check` says it read.

Usage: python3 v012_cases.py pcb-binary workdir
"""
import json
import os
import shutil
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402
from m4_synth import PRE, eda, project, smd  # noqa: E402

pcb, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
fails = []
BOARD = "board.kicad_pcb"


def run(*args):
    r = subprocess.run([pcb, "--json", *[str(a) for a in args]], capture_output=True, text=True)
    d, problems = check(r.stdout, r.returncode)
    if problems:
        fails.append(f"contract {args[:1]}: {problems}")
    return d or {"outcome": "?", "data": {}}


def pcbnew_run(path, code, *args, save=True):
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


def checked(d, w):
    return run("check", "--project", d, "--work", os.path.join(d, w))


def of(c, kind):
    return [x for x in (c.get("data") or {}).get("findings") or [] if x["check"] == kind]


def toml_sub(d, old, new):
    p = os.path.join(d, "pcb.toml")
    t = open(p).read()
    assert old in t, old
    open(p, "w").write(t.replace(old, new, 1))


def toml_add(d, text):
    open(os.path.join(d, "pcb.toml"), "a").write(text)


def two(a, b, more=()):
    return eda([smd("1", 4000, 3000), smd("2", 4010, 3000), *more], [("1", a), ("2", b)])


def built(d):
    a = run("sync", "--project", d, "--work", os.path.join(d, "w"))
    c = run("place", "--project", d, "--work", os.path.join(d, "wp"))
    return a["outcome"] == "done" and c["outcome"] == "done", (a, c)


# ---- the body outline in the courtyard
# source: examples/usb-buck. JLCPCB gives every part's body as one filled outline on layer 99; pcb read only lines,
# arcs and circles there, so a USB-C receptacle's courtyard stopped 1.7 mm short of its mouth and [[edge]] from =
# "body" measured to its pads. This body is 10.16 mm by 5.08 mm about pads 3.56 mm across
BODY = "SOLIDREGION~99~~M 3980 2990 L 4020 2990 L 4020 3010 L 3980 3010 Z ~solid~gge9~~~~0"
EDGE = '[[edge]]\nside = "right"\nparts = ["J1"]\nmax_mm = 0.2\nfrom = "body"\nwhy = "the plug"\n'
d = project(os.path.join(work, "body"), [("J1", "conn", "", "C9500001"), ("R1", "10k", "", "C11")],
            {"A": [("J1", "1", "VDD"), ("R1", "1", "")], "GND": [("J1", "2", "GND"), ("R1", "2", "")]},
            {"C9500001": two("VDD", "GND", [BODY]), "C11": two("1", "2")}, place=[("J1", 9.92, 0, 0, "top"), ("R1", -5, 0, 0, "top")], extra=EDGE)
ok, why = built(d)
BOX = """
f = fp('J1')
x = f.GetPosition().x
xs = [q for g in f.GraphicalItems() if g.GetLayer() == pcbnew.F_CrtYd for q in (g.GetStart().x, g.GetEnd().x)]
fab = [q for g in f.GraphicalItems() if g.GetLayer() == pcbnew.F_Fab and g.GetClass() == 'PCB_SHAPE' for q in (g.GetStart().x, g.GetEnd().x)]
pads = [q for p in f.Pads() for q in (p.GetBoundingBox().GetLeft(), p.GetBoundingBox().GetRight())]
print(json.dumps({"court": [mm(min(xs) - x), mm(max(xs) - x)], "fab": [mm(min(fab) - x), mm(max(fab) - x)], "pads": [mm(min(pads) - x), mm(max(pads) - x)]}))
"""
g = pcbnew_run(os.path.join(d, BOARD), BOX, save=False)
want("body: the courtyard is 0.1 mm round the body outline, wider than the pads, and the outline is drawn on F.Fab",
     ok and abs(g["court"][0] + 5.18) < 0.002 and abs(g["court"][1] - 5.18) < 0.002 and abs(g["fab"][1] - 5.08) < 0.002 and g["pads"][1] < 3.2, (why, g))
c = checked(d, "c1")
want("body: a part whose body is flush with the edge is at the edge", of(c, "edge") == [], of(c, "edge"))
toml_sub(d, "at = [9.92, 0]", "at = [8.92, 0]")
run("place", "--project", d, "--work", os.path.join(d, "wp2"))
f = of(checked(d, "c2"), "edge")
want("body: moved 1 mm in, its body is 0.90 mm from the edge", len(f) == 1 and "J1's body is 0.90 mm from the right edge" in f[0]["message"], f)

# a board made before 0.12.0 has the courtyard round the pads alone: pcb sync warns of it, and --refit replaces the
# part where it stands (source: review 28, 6: nothing reported it and no command refitted)
toml_sub(d, "at = [8.92, 0]", "at = [9.92, 0]")
run("place", "--project", d, "--work", os.path.join(d, "wp3"))
pcbnew_run(os.path.join(d, BOARD), """
for g in fp('J1').GraphicalItems():
    if g.GetLayer() == pcbnew.F_CrtYd:
        c = g.GetCenter(); g.SetStart(pcbnew.VECTOR2I(c.x - FM(1.9), c.y - FM(0.9))); g.SetEnd(pcbnew.VECTOR2I(c.x + FM(1.9), c.y + FM(0.9)))
""")
f = of(checked(d, "c3"), "edge")
want("body: with the old courtyard on the board the same part reads as short of the edge", len(f) == 1 and "J1's body is" in f[0]["message"], f)
s3 = run("sync", "--project", d, "--work", os.path.join(d, "w3"))
want("body: pcb sync warns of a courtyard other than the footprint's, and replaces nothing", s3["outcome"] == "done" and s3["data"]["replaced"] == [] and any(x["code"] == "courtyard-old" and "J1" in x["message"] for x in s3["warnings"]), s3)
s4 = run("sync", "--project", d, "--work", os.path.join(d, "w4"), "--refit")
g2 = pcbnew_run(os.path.join(d, BOARD), BOX, save=False)
want("body: pcb sync --refit replaces it where it stands, and the courtyard holds the body again", s4["outcome"] == "done" and s4["data"]["replaced"] == ["J1"] and abs(g2["court"][1] - 5.18) < 0.002 and not [x for x in s4["warnings"] if x["code"] == "courtyard-old"], (s4, g2))
want("body: and it is at the edge again", of(checked(d, "c4"), "edge") == [], of(checked(d, "c4"), "edge"))

# ---- [nets.<NET>] carries
# source: examples/usb-buck. current_a was held against every branch: a 10 k sense resistor behind one via and a
# 0.2 mm track on a 1.5 A rail was a width-current and a via-current finding
COPPER = """
def pad(r, n):
    q = [p for p in fp(r).Pads() if p.GetNumber() == n][0].GetPosition()
    return mm(q.x), mm(q.y)
def trk(a, c, layer, w):
    t = pcbnew.PCB_TRACK(b); t.SetStart(V(*a)); t.SetEnd(V(*c)); t.SetWidth(FM(w)); t.SetLayer(layer); t.SetNet(b.FindNet("V")); b.Add(t)
a, c, r = pad("A1", "1"), pad("B1", "1"), pad("R1", "1")
mid = ((a[0] + c[0]) / 2, a[1] - 3)
# the trunk: A1 up 3 mm, across, down to B1, 1 mm wide. The branch: from the trunk's middle up 2 mm at 0.2 mm, a
# via, and on the back to under R1, a via, and R1's pad
trk(a, (a[0], a[1] - 3), pcbnew.F_Cu, 1.0); trk((a[0], a[1] - 3), (c[0], c[1] - 3), pcbnew.F_Cu, 1.0); trk((c[0], c[1] - 3), c, pcbnew.F_Cu, 1.0)
trk(mid, (mid[0], mid[1] - 2), pcbnew.F_Cu, 0.2)
for at in ((mid[0], mid[1] - 2), (r[0], r[1] - 2)):
    v = pcbnew.PCB_VIA(b); v.SetPosition(V(*at)); v.SetWidth(pcbnew.F_Cu, FM(0.6)); v.SetDrill(FM(0.3)); v.SetNet(b.FindNet("V")); b.Add(v)
trk((mid[0], mid[1] - 2), (r[0], r[1] - 2), pcbnew.B_Cu, 0.2)
trk((r[0], r[1] - 2), r, pcbnew.F_Cu, 0.2)
"""
P2 = {"C11": two("1", "2")}
d = project(os.path.join(work, "carries"), [("A1", "src", "", "C11"), ("B1", "load", "", "C11"), ("R1", "10k", "", "C11")],
            {"V": [("A1", "1", ""), ("B1", "1", ""), ("R1", "1", "")], "GND": [("A1", "2", ""), ("B1", "2", ""), ("R1", "2", "")]}, P2,
            place=[("A1", -8, -4, 0, "top"), ("B1", 4, -4, 0, "top"), ("R1", -2, 8, 0, "top")], extra="[nets.V]\ncurrent_a = 2.0\n", rect=(40, 40))
ok, why = built(d)
pcbnew_run(os.path.join(d, BOARD), COPPER)
c = checked(d, "c1")
w, v = of(c, "width-current"), of(c, "via-current")
want("carries: without it, the branch's 0.2 mm track and its vias are held to the net's 2 A", ok and sorted(x["item"] for x in w) == ["V B.Cu", "V F.Cu"] and len(v) == 2, (why, w, v))
toml_sub(d, "current_a = 2.0\n", 'current_a = 2.0\ncarries = ["A1", "B1"]\n')
c = checked(d, "c2")
want("carries: naming the two parts the current flows between leaves the branch out", of(c, "width-current") == [] and of(c, "via-current") == [], (of(c, "width-current"), of(c, "via-current")))
toml_sub(d, 'carries = ["A1", "B1"]', 'carries = ["A1", "B1", "R1.1"]')
c = checked(d, "c3")
w = of(c, "width-current")
want("carries: with the branch's own pad named, by REF.PAD, it is judged again, and the finding says between what",
     len(w) == 2 and len(of(c, "via-current")) == 2 and "between A1, B1, R1.1 is 0.2 mm" in w[0]["message"], (w, of(c, "via-current")))
# the trunk too narrow is still found with the branch left out
pcbnew_run(os.path.join(d, BOARD), "for t in b.GetTracks():\n    if t.GetWidth() == FM(1.0): t.SetWidth(FM(0.5))\n")
toml_sub(d, 'carries = ["A1", "B1", "R1.1"]', 'carries = ["A1", "B1"]')
w = of(checked(d, "c4"), "width-current")
want("carries: a trunk under the width is found with the branch left out", [x["item"] for x in w] == ["V F.Cu"] and "between A1, B1 is 0.5 mm" in w[0]["message"], w)
toml_sub(d, 'carries = ["A1", "B1"]', 'carries = ["A1", "Q9"]')
c = checked(d, "c5")
want("carries: a part with no pad on the net is refused", err(c) == "config" and "nets.V.carries: Q9 has no pad on V" in c["error"]["message"], c)
toml_sub(d, 'carries = ["A1", "Q9"]', 'carries = ["A1"]')
c = checked(d, "c6")
want("carries: one part alone is refused", err(c) == "config" and "name the two or more parts" in c["error"]["message"], c)
toml_sub(d, 'current_a = 2.0\ncarries = ["A1"]', 'carries = ["A1", "B1"]')
c = checked(d, "c7")
want("carries: without current_a it is refused", err(c) == "config" and "needs current_a" in c["error"]["message"], c)
# source: review 28, 2: two entries that name one pad passed the one-entry refusal and switched both checks off
for k, dup in enumerate(('["A1", "A1"]', '["A1", "A1.1"]', '["A1.1", "A1.1"]')):
    toml_sub(d, 'carries = ["A1", "B1"]' if k == 0 else f"carries = {prev}", f"current_a = 2.0\ncarries = {dup}" if k == 0 else f"carries = {dup}")
    prev = dup
    c = checked(d, f"c8{k}")
    want(f"carries: {dup} names one pad and is refused", err(c) == "config" and "names one pad" in c["error"]["message"], c)
toml_sub(d, f"carries = {prev}", 'carries = ["A1", "B1.2"]')
c = checked(d, "c9")
want("carries: a pad of the part that is on another net is refused", err(c) == "config" and "B1.2 has no pad on V" in c["error"]["message"], c)

# REF.PAD names one pad of a part with two on the net; pads no copper joins are judged as without carries
# source: review 28, 5 (REF.PAD could be read as REF with every case passing) and 1 (unjoined pads judged on nothing)
LINK = """
def pad(r, n):
    q = [p for p in fp(r).Pads() if p.GetNumber() == n][0].GetPosition()
    return mm(q.x), mm(q.y)
def trk(a, c, w):
    t = pcbnew.PCB_TRACK(b); t.SetStart(V(*a)); t.SetEnd(V(*c)); t.SetWidth(FM(w)); t.SetLayer(pcbnew.F_Cu); t.SetNet(b.FindNet("V")); b.Add(t)
a, c1, c2 = pad("A1", "1"), pad("B1", "1"), pad("B1", "2")
trk(a, (a[0], a[1] - 3), 1.0); trk((a[0], a[1] - 3), (c1[0], c1[1] - 3), 1.0); trk((c1[0], c1[1] - 3), c1, 1.0)
# B1's second pad, on the same net, by a 0.2 mm link below the part
trk(c1, (c1[0], c1[1] + 2), 0.2); trk((c1[0], c1[1] + 2), (c2[0], c2[1] + 2), 0.2); trk((c2[0], c2[1] + 2), c2, 0.2)
"""
d = project(os.path.join(work, "refpad"), [("A1", "src", "", "C11"), ("B1", "load", "", "C11"), ("R1", "10k", "", "C11")],
            {"V": [("A1", "1", ""), ("B1", "1", ""), ("B1", "2", ""), ("R1", "1", "")], "GND": [("A1", "2", ""), ("R1", "2", "")]}, P2,
            place=[("A1", -8, -4, 0, "top"), ("B1", 4, -4, 0, "top"), ("R1", -2, 8, 0, "top")], extra='[nets.V]\ncurrent_a = 2.0\ncarries = ["A1", "B1.1"]\n', rect=(40, 40))
ok, why = built(d)
pcbnew_run(os.path.join(d, BOARD), LINK)
c = checked(d, "c1")
want("carries: REF.PAD takes that pad alone, so a thin link to the part's other pad on the net is left out", ok and of(c, "width-current") == [], (why, of(c, "width-current"), c.get("error")))
toml_sub(d, 'carries = ["A1", "B1.1"]', 'carries = ["A1", "B1"]')
w = of(checked(d, "c2"), "width-current")
want("carries: REF takes both of its pads, and the link between them is judged", [x["item"] for x in w] == ["V F.Cu"] and "is 0.2 mm" in w[0]["message"], w)
toml_sub(d, 'carries = ["A1", "B1"]', 'carries = ["A1", "R1"]')
w = of(checked(d, "c3"), "width-current")
want("carries: R1 is on the net and no copper reaches it, so the whole net is judged as without carries", [x["item"] for x in w] == ["V F.Cu"] and "between" not in w[0]["message"] and "is 0.2 mm" in w[0]["message"], w)

# ---- pcb edit --project
# source: examples/usb-buck. A ground via laid by hand has no pour to land on until pcb zone runs, and by then the
# stitching vias sit where hand-laid copper goes
ZONE = '[[zone]]\nnet = "GND"\nlayers = ["F.Cu", "B.Cu"]\nclearance_mm = 0.25\n'
d = project(os.path.join(work, "editp"), [("A1", "src", "", "C11"), ("B1", "load", "", "C11")],
            {"V": [("A1", "1", ""), ("B1", "1", "")], "GND": [("A1", "2", ""), ("B1", "2", "")]}, P2,
            place=[("A1", -6, 0, 0, "top"), ("B1", 6, 0, 0, "top")], extra=ZONE)
ok, why = built(d)
ops = os.path.join(d, "ops.json")
json.dump({"ops": [{"op": "add_via", "net": "GND", "at": [35.0, 30.0], "size": 0.6, "drill": 0.3, "free": True}]}, open(ops, "w"))
r1 = run("edit", os.path.join(d, BOARD), "--ops", ops, "--work", os.path.join(d, "we1"))
want("edit: a ground via laid before the pour is rejected as left hanging", ok and r1["outcome"] == "rejected" and any("via_dangling GND" in x for x in r1["data"]["regressions"]), (why, r1))
r2 = run("edit", os.path.join(d, BOARD), "--ops", ops, "--work", os.path.join(d, "we2"), "--project", d)
want("edit: with --project it is accepted, GND having a [[zone]]", r2["outcome"] == "done" and r2["data"]["regressions"] == [], r2)
json.dump({"ops": [{"op": "add_via", "net": "V", "at": [35.0, 36.0], "size": 0.6, "drill": 0.3, "free": True}]}, open(ops, "w"))
r3 = run("edit", os.path.join(d, BOARD), "--ops", ops, "--work", os.path.join(d, "we3"), "--project", d)
want("edit: a via left hanging on a net with no zone is still rejected", r3["outcome"] == "rejected" and any("via_dangling V" in x for x in r3["data"]["regressions"]), r3)
# source: review 28, 5: track_dangling could be left out of the allowance with every case passing
json.dump({"ops": [{"op": "add_track", "net": "GND", "layer": "F.Cu", "width": 0.3, "points": [[35.0, 30.0], [35.0, 33.0]], "free_end": True}]}, open(ops, "w"))
r4 = run("edit", os.path.join(d, BOARD), "--ops", ops, "--work", os.path.join(d, "we4"))
r5 = run("edit", os.path.join(d, BOARD), "--ops", ops, "--work", os.path.join(d, "we5"), "--project", d)
want("edit: a ground track left hanging from that via is rejected without --project and accepted with it",
     r4["outcome"] == "rejected" and any("track_dangling GND" in x for x in r4["data"]["regressions"]) and r5["outcome"] == "done", (r4, r5))
z = run("zone", "--project", d, "--work", os.path.join(d, "wz"))
c = checked(d, "c1")
want("edit: pcb zone then joins the via, and pcb check has no hanging via", z["outcome"] == "done" and not [x for x in of(c, "drc") if "via_dangling" in x["item"]], (z, of(c, "drc")))

# ---- a regulator's VIN and VSENSE, and what pcb check read
# source: examples/usb-buck. pcb symbol types every pin passive, so the rules go by name: a TPS54331's VIN was no
# supply pin and its VSENSE no feedback pin, and neither its capacitor, its loop nor its divider was judged
REG = eda([smd("1", 3990, 3000), smd("2", 4000, 3000), smd("3", 4010, 3000)], [("1", "VIN"), ("2", "GND"), ("3", "VSENSE")])
parts = {"C9500005": REG, "C11": two("1", "2")}
comps = [("U1", "buck", "", "C9500005"), ("C1", "10u", "", "C11"), ("C2", "22u", "", "C11"), ("R1", "22k", "", "C11"), ("R2", "150k", "", "C11")]
nets = {"V5": [("U1", "1", "VIN"), ("C1", "1", "")], "GND": [("U1", "2", "GND"), ("C1", "2", ""), ("C2", "2", ""), ("R2", "2", "")],
        "FB": [("U1", "3", "VSENSE"), ("R1", "2", ""), ("R2", "1", "")], "V3V3": [("R1", "1", ""), ("C2", "1", "")]}
d = project(os.path.join(work, "reg"), comps, nets, parts, place=[("U1", 0, 0, 0, "top"), ("C1", -6, 4, 0, "top"), ("C2", 6, 4, 0, "top"), ("R1", 6, -4, 0, "top"), ("R2", 0, -6, 0, "top")])
ok, why = built(d)
c = checked(d, "c1")
circ = [x["item"] for x in of(c, "circuit")]
read = (c.get("data") or {}).get("read") or {}
want("regulator: a divider with its resistors swapped on a pin named VSENSE is a feedback finding", ok and circ == ["feedback U1 VSENSE"], (why, circ))
want("regulator: pcb check lists what its circuit rules read, passed or not", read.get("circuit") == ["decoupling U1 V5", "feedback U1 VSENSE"], read)
# source: review 28, 5: the loops in data.read and both printed lines could be removed with every case passing.
# C1 to U1 by copper: its supply pad to VIN and its ground pad to GND, each by one straight track
ROUTE = """
def pad(r, n):
    q = [p for p in fp(r).Pads() if p.GetNumber() == n][0].GetPosition()
    return mm(q.x), mm(q.y)
tot = 0
for (a, c, net) in ((pad("C1", "1"), pad("U1", "1"), "V5"), (pad("C1", "2"), pad("U1", "2"), "GND")):
    t = pcbnew.PCB_TRACK(b); t.SetStart(V(*a)); t.SetEnd(V(*c)); t.SetWidth(FM(0.3)); t.SetLayer(pcbnew.F_Cu); t.SetNet(b.FindNet(net)); b.Add(t)
    tot += math.hypot(a[0] - c[0], a[1] - c[1])
print(json.dumps({"mm": tot}))
"""
g = pcbnew_run(os.path.join(d, BOARD), ROUTE)
c = checked(d, "c1b")
loops = ((c.get("data") or {}).get("read") or {}).get("decap_loops") or []
want("regulator: the loop of a pin named VIN is measured and listed with its length and capacitor",
     len(loops) == 1 and (loops[0]["ic"], loops[0]["net"], loops[0]["cap"], loops[0]["pin"]) == ("U1", "V5", "C1", "1") and abs(loops[0]["mm"] - g["mm"]) < 0.02, (loops, g))
o = subprocess.run([pcb, "check", "--project", d, "--work", os.path.join(d, "c1c")], capture_output=True, text=True)
human = o.stdout + o.stderr
want("regulator: pcb check prints what it read and the loops it measured",
     "  read   circuit: decoupling U1 V5; feedback U1 VSENSE" in human and f"  read   decoupling loops: U1 V5 {loops[0]['mm'] if loops else '?'} mm through C1" in human, human[-600:])
# no capacitor on VIN
nets2 = dict(nets, V5=[("U1", "1", "VIN"), ("R3", "1", "")], GND=nets["GND"][:1] + nets["GND"][2:] + [("R3", "2", "")])
d = project(os.path.join(work, "reg2"), [x for x in comps if x[0] != "C1"] + [("R3", "10k", "", "C11")], nets2, parts)
run("sync", "--project", d, "--work", os.path.join(d, "w"))
circ = [x["item"] for x in of(checked(d, "c1"), "circuit")]
want("regulator: VIN with no capacitor to ground is a decoupling finding", "decoupling U1 V5" in circ, circ)
# an amplifier's inputs are not supplies
AMP = eda([smd("1", 3990, 3000), smd("2", 4000, 3000), smd("3", 4010, 3000)], [("1", "VIN+"), ("2", "GND"), ("3", "VIN-")])
d = project(os.path.join(work, "amp"), [("U1", "amp", "", "C9500006"), ("R1", "10k", "", "C11"), ("R2", "10k", "", "C11")],
            {"INP": [("U1", "1", "VIN+"), ("R1", "1", "")], "GND": [("U1", "2", "GND"), ("R1", "2", ""), ("R2", "2", "")], "INN": [("U1", "3", "VIN-"), ("R2", "1", "")]}, {"C9500006": AMP, "C11": two("1", "2")})
run("sync", "--project", d, "--work", os.path.join(d, "w"))
c = checked(d, "c1")
want("regulator: an amplifier's VIN+ and VIN- are not read as supply pins", of(c, "circuit") == [] and ((c.get("data") or {}).get("read") or {}).get("circuit") == [], (of(c, "circuit"), (c.get("data") or {}).get("read")))

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
