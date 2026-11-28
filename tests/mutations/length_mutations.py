"""Sensitivity test for tests/oracles/verify_length.py: each mutation damages a board from tests/cases/v013_cases.py in
one way, and the oracle must see it; the undamaged board must give the lengths its stackup implies.

Usage: python3 length_mutations.py v013-cases-workdir
"""
import json
import os
import subprocess
import sys

work = sys.argv[1]
here = os.path.dirname(os.path.abspath(__file__))
oracle = os.path.join(here, "..", "oracles", "verify_length.py")
sys.path.insert(0, os.path.join(here, "..", "lib"))
from length_board import Z  # noqa: E402

board = os.path.join(work, "barrel", "board.kicad_pcb")
spec = os.path.join(work, "mutations_spec.json")
json.dump({"members": [{"net": n, "from": "U1", "to": "U2"} for n in "RST"]}, open(spec, "w"))
fails = []


def lengths(text, name):
    p = os.path.join(work, f"mut_{name}.kicad_pcb")
    open(p, "w").write(text)
    r = subprocess.run([sys.executable, oracle, p, spec], capture_output=True, text=True)
    if r.returncode != 0:
        return None
    return json.loads(r.stdout)["lengths"]


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {detail}"))
    if not ok:
        fails.append(name)


src = open(board).read()
barrel = Z["In2.Cu"] - Z["F.Cu"]
base = lengths(src, "control")
want("control: S is 30 mm and two F.Cu to In2.Cu barrels", base is not None and abs(base["S"] - (30 + 2 * barrel)) < 1e-6, base)
want("control: R is 30 mm", base is not None and abs(base["R"] - 30) < 1e-6, base)
want("control: T's two tracks 3 um apart are joined", base is not None and base["T"] is not None and abs(base["T"] - 30) < 1e-3, base)

# a thicker core: each barrel through it grows by the difference
m = lengths(src.replace('(layer "dielectric 2" (type "core") (thickness 1.065)', '(layer "dielectric 2" (type "core") (thickness 1.465)'), "core")
want("core 0.4 mm thicker: S grows by 0.8 mm", m is not None and abs(m["S"] - (30 + 2 * (barrel + 0.4))) < 1e-6, m)

# a via moved off the track ends: the path is broken
m = lengths(src.replace("(via (at 12 20)", "(via (at 12 20.5)"), "via")
want("a via moved off its tracks: S has no length", m is not None and m["S"] is None, m)

# two ends 6 um apart: not joined
m = lengths(src.replace("(start 20.003 30)", "(start 20.006 30)"), "gap")
want("ends 6 um apart: T has no length", m is not None and m["T"] is None, m)

print(f"\n{len(fails)} failed" if fails else "\nall passed")
sys.exit(1 if fails else 0)
