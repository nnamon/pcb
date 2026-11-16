"""Every project under examples/ still passes the tool it is pinned to: on a copy, `pcb sync` changes nothing,
`pcb parts` and `pcb check --fab` find nothing unwaived, the recorded gate is fresh, and `pcb release` writes an
order that reads back. An example that a change to pcb breaks fails here.

Usage: python3 examples_cases.py pcb-binary workdir
"""
import glob
import os
import shutil
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402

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


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:1200]}"))
    if not ok:
        fails.append(name)


examples = sorted(os.path.dirname(p) for p in glob.glob(os.path.join(here, "..", "..", "examples", "*", "pcb.toml")))
want("examples: there is one to check", len(examples) >= 1, examples)
for src in examples:
    name = os.path.basename(src)
    d = os.path.join(work, name)
    shutil.copytree(src, d, ignore=shutil.ignore_patterns("pcb_work", "order", "*.rejected.*"))
    w = lambda x: os.path.join(d, "pcb_work", x)  # noqa: E731
    board = open(glob.glob(os.path.join(d, "hw", "*.kicad_pcb"))[0]).read()
    s = run("sync", "--project", d, "--work", w("sync"))
    sd = s.get("data") or {}
    want(f"{name}: pcb sync finds the board is what the schematic gives", s["outcome"] == "done" and [sd.get(k) for k in ("added", "replaced", "removed", "renetted")] == [[], [], [], []], (s.get("error"), {k: sd.get(k) for k in ("added", "replaced", "removed", "renetted")}))
    p = run("parts", "--project", d)
    want(f"{name}: pcb parts has no finding", p["outcome"] == "done" and not (p.get("data") or {}).get("findings"), (p.get("error"), (p.get("data") or {}).get("findings")))
    c = run("check", "--project", d, "--work", w("check"), "--fab")
    cd = c.get("data") or {}
    want(f"{name}: pcb check --fab leaves nothing unwaived", c["outcome"] == "done" and cd.get("unwaived") == 0, (c.get("error"), [f for f in cd.get("findings") or [] if not f.get("waived")]))
    want(f"{name}: no waiver is unused", not [x for x in c.get("warnings") or [] if x["code"] == "waiver-unused"], c.get("warnings"))
    g = run("gate", "status", "--project", d)
    gates = (g.get("data") or {}).get("gates") or []
    want(f"{name}: the layout gate is recorded and fresh", any(x.get("name") == "layout" and x.get("fresh") for x in gates), g)
    r = run("release", "--project", d, "-o", os.path.join(d, "order"), "--work", w("release"))
    want(f"{name}: pcb release writes an order that reads back", r["outcome"] == "done", (r.get("error"), r.get("data")))

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
