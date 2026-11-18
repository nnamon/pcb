"""Cases for pcb 0.10.0: the parts that could replace one short on stock (`pcb parts`), JLCPCB's symbols as a KiCad
library (`pcb symbol`) and `pcb place --suggest`, on copies of the paddle_keyer_m4 fixture.

Usage: python3 v010_cases.py pcb-binary workdir
"""
import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402
import kisexp  # noqa: E402

pcb, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
FX = os.path.join(here, "..", "fixtures", "paddle_keyer_m4")
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
fails = []


def run(*args):
    r = subprocess.run([pcb, "--json", *args], capture_output=True, text=True)
    d, problems = check(r.stdout, r.returncode)
    if problems:
        fails.append(f"contract {args[:1]}: {problems}")
    return d or {"outcome": "?", "data": {}}


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:900]}"))
    if not ok:
        fails.append(name)


def copy(name):
    d = os.path.join(work, name)
    shutil.copytree(FX, d, ignore=shutil.ignore_patterns("make_fixture.py"))
    return d


def err(r):
    return (r.get("error") or {}).get("code")


def sha(p):
    return hashlib.sha256(open(p, "rb").read()).hexdigest()


# ---- pcb parts: what could replace a part short on stock
# source: Copper comparison, 14 Nov 2026: a part short on stock stopped `pcb parts` with nothing to try next
d = copy("alternatives")
t = open(os.path.join(d, "pcb.toml")).read()
open(os.path.join(d, "pcb.toml"), "w").write(t.replace("boards = 5", "boards = 100000000", 1))
alt = {"fetched": "2026-11-15", "need": 100000000, "searched": ["0402WGF1002TCE", "10kΩ ±1%"], "candidates": [
    {"lcsc": "C60490", "mpn": "RC0402FR-0710KL", "brand": "YAGEO", "library": "Extended", "stock": 900000000, "differs": []},
    {"lcsc": "C99999", "mpn": "X", "brand": "Y", "library": "Basic", "stock": 800000000, "differs": ["Tolerance ±5% (±1%)"]}]}
json.dump(alt, open(os.path.join(d, "parts", "C25744.alt.json"), "w"))
json.dump({"fetched": "2026-11-15", "need": 1, "searched": [], "candidates": []}, open(os.path.join(d, "parts", "C11702.alt.json"), "w"))
r = run("parts", "--project", d, "--work", os.path.join(d, "w"))
f = {x["item"]: x["message"] for x in r["data"].get("findings", [])}
want("parts: a short part names what --live found, the one with the same attributes first", "C60490 (RC0402FR-0710KL, Extended, JLCPCB's attributes the same); C99999 (X, Basic, differs in Tolerance ±5% (±1%))" in f.get("C25744 stock", ""), f.get("C25744 stock"))
want("parts: the candidates are in the data", [a["for"] for a in r["data"].get("alternatives", [])] == ["C11702", "C25744"] and r["data"]["alternatives"][1]["candidates"][0]["lcsc"] == "C60490", r["data"].get("alternatives"))
want("parts: a search that found nothing says so", "found no part of its kind in its package" in f.get("C11702 stock", ""), f.get("C11702 stock"))
want("parts: a short part never searched for points at --live", "`pcb parts --live` looks for parts that could replace it" in f.get("C2040 stock", ""), f.get("C2040 stock"))
d = copy("alternatives_in_stock")
json.dump(alt, open(os.path.join(d, "parts", "C25744.alt.json"), "w"))
r = run("parts", "--project", d, "--work", os.path.join(d, "w"))
want("parts: a part in stock lists no candidates though the cache has some", r["outcome"] == "done" and r["data"].get("alternatives") == [], r["data"].get("alternatives"))

# ---- pcb symbol
# source: Copper comparison, 14 Nov 2026: a schematic drawn with hand-made symbols is refused at pcb sync for its pin
# names, after the drawing is done
d = copy("symbol")
r = run("symbol", "--project", d)
lib = os.path.join(d, "schematic", "jlc.kicad_sym")
want("symbol: every part in the cache, written beside the schematic", r["outcome"] == "done" and len(r["data"].get("symbols", [])) == 26 and os.path.samefile(r.get("written", "."), lib), r)
# the oracle: a schematic drawn with these symbols, each pin joined to the net the fixture's own schematic gives
# it by a label at the pin's end. KiCad must read the same circuit from it, and pcb sync must take it
def netlist(sch, out):
    subprocess.run(["kicad-cli", "sch", "export", "netlist", "--format", "kicadsexpr", "-o", out, sch], capture_output=True)
    root = kisexp.parse(open(out).read())
    comps = {}
    for c in root.find("components").find_all("comp"):
        fields = {fl.find("name").arg(1): (fl.arg(2) or "") for fl in (c.find("fields").find_all("field") if c.find("fields") else [])}
        comps[c.find("ref").arg(1)] = {"value": c.find("value").arg(1), "lcsc": fields.get("LCSC", ""), "footprint": c.find("footprint").arg(1) if c.find("footprint") else ""}
    pins = {}
    for n in root.find("nets").find_all("net"):
        for node in n.find_all("node"):
            pins[(node.find("ref").arg(1), node.find("pin").arg(1))] = (n.find("name").arg(1), node.find("pinfunction").arg(1) if node.find("pinfunction") else "")
    return comps, pins


def esc(x):
    return '"' + x.replace("\\", "\\\\").replace('"', '\\"') + '"'


comps, pins = netlist(os.path.join(d, "schematic", "paddle-keyer.kicad_sch"), os.path.join(d, "old.net"))
text = open(lib).read() if os.path.exists(lib) else "(kicad_symbol_lib)"
sym = {}
for s in kisexp.parse(text).find_all("symbol"):
    code = next((q.arg(2) for q in s.find_all("property") if q.arg(1) == "LCSC"), None)
    body = text[s.span[0]:s.span[1]]
    name = s.arg(1)
    sym[code] = {"name": name, "text": body.replace(f'(symbol "{name}"', f'(symbol "jlc:{name}"', 1),
                 "pins": {q.find("number").arg(1): (q.nums("at"), q.find("name").arg(1)) for u in s.find_all("symbol") for q in u.find_all("pin")}}
libsyms, insts, labels, uid = [], [], [], [0]


def u():
    uid[0] += 1
    return f"00000000-0000-4000-8000-{uid[0]:012d}"


rootid = u()
missing = []
for k, ref in enumerate(sorted(comps)):
    c = comps[ref]
    x, y = 152.4 * (1 + k % 8), 152.4 * (1 + k // 8)
    mine = {pin: v for (r_, pin), v in pins.items() if r_ == ref}
    if c["lcsc"] in sym:
        sy = sym[c["lcsc"]]
        lib_id = "jlc:" + sy["name"]
        if sy["text"] not in libsyms:
            libsyms.append(sy["text"])
        at = {pin: (x + a[0], y - a[1]) for pin, (a, _) in sy["pins"].items()}
        missing += [f"{ref}.{pin}" for pin in mine if pin not in at]
        fp = ""
    else:
        # a part with no LCSC code (a test point): a plain symbol, its pins down the left
        lib_id = f"pk:{ref}"
        rows = sorted(mine)
        libsyms.append(f'(symbol {esc(lib_id)} (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "TP" (at 0 2.54 0) (effects (font (size 1.27 1.27)))) (property "Value" "" (at 0 5.08 0) (effects (font (size 1.27 1.27)))) (symbol {esc(ref + "_1_1")} ' + " ".join(f'(pin passive line (at -2.54 {-2.54 * (i + 1):.2f} 0) (length 2.54) (name "~" (effects (font (size 1.27 1.27)))) (number {esc(pin)} (effects (font (size 1.27 1.27)))))' for i, pin in enumerate(rows)) + "))")
        at = {pin: (x - 2.54, y + 2.54 * (i + 1)) for i, pin in enumerate(rows)}
        fp = c["footprint"]
    props = [f'(property "Reference" {esc(ref)} (at {x:.2f} {y - 40:.2f} 0) (effects (font (size 1.27 1.27))))', f'(property "Value" {esc(c["value"])} (at {x:.2f} {y - 42:.2f} 0) (effects (font (size 1.27 1.27))))']
    if fp:
        props.append(f'(property "Footprint" {esc(fp)} (at {x:.2f} {y:.2f} 0) (effects (font (size 1.27 1.27)) (hide yes)))')
    if c["lcsc"]:
        props.append(f'(property "LCSC" {esc(c["lcsc"])} (at {x:.2f} {y:.2f} 0) (effects (font (size 1.27 1.27)) (hide yes)))')
    insts.append(f'(symbol (lib_id {esc(lib_id)}) (at {x:.2f} {y:.2f} 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid {u()}) ' + " ".join(props) + " " + " ".join(f"(pin {esc(pin)} (uuid {u()}))" for pin in at) + f' (instances (project "paddle-keyer" (path "/{rootid}" (reference {esc(ref)}) (unit 1)))))')
    for pin, (px, py) in at.items():
        net = mine.get(pin, ("", ""))[0]
        if net and not net.startswith("unconnected-"):
            labels.append(f'(global_label {esc(net.lstrip("/"))} (shape passive) (at {px:.2f} {py:.2f} 0) (effects (font (size 1.27 1.27))) (uuid {u()}))')
        else:
            labels.append(f"(no_connect (at {px:.2f} {py:.2f}) (uuid {u()}))")
new_sch = os.path.join(d, "schematic", "with-symbols.kicad_sch")
open(new_sch, "w").write(f'(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid {rootid}) (paper "User" 1500 1300)\n(lib_symbols\n' + "\n".join(libsyms) + "\n)\n" + "\n".join(labels) + "\n" + "\n".join(insts) + '\n(sheet_instances (path "/" (page "1")))\n)\n')
comps2, pins2 = netlist(new_sch, os.path.join(d, "new.net"))
real = lambda m: {k: v[0] for k, v in m.items() if not v[0].startswith("unconnected-")}
a, b = real(pins), real(pins2)
diff = [f"{k}: {a.get(k)} -> {b.get(k)}" for k in sorted(set(a) | set(b)) if a.get(k) != b.get(k)]
want("symbol: a schematic drawn with the symbols gives KiCad the fixture's circuit, pin for pin", len(a) > 150 and not diff and not missing, (len(a), len(b), diff[:8], missing[:8]))
ds = copy("symbol_sync")
shutil.copy(new_sch, os.path.join(ds, "schematic", "with-symbols.kicad_sch"))
t = open(os.path.join(ds, "pcb.toml")).read()
assert 'netlist = "schematic/paddle-keyer.kicad_sch"' in t
open(os.path.join(ds, "pcb.toml"), "w").write(t.replace('netlist = "schematic/paddle-keyer.kicad_sch"', 'netlist = "schematic/with-symbols.kicad_sch"', 1))
rs = run("sync", "--project", ds, "--work", os.path.join(ds, "w"))
# the footprint each symbol names is the one pcb sync fits for its LCSC code
fitted = {}
if os.path.exists(os.path.join(ds, "board.kicad_pcb")):
    for fpn in kisexp.parse(open(os.path.join(ds, "board.kicad_pcb")).read()).find_all("footprint"):
        code = next((q.arg(2) for q in fpn.find_all("property") if q.arg(1) == "LCSC"), None)
        if code:
            fitted[code] = fpn.arg(1)
named = {code: next(q.arg(2) for q in kisexp.parse(v["text"]).find_all("property") if q.arg(1) == "Footprint") for code, v in sym.items()}
want("symbol: each symbol names the footprint pcb sync fits for its part", len(fitted) == 26 and all(named.get(c_) == f_ for c_, f_ in fitted.items()), [(c_, f_, named.get(c_)) for c_, f_ in fitted.items() if named.get(c_) != f_][:5])
want("symbol: pcb sync takes that schematic, every pin name checked", rs["outcome"] == "done" and rs["data"].get("pins_checked", 0) >= 185 and len(rs["data"].get("added", [])) == 56, (rs.get("outcome"), rs.get("error"), rs["data"].get("pins_checked")))
svg = os.path.join(d, "svg")
os.makedirs(svg)
k = subprocess.run(["kicad-cli", "sym", "export", "svg", "-o", svg, lib], capture_output=True, text=True)
want("symbol: KiCad loads the library and draws every symbol", k.returncode == 0 and len(glob.glob(os.path.join(svg, "*.svg"))) == 26, (k.returncode, k.stderr[-300:], len(glob.glob(os.path.join(svg, "*.svg")))))
rp = next((s for s in r["data"].get("symbols", []) if s["lcsc"] == "C2040"), {})
want("symbol: the RP2040 has 57 pins and names the footprint pcb sync fits", rp.get("pins") == 57 and rp.get("footprint") == "jlc:LQFN-56_L7.0-W7.0-P0.4-EP" and rp.get("name") == "RP2040_C2040", rp)
before = open(lib).read()
t = open(os.path.join(d, "pcb.toml")).read()
assert "[parts.C5446]" not in t
open(os.path.join(d, "pcb.toml"), "a").write('\n[parts.C5446]\nsource = "datasheet"\npins = { "1" = "VSS" }\n')
r = run("symbol", "C5446", "--project", d)
after = open(lib).read()
names = {p.find("number").arg(1): p.find("name").arg(1) for s in kisexp.parse(after).find_all("symbol") if any(q.arg(1) == "LCSC" and q.arg(2) == "C5446" for q in s.find_all("property")) for u in s.find_all("symbol") for p in u.find_all("pin")}
want("symbol: one part written again takes pcb.toml's pin name and the others stay", r["outcome"] == "done" and len(r["data"].get("symbols", [])) == 1 and names.get("1") == "VSS" and after.count('(property "LCSC"') == 26, (r["data"], names))
r = run("symbol", "C999999999", "--project", d)
want("symbol: a part not in the cache is refused", err(r) == "parts-cache", r)
r = run("symbol", "RP2040", "--project", d)
want("symbol: a name that is no LCSC code is refused", err(r) == "usage", r)
r = run("symbol", "--project", d, "--live")
want("symbol: --live with no code is refused", err(r) == "usage", r)
other = os.path.join(d, "other.kicad_sym")
open(other, "w").write('(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor") (symbol "R" (property "Reference" "R" (at 0 0 0))))\n')
r = run("symbol", "C2040", "--project", d, "--out", other)
t = open(other).read()
want("symbol: a library KiCad wrote keeps its header and its own symbol, and gains the part (review 26, 1)", r["outcome"] == "done" and "kicad_symbol_editor" in t and '(symbol "R" (property "Reference" "R"' in t and '(symbol "RP2040_C2040"' in t, (r.get("outcome"), t[:300]))
k = subprocess.run(["kicad-cli", "sym", "export", "svg", "-o", os.path.join(d, "svg2"), other], capture_output=True, text=True)
want("symbol: KiCad loads that library", k.returncode == 0 and len(glob.glob(os.path.join(d, "svg2", "*.svg"))) == 2, (k.returncode, k.stderr[-300:]))
open(other, "w").write("(kicad_sch (version 20250114))\n")
r = run("symbol", "C2040", "--project", d, "--out", other)
want("symbol: a file that is no symbol library is refused and left as it is", err(r) == "exists" and open(other).read().startswith("(kicad_sch"), r)
# review 26, 2: every pin runs from its end into the symbol's drawing, not away from it. The inner end of each pin
# of the four capacitors whose line EasyEDA draws from the body lies between the two pins
caps = {}
for s_ in kisexp.parse(open(lib).read()).find_all("symbol"):
    code = next((q.arg(2) for q in s_.find_all("property") if q.arg(1) == "LCSC"), None)
    if code in ("C1525", "C19702", "C23733", "C52923"):
        import math
        ends = []
        for u_ in s_.find_all("symbol"):
            for q in u_.find_all("pin"):
                x, y, a = q.nums("at")
                ln = q.nums("length")[0]
                ends.append(((x, y), (x + ln * math.cos(math.radians(a)), y + ln * math.sin(math.radians(a)))))
        (p1, i1), (p2, i2) = ends
        span = math.dist(p1, p2)
        caps[code] = math.dist(i1, i2) < span and math.dist(i1, p2) < span and math.dist(i2, p1) < span
want("symbol: the pins of the capacitors EasyEDA draws from the body point into the symbol", len(caps) == 4 and all(caps.values()), caps)

# ---- pcb place --suggest
# source: Copper comparison, 14 Nov 2026: after pcb sync every new part lies beside the board and each needs a
# [[place]] written by hand
d = copy("suggest")
p = os.path.join(d, "pcb.toml")
t = open(p).read()
blocks = re.split(r"(?m)^(?=\[\[place\]\])", t)
kept, dropped = [], []
for b in blocks:
    m = re.search(r'ref\s*=\s*"(\w+)"', b) if b.startswith("[[place]]") else None
    if m and re.match(r"(C|R|D)\d+$", m.group(1)):
        rest = re.split(r"(?m)^(?=\[)", b[len("[[place]]"):], maxsplit=1)
        dropped.append(m.group(1))
        kept.append(rest[1] if len(rest) > 1 else "")
    else:
        kept.append(b)
open(p, "w").write("".join(kept))
board = os.path.join(d, "board.kicad_pcb")
r = run("sync", "--project", d, "--work", os.path.join(d, "w1"))
r = run("place", "--project", d, "--work", os.path.join(d, "w2"))
want("suggest: the parts with no [[place]] are beside the board", r["outcome"] == "done" and sorted(r["data"].get("unplaced", [])) == sorted(dropped), (r.get("outcome"), r["data"].get("unplaced"), dropped))
h = sha(board)
r = run("place", "--project", d, "--suggest")
sug = {s["reference"]: s for s in r["data"].get("suggested", [])}
left = [x.split(":")[0] for x in r["data"].get("unsuggested", [])]
want("suggest: every part beside the board has an entry or a reason, and the board is not written", r["outcome"] == "done" and sorted(list(sug) + left) == sorted(dropped) and len(sug) >= len(dropped) - 2 and sha(board) == h and "written" not in r, (sorted(sug), left))
want("suggest: each entry says which pads it was put near", all(s["basis"].startswith(("near ", "decouples ")) and len(s["basis"]) > 6 for s in sug.values()), [s["basis"] for s in sug.values()][:5])
open(p, "a").write("\n" + r["data"].get("toml", ""))
r2 = run("place", "--project", d, "--work", os.path.join(d, "w3"))
grew = [a for a in r2["data"].get("allowed", []) if not a.startswith(("silk_over_copper", "silk_overlap", "silk_edge_clearance"))]
want("suggest: nothing grows in the DRC but silkscreen kinds the project allows", grew == [], grew)
# 0.11.0: pads are kept off the silkscreen drawings in place (the fixture's designators are hidden, so it is the
# drawings this tests; 0.10.0 put C3's pads under U2's outline). No entry is marked and no silkscreen kind grows
silk_grew = [a for a in r2["data"].get("allowed", []) if a.startswith("silk")]
marked = sorted(s["reference"] for s in sug.values() if s.get("over_silk"))
want("suggest: no entry is marked over silkscreen and no silkscreen kind grows in the DRC", silk_grew == [] and marked == [], (silk_grew, marked))
want("suggest: pcb place takes the entries as they are, with no DRC regression", r2["outcome"] == "done" and sorted(r2["data"].get("moved", [])) == sorted(sug) and r2["data"].get("regressions") == [], (r2.get("outcome"), r2.get("error"), r2["data"].get("regressions")))
# read back with pcbnew: every part put somewhere has a pad within 5 mm of a pad of its net on another part
code = """
b = pcbnew.LoadBoard(sys.argv[1]); refs = set(sys.argv[2].split(','))
pads = [(p.GetParentFootprint().GetReference(), p.GetNetname(), pcbnew.ToMM(p.GetPosition().x), pcbnew.ToMM(p.GetPosition().y)) for p in b.GetPads()]
out = {}
for r in refs:
    best = 1e9
    for (r1, n1, x1, y1) in pads:
        if r1 != r or n1 in ('', 'GND'): continue
        for (r2, n2, x2, y2) in pads:
            if r2 != r and n2 == n1: best = min(best, ((x1 - x2) ** 2 + (y1 - y2) ** 2) ** 0.5)
    out[r] = round(best, 2)
print(json.dumps(out))
"""
k = subprocess.run([sys.executable, "-c", "import sys, json, pcbnew\n" + code, board, ",".join(sug)], capture_output=True, text=True)
near = json.loads(k.stdout.strip().splitlines()[-1]) if k.returncode == 0 else {"error": k.stderr[-400:]}
print("     distances:", sorted(near.values()) if k.returncode == 0 else near)
vals = sorted(near.values()) if k.returncode == 0 else [99]
want("suggest: half the parts put somewhere have a pad within 2.5 mm of a pad of their net, and none is over 12 mm (pcbnew)", k.returncode == 0 and vals[len(vals) // 2] <= 2.5 and vals[-1] <= 12, vals)
# a part on the board with no entry gets the place it has
t = open(p).read()
i = t.rfind("[[place]]  # near")
last = t[i:]
ref = re.search(r'ref = "(\w+)"', last).group(1)
open(p, "w").write(t[:i])
r = run("place", "--project", d, "--suggest")
s = r["data"].get("suggested", [])
s = [x for x in s if x["reference"] == ref]
want("suggest: a part on the board with no [[place]] gets the place it has", len(s) == 1 and s[0]["basis"] == "where it is" and s[0]["at"] == sug[ref]["at"] and s[0]["rot_deg"] == sug[ref]["rot_deg"], (s, sug.get(ref)))
r = run("place", "--project", d, "--suggest", "--ref", "NOPE1")
want("suggest: an unknown --ref is refused", err(r) == "unknown-ref", r)
r = run("place", "--project", d, "--suggest", "--out", os.path.join(d, "x.kicad_pcb"))
want("suggest: --out is refused, since nothing is written", err(r) == "usage", r)

# source: review 27, 1: with every designator showing at 1 mm above its part, suggested pads lay on the letters of
# designators (the rule's box was 0.8 of the text height, KiCad's letters reach higher), with no entry marked.
# The entries not marked over silkscreen must add no silk_over_copper, by KiCad's DRC
d = copy("suggest_shown")
p = os.path.join(d, "pcb.toml")
blocks = re.split(r"(?m)^(?=\[\[place\]\])", open(p).read())
kept = []
for b in blocks:
    m = re.search(r'ref\s*=\s*"(\w+)"', b) if b.startswith("[[place]]") else None
    if m and re.match(r"(C|R|D)\d+$", m.group(1)):
        rest = re.split(r"(?m)^(?=\[)", b[len("[[place]]"):], maxsplit=1)
        kept.append(rest[1] if len(rest) > 1 else "")
    else:
        kept.append(b)
open(p, "w").write("".join(kept))
board = os.path.join(d, "board.kicad_pcb")
run("sync", "--project", d, "--work", os.path.join(d, "w1"))
run("place", "--project", d, "--work", os.path.join(d, "w2"))
show = """
b = pcbnew.LoadBoard(sys.argv[1]); FM = pcbnew.FromMM
for f in b.GetFootprints():
    xs = []; ys = []
    for q in f.Pads():
        r = q.GetBoundingBox(); xs += [r.GetLeft(), r.GetRight()]; ys += [r.GetTop(), r.GetBottom()]
    if not xs: continue
    t = f.Reference(); t.SetVisible(True); t.SetLayer(pcbnew.B_SilkS if f.GetLayer() == pcbnew.B_Cu else pcbnew.F_SilkS)
    t.SetTextSize(pcbnew.VECTOR2I(FM(1), FM(1))); t.SetTextThickness(FM(0.15))
    t.SetHorizJustify(pcbnew.GR_TEXT_H_ALIGN_CENTER); t.SetVertJustify(pcbnew.GR_TEXT_V_ALIGN_CENTER); t.SetTextAngleDegrees(0)
    t.SetPosition(pcbnew.VECTOR2I((min(xs) + max(xs)) // 2, min(ys) - FM(0.9)))
pcbnew.SaveBoard(sys.argv[1], b)
print(json.dumps(len(b.GetFootprints())))
"""
k = subprocess.run([sys.executable, "-c", "import sys, json, pcbnew\n" + show, board], capture_output=True, text=True)
r = run("place", "--project", d, "--suggest")
sug = r["data"].get("suggested", [])
marked = sorted(s["reference"] for s in sug if s.get("over_silk"))
codes = [w["code"] for w in r.get("warnings", [])]
print("     with 1 mm designators showing:", len(sug), "entries,", len(marked), "marked over silkscreen:", marked)
want("suggest: with designators showing, the entries marked over silkscreen are warned of", k.returncode == 0 and len(sug) >= 25 and (("over-silk" in codes) == bool(marked)), (k.stderr[-300:], len(sug), marked, codes))
clear = [s for s in sug if not s.get("over_silk")]
open(p, "a").write("\n" + "".join(f'[[place]]\nref = "{s["reference"]}"\nat = [{s["at"][0]}, {s["at"][1]}]\nrot_deg = {s["rot_deg"]}\nside = "{s["side"]}"\n\n' for s in clear))
r2 = run("place", "--project", d, "--work", os.path.join(d, "w3"))
over = [a for a in r2["data"].get("allowed", []) + r2["data"].get("regressions", []) if a.startswith("silk_over_copper")]
want("suggest: the entries not marked put no pad under a designator or drawing (KiCad's DRC)", r2["outcome"] == "done" and len(clear) >= 10 and sorted(r2["data"].get("moved", [])) == sorted(s["reference"] for s in clear) and over == [], (r2.get("outcome"), r2.get("error"), len(clear), over))

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
