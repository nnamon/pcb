"""Cases for pcb 0.13.0: routed length with via barrels (`pcb length`, `length` findings), the plane under a track
(`return-path`), and `pcb tune`.

Source: am3356-sbc 0.2.0. Its DDR3 nets were matched on planar track length; with the barrels of their vias
counted, 21 were 1.1 to 2.0 mm outside TI's ±0.635 mm window (am3356-sbc fe7216b, fixed by the project's scripts in
872e3ab). Both boards are in tests/boards/am3356-sbc. Lengths are checked against tests/oracles/verify_length.py,
which reads the boards with pcbnew.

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
    open(os.path.join(d, "pcb.toml"), "w").write(f'schema = 1\n[project]\nname = "len"\nversion = "0.1.0"\nboard = "board.kicad_pcb"\nlayers = {layers}\nfab = "{fab}"\npcb = "0.13"\n\n{groups}\n{extra}')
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

print(f"\n{len(fails)} failed" if fails else "\nall passed")
sys.exit(1 if fails else 0)
