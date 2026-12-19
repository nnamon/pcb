"""Cases for pcb 0.17.0: `pcb tidy` (octilinear 0/45/90-degree track straightening, multi-pass
parallel bundle peeling, local octilinear A* detour, NPTH hole_clearance, staircase collapse,
locked/critical/T-junction protection, --ops-out replay, and CLI validation).

Usage: python3 v017_cases.py pcb-binary workdir
"""
import json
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
        print(f"FAIL contract {args[:2]}: {problems}")
        fails.append(f"contract {args[:2]}: {problems}")
    return d or {"outcome": "?", "data": {}, "warnings": []}


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:1200]}"))
    if not ok:
        fails.append(name)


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


def npth_hole(ref, x, y, drill=2.2):
    return (
        f'  (footprint "Test:MountHole" (layer "F.Cu") (at {x} {y})\n'
        f'    (property "Reference" "{ref}" (at 0 0 0) (layer "F.SilkS") (hide yes) (effects (font (size 0.5 0.5) (thickness 0.1))))\n'
        f'    (property "Value" "H" (at 0 0 0) (layer "F.Fab") (hide yes) (effects (font (size 0.5 0.5) (thickness 0.1))))\n'
        f'    (pad "" np_thru_hole circle (at 0 0) (size {drill} {drill}) (drill {drill}) (layers "*.Cu" "*.Mask"))\n'
        f'  )'
    )


def seg(net, layer, x0, y0, x1, y1, w=0.2, locked=False, uuid=None):
    lk = " (locked yes)" if locked else ""
    uu = f' (uuid "{uuid}")' if uuid else ""
    return f'  (segment (start {x0} {y0}) (end {x1} {y1}) (width {w}){lk} (layer "{layer}") (net "{net}"){uu})'


def write_board(path, nets, items, w=32, h=22, min_clr=0.2, min_hole_clr=0.25):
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
    pro_path = os.path.splitext(path)[0] + ".kicad_pro"
    json.dump(
        {
            "board": {
                "design_settings": {
                    "rules": {
                        "min_clearance": min_clr,
                        "min_copper_edge_clearance": 0.3,
                        "min_hole_clearance": min_hole_clr,
                        "min_hole_to_hole": 0.5,
                        "min_track_width": 0.12,
                        "min_via_diameter": 0.5,
                        "min_via_annular_width": 0.1,
                        "min_through_hole_diameter": 0.25,
                    }
                }
            }
        },
        open(pro_path, "w"),
    )


# 1. Parallel off-45 bundle: middle track A is boxed in by outer tracks B and C (0.60 mm pitch)
# and sorts first, forcing >= 2 passes so B and C peel outward on pass 1 and A straightens on pass 2.
b_bun = os.path.join(work, "bundle.kicad_pcb")
b_bun_out = os.path.join(work, "bundle_out.kicad_pcb")
write_board(b_bun, ["A", "B", "C"], [
    pad_fp("B1", 4, 6.6, "B", "F.Cu", w=0.4, h=0.4),
    pad_fp("B2", 26, 12.6, "B", "F.Cu", w=0.4, h=0.4),
    pad_fp("A1", 4, 7.2, "A", "F.Cu", w=0.4, h=0.4),
    pad_fp("A2", 26, 13.2, "A", "F.Cu", w=0.4, h=0.4),
    pad_fp("C1", 4, 7.8, "C", "F.Cu", w=0.4, h=0.4),
    pad_fp("C2", 26, 13.8, "C", "F.Cu", w=0.4, h=0.4),
    seg("B", "F.Cu", 4, 6.6, 26, 12.6, 0.2, uuid="u-bb"),
    seg("A", "F.Cu", 4, 7.2, 26, 13.2, 0.2, uuid="u-ba"),
    seg("C", "F.Cu", 4, 7.8, 26, 13.8, 0.2, uuid="u-bc"),
])
d_bun = run("tidy", b_bun, "--layers", "F.Cu", "--work", os.path.join(work, "w_bun"), "-o", b_bun_out)
ops1 = os.path.join(work, "bun_ops1.json")
ops2 = os.path.join(work, "bun_ops2.json")
run("tidy", b_bun, "--layers", "F.Cu", "--ops-out", ops1)
run("tidy", b_bun, "--layers", "F.Cu", "--ops-out", ops2)
b_bun_rep = os.path.join(work, "bundle_replay.kicad_pcb")
d_rep = run("edit", b_bun, "--ops", ops1, "--work", os.path.join(work, "w_bun_rep"), "-o", b_bun_rep)
want(
    "tidy peels parallel off-45 bundle in >= 2 passes deterministically with 0 DRC regressions and clean edit replay",
    d_bun["outcome"] == "done"
    and d_bun["data"]["before_off_45_segments"] == 3
    and d_bun["data"]["after_off_45_segments"] == 0
    and d_bun["data"]["passes"] >= 2
    and d_bun["data"]["regressions"] == []
    and open(ops1).read() == open(ops2).read()
    and d_rep["outcome"] == "done"
    and d_rep["data"]["regressions"] == [],
    (d_bun, d_rep),
)

# 2. Non-shorted obstacles blocking all 2- and 3-segment doglegs -> octilinear A* detour; --no-reroute skips.
# Diagonal A runs (4, 6) -> (24, 14): y_diag(10) = 8.4, y_diag(18) = 11.6. Locked vertical bars K1..K4
# leave A >= 1.4 mm clear at baseline while intersecting every 2- and 3-segment monotonic dogleg.
b_ast = os.path.join(work, "astar.kicad_pcb")
b_ast_out = os.path.join(work, "astar_out.kicad_pcb")
write_board(b_ast, ["A", "K1", "K2", "K3", "K4"], [
    pad_fp("A1", 4, 6, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("A2", 24, 14, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("K1a", 10, 10.0, "K1", "F.Cu", w=0.5, h=0.5),
    pad_fp("K1b", 10, 14.2, "K1", "F.Cu", w=0.5, h=0.5),
    pad_fp("K2a", 18, 5.8, "K2", "F.Cu", w=0.5, h=0.5),
    pad_fp("K2b", 18, 10.0, "K2", "F.Cu", w=0.5, h=0.5),
    pad_fp("K3a", 10, 5.8, "K3", "F.Cu", w=0.5, h=0.5),
    pad_fp("K3b", 10, 6.8, "K3", "F.Cu", w=0.5, h=0.5),
    pad_fp("K4a", 18, 13.2, "K4", "F.Cu", w=0.5, h=0.5),
    pad_fp("K4b", 18, 14.2, "K4", "F.Cu", w=0.5, h=0.5),
    seg("K1", "F.Cu", 10, 10.0, 10, 14.2, 0.3, locked=True, uuid="u-ak1"),
    seg("K2", "F.Cu", 18, 5.8, 18, 10.0, 0.3, locked=True, uuid="u-ak2"),
    seg("K3", "F.Cu", 10, 5.8, 10, 6.8, 0.3, locked=True, uuid="u-ak3"),
    seg("K4", "F.Cu", 18, 13.2, 18, 14.2, 0.3, locked=True, uuid="u-ak4"),
    seg("A", "F.Cu", 4, 6, 24, 14, 0.2, uuid="u-aa"),
])
d_no_rr = run("tidy", b_ast, "--layers", "F.Cu", "--no-reroute", "--dry-run")
d_ast = run("tidy", b_ast, "--layers", "F.Cu", "--work", os.path.join(work, "w_ast"), "-o", b_ast_out)
want(
    "tidy uses octilinear A* when doglegs are blocked (and --no-reroute skips)",
    d_no_rr["outcome"] == "done"
    and d_no_rr["data"]["after_off_45_segments"] == 1
    and d_ast["outcome"] == "done"
    and d_ast["data"]["after_off_45_segments"] == 0
    and "astar" in d_ast["data"]["nets"][0]["methods"]
    and d_ast["data"]["regressions"] == [],
    (d_no_rr, d_ast),
)

# 3. NPTH mounting hole honours min_hole_clearance (0.40 mm > 0.20 mm copper clearance) through KiCad DRC.
# Analytic dogleg 1 (lower: y = 14.5) passes 16.35 - 14.5 - 1.5 - 0.1 = 0.250 mm from H1 (strictly inside
# (0.202, 0.400)), so without min_hole_clearance tidy would pick it and fail KiCad DRC hole_clearance.
b_hole = os.path.join(work, "npth_hole.kicad_pcb")
b_hole_out = os.path.join(work, "npth_hole_out.kicad_pcb")
write_board(b_hole, ["A"], [
    pad_fp("A1", 4, 10.5, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("A2", 26, 14.5, "A", "F.Cu", w=0.6, h=0.6),
    npth_hole("H1", 15, 16.35, drill=3.0),
    seg("A", "F.Cu", 4, 10.5, 26, 14.5, 0.2, uuid="u-ha"),
], min_clr=0.2, min_hole_clr=0.40)
d_hole = run("tidy", b_hole, "--layers", "F.Cu", "--work", os.path.join(work, "w_hole"), "-o", b_hole_out)
want(
    "tidy honours NPTH min_hole_clearance (0.25 mm < 0.40 mm rejected) with 0 KiCad DRC regressions",
    d_hole["outcome"] == "done"
    and d_hole["data"]["after_off_45_segments"] == 0
    and d_hole["data"]["regressions"] == [],
    d_hole,
)

# Also verify pcb shove honours NPTH min_hole_clearance when routing past a mounting hole.
b_sh_hole = os.path.join(work, "shove_npth_hole.kicad_pcb")
b_sh_hole_out = os.path.join(work, "shove_npth_hole_out.kicad_pcb")
write_board(b_sh_hole, ["A"], [
    pad_fp("A1", 4, 10.5, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("A2", 26, 10.5, "A", "F.Cu", w=0.6, h=0.6),
    npth_hole("H1", 15, 12.35, drill=3.0),
], min_clr=0.2, min_hole_clr=0.40)
d_sh_hole = run("shove", b_sh_hole, "--net", "A", "--layers", "F.Cu", "--work", os.path.join(work, "w_sh_hole"), "-o", b_sh_hole_out)
want(
    "shove routes clear of NPTH min_hole_clearance with 0 KiCad DRC regressions",
    d_sh_hole["outcome"] == "done"
    and d_sh_hole["data"]["routed"][0]["connected"]
    and d_sh_hole["data"]["regressions"] == [],
    d_sh_hole,
)

# 4. Staircase simplification (>= 4 octilinear segments collapsed into 2-segment dogleg).
b_st = os.path.join(work, "staircase.kicad_pcb")
b_st_out = os.path.join(work, "staircase_out.kicad_pcb")
write_board(b_st, ["A"], [
    pad_fp("A1", 4, 8, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("A2", 16, 11, "A", "F.Cu", w=0.6, h=0.6),
    seg("A", "F.Cu", 4, 8, 7, 8, 0.2, uuid="u-s1"),
    seg("A", "F.Cu", 7, 8, 8, 9, 0.2, uuid="u-s2"),
    seg("A", "F.Cu", 8, 9, 11, 9, 0.2, uuid="u-s3"),
    seg("A", "F.Cu", 11, 9, 12, 10, 0.2, uuid="u-s4"),
    seg("A", "F.Cu", 12, 10, 15, 10, 0.2, uuid="u-s5"),
    seg("A", "F.Cu", 15, 10, 16, 11, 0.2, uuid="u-s6"),
])
d_st = run("tidy", b_st, "--layers", "F.Cu", "--work", os.path.join(work, "w_st"), "-o", b_st_out)
want(
    "tidy collapses multi-step octilinear staircase into minimal 45-degree dogleg",
    d_st["outcome"] == "done"
    and d_st["data"]["chains_tidied"] == 1
    and "simplify" in d_st["data"]["nets"][0]["methods"]
    and d_st["data"]["regressions"] == [],
    d_st,
)

# 5. Locked, critical, T-junction, and dangling stub protection + --unlock preserves lock.
proj_dir = os.path.join(work, "prot_proj")
os.makedirs(proj_dir, exist_ok=True)
b_prot = os.path.join(proj_dir, "b.kicad_pcb")
write_board(b_prot, ["A", "B", "C", "D"], [
    pad_fp("A1", 4, 8, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("A2", 24, 12, "A", "F.Cu", w=0.6, h=0.6),
    pad_fp("B1", 4, 16, "B", "F.Cu", w=0.6, h=0.6),
    pad_fp("B2", 24, 20, "B", "F.Cu", w=0.6, h=0.6),
    pad_fp("C1", 4, 3, "C", "F.Cu", w=0.6, h=0.6),
    pad_fp("C2", 24, 6, "C", "F.Cu", w=0.6, h=0.6),
    pad_fp("C3", 14, 1.5, "C", "F.Cu", w=0.6, h=0.6),
    pad_fp("D1", 28, 3, "D", "F.Cu", w=0.6, h=0.6),
    seg("A", "F.Cu", 4, 8, 24, 12, 0.2, locked=True, uuid="u-pl"),
    seg("B", "F.Cu", 4, 16, 24, 20, 0.2, uuid="u-pc"),
    seg("C", "F.Cu", 4, 3, 24, 6, 0.2, uuid="u-pt"),
    seg("C", "F.Cu", 14, 4.5, 14, 1.5, 0.2, uuid="u-pb"),
    seg("D", "F.Cu", 28, 3, 30.5, 4.2, 0.2, uuid="u-pd"),  # loose dangling end at (30.5, 4.2)
])
open(os.path.join(proj_dir, "pcb.toml"), "w").write(
    'schema = 1\n[project]\nname = "tp"\nversion = "0.1.0"\nboard = "b.kicad_pcb"\nlayers = 2\nfab = "jlcpcb-2layer-1.6mm"\npcb = "0.19"\n\n[nets.B]\nclass = "critical"\n'
)
d_p1 = run("tidy", b_prot, "--project", proj_dir, "--dry-run")
d_p2 = run("tidy", b_prot, "--project", proj_dir, "--unlock", "--dry-run")
d_p3 = run("tidy", b_prot, "--project", proj_dir, "--net", "B", "--dry-run")
want(
    "tidy protects locked, critical, T-tapped, and dangling tracks; --unlock preserves lock on A",
    d_p1["outcome"] == "done"
    and d_p1["data"]["ops"] == []
    and d_p1["data"]["locked_or_critical_skipped"] == 2
    and d_p2["outcome"] == "done"
    and any(op["op"] == "add_track" and op["net"] == "A" and op["locked"] is True for op in d_p2["data"]["ops"])
    and all(op.get("net") != "B" for op in d_p2["data"]["ops"])
    and d_p3["outcome"] == "refused"
    and d_p3["error"]["code"] == "critical-net",
    (d_p1, d_p2, d_p3),
)

# 6. CLI numeric, flag-combination and selector refusals.
d_u1 = run("tidy", b_bun, "--min-length", "-1", "--dry-run")
d_u2 = run("tidy", b_bun, "--angle-tol", "0", "--dry-run")
d_u3 = run("tidy", b_bun, "--angle-tol", "25", "--dry-run")
d_u4 = run("tidy", b_bun, "--clearance", "-0.1", "--dry-run")
d_u5 = run("tidy", b_bun, "--net", "NO_SUCH_NET", "--dry-run")
d_u6 = run("tidy", b_bun, "--layers", "In99.Cu", "--dry-run")
d_u7 = run("tidy", b_bun, "--dry-run", "--ops-out", os.path.join(work, "nope.json"))
d_u8 = run("tidy", b_bun, "--dry-run", "-o", os.path.join(work, "nope.kicad_pcb"))
d_u9 = run("tidy", b_bun, "-o", os.path.join(work, "no_such_dir", "nope.kicad_pcb"))
want(
    "tidy refuses invalid numeric flags, flag combinations, output paths, unknown nets and unknown layers",
    all(x["outcome"] == "refused" for x in (d_u1, d_u2, d_u3, d_u4, d_u5, d_u6, d_u7, d_u8, d_u9))
    and all(x["error"]["code"] == "usage" for x in (d_u1, d_u2, d_u3, d_u4, d_u7, d_u8, d_u9))
    and d_u5["error"]["code"] == "unknown-net"
    and d_u6["error"]["code"] == "bad-layer",
    (d_u1, d_u2, d_u3, d_u4, d_u5, d_u6, d_u7, d_u8, d_u9),
)

print(f"\n{len(fails)} failure(s)" + ("" if not fails else ": " + ", ".join(fails)))
sys.exit(1 if fails else 0)
