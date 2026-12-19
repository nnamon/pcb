"""Cases for pcb 0.16.0: `pcb bottleneck` (cut-capacity diagnosis) and `pcb shove` (push-and-shove routing,
interactive track/via dragging and gap opening).

Usage: python3 v016_cases.py pcb-binary workdir
"""
import json
import os
import re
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
        print(f"FAIL contract {args[:2]}: {problems}")
        fails.append(f"contract {args[:2]}: {problems}")
    return d or {"outcome": "?", "data": {}, "warnings": []}


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:1200]}"))
    if not ok:
        fails.append(name)


def codes(d):
    return [w["code"] for w in d.get("warnings") or []]


def pad_fp(ref, x, y, net, layer="F.Cu", w=0.8, h=0.8):
    cy = "F.CrtYd" if layer == "F.Cu" else "B.CrtYd"
    hw, hh = w / 2.0 + 0.05, h / 2.0 + 0.05
    return (
        f'  (footprint "Test:Pad" (layer "{layer}") (at {x} {y})\n'
        f'    (property "Reference" "{ref}" (at 0 0 0) (layer "F.SilkS") (hide yes) (effects (font (size 0.5 0.5) (thickness 0.1))))\n'
        f'    (property "Value" "P" (at 0 0 0) (layer "F.Fab") (hide yes) (effects (font (size 0.5 0.5) (thickness 0.1))))\n'
        f'    (fp_rect (start {-hw:.3f} {-hh:.3f}) (end {hw:.3f} {hh:.3f}) (stroke (width 0.05) (type solid)) (fill none) (layer "{cy}"))\n'
        f'    (pad "1" smd rect (at 0 0) (size {w} {h}) (layers "{layer}") (net "{net}"))\n'
        f'  )'
    )


def seg(net, layer, x0, y0, x1, y1, w=0.2, locked=False, uuid=None):
    lk = " (locked yes)" if locked else ""
    uu = f' (uuid "{uuid}")' if uuid else ""
    return f'  (segment (start {x0} {y0}) (end {x1} {y1}) (width {w}){lk} (layer "{layer}") (net "{net}"){uu})'


def via(net, x, y, size=0.6, drill=0.3, locked=False, uuid=None):
    lk = " (locked yes)" if locked else ""
    uu = f' (uuid "{uuid}")' if uuid else ""
    return f'  (via (at {x} {y}) (size {size}) (drill {drill}){lk} (layers "F.Cu" "B.Cu") (net "{net}"){uu})'


def write_board(path, nets, items, w=32, h=22, pro=True):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    net_lines = ['  (net 0 "")'] + [f'  (net {i + 1} "{n}")' for i, n in enumerate(nets)]
    text = (
        "(kicad_pcb\n"
        "  (version 20260206)\n"
        '  (generator "pcb-test")\n'
        "  (layers\n"
        '    (0 "F.Cu" signal)\n'
        '    (2 "B.Cu" signal)\n'
        '    (44 "Edge.Cuts" user)\n'
        "  )\n"
        + "\n".join(net_lines) + "\n"
        + f'  (gr_rect (start 0 0) (end {w} {h}) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))\n'
        + "\n".join(items) + "\n"
        + ")\n"
    )
    open(path, "w").write(text)
    if pro:
        pro_path = os.path.splitext(path)[0] + ".kicad_pro"
        json.dump(
            {
                "board": {
                    "design_settings": {
                        "rules": {
                            "min_clearance": 0.2,
                            "min_copper_edge_clearance": 0.3,
                            "min_hole_to_hole": 0.5,
                            "min_track_width": 0.15,
                            "min_via_diameter": 0.5,
                        }
                    }
                },
                "net_settings": {
                    "classes": [
                        {
                            "name": "Default",
                            "clearance": 0.2,
                            "track_width": 0.2,
                            "via_diameter": 0.6,
                            "via_drill": 0.3,
                        }
                    ]
                },
            },
            open(pro_path, "w"),
        )


def copper_of(text, skip=()):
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
        item = text[m.start():j + 1]
        nm = re.search(r'\(net "([^"]*)"\)', item)
        net = nm.group(1) if nm else ""
        if net in skip:
            continue
        out.setdefault(net, []).append(item)
    return out


# 1. Bottleneck verdicts: clear, shoveable, blocked_locked, saturated, connected
b_clear = os.path.join(work, "bn_clear.kicad_pcb")
write_board(b_clear, ["A", "B"], [
    pad_fp("A1", 4, 10, "A"),
    pad_fp("A2", 26, 10, "A"),
    pad_fp("B1", 4, 4, "B"),
    pad_fp("B2", 26, 4, "B"),
    seg("B", "F.Cu", 4, 4, 26, 4, 0.2, uuid="u-b"),
])
d = run("bottleneck", b_clear, "--layers", "F.Cu")
nets_by_name = {n["net"]: n for n in d["data"]["nets"]}
want("bottleneck clear verdict", d["outcome"] == "done" and d["data"]["open_nets"] == 1 and nets_by_name["A"]["verdict"] == "clear" and len(nets_by_name["A"]["suggested_waypoints"]) >= 2 and nets_by_name["A"]["region"] is not None, d)

d_conn = run("bottleneck", b_clear, "--net", "B", "--layers", "F.Cu")
want("bottleneck explicit connected net", d_conn["outcome"] == "done" and d_conn["data"]["nets"][0]["status"] == "connected" and d_conn["data"]["nets"][0]["verdict"] == "connected", d_conn)

# Shoveable parallel corridor on single layer F.Cu: WT1 (y=0..10.0) and WB1 (y=11.10..22.0) form a 1.10 mm
# channel at x=9..21. Track B sits centered at y=10.55 (0.45 mm to each wall, too tight for A without shoving,
# while 0.20 + 0.15 + 3*0.21 = 0.98 mm <= 1.10 mm fits once B shifts). Zero pad overlaps.
b_shove = os.path.join(work, "bn_shove.kicad_pcb")
b_shove_out = os.path.join(work, "bn_shove_out.kicad_pcb")
write_board(b_shove, ["A", "B", "W"], [
    pad_fp("A1", 4, 10.55, "A", w=0.5, h=0.5),
    pad_fp("A2", 26, 10.55, "A", w=0.5, h=0.5),
    pad_fp("WT1", 15, 5.0, "W", w=12.0, h=10.0),
    pad_fp("WB1", 15, 16.55, "W", w=12.0, h=10.9),
    pad_fp("B1", 6.5, 10.55, "B", w=0.5, h=0.5),
    pad_fp("B2", 23.5, 10.55, "B", w=0.5, h=0.5),
    seg("B", "F.Cu", 6.5, 10.55, 23.5, 10.55, 0.2, uuid="u-b1"),
])
d = run("bottleneck", b_shove, "--net", "A", "--layers", "F.Cu")
na = d["data"]["nets"][0]
want("bottleneck shoveable verdict", d["outcome"] == "done" and na["verdict"] == "shoveable" and na["spare_mm"] is not None and na["spare_mm"] >= na["needed_mm"] and len(na["blockers"]) >= 1, d)

# Pass 2 automatic route-with-shove (no --waypoints!) on the shoveable parallel corridor
d_auto = run("shove", b_shove, "--net", "A", "--layers", "F.Cu", "--work", os.path.join(work, "w_auto"), "-o", b_shove_out)
want("shove Pass 2 automatic route-with-shove without --waypoints passes DRC", d_auto["outcome"] == "done" and d_auto["data"]["routed"][0]["connected"] and "B" in d_auto["data"]["routed"][0]["shoved_nets"] and d_auto["data"]["regressions"] == [] and "unconnected_items A: 1 -> 0" in d_auto["data"]["fixed"], d_auto)

# Tight parallel corridor (0.85 mm channel: used 0.62, spare 0.23 < needed 0.36) -> rip_or_layer
b_rip = os.path.join(work, "bn_rip.kicad_pcb")
write_board(b_rip, ["A", "B", "W"], [
    pad_fp("A1", 4, 10.425, "A", w=0.5, h=0.5),
    pad_fp("A2", 26, 10.425, "A", w=0.5, h=0.5),
    pad_fp("WT1", 15, 5.0, "W", w=12.0, h=10.0),
    pad_fp("WB1", 15, 16.425, "W", w=12.0, h=11.15),
    pad_fp("B1", 6.5, 10.425, "B", w=0.5, h=0.5),
    pad_fp("B2", 23.5, 10.425, "B", w=0.5, h=0.5),
    seg("B", "F.Cu", 6.5, 10.425, 23.5, 10.425, 0.2, uuid="u-br1"),
])
d_rip = run("bottleneck", b_rip, "--net", "A", "--layers", "F.Cu")
nr = d_rip["data"]["nets"][0]
want("bottleneck rip_or_layer verdict", d_rip["outcome"] == "done" and nr["verdict"] == "rip_or_layer" and nr["spare_mm"] is not None and nr["spare_mm"] < nr["needed_mm"], d_rip)

# Same shoveable corridor but with locked track B -> blocked_locked, flips to shoveable with --unlock
b_locked = os.path.join(work, "bn_locked.kicad_pcb")
write_board(b_locked, ["A", "B", "W"], [
    pad_fp("A1", 4, 10.55, "A", w=0.5, h=0.5),
    pad_fp("A2", 26, 10.55, "A", w=0.5, h=0.5),
    pad_fp("WT1", 15, 5.0, "W", w=12.0, h=10.0),
    pad_fp("WB1", 15, 16.55, "W", w=12.0, h=10.9),
    pad_fp("B1", 6.5, 10.55, "B", w=0.5, h=0.5),
    pad_fp("B2", 23.5, 10.55, "B", w=0.5, h=0.5),
    seg("B", "F.Cu", 6.5, 10.55, 23.5, 10.55, 0.2, locked=True, uuid="u-bl"),
])
d1 = run("bottleneck", b_locked, "--net", "A", "--layers", "F.Cu")
d2 = run("bottleneck", b_locked, "--net", "A", "--layers", "F.Cu", "--unlock")
want("bottleneck blocked_locked verdict", d1["outcome"] == "done" and d1["data"]["nets"][0]["verdict"] == "blocked_locked", d1)
want("bottleneck unlock flips blocked_locked to shoveable", d2["outcome"] == "done" and d2["data"]["nets"][0]["verdict"] == "shoveable", d2)

# Saturated corridor: solid fixed pad wall completely divides F.Cu (edge to edge)
b_sat = os.path.join(work, "bn_sat.kicad_pcb")
write_board(b_sat, ["A", "W"], [
    pad_fp("A1", 4, 11, "A"),
    pad_fp("A2", 26, 11, "A"),
    pad_fp("W1", 15, 11, "W", w=2.0, h=21.6),
])
d = run("bottleneck", b_sat, "--net", "A", "--layers", "F.Cu")
want("bottleneck saturated verdict", d["outcome"] == "done" and d["data"]["nets"][0]["verdict"] == "saturated", d)

# 2. Shove route mode: 1 blocking parallel track + untouched locked track stays byte-identical
b_r1 = os.path.join(work, "shove_r1.kicad_pcb")
b_r1_out = os.path.join(work, "shove_r1_out.kicad_pcb")
write_board(b_r1, ["A", "B", "K"], [
    pad_fp("A1", 4, 10, "A"),
    pad_fp("A2", 26, 10, "A"),
    pad_fp("B1", 8, 8.2, "B", w=0.6, h=0.6),
    pad_fp("B2", 22, 8.2, "B", w=0.6, h=0.6),
    seg("B", "F.Cu", 8, 8.2, 10, 10, 0.2, uuid="u-bl"),
    seg("B", "F.Cu", 10, 10, 20, 10, 0.2, uuid="u-b"),
    seg("B", "F.Cu", 20, 10, 22, 8.2, 0.2, uuid="u-br"),
    pad_fp("K1", 4, 3, "K"),
    pad_fp("K2", 26, 3, "K"),
    seg("K", "F.Cu", 4, 3, 26, 3, 0.2, locked=True, uuid="u-k"),
])
d = run("shove", b_r1, "--net", "A", "--waypoints", "4,10,F.Cu;26,10,F.Cu", "--layers", "F.Cu", "--work", os.path.join(work, "w_r1"), "-o", b_r1_out)
want("shove route 1 parallel track passes DRC gate", d["outcome"] == "done" and d["data"]["routed"][0]["connected"] and "B" in d["data"]["routed"][0]["shoved_nets"] and d["data"]["regressions"] == [] and "unconnected_items A: 1 -> 0" in d["data"]["fixed"] and d["data"]["drc_total_after"] == d["data"]["drc_total_before"] - 1, d)
want("shove leaves untouched locked net K byte-identical", os.path.exists(b_r1_out) and copper_of(open(b_r1).read(), skip=("A", "B")) == copper_of(open(b_r1_out).read(), skip=("A", "B")))

# 3. Shove domino cascade: 3 parallel tracks pushed in sequence, 0 DRC regressions
b_dom = os.path.join(work, "shove_domino.kicad_pcb")
b_dom_out = os.path.join(work, "shove_domino_out.kicad_pcb")
write_board(b_dom, ["B", "C", "D"], [
    pad_fp("B1", 4, 7.5, "B", w=0.5, h=0.5),
    pad_fp("B2", 26, 7.5, "B", w=0.5, h=0.5),
    pad_fp("C1", 4, 9.45, "C", w=0.5, h=0.5),
    pad_fp("C2", 26, 9.45, "C", w=0.5, h=0.5),
    pad_fp("D1", 4, 11.5, "D", w=0.5, h=0.5),
    pad_fp("D2", 26, 11.5, "D", w=0.5, h=0.5),
    seg("B", "F.Cu", 4, 7.5, 6, 9.0, 0.2, uuid="u-dbl"),
    seg("B", "F.Cu", 6, 9.0, 24, 9.0, 0.2, uuid="u-db"),
    seg("B", "F.Cu", 24, 9.0, 26, 7.5, 0.2, uuid="u-dbr"),
    seg("C", "F.Cu", 4, 9.45, 26, 9.45, 0.2, uuid="u-dc"),
    seg("D", "F.Cu", 4, 11.5, 6, 9.90, 0.2, uuid="u-ddl"),
    seg("D", "F.Cu", 6, 9.90, 24, 9.90, 0.2, uuid="u-dd"),
    seg("D", "F.Cu", 24, 9.90, 26, 11.5, 0.2, uuid="u-ddr"),
])
d = run("shove", b_dom, "--drag-track", "u-db", "--to", "15,9.65", "--layers", "F.Cu", "--work", os.path.join(work, "w_dom"), "-o", b_dom_out)
shoved_names = {s["net"] for s in d["data"].get("shoved_nets", [])}
want("shove drag-track domino cascade 3 tracks passes DRC", d["outcome"] == "done" and {"B", "C", "D"} <= shoved_names and d["data"]["regressions"] == [] and d["data"]["drc_total_after"] == d["data"]["drc_total_before"], d)

# 4. Shove via: route through blocking via -> via shifts, attached tracks stay connected, 0 DRC regressions
b_via = os.path.join(work, "shove_via.kicad_pcb")
b_via_out = os.path.join(work, "shove_via_out.kicad_pcb")
write_board(b_via, ["A", "B"], [
    pad_fp("A1", 4, 10, "A"),
    pad_fp("A2", 26, 10, "A"),
    pad_fp("B1", 15, 4, "B", "F.Cu"),
    pad_fp("B2", 15, 16, "B", "B.Cu"),
    seg("B", "F.Cu", 15, 4, 15, 10, 0.2, uuid="u-vbf"),
    seg("B", "B.Cu", 15, 10, 15, 16, 0.2, uuid="u-vbb"),
    via("B", 15, 10, 0.6, 0.3, uuid="u-vb"),
])
d = run("shove", b_via, "--net", "A", "--waypoints", "4,10,F.Cu;26,10,F.Cu", "--layers", "F.Cu", "--work", os.path.join(work, "w_via"), "-o", b_via_out)
want("shove route pushes blocking via and passes DRC", d["outcome"] == "done" and d["data"]["routed"][0]["connected"] and "B" in d["data"]["routed"][0]["shoved_nets"] and d["data"]["regressions"] == [] and "unconnected_items A: 1 -> 0" in d["data"]["fixed"] and d["data"]["drc_total_after"] == d["data"]["drc_total_before"] - 1, d)

# Explicit --drag-via mode (and coordinate selector net,x,y)
b_dvia_out = os.path.join(work, "shove_drag_via_out.kicad_pcb")
d = run("shove", b_via, "--drag-via", "u-vb", "--to", "16.5,11.0", "--work", os.path.join(work, "w_dvia"), "-o", b_dvia_out)
moved_via_ops = [op for op in d["data"]["ops"] if op.get("op") == "move_via" and op.get("to") == [16.5, 11.0]]
want("shove drag-via moves via, reconnects tracks and passes DRC", d["outcome"] == "done" and d["data"]["mode"] == "drag-via" and len(moved_via_ops) == 1 and d["data"]["regressions"] == [], d)
d_xy = run("shove", b_via, "--drag-via", "B,15,10", "--to", "16.5,11.0", "--dry-run")
want("shove drag-via accepts net,x,y selector", d_xy["outcome"] == "done" and len(d_xy["data"]["ops"]) >= 3, d_xy)

# 5. Perpendicular crossing walkaround -> hops to B.Cu, 0 DRC regressions
b_cross = os.path.join(work, "shove_cross.kicad_pcb")
b_cross_out = os.path.join(work, "shove_cross_out.kicad_pcb")
write_board(b_cross, ["A", "B"], [
    pad_fp("A1", 4, 10, "A"),
    pad_fp("A2", 26, 10, "A"),
    pad_fp("B1", 15, 4, "B"),
    pad_fp("B2", 15, 16, "B"),
    seg("B", "F.Cu", 15, 4, 15, 16, 0.2, uuid="u-cb"),
])
d = run("shove", b_cross, "--net", "A", "--waypoints", "4,10,F.Cu;26,10,F.Cu", "--layers", "F.Cu,B.Cu", "--work", os.path.join(work, "w_cross"), "-o", b_cross_out)
shoved_b = [s for s in d["data"]["shoved_nets"] if s["net"] == "B" and "layer-hop" in s["method"]]
want("shove perpendicular crossing hops layer and passes DRC", d["outcome"] == "done" and d["data"]["routed"][0]["connected"] and len(shoved_b) == 1 and d["data"]["regressions"] == [] and "unconnected_items A: 1 -> 0" in d["data"]["fixed"] and d["data"]["drc_total_after"] == d["data"]["drc_total_before"] - 1, d)

# 6. Open-gap mode -> spreads parallel tracks, 0 DRC regressions
b_gap = os.path.join(work, "shove_gap.kicad_pcb")
b_gap_out = os.path.join(work, "shove_gap_out.kicad_pcb")
write_board(b_gap, ["B", "C"], [
    pad_fp("B1", 4, 8.5, "B", w=0.5, h=0.5),
    pad_fp("B2", 26, 8.5, "B", w=0.5, h=0.5),
    pad_fp("C1", 4, 11.5, "C", w=0.5, h=0.5),
    pad_fp("C2", 26, 11.5, "C", w=0.5, h=0.5),
    seg("B", "F.Cu", 4, 8.5, 6, 9.75, 0.2, uuid="u-gbl"),
    seg("B", "F.Cu", 6, 9.75, 24, 9.75, 0.2, uuid="u-gb"),
    seg("B", "F.Cu", 24, 9.75, 26, 8.5, 0.2, uuid="u-gbr"),
    seg("C", "F.Cu", 4, 11.5, 6, 10.25, 0.2, uuid="u-gcl"),
    seg("C", "F.Cu", 6, 10.25, 24, 10.25, 0.2, uuid="u-gc"),
    seg("C", "F.Cu", 24, 10.25, 26, 11.5, 0.2, uuid="u-gcr"),
])
d = run("shove", b_gap, "--open-gap", "15,10", "--layer", "F.Cu", "--gap", "0.9", "--axis", "y", "--work", os.path.join(work, "w_gap"), "-o", b_gap_out)
gap_shoved = {s["net"] for s in d["data"]["shoved_nets"]}
want("shove open-gap spreads tracks and passes DRC", d["outcome"] == "done" and d["data"]["mode"] == "open-gap" and {"B", "C"} <= gap_shoved and len(d["data"]["ops"]) >= 4 and d["data"]["regressions"] == [] and d["data"]["drc_total_after"] == d["data"]["drc_total_before"], d)

# 7. Batch --all routes multiple open nets cleanly
b_all = os.path.join(work, "shove_all.kicad_pcb")
b_all_out = os.path.join(work, "shove_all_out.kicad_pcb")
write_board(b_all, ["A", "B"], [
    pad_fp("A1", 4, 8, "A"),
    pad_fp("A2", 26, 8, "A"),
    pad_fp("B1", 4, 14, "B"),
    pad_fp("B2", 26, 14, "B"),
])
d = run("shove", b_all, "--all", "--layers", "F.Cu", "--work", os.path.join(work, "w_all"), "-o", b_all_out)
d_after = run("bottleneck", b_all_out, "--layers", "F.Cu")
want("shove --all connects all open nets with 0 DRC regressions", d["outcome"] == "done" and len(d["data"]["routed"]) == 2 and all(r["connected"] for r in d["data"]["routed"]) and d["data"]["regressions"] == [] and d["data"]["drc_total_after"] == d["data"]["drc_total_before"] - 2 and d_after["data"]["open_nets"] == 0, (d, d_after))

# 8. Locked protection, critical-net refusal, --ops-out replay, --dry-run, and usage refusals
d_lk = run("shove", b_r1, "--drag-track", "u-k", "--to", "15,4.5", "--dry-run")
want("shove drag locked track refused without --unlock", d_lk["outcome"] == "refused" and d_lk["error"]["code"] == "edit-locked", d_lk)
d_ulk = run("shove", b_r1, "--drag-track", "u-k", "--to", "15,4.5", "--unlock", "--dry-run")
want("shove drag locked track succeeds with --unlock --dry-run", d_ulk["outcome"] == "done" and len(d_ulk["data"]["ops"]) >= 2 and d_ulk["data"]["written"] is None, d_ulk)

proj_dir = os.path.join(work, "crit_proj")
os.makedirs(proj_dir, exist_ok=True)
shutil.copy(b_r1, os.path.join(proj_dir, "b.kicad_pcb"))
shutil.copy(os.path.splitext(b_r1)[0] + ".kicad_pro", os.path.join(proj_dir, "b.kicad_pro"))
open(os.path.join(proj_dir, "pcb.toml"), "w").write(
    'schema = 1\n[project]\nname = "c"\nversion = "0.1.0"\nboard = "b.kicad_pcb"\nlayers = 2\nfab = "jlcpcb-2layer-1.6mm"\npcb = "0.19"\n\n[nets.K]\nclass = "critical"\n[nets.A]\nclass = "critical"\n'
)
d_crit1 = run("shove", os.path.join(proj_dir, "b.kicad_pcb"), "--net", "A", "--project", proj_dir, "--dry-run")
d_crit2 = run("shove", os.path.join(proj_dir, "b.kicad_pcb"), "--drag-track", "u-k", "--to", "15,4.5", "--unlock", "--project", proj_dir, "--dry-run")
want("shove refuses critical net in --net", d_crit1["outcome"] == "refused" and d_crit1["error"]["code"] == "critical-net", d_crit1)
want("shove refuses critical net drag even with --unlock", d_crit2["outcome"] == "refused" and d_crit2["error"]["code"] == "critical-net", d_crit2)

# --ops-out writes valid pcb edit ops that replay identically via pcb edit
ops_file = os.path.join(work, "shove_ops.json")
b_replay = os.path.join(work, "shove_replay.kicad_pcb")
d_ops = run("shove", b_r1, "--net", "A", "--waypoints", "4,10,F.Cu;26,10,F.Cu", "--layers", "F.Cu", "--ops-out", ops_file)
d_ed = run("edit", b_r1, "--ops", ops_file, "--work", os.path.join(work, "w_replay"), "-o", b_replay)
want("shove --ops-out replays cleanly via pcb edit", d_ops["outcome"] == "done" and d_ed["outcome"] == "done" and d_ed["data"]["regressions"] == [] and "unconnected_items A: 1 -> 0" in d_ed["data"]["fixed"], (d_ops, d_ed))

# Usage and numeric validation refusals
d_u1 = run("shove", b_r1)
d_u2 = run("shove", b_r1, "--net", "A", "--all")
d_u3 = run("shove", b_r1, "--drag-track", "u-b")
d_u4 = run("shove", b_r1, "--net", "NO_SUCH_NET", "--dry-run")
d_u5 = run("shove", b_r1, "--net", "A", "--layers", "In99.Cu", "--dry-run")
d_u6 = run("shove", b_r1, "--drag-track", "u-b", "--to", "NaN,10", "--dry-run")
d_u7 = run("shove", b_r1, "--net", "A", "--clearance", "-1", "--dry-run")
d_u8 = run("bottleneck", b_r1, "--width", "0")
d_u9 = run("shove", b_r1, "--net", "A", "--via", "0.2", "--drill", "0.5", "--dry-run")
want("shove usage and numeric refusals", all(x["outcome"] == "refused" for x in (d_u1, d_u2, d_u3, d_u4, d_u5, d_u6, d_u7, d_u8, d_u9)) and d_u4["error"]["code"] == "unknown-net" and d_u5["error"]["code"] == "bad-layer" and all(x["error"]["code"] == "usage" for x in (d_u6, d_u7, d_u8, d_u9)), (d_u6, d_u7, d_u8, d_u9))

# Blocked route returns rejected + shove-blocked warning AND populates blockers/blocked_at
d_blk = run("shove", b_sat, "--net", "A", "--layers", "F.Cu", "--dry-run")
want("shove blocked route warns shove-blocked and names blockers", d_blk["outcome"] == "rejected" and "shove-blocked" in codes(d_blk) and d_blk["data"]["blocked"] == ["A"] and d_blk["data"]["routed"][0]["blocked_at"] is not None and len(d_blk["data"]["routed"][0]["blockers"]) >= 1, d_blk)

# 9. Review 34 regressions: multi-line .kicad_dru, reversed --waypoints, critical cascade protection,
# --all skipping critical nets, --drag-via in-pad/locked refusals, coordinate track selector, bottleneck --project.
b_dru = os.path.join(work, "dru_test.kicad_pcb")
write_board(b_dru, ["A"], [pad_fp("A1", 4, 10, "A"), pad_fp("A2", 26, 10, "A")])
open(os.path.splitext(b_dru)[0] + ".kicad_dru", "w").write(
    '(version 1)\n# hole_to_hole (min 9.9mm)\n(rule "bga_hole_to_hole"\n  (constraint clearance (min 0.9mm)))\n(rule "fab_h2h"\n  (constraint hole_to_hole\n    (min 0.65mm)))\n'
)
d_dru = run("bottleneck", b_dru, "--net", "A", "--layers", "F.Cu")
want("bottleneck reads multi-line .kicad_dru hole_to_hole", d_dru["outcome"] == "done" and abs(d_dru["data"]["rules"]["hole_to_hole_mm"] - 0.65) < 1e-6, d_dru)

# Reversed --waypoints order connects in 1 segment without tripling back
d_rev = run("shove", b_r1, "--net", "A", "--waypoints", "26,10,F.Cu;4,10,F.Cu", "--layers", "F.Cu", "--dry-run")
want("shove reversed waypoints connect cleanly in 1 segment", d_rev["outcome"] == "done" and d_rev["data"]["routed"][0]["connected"] and d_rev["data"]["routed"][0]["segments_added"] == 1, d_rev)

# Critical neighbor protected during cascade even with --unlock, and bottleneck --project reports blocked_locked
crit_shove = os.path.join(work, "crit_shove")
os.makedirs(crit_shove, exist_ok=True)
shutil.copy(b_shove, os.path.join(crit_shove, "b.kicad_pcb"))
shutil.copy(os.path.splitext(b_shove)[0] + ".kicad_pro", os.path.join(crit_shove, "b.kicad_pro"))
open(os.path.join(crit_shove, "pcb.toml"), "w").write(
    'schema = 1\n[project]\nname = "cs"\nversion = "0.1.0"\nboard = "b.kicad_pcb"\nlayers = 2\nfab = "jlcpcb-2layer-1.6mm"\npcb = "0.19"\n\n[nets.B]\nclass = "critical"\n'
)
d_bn_crit = run("bottleneck", os.path.join(crit_shove, "b.kicad_pcb"), "--net", "A", "--layers", "F.Cu", "--project", crit_shove, "--unlock")
d_sh_crit = run("shove", os.path.join(crit_shove, "b.kicad_pcb"), "--net", "A", "--layers", "F.Cu", "--project", crit_shove, "--unlock", "--dry-run")
want("critical neighbor stays blocked_locked and unshoveable even with --unlock", d_bn_crit["data"]["nets"][0]["verdict"] == "blocked_locked" and d_sh_crit["outcome"] == "rejected" and "shove-blocked" in codes(d_sh_crit), (d_bn_crit, d_sh_crit))

# --all skips critical open nets
d_all_crit = run("shove", os.path.join(proj_dir, "b.kicad_pcb"), "--all", "--layers", "F.Cu", "--project", proj_dir, "--dry-run")
want("shove --all skips critical open nets", d_all_crit["outcome"] == "done" and all(r["net"] != "A" for r in d_all_crit["data"]["routed"]), d_all_crit)

# --drag-via in-pad refusal and --drag-track coordinate selector
b_vip = os.path.join(work, "vip.kicad_pcb")
write_board(b_vip, ["A"], [pad_fp("A1", 10, 10, "A"), via("A", 10, 10, 0.5, 0.25, uuid="u-vip")])
d_vip = run("shove", b_vip, "--drag-via", "u-vip", "--to", "12,10", "--dry-run")
want("shove drag-via refuses via-in-pad", d_vip["outcome"] == "refused" and d_vip["error"]["code"] == "refused", d_vip)
d_trk_xy = run("shove", b_dom, "--drag-track", "B,F.Cu,6,9,24,9", "--to", "15,9.65", "--layers", "F.Cu", "--dry-run")
want("shove drag-track accepts coordinate selector", d_trk_xy["outcome"] == "done" and len(d_trk_xy["data"]["ops"]) >= 6, d_trk_xy)

# 10. 0.16.1 Pass 3 PathFinder negotiated congestion + determinism (clean non-shorted fixture)
# Locked horizontal fences KF1/KF2 (F.Cu) and KB1/KB2 (B.Cu) box in corridor y = 5..15 extending
# close enough to the board edges that no route can detour outside. Inside the corridor, unlocked
# vertical bundles B, D, F (F.Cu) and C, E, G (B.Cu) sit at x = 14.5, 15.3, 16.1 (0.80 mm pitch,
# keeping 0.40 mm clearance from the fences and 0 baseline shorts). No 0.60 mm via fits between the
# tracks on either layer, so Pass 1 and Pass 2 cannot clear the double-sided crossing; PathFinder
# negotiates and routes A cleanly across F.Cu/B.Cu with 0 DRC regressions and identical ops on replay.
b_pf = os.path.join(work, "pf_knot.kicad_pcb")
b_pf_out = os.path.join(work, "pf_knot_out.kicad_pcb")
write_board(b_pf, ["A", "B", "C", "D", "E", "F", "G", "KF1", "KF2", "KB1", "KB2"], [
    pad_fp("A1", 4, 10, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("A2", 28, 10, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("B1", 14.5, 5.85, "B", "F.Cu", w=0.4, h=0.5),
    pad_fp("B2", 14.5, 14.15, "B", "F.Cu", w=0.4, h=0.5),
    pad_fp("D1", 15.3, 5.85, "D", "F.Cu", w=0.4, h=0.5),
    pad_fp("D2", 15.3, 14.15, "D", "F.Cu", w=0.4, h=0.5),
    pad_fp("F1", 16.1, 5.85, "F", "F.Cu", w=0.4, h=0.5),
    pad_fp("F2", 16.1, 14.15, "F", "F.Cu", w=0.4, h=0.5),
    pad_fp("C1", 14.5, 5.85, "C", "B.Cu", w=0.4, h=0.5),
    pad_fp("C2", 14.5, 14.15, "C", "B.Cu", w=0.4, h=0.5),
    pad_fp("E1", 15.3, 5.85, "E", "B.Cu", w=0.4, h=0.5),
    pad_fp("E2", 15.3, 14.15, "E", "B.Cu", w=0.4, h=0.5),
    pad_fp("G1", 16.1, 5.85, "G", "B.Cu", w=0.4, h=0.5),
    pad_fp("G2", 16.1, 14.15, "G", "B.Cu", w=0.4, h=0.5),
    pad_fp("KF1a", 0.8, 5.0, "KF1", "F.Cu", w=0.6, h=0.6),
    pad_fp("KF1b", 31.2, 5.0, "KF1", "F.Cu", w=0.6, h=0.6),
    pad_fp("KF2a", 0.8, 15.0, "KF2", "F.Cu", w=0.6, h=0.6),
    pad_fp("KF2b", 31.2, 15.0, "KF2", "F.Cu", w=0.6, h=0.6),
    pad_fp("KB1a", 0.8, 5.0, "KB1", "B.Cu", w=0.6, h=0.6),
    pad_fp("KB1b", 31.2, 5.0, "KB1", "B.Cu", w=0.6, h=0.6),
    pad_fp("KB2a", 0.8, 15.0, "KB2", "B.Cu", w=0.6, h=0.6),
    pad_fp("KB2b", 31.2, 15.0, "KB2", "B.Cu", w=0.6, h=0.6),
    seg("KF1", "F.Cu", 0.8, 5.0, 31.2, 5.0, 0.3, locked=True, uuid="u-pfk1"),
    seg("KF2", "F.Cu", 0.8, 15.0, 31.2, 15.0, 0.3, locked=True, uuid="u-pfk2"),
    seg("KB1", "B.Cu", 0.8, 5.0, 31.2, 5.0, 0.3, locked=True, uuid="u-pfk3"),
    seg("KB2", "B.Cu", 0.8, 15.0, 31.2, 15.0, 0.3, locked=True, uuid="u-pfk4"),
    seg("B", "F.Cu", 14.5, 5.85, 14.5, 14.15, 0.2, uuid="u-pfb"),
    seg("D", "F.Cu", 15.3, 5.85, 15.3, 14.15, 0.2, uuid="u-pfd"),
    seg("F", "F.Cu", 16.1, 5.85, 16.1, 14.15, 0.2, uuid="u-pff"),
    seg("C", "B.Cu", 14.5, 5.85, 14.5, 14.15, 0.2, uuid="u-pfc"),
    seg("E", "B.Cu", 15.3, 5.85, 15.3, 14.15, 0.2, uuid="u-pfe"),
    seg("G", "B.Cu", 16.1, 5.85, 16.1, 14.15, 0.2, uuid="u-pfg"),
])
d_pf = run("shove", b_pf, "--net", "A", "--layers", "F.Cu,B.Cu", "--max-shoved-nets", "6", "--work", os.path.join(work, "w_pf"), "-o", b_pf_out)
ops_pf1 = os.path.join(work, "pf_ops1.json")
ops_pf2 = os.path.join(work, "pf_ops2.json")
run("shove", b_pf, "--net", "A", "--layers", "F.Cu,B.Cu", "--max-shoved-nets", "6", "--ops-out", ops_pf1)
run("shove", b_pf, "--net", "A", "--layers", "F.Cu,B.Cu", "--max-shoved-nets", "6", "--ops-out", ops_pf2)
want(
    "shove PathFinder resolves walled crossing knot deterministically with 0 DRC regressions",
    d_pf["outcome"] == "done"
    and d_pf["data"]["routed"][0]["connected"]
    and any("PathFinder" in s for s in d_pf["data"]["routed"][0]["done"])
    and any("negotiate" in s["method"] for s in d_pf["data"]["shoved_nets"])
    and d_pf["data"]["regressions"] == []
    and "unconnected_items A: 1 -> 0" in d_pf["data"]["fixed"]
    and open(ops_pf1).read() == open(ops_pf2).read(),
    d_pf,
)

# 11. 0.16.1 review 35 regressions: courtyard .kicad_dru hole_to_hole waiver through KiCad DRC,
# exact 1e-4 mm copper contact in Scene::islands, and empty-layer-anchor safety.
b_cy = os.path.join(work, "courtyard_h2h.kicad_pcb")
b_cy_out = os.path.join(work, "courtyard_h2h_out.kicad_pcb")
u1_fp = (
    '  (footprint "Test:BGA" (layer "F.Cu") (at 16 11)\n'
    '    (property "Reference" "U1" (at 0 0 0) (layer "F.SilkS") (hide yes) (effects (font (size 0.5 0.5) (thickness 0.1))))\n'
    '    (property "Value" "BGA" (at 0 0 0) (layer "F.Fab") (hide yes) (effects (font (size 0.5 0.5) (thickness 0.1))))\n'
    '    (fp_rect (start -4.0 -4.0) (end 4.0 4.0) (stroke (width 0.05) (type solid)) (fill none) (layer "F.CrtYd"))\n'
    '    (pad "1" smd rect (at -3.0 0) (size 0.5 0.5) (layers "F.Cu") (net "A"))\n'
    '    (pad "2" smd rect (at 3.0 0) (size 0.5 0.5) (layers "F.Cu") (net "B"))\n'
    '  )'
)
write_board(b_cy, ["A", "B"], [
    u1_fp,
    pad_fp("A2", 10, 11, "A", "B.Cu", w=0.6, h=0.6),
    pad_fp("B2", 22, 11, "B", "B.Cu", w=0.6, h=0.6),
    via("A", 14.5, 11.0, size=0.4, drill=0.2, uuid="u-cva"),
    via("B", 16.0, 11.0, size=0.4, drill=0.2, locked=True, uuid="u-cvb"),
    seg("A", "F.Cu", 13.0, 11.0, 14.5, 11.0, 0.15, uuid="u-caf"),
    seg("A", "B.Cu", 10.0, 11.0, 14.5, 11.0, 0.15, uuid="u-cab"),
    seg("B", "F.Cu", 16.0, 11.0, 19.0, 11.0, 0.15, locked=True, uuid="u-cbf"),
    seg("B", "B.Cu", 16.0, 11.0, 22.0, 11.0, 0.15, locked=True, uuid="u-cbb"),
])
# Without a courtyard waiver, dragging u-cva to (15.35, 11.0) has 0.25 mm copper clearance (>= 0.21)
# but 0.45 mm hole_to_hole (< 0.50 mm in .kicad_pro), so it is rejected.
d_cy_no = run("shove", b_cy, "--drag-via", "u-cva", "--to", "15.35,11.0", "--dry-run")
# Add a .kicad_dru with both an unrelated conditional HV rule (must NOT become global) and a U1 courtyard waiver.
open(os.path.splitext(b_cy)[0] + ".kicad_dru", "w").write(
    '(version 1)\n'
    '(rule "hv_h2h"\n'
    '  (condition "A.NetClass == \'HV\'")\n'
    '  (constraint hole_to_hole (min 1.5mm)))\n'
    '(rule "u1_h2h"\n'
    '  (condition "A.intersectsCourtyard(\'U1\') && B.intersectsCourtyard(\'U1\')")\n'
    '  (constraint hole_to_hole (min 0.25mm)))\n'
)
d_cy_ok = run("shove", b_cy, "--drag-via", "u-cva", "--to", "15.35,11.0", "--work", os.path.join(work, "w_cy"), "-o", b_cy_out)
want(
    "courtyard .kicad_dru hole_to_hole waiver allows closer via drag and passes KiCad DRC",
    d_cy_no["outcome"] == "rejected"
    and d_cy_ok["outcome"] == "done"
    and d_cy_ok["data"]["regressions"] == []
    and len(d_cy_ok["data"]["ops"]) >= 1,
    (d_cy_no, d_cy_ok),
)

# 0.003 mm copper air gap (< JOIN_MM = 0.005 mm) must still be reported as open by Scene::islands.
b_gap3 = os.path.join(work, "air_gap_3um.kicad_pcb")
write_board(b_gap3, ["A"], [
    pad_fp("A1", 4, 10, "A", "F.Cu", w=0.8, h=0.8),
    pad_fp("A2", 20, 10, "A", "F.Cu", w=0.8, h=0.8),
    seg("A", "F.Cu", 4.0, 10.0, 11.897, 10.0, 0.2, uuid="u-g1"),
    seg("A", "F.Cu", 12.100, 10.0, 20.0, 10.0, 0.2, uuid="u-g2"),
])
d_gap3 = run("bottleneck", b_gap3, "--net", "A", "--layers", "F.Cu")
want(
    "Scene::islands rejects 3 um copper air gap as open",
    d_gap3["outcome"] == "done" and d_gap3["data"]["open_nets"] == 1 and d_gap3["data"]["nets"][0]["status"] == "open",
    d_gap3,
)

# B.Cu-only open net routed with --layers F.Cu must reject cleanly without panicking in Pass 3.
b_nolay = os.path.join(work, "no_layer_anchors.kicad_pcb")
write_board(b_nolay, ["A"], [
    pad_fp("A1", 4, 10, "A", "B.Cu", w=0.8, h=0.8),
    pad_fp("A2", 20, 10, "A", "B.Cu", w=0.8, h=0.8),
])
d_nolay = run("shove", b_nolay, "--net", "A", "--layers", "F.Cu", "--dry-run")
want(
    "shove rejects net with no anchors on --layers cleanly without panic",
    d_nolay["outcome"] == "rejected" and "shove-blocked" in codes(d_nolay),
    d_nolay,
)

print(f"\n{len(fails)} failure(s)" + ("" if not fails else ": " + ", ".join(fails)))
sys.exit(1 if fails else 0)
