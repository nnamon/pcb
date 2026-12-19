"""Cases for pcb 0.13.0: routed length with via barrels (`pcb length`, `length` findings), the plane under a track
(`return-path`), and `pcb tune`.

Source: am3356-sbc 0.2.0. Its DDR3 nets were matched on planar track length; with the barrels of their vias
counted, 21 were 1.1 to 2.0 mm from their reference, against TI's ±0.635 mm (am3356-sbc fe7216b, fixed by the
project's scripts in 872e3ab). Both boards are in tests/boards/am3356-sbc. Lengths are checked against
tests/oracles/verify_length.py, which reads the boards with pcbnew. Section 6 holds review 30's cases.

Usage: python3 v013_cases.py pcb-binary workdir
"""
import gzip
import json
import os
import re
import shutil
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402
import length_board  # noqa: E402

pcb, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
fails = []
ORACLE = os.path.join(here, "..", "oracles", "verify_length.py")
AM = os.path.join(here, "..", "boards", "am3356-sbc")


def run(*args):
    r = subprocess.run([pcb, "--json", *[str(a) for a in args]], capture_output=True, text=True)
    d, problems = check(r.stdout, r.returncode)
    if problems:
        print(f"FAIL contract {args[:1]}: {problems}")
        fails.append(f"contract {args[:1]}: {problems}")
    return d or {"outcome": "?", "data": {}, "warnings": []}


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:1500]}"))
    if not ok:
        fails.append(name)


def codes(d):
    return [w["code"] for w in d.get("warnings") or []]


def project(name, variant, groups, layers=4, fab="jlcpcb-4layer-1.6mm", extra=""):
    d = os.path.join(work, name)
    os.makedirs(d, exist_ok=True)
    if variant:
        subprocess.run([sys.executable, os.path.join(here, "..", "lib", "length_board.py"), variant, os.path.join(d, "board.kicad_pcb")], check=True)
    open(os.path.join(d, "pcb.toml"), "w").write(f'schema = 1\n[project]\nname = "len"\nversion = "0.1.0"\nboard = "board.kicad_pcb"\nlayers = {layers}\nfab = "{fab}"\npcb = "0.19"\n\n{groups}\n{extra}')
    return d


def group(nets, delta=1.0, ref="R", extra=""):
    return f'[[length]]\nname = "g"\nnets = {json.dumps(nets)}\nfrom = "U1"\nto = "U2"\nreference = "{ref}"\nmax_delta_mm = {delta}\n{extra}\nwhy = "test"\n'


def oracle(board, nets):
    spec = board + ".spec.json"
    json.dump({"members": [{"net": n, "from": "U1", "to": "U2"} for n in nets]}, open(spec, "w"))
    r = subprocess.run([sys.executable, ORACLE, board, spec], capture_output=True, text=True)
    if r.returncode != 0:
        return {"lengths": {}, "error": r.stderr[-800:]}
    return json.loads(r.stdout)


def member(d, name):
    return next((m for g in d["data"].get("groups", []) for m in g["members"] if m["member"] == name), None)


def copper(text, skip=()):
    """Every track and via of the board as text without its uuid, by net, the nets in `skip` left out."""
    out = {}
    for m in re.finditer(r"\((segment|via)\b", text):
        depth, j = 0, m.start()
        while True:
            c = text[j]
            if c == '"':
                j = text.index('"', j + 1)
            elif c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    break
            j += 1
        blk = text[m.start():j + 1]
        net = re.search(r'\(net "([^"]*)"\)', blk).group(1)
        if net not in skip:
            out.setdefault(net, set()).add(re.sub(r"\s+", " ", re.sub(r'\(uuid "[^"]*"\)', "", blk)))
    return out


Zb = length_board.Z["In2.Cu"] - length_board.Z["F.Cu"]

# --- 1. pcb length: a via barrel counts (source: am3356-sbc fe7216b, lengths matched on planar track only)
d = project("barrel", "barrel", group(["S", "T"], delta=0.5))
r = run("length", "--project", d)
s, t = member(r, "S"), member(r, "T")
want("length: a net through two vias is rejected against a planar reference", r["outcome"] == "rejected" and s and s["problems"], r)
want("length: the barrels are F.Cu to In2.Cu from the stackup", s and abs(s["barrel_mm"] - 2 * Zb) < 1e-3 and s["vias"] == 2 and abs(s["planar_mm"] - 30) < 1e-3, s)
want("length: two tracks 3 um apart are one path (ends joined within 5 um)", t and t["mm"] is not None and not t["problems"], t)
want("length: the stackup is the board's", r["data"].get("stackup", {}).get("from_stackup") is True and "stackup-missing" not in codes(r), r["data"].get("stackup"))
o = oracle(os.path.join(d, "board.kicad_pcb"), ["R", "S", "T"])
want("length: pcb's lengths are the oracle's", all(abs(member(r, n)["mm"] - (o["lengths"].get(n) or -99)) < 5e-3 for n in "RST"), (o, [member(r, n)["mm"] for n in "RST"]))
# with no stackup the board's thickness is shared evenly, and it says so
b = open(os.path.join(d, "board.kicad_pcb")).read()
dn = project("nostack", None, group(["S", "T"], delta=0.5))
open(os.path.join(dn, "board.kicad_pcb"), "w").write(re.sub(r"\(stackup.*?\n    \)\n", "", b, flags=re.S))
r = run("length", "--project", dn)
want("length: no stackup is warned, the thickness shared evenly", "stackup-missing" in codes(r) and abs(member(r, "S")["barrel_mm"] - 2 * 1.6 * 2 / 3) < 1e-3, (codes(r), member(r, "S")))
# check: a length finding, fixed by pcb tune, waived by a [[waiver]]
r = run("check", "--project", d, "--work", os.path.join(d, "w"))
f = [x for x in r["data"].get("findings", []) if x["check"] == "length"]
want("check: a length finding names the group and member", [x["item"] for x in f] == ["g S"] and "pcb tune" in (f[0].get("fix") or ""), f)
open(os.path.join(d, "pcb.toml"), "a").write('\n[[waiver]]\ncheck = "length"\nitem = "g S"\nwhy = "test"\n')
r = run("check", "--project", d, "--work", os.path.join(d, "w"))
want("check: a waiver covers a length finding", any(x["check"] == "length" and x["waived"] for x in r["data"].get("findings", [])), r["data"].get("findings"))

# --- 2. paths through parts, absolute limits, and the config refusals
d = project("paths", "barrel", '[[length]]\nname = "p"\npaths = ["U1.1 R U2"]\nmin_mm = 31\nwhy = "test"\n')
r = run("length", "--project", d)
want("length: a path's absolute minimum", r["outcome"] == "rejected" and member(r, "U1.1 R U2")["mm"] == 30, r["data"])
for name, g, word in [
    ("no ends", '[[length]]\nname = "x"\nnets = ["S"]\nmax_mm = 1\nwhy = "t"\n', "from and to"),
    ("no limit", '[[length]]\nname = "x"\nnets = ["S"]\nfrom = "U1"\nto = "U2"\nwhy = "t"\n', "no limit"),
    ("bad path", '[[length]]\nname = "x"\npaths = ["U1 R"]\nmax_mm = 1\nwhy = "t"\n', "END NET END"),
]:
    dd = project("bad_" + name.replace(" ", "_"), "barrel", g)
    r = run("length", "--project", dd)
    want(f"length refuses a group with {name}", r["outcome"] == "refused" and word in (r.get("error") or {}).get("message", ""), r.get("error"))
dd = project("unmatched", "barrel", group(["S", "Q*"]))
r = run("status", "--project", dd, "--no-drc")
want("status: a pattern that matches no net is named", any("Q*" in w["message"] for w in r.get("warnings") or []), r.get("warnings"))

# --- 3. return-path: a gap in the plane and a split (GUIDELINES check 9: unbroken return paths)
d = project("plane", "plane", group(["S", "T"]), extra='[[return_path]]\nnets = ["S", "T"]\nlayers = { "F.Cu" = ["In1.Cu"] }\nwhy = "test"\n')
r = run("check", "--project", d, "--work", os.path.join(d, "w"))
f = {x["item"]: x for x in r["data"].get("findings", []) if x["check"] == "return-path"}
want("return-path: 1 mm of track over a gap in the plane", "S F.Cu bare In1.Cu" in f and "1 mm of 30 mm" in f["S F.Cu bare In1.Cu"]["message"], f)
want("return-path: a track over two planes crosses a split", "T F.Cu split In1.Cu" in f and "S F.Cu split In1.Cu" not in f, f)
q = run("quality", "--project", d)
want("quality: the return path per net and layer", {(x["net"], x["bare_mm"]) for x in q["data"].get("return_path", [])} == {("S", 1.0), ("T", 0.2)}, q["data"].get("return_path"))

# --- 4. pcb tune, each way of changing a member, through pcb edit's checks and the gate
cases = [
    ("long", ["S", "T"], "", "lowered serpentines"),
    ("excursion", ["S"], "", "two vias removed"),
    ("short", ["S"], "", "serpentines, +"),
    ("pair", ["P", "N"], 'pairs = [["P", "N"]]', "coupled serpentines"),
    ("reroute", ["S"], "", "local reroute"),
]
for variant, nets, extra, how in cases:
    d = project("tune_" + variant, variant, group(nets, extra=extra))
    bpath = os.path.join(d, "board.kicad_pcb")
    before = open(bpath).read()
    out = os.path.join(d, "tuned.kicad_pcb")
    r = run("tune", "--project", d, "-o", out, "--work", os.path.join(d, "w"))
    done = [m for m in r["data"].get("members", [])]
    want(f"tune {variant}: done, nothing worse in DRC, written", r["outcome"] == "done" and not r["data"].get("regressions") and os.path.exists(out), r)
    want(f"tune {variant}: every member it changed is in the window ({how})", done and all(m["ok"] for m in done) and any(how in " ".join(m["done"]) for m in done), done)
    if not os.path.exists(out):
        continue
    after = open(out).read()
    o = oracle(out, ["R"] + nets)
    lo, hi = 30 - 1 if variant not in ("short", "pair") else 32 - 1, 30 + 1 if variant not in ("short", "pair") else 32 + 1
    want(f"tune {variant}: the oracle measures every member in the window", all(o["lengths"].get(n) is not None and lo <= o["lengths"][n] <= hi for n in nets), o)
    changed = sorted(n for n in set(copper(before)) | set(copper(after)) if copper(before).get(n) != copper(after).get(n))
    want(f"tune {variant}: only the members' copper changed", set(changed) <= set(nets) and changed, changed)
    if variant == "pair":
        want("tune pair: both lines gained the same", abs(o["lengths"]["P"] - o["lengths"]["N"]) < 5e-3, o["lengths"])
    if variant == "excursion":
        want("tune excursion: the excursion's vias are gone", not any(x.startswith("(via") for x in copper(after).get("S", set())), copper(after).get("S"))
    # the result is what pcb edit makes of the same operations, so tune writes only through pcb edit
    ops = os.path.join(d, "ops.json")
    r2 = run("tune", "--project", d, "--ops-out", ops, "--work", os.path.join(d, "w2"))
    want(f"tune {variant}: --ops-out writes the operations and no board", r2["outcome"] == "done" and os.path.exists(ops) and not r2.get("written") and open(bpath).read() == before, r2)
    e = run("edit", bpath, "--ops", ops, "-o", os.path.join(d, "edited.kicad_pcb"), "--work", os.path.join(d, "w3"))
    want(f"tune {variant}: pcb edit of the operations gives the same board", e["outcome"] == "done" and open(os.path.join(d, "edited.kicad_pcb")).read() == after, e)
    r3 = run("tune", "--project", d, "--ops-out", ops + "2", "--work", os.path.join(d, "w4"))
    want(f"tune {variant}: the same input gives the same operations", open(ops).read() == open(ops + "2").read())
    shutil.copy(out, bpath)
    r4 = run("length", "--project", d)
    want(f"tune {variant}: pcb length passes the result", r4["outcome"] == "done", r4["data"])

# locked copper is changed only with --unlock, and what replaces it is locked
d = project("tune_locked", "locked", group(["S", "T"]))
bpath = os.path.join(d, "board.kicad_pcb")
before = open(bpath).read()
r = run("tune", "--project", d, "-o", os.path.join(d, "t.kicad_pcb"), "--work", os.path.join(d, "w"))
want("tune: locked tracks are left without --unlock, and it says so", "tune-locked" in codes(r) and "tune-incomplete" in codes(r) and not os.path.exists(os.path.join(d, "t.kicad_pcb")), r)
r = run("tune", "--project", d, "--unlock", "-o", os.path.join(d, "t.kicad_pcb"), "--work", os.path.join(d, "w2"))
s_after = copper(open(os.path.join(d, "t.kicad_pcb")).read()).get("S", set()) if os.path.exists(os.path.join(d, "t.kicad_pcb")) else set()
want("tune --unlock: the member is tuned and its new tracks are locked", r["outcome"] == "done" and s_after and all("(locked yes)" in x for x in s_after), (r.get("outcome"), sorted(s_after)[:3]))

# --- 5. am3356-sbc: the board that found it, before and after its fix
groups = open(os.path.join(AM, "groups.toml")).read()
REFERENCE_FAILS = {"DDR_D4", "DDR_D5", "DDR_D7", "DDR_DQM0", "DDR_D11", "DDR_A0", "DDR_A1", "DDR_A10", "DDR_A11", "DDR_A12", "DDR_A13", "DDR_A2", "DDR_A3", "DDR_A4", "DDR_A5", "DDR_A6", "DDR_A8", "DDR_BA0", "DDR_BA1", "DDR_BA2", "DDR_CKE"}
for commit in ("fe7216b", "872e3ab"):
    d = project("am_" + commit, None, groups, layers=6, fab="jlcpcb-6layer-1.6mm")
    with gzip.open(os.path.join(AM, commit + ".kicad_pcb.gz"), "rt") as f:
        open(os.path.join(d, "board.kicad_pcb"), "w").write(f.read())
    shutil.copy(os.path.join(AM, "board.kicad_pro"), os.path.join(d, "board.kicad_pro"))
    r = run("length", "--project", d)
    failing = {m["member"] for g in r["data"].get("groups", []) for m in g["members"] if m["problems"]}
    worst = {g["name"]: g["worst_mm"] for g in r["data"].get("groups", [])}
    if commit == "fe7216b":
        want("am3356-sbc fe7216b: the 21 nets its pathlen script failed, and no others", failing == REFERENCE_FAILS, sorted(failing ^ REFERENCE_FAILS))
    else:
        want("am3356-sbc 872e3ab: every group passes", r["outcome"] == "done" and not failing, failing)
        want("am3356-sbc 872e3ab: worst per group is the script's (0.548, 0.461, 0.553) within 0.005", abs(worst["lane0"] - 0.548) <= 0.005 and abs(worst["lane1"] - 0.461) <= 0.005 and abs(worst["addr-ctrl"] - 0.553) <= 0.005, worst)
    q = run("quality", "--project", d)
    rp = q["data"].get("return_path", [])
    want(f"am3356-sbc {commit}: DDR track has its planes (0 mm bare, no split), as its refplane script found", rp and all(x["bare_mm"] <= 0.05 and len(x["planes"]) == 1 for x in rp), [x for x in rp if x["bare_mm"] > 0.05 or len(x["planes"]) > 1][:5])
    if commit == "fe7216b":
        bpath = os.path.join(d, "board.kicad_pcb")
        before = open(bpath).read()
        out = os.path.join(d, "tuned.kicad_pcb")
        r = run("tune", "--project", d, "--unlock", "-o", out, "--work", os.path.join(d, "w"))
        ms = r["data"].get("members", [])
        want("am3356-sbc fe7216b: tune brings all 21 into the window, nothing worse in DRC", r["outcome"] == "done" and len(ms) == 21 and all(m["ok"] for m in ms) and not r["data"].get("regressions"), (r.get("outcome"), [m for m in ms if not m["ok"]], r["data"].get("regressions")))
        if os.path.exists(out):
            after = open(out).read()
            changed = {n for n in set(copper(before)) | set(copper(after)) if copper(before).get(n) != copper(after).get(n)}
            want("am3356-sbc fe7216b: only those 21 nets' copper changed", changed == REFERENCE_FAILS, sorted(changed ^ REFERENCE_FAILS))
            refs = {"lane0": "DDR_DQS0", "lane1": "DDR_DQS1", "addr-ctrl": "DDR_CK"}
            nets = sorted(REFERENCE_FAILS | set(refs.values()))
            o = oracle(out, nets)
            byg = {m["member"]: m["group"] for m in ms}
            bad = {n: (o["lengths"].get(n), o["lengths"].get(refs[byg[n]])) for n in REFERENCE_FAILS if o["lengths"].get(n) is None or abs(o["lengths"][n] - o["lengths"][refs[byg[n]]]) > 0.635}
            want("am3356-sbc fe7216b: the oracle finds every tuned net within 0.635 mm of its reference", not bad and not o.get("error"), (bad, o.get("error")))

# --- 6. review 30 (docs/reviews/30_0.13.0.md): each finding's input, the outcome it must have
L = length_board


def custom(name, text, groups, extra=""):
    d = project(name, None, groups, extra=extra)
    open(os.path.join(d, "board.kicad_pcb"), "w").write(text)
    json.dump(L.PRO, open(os.path.join(d, "board.kicad_pro"), "w"))
    return d


def parts(nets="RSTPNX"):
    return L.outline(0, 0, 40, 56) + L.part("U1", 5, [(k, L.ROW[k]) for k in nets]) + L.part("U2", 35, [(k, L.ROW[k]) for k in nets])


def tuned(d, unlock=False):
    """Runs pcb tune to tuned.kicad_pcb; returns the reply and the board it wrote (the .rejected one too), or None."""
    out = os.path.join(d, "tuned.kicad_pcb")
    r = run("tune", "--project", d, "-o", out, "--work", os.path.join(d, "w"), *(["--unlock"] if unlock else []))
    w = r.get("written")
    return r, (w if w and os.path.exists(w) else None)


def measured(d, board):
    """pcb length of `board` in project d's groups: {member: (mm, problems)}."""
    shutil.copy(board, os.path.join(d, "board.kicad_pcb"))
    r = run("length", "--project", d)
    return {m["member"]: (m["mm"], m["problems"]) for g in r["data"].get("groups", []) for m in g["members"]}


def result(r, name):
    return next((m for m in r["data"].get("members", []) if m["member"] == name), None)


yN = L.ROW["N"]
pair_g = group(["P", "N"], extra='pairs = [["P", "N"]]')
# source: review 30, 1 (probe.py P5). R 32 mm, window 31 to 33; P 30 mm and N 31.8 mm. Both gain the same, so no gain
# lands both: N must not be pushed over the top, and tune must not say done
for name, h in (("tight", 0.9), ("room", 0.65)):
    body = parts() + L.bumpy("R", 1.0, at=10) + L.straight("P") + L.chain([(5, yN), (30, yN), (30, yN + h), (32, yN + h), (32, yN), (35, yN)], "N")
    d = custom("r30_pair_" + name, L.HEAD + body + ")\n", pair_g)
    r, w = tuned(d)
    after = measured(d, w) if w else {}
    n_ok = not after or not after["N"][1]
    if name == "tight":
        want("tune pair (review 30, 1): a gain that would push the partner out is not made, and the result is not done", r["outcome"] == "rejected" and n_ok and not any(o["net"] == "N" for o in r["data"].get("ops", [])), (r["outcome"], after, [m for m in r["data"].get("members", [])]))
        # source: review 31, 3 (mine.py M4): P's entry says why nothing was done, with the gain that would land both
        pres = result(r, "P")
        want("tune pair (review 31, 3): the member's entry gives the coupled gain that lands both, and that none fits", pres and any("a coupled gain of 1.08 to 1.12 mm lands both it and N; none fits" in t for t in pres["done"]), pres)
        d = custom("r31_pair_tight_nfirst", L.HEAD + body + ")\n", group(["N", "P"], extra='pairs = [["N", "P"]]'))
        r, w = tuned(d)
        pres = result(r, "P")
        want("tune pair (review 31, 3): the same with N listed first", r["outcome"] == "rejected" and pres and any("a coupled gain of 1.08 to 1.12 mm lands both it and N; none fits" in t for t in pres["done"]), (r["outcome"], pres))
    else:
        nres = result(r, "N")
        want("tune pair (review 30, 1): with room for both, both land in the window, the partner with a result of its own", r["outcome"] == "done" and after and not after["P"][1] and not after["N"][1] and nres and nres["ok"] and abs(nres["after_mm"] - after["N"][0]) < 1e-3, (r["outcome"], after, r["data"].get("members")))

# source: review 30, 2 (probe3.py P9): the partner's track locked, no --unlock: N's copper is left, and its entry is true
t = L.build("pair").replace(L.straight("N"), L.seg((5, yN), (35, yN), "N", locked=True))
d = custom("r30_locked_partner", t, pair_g)
r, w = tuned(d)
want("tune pair (review 30, 2): a locked partner track is not changed without --unlock", not any(o["net"] == "N" for o in r["data"].get("ops", [])) and "tune-locked" in codes(r) and r["outcome"] == "rejected", (r["outcome"], [o for o in r["data"].get("ops", []) if o["net"] == "N"][:3], codes(r)))
d2 = custom("r30_locked_partner_unlock", t, pair_g)
r, w = tuned(d2, unlock=True)
after = measured(d2, w) if w else {}
nres = result(r, "N")
want("tune pair --unlock (review 30, 2): the partner's entry is its length after the change", r["outcome"] == "done" and nres and nres["ok"] and after and abs(nres["after_mm"] - after["N"][0]) < 1e-3, (r["outcome"], nres, after))


def seg_dist(a, b, c, d_):
    def ps(p, a, b):
        dx, dy = b[0] - a[0], b[1] - a[1]
        l2 = dx * dx + dy * dy
        t = 0 if l2 == 0 else max(0, min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2))
        return ((p[0] - a[0] - t * dx) ** 2 + (p[1] - a[1] - t * dy) ** 2) ** 0.5

    def cross(a, b, c, d_):
        o = lambda p, q, r: (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
        return o(a, b, c) * o(a, b, d_) < 0 and o(c, d_, a) * o(c, d_, b) < 0
    return 0.0 if cross(a, b, c, d_) else min(ps(a, c, d_), ps(b, c, d_), ps(c, a, b), ps(d_, a, b))


def segs_of(text, net):
    return [((float(m[0]), float(m[1])), (float(m[2]), float(m[3])), float(m[4])) for m in re.findall(r'\(segment \(start ([-\d.]+) ([-\d.]+)\) \(end ([-\d.]+) ([-\d.]+)\) \(width ([-\d.]+)\)[^\n]*\(net "' + net + r'"\)', text)]


# source: review 30, 3 (probe2.py): the reroute keeps tune.clearance_mm, and each member says what it kept
for clr in (0.15, 0.4):
    d = project(f"r30_reroute_{clr}", "reroute", group(["S"], extra=f"tune = {{ clearance_mm = {clr} }}"))
    r, w = tuned(d)
    sres = result(r, "S")
    gap = None
    if w:
        txt = open(w).read()
        x = segs_of(txt, "X")
        gap = min(seg_dist(a, b, c, e) - wa / 2 - wc / 2 for a, b, wa in segs_of(txt, "S") for c, e, wc in x)
    rerouted = sres and any("local reroute" in t for t in sres["done"])
    want(f"tune reroute, clearance_mm = {clr} (review 30, 3): rerouted copper keeps it from X, or there is no reroute", sres and sres.get("clearance_mm") == clr and (not rerouted or (gap is not None and gap >= clr - 1e-4)), (r["outcome"], sres, gap))
    if clr == 0.15:
        want("tune reroute, clearance_mm = 0.15 (review 30, 3): a route that keeps it is found", rerouted and r["outcome"] == "done", (r["outcome"], sres, gap))

# source: review 30, 4: pcb check on a board with no stackup says the barrels are guessed
r = run("check", "--project", dn, "--work", os.path.join(dn, "w"))
f = [x for x in r["data"].get("findings", []) if x["check"] == "length"]
want("check (review 30, 4): no stackup is warned, and the length finding says so", "stackup-missing" in codes(r) and f and "no stackup" in f[0]["message"], (codes(r), f))
r = run("check", "--project", os.path.join(work, "barrel"), "--work", os.path.join(work, "barrel", "w5"))
want("check (review 30, 4): a board with a stackup has no stackup-missing", "stackup-missing" not in codes(r), codes(r))

# source: review 30, 5 (probe2.py): a window open on one side is aimed inside its edge
for name, lim, variant in (("min", "min_mm = 31", "short"), ("max", "max_mm = 31", "long")):
    d = project("r30_only_" + name, variant, f'[[length]]\nname = "g"\nnets = ["S"]\nfrom = "U1"\nto = "U2"\n{lim}\nwhy = "test"\n')
    r, w = tuned(d)
    sres = result(r, "S")
    edge = 31.08 if name == "min" else 30.92
    want(f"tune {name}_mm only (review 30, 5): done, in the window, not on its narrowed edge", r["outcome"] == "done" and sres and sres["ok"] and abs(sres["after_mm"] - edge) > 0.04, (r["outcome"], sres))

# source: review 30, 6: members left outside are a rejected result; the board is untouched and the result is beside it
t = L.build("long").replace(L.chain([(5, L.ROW["T"]), (35, L.ROW["T"])], "T"), L.bumpy("T", 1.5, locked=True))
d = custom("r30_outside", t, group(["S", "T"]))
before = open(os.path.join(d, "board.kicad_pcb")).read()
r, w = tuned(d)
want("tune (review 30, 6): a member left outside rejects the result, written to the .rejected name", r["outcome"] == "rejected" and "tune-incomplete" in codes(r) and w and w.endswith("tuned.rejected.kicad_pcb") and not os.path.exists(os.path.join(d, "tuned.kicad_pcb")) and open(os.path.join(d, "board.kicad_pcb")).read() == before, (r["outcome"], w, codes(r)))

# source: review 30, 7 (probe.py P4): an arc is measured by its radius and angle
y = L.ROW["S"]
body = parts() + L.straight("R") + L.seg((5, y), (18, y), "S") + f'  (arc (start 18 {y}) (mid 20 {y - 2}) (end 22 {y}) (width 0.1) (layer "F.Cu") (net "S"))\n' + L.seg((22, y), (35, y), "S")
d = custom("r30_arc", L.HEAD + body + ")\n", group(["S"], delta=10))
r = run("length", "--project", d)
o = oracle(os.path.join(d, "board.kicad_pcb"), ["S"])
want("length (review 30, 7): a 2 mm half circle counts pi times 2", member(r, "S") and abs(member(r, "S")["mm"] - (26 + 2 * 3.141592653589793)) < 1e-3 and abs(member(r, "S")["mm"] - (o["lengths"].get("S") or -99)) < 2e-3, (member(r, "S"), o))

# source: review 30, 9 (probe.py P6): a via of the plane's own net has no clearance hole in it, so excuses nothing.
# Changed in 0.14.0 (review 31, 2): a via counts as joined only where a fill of its net holds its centre, so the case
# gives the GND via the fill KiCad pours round a joined via (0.4 by 0.24 mm, clear of S's track); 0.13.1's board had
# none, and its GND via now reads as one with a clearance hole, like P6's X via
body = parts() + L.straight("R") + L.straight("S") + L.zone("GND", "In1.Cu", (1, 15, 20, 25)) + L.zone("GND", "In1.Cu", (20.8, 15, 39, 25)) + L.via((20.4, y + 0.1), "GND") + L.zone("GND", "In1.Cu", (20.2, y + 0.06, 20.6, y + 0.3))
d = custom("r30_slot_gnd_via", L.HEAD + body + ")\n", group(["S"]), extra='[[return_path]]\nnets = ["S"]\nlayers = { "F.Cu" = ["In1.Cu"] }\nwhy = "test"\n')
q = run("quality", "--project", d)
want("return-path (review 30, 9): a 0.8 mm slot with a GND via in it is 0.8 mm bare", [x["bare_mm"] for x in q["data"].get("return_path", [])] == [0.8], q["data"].get("return_path"))

# source: review 31, 2 (mine.py M2): review 30's P6 board (an X via 0.1 mm beside S in the slot) with a 5 by 7 mm X fill
# far off in a corner of In1.Cu. The X via is not joined to that fill, so it still has a clearance hole in GND and
# excuses S's track round it: 0 mm bare. 0.13.1 read 0.8 mm, as on a split plane where the via's net is poured elsewhere
slot = parts() + L.straight("R") + L.straight("S") + L.zone("GND", "In1.Cu", (1, 15, 20, 25)) + L.zone("GND", "In1.Cu", (20.8, 15, 39, 25)) + L.via((20.4, y + 0.1), "X")
rp = '[[return_path]]\nnets = ["S"]\nlayers = { "F.Cu" = ["In1.Cu"] }\nwhy = "test"\n'
d = custom("r31_split_via", L.HEAD + slot + L.zone("X", "In1.Cu", (33, 47, 38, 54)) + ")\n", group(["S"]), extra=rp)
q = run("quality", "--project", d)
want("return-path (review 31, 2): a via whose net is poured elsewhere on the layer still excuses the track round it", [x["bare_mm"] for x in q["data"].get("return_path", [])] == [0.0], q["data"].get("return_path"))
r = run("check", "--project", d, "--work", os.path.join(d, "w"))
want("return-path (review 31, 2): pcb check has no return-path finding on it", not any(x["check"] == "return-path" for x in r["data"].get("findings", [])), [x for x in r["data"].get("findings", []) if x["check"] == "return-path"])
# and the same X via inside an X fill on In1.Cu is joined there: it excuses nothing, so the slot is 0.8 mm bare
d = custom("r31_joined_via", L.HEAD + slot + L.zone("X", "In1.Cu", (20.2, y + 0.06, 20.6, y + 0.3)) + ")\n", group(["S"]), extra=rp)
q = run("quality", "--project", d)
want("return-path (review 31, 2): a via inside a fill of its own net excuses nothing", [x["bare_mm"] for x in q["data"].get("return_path", [])] == [0.8], q["data"].get("return_path"))

# source: review 32, 1 (probe32.py r30_9_as_0131): review 30, 9's board as 0.13.1 had it, a GND via 0.1 mm beside S
# in the 0.8 mm slot with no GND fill round it. The only fill near the via is its own net's, so it has no clearance
# hole in In1.Cu and the slot is 0.8 mm bare. 0.14.0 read the via as unjoined and excused the slot: 0 mm
d = custom("r32_slot_gnd_via_bare", L.HEAD + parts() + L.straight("R") + L.straight("S") + L.zone("GND", "In1.Cu", (1, 15, 20, 25)) + L.zone("GND", "In1.Cu", (20.8, 15, 39, 25)) + L.via((20.4, y + 0.1), "GND") + ")\n", group(["S"]), extra=rp)
q = run("quality", "--project", d)
want("return-path (review 32, 1): a GND via in a slot of the GND plane, no GND copper round it, leaves the slot 0.8 mm bare", [x["bare_mm"] for x in q["data"].get("return_path", [])] == [0.8], q["data"].get("return_path"))
r = run("check", "--project", d, "--work", os.path.join(d, "w"))
want("return-path (review 32, 1): pcb check finds S F.Cu bare In1.Cu on it", any(x["check"] == "return-path" and x["item"] == "S F.Cu bare In1.Cu" for x in r["data"].get("findings", [])), [x for x in r["data"].get("findings", []) if x["check"] == "return-path"])

# source: review 32, 3: S on B.Cu over a 0.8 mm slot in the GND plane on In2.Cu, with a blind X via (F.Cu to In1.Cu)
# 0.1 mm beside it in the slot. The via does not reach In2.Cu, so it has no hole there: 0.8 mm bare. 0.14.0 excused
# the slot round it (0 mm). A through X via in the same place has its hole in In2.Cu and excuses the slot
for kind, layers, bare in (("blind", '"F.Cu" "In1.Cu"', 0.8), ("through", '"F.Cu" "B.Cu"', 0.0)):
    xv = L.via((20.4, y + 0.1), "X").replace('"F.Cu" "B.Cu"', layers).replace("(via ", "(via blind " if kind == "blind" else "(via ")
    body = parts() + L.straight("R") + L.seg((5, y), (12, y), "S") + L.via((12, y), "S") + L.seg((12, y), (28, y), "S", "B.Cu") + L.via((28, y), "S") + L.seg((28, y), (35, y), "S") + L.zone("GND", "In2.Cu", (1, 15, 20, 25)) + L.zone("GND", "In2.Cu", (20.8, 15, 39, 25)) + xv
    d = custom("r32_" + kind + "_via", L.HEAD + body + ")\n", group(["S"]), extra='[[return_path]]\nnets = ["S"]\nlayers = { "B.Cu" = ["In2.Cu"] }\nwhy = "test"\n')
    q = run("quality", "--project", d)
    want(f"return-path (review 32, 3): a {kind} X via in the slot on In2.Cu leaves {bare} mm bare under S on B.Cu", [x["bare_mm"] for x in q["data"].get("return_path", [])] == [bare], q["data"].get("return_path"))

# source: review 32, 2: a pair whose partner N has no track. P's entry says no coupled gain was tried
d = custom("r32_pair_no_n", L.HEAD + parts() + L.bumpy("R", 1.0, at=10) + L.straight("P") + ")\n", pair_g)
r, w = tuned(d)
pres = result(r, "P")
want("tune pair (review 32, 2): a partner with no length gets no coupled gain, and the member's entry says so", r["outcome"] == "rejected" and pres and "N has no length, so no coupled gain was tried" in pres["done"], (r["outcome"], pres, r["data"].get("members")))

# source: review 30, 11 (probe.py P7): with no layers, a signal layer's references are the neighbours that hold a fill
body = parts() + L.straight("R") + L.seg((5, y), (12, y), "S") + L.via((12, y), "S") + L.seg((12, y), (28, y), "S", "In1.Cu") + L.via((28, y), "S") + L.seg((28, y), (35, y), "S") + L.zone("GND", "In2.Cu", (1, 1, 39, 55)) + L.zone("GND", "In1.Cu", (1, 1, 39, 55))
d = custom("r30_default_refs", L.HEAD + body + ")\n", group(["S"]), extra='[[return_path]]\nnets = ["S"]\nwhy = "test"\n')
q = run("quality", "--project", d)
got = sorted((x["layer"], x["reference"], x["bare_mm"]) for x in q["data"].get("return_path", []))
want("return-path (review 30, 11): In1.Cu is judged against In2.Cu, not the signal layer F.Cu", got == [("F.Cu", "In1.Cu", 0.0), ("In1.Cu", "In2.Cu", 0.0)], got)

# source: review 30, 13: a missing end names the part once
d = project("r30_no_pad", "reroute", '[[length]]\nname = "g"\nnets = ["S"]\nfrom = "U1"\nto = "U3"\nmax_mm = 99\nwhy = "test"\n')
r = run("length", "--project", d)
want("length (review 30, 13): the message for a part with no pad on the net", member(r, "S") and member(r, "S")["problems"] == ["U3 has no pad on S"], member(r, "S"))

print(f"\n{len(fails)} failed" if fails else "\nall passed")
sys.exit(1 if fails else 0)
