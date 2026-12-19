"""Cases for pcb 0.19.0: Backplane domain-expert ports:
1. `pcb place-audit`: pin-centred audit, reversed decoupler, GND via sites, crystal symmetry,
   blocked fronts, RF chain/shunt, dual-order pre-routing witness, weighted group search.
2. `pcb corridor` & `pcb shove --min-width` & oval/slotted drill clearance.
3. `pcb fab`: tiered limits, published JLCPCB stackups + closed-form impedance widths,
   `--write-stackup`, and managed `--write-dru` preserving user rules and flagging conflicts.
4. `pcb sch`: `pins`, offline `check`, and `build` -> KiCad 10 `.kicad_sch` verified by real `kicad-cli sch erc`.
5. `pcb sim`: `measure` on waveforms, `run --netlist-only`, convergence retry ladder & Tian `loopgain`
   verified via a deterministic mock `PCB_NGSPICE` script.
6. `pcb review-packet`: Gate 1/2 evidence packet on `examples/usb-buck` + `--record` citation enforcement.

Usage: python3 v019_cases.py pcb-binary workdir
"""
import json
import math
import os
import shutil
import stat
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
repo = os.path.abspath(os.path.join(here, "..", ".."))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402

pcb, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
fails = []


def run(*args, env=None):
    r = subprocess.run([pcb, "--json", *[str(a) for a in args]], capture_output=True, text=True, env=env)
    d, problems = check(r.stdout, r.returncode)
    if problems:
        print(f"FAIL contract {args[:2]}: {problems}")
        fails.append(f"contract {args[:2]}: {problems}")
    return d or {"outcome": "?", "data": {}, "warnings": []}


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:1200]}"))
    if not ok:
        fails.append(name)


def write_pro(board_path, min_clr=0.15, min_track=0.15):
    pro = os.path.splitext(board_path)[0] + ".kicad_pro"
    data = {
        "board": {
            "design_settings": {
                "rules": {
                    "min_clearance": min_clr,
                    "min_track_width": min_track,
                    "min_via_diameter": 0.6,
                    "min_via_annular_width": 0.13,
                    "min_copper_edge_clearance": 0.3,
                    "min_hole_to_hole": 0.5,
                    "min_hole_clearance": 0.2,
                }
            }
        }
    }
    with open(pro, "w") as f:
        json.dump(data, f)


# --- 1. pcb place-audit: reversed cap, blocked front, crystal symmetry, RF chain, route witness, group search
b_pa = os.path.join(work, "pa.kicad_pcb")
with open(b_pa, "w") as f:
    f.write(
        """(kicad_pcb (version 20260206) (generator "pcb-test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (44 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "") (net 1 "VDD") (net 2 "GND") (net 3 "SIG1") (net 4 "XIN") (net 5 "XOUT") (net 6 "RF_PIN") (net 7 "RF_MID") (net 8 "RF_PORT") (net 9 "OTHER")
  (gr_rect (start 0 0) (end 45 35) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
  (footprint "Test:IC" (layer "F.Cu") (at 20 15 0)
    (property "Reference" "U1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "MCU" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -2.5 -2.5) (end 2.5 2.5) (layer "F.CrtYd"))
    (pad "1" smd rect (at -2.2 -1 0) (size 0.5 0.3) (layers "F.Cu") (net "VDD"))
    (pad "2" smd rect (at -2.2 0 0) (size 0.5 0.3) (layers "F.Cu") (net "SIG1"))
    (pad "3" smd rect (at -2.2 1 0) (size 0.5 0.3) (layers "F.Cu") (net "GND"))
    (pad "4" smd rect (at 2.2 -1 0) (size 0.5 0.3) (layers "F.Cu") (net "XIN"))
    (pad "5" smd rect (at 2.2 0 0) (size 0.5 0.3) (layers "F.Cu") (net "XOUT"))
    (pad "6" smd rect (at 2.2 1 0) (size 0.5 0.3) (layers "F.Cu") (net "RF_PIN"))
  )
  (footprint "Test:C0603" (layer "F.Cu") (at 14.5 14 180)
    (property "Reference" "C1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "100nF" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -1.2 -0.6) (end 1.2 0.6) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.75 0 180) (size 0.7 0.7) (layers "F.Cu") (net "GND"))
    (pad "2" smd rect (at 0.75 0 180) (size 0.7 0.7) (layers "F.Cu") (net "VDD"))
  )
  (footprint "Test:C0603" (layer "F.Cu") (at 16.5 15 0)
    (property "Reference" "C2" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "10nF" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -1.2 -0.6) (end 1.2 0.6) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.75 0 0) (size 0.7 0.7) (layers "F.Cu") (net "OTHER"))
    (pad "2" smd rect (at 0.75 0 0) (size 0.7 0.7) (layers "F.Cu") (net "GND"))
  )
  (footprint "Test:XTAL" (layer "F.Cu") (at 26 14.5 0)
    (property "Reference" "Y1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "16MHz" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -1.5 -1.5) (end 1.5 1.5) (layer "F.CrtYd"))
    (pad "1" smd rect (at 0 -0.5 0) (size 0.5 0.5) (layers "F.Cu") (net "XIN"))
    (pad "2" smd rect (at 0 0.5 0) (size 0.5 0.5) (layers "F.Cu") (net "XOUT"))
  )
  (footprint "Test:L0402" (layer "F.Cu") (at 25 16 0)
    (property "Reference" "L1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "3.9nH" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -0.9 -0.5) (end 0.9 0.5) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.5 0 0) (size 0.5 0.5) (layers "F.Cu") (net "RF_PIN"))
    (pad "2" smd rect (at 0.5 0 0) (size 0.5 0.5) (layers "F.Cu") (net "RF_MID"))
  )
  (footprint "Test:L0402" (layer "F.Cu") (at 30 16 0)
    (property "Reference" "L2" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "2.7nH" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -0.9 -0.5) (end 0.9 0.5) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.5 0 0) (size 0.5 0.5) (layers "F.Cu") (net "RF_MID"))
    (pad "2" smd rect (at 0.5 0 0) (size 0.5 0.5) (layers "F.Cu") (net "RF_PORT"))
  )
  (footprint "Test:C0402" (layer "F.Cu") (at 27.5 18.5 90)
    (property "Reference" "C3" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "1pF" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -0.9 -0.5) (end 0.9 0.5) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.5 0 90) (size 0.5 0.5) (layers "F.Cu") (net "RF_MID"))
    (pad "2" smd rect (at 0.5 0 90) (size 0.5 0.5) (layers "F.Cu") (net "GND"))
  )
)
"""
    )
write_pro(b_pa)

r = run(
    "place-audit", b_pa, "--ic", "U1", "--route-check",
    "--chain", "U1.6,L1,L2,RF_PORT", "--rf-track", "0.35",
    "--group", "C1:1", "--radius", "3.0", "--step", "0.25",
)
want("place-audit: done", r["outcome"] == "done", r)
s = r["data"]["summary"]
want("place-audit: flags reversed decoupler C1", s["wrong_orientation"] == 1, s)
want("place-audit: flags blocked front SIG1", s["blocked_fronts"] >= 1, s)
want("place-audit: flags off-path RF shunt C3", s["off_path_shunts"] == 1, s)
want("place-audit: emits place-orientation and fanout-blocked warnings", {"place-orientation", "fanout-blocked"}.issubset({w["code"] for w in r["warnings"]}), r["warnings"])
gs = r["data"]["ics"][0].get("group_search", {})
want("place-audit: group_search proposes placement TOML for C1", bool(gs.get("candidates")) and "[[place]]" in gs["candidates"][0]["toml"], gs)

# --- 2. pcb corridor & pcb shove --min-width & oval slot
b_cor = os.path.join(work, "cor.kicad_pcb")
with open(b_cor, "w") as f:
    f.write(
        """(kicad_pcb (version 20260206) (generator "pcb-test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (44 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "") (net 1 "GND") (net 2 "VCC") (net 3 "DP") (net 4 "DM") (net 5 "WIDE")
  (gr_rect (start 0 0) (end 40 30) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
  (segment (start 5 10) (end 35 10) (width 0.2) (layer "F.Cu") (net "GND"))
  (segment (start 5 11.2) (end 35 11.2) (width 0.2) (layer "F.Cu") (net "VCC"))
  (footprint "Test:Slot" (layer "F.Cu") (at 20 20 0)
    (property "Reference" "H1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "SLOT" (at 0 0 0) (layer "F.Fab") (hide yes))
    (pad "" np_thru_hole oval (at 0 0 0) (size 3.0 1.0) (drill oval 3.0 1.0) (layers "*.Cu" "*.Mask"))
  )
  (footprint "Test:Fine" (layer "F.Cu") (at 8 5 0)
    (property "Reference" "P1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "P" (at 0 0 0) (layer "F.Fab") (hide yes))
    (pad "1" smd rect (at 0 0 0) (size 0.3 0.3) (layers "F.Cu") (net "WIDE"))
    (pad "2" smd rect (at 0 -0.65 0) (size 0.3 0.3) (layers "F.Cu") (net "GND"))
    (pad "3" smd rect (at 0 0.65 0) (size 0.3 0.3) (layers "F.Cu") (net "VCC"))
  )
  (footprint "Test:Fine" (layer "F.Cu") (at 18 5 0)
    (property "Reference" "P2" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "P" (at 0 0 0) (layer "F.Fab") (hide yes))
    (pad "1" smd rect (at 0 0 0) (size 0.3 0.3) (layers "F.Cu") (net "WIDE"))
  )
)
"""
    )
write_pro(b_cor)

rc1 = run("corridor", b_cor, "--from", "20,9.8", "--to", "20,11.4", "--layer", "F.Cu", "--nets", "DP,DM", "--width", "0.2", "--gap", "0.15", "--clearance", "0.15")
want("corridor: 0.85 mm diff-pair fits in 1.0 mm gap", rc1["outcome"] == "done" and rc1["data"]["fits"] is True and abs(rc1["data"]["available_mm"] - 1.0) < 0.03, rc1)
rc2 = run("corridor", b_cor, "--from", "20,9.8", "--to", "20,11.4", "--layer", "F.Cu", "--nets", "DP,DM", "--width", "0.35", "--gap", "0.2", "--clearance", "0.15")
want("corridor: 1.20 mm diff-pair reports deficit ~0.20 mm", rc2["outcome"] == "done" and rc2["data"]["fits"] is False and abs(rc2["data"]["deficit_mm"] - 0.2) < 0.03, rc2)

# Shove neck-down: nominal 0.55 mm track between pads at 0.65 mm pitch is blocked, --min-width 0.15 connects it
rs = run("shove", b_cor, "--net", "WIDE", "--layers", "F.Cu", "--width", "0.55", "--min-width", "0.15", "--dry-run")
want("shove: --min-width neck-down closes tight pad exit", rs["outcome"] == "done" and rs["data"]["routed"][0]["connected"] is True, rs)

# Corridor across oval NPTH slot H1 (3.0 x 1.0 mm centered at 20,20): vertical cut at x=21.0 (off center, inside oval) must see the slot
rc_slot = run("corridor", b_cor, "--from", "21,18.5", "--to", "21,21.5", "--layer", "F.Cu", "--nets", "DP", "--width", "0.2", "--clearance", "0.15")
want("corridor: detects oval NPTH slot off-centre along major axis",
     rc_slot["outcome"] == "done" and rc_slot["data"]["available_mm"] < 2.2,
     rc_slot)

# --- 3. pcb fab: stackups, closed-form impedance, --write-stackup, --write-dru
rf = run("fab", "--fab", "jlcpcb-4layer-1.6mm", "--z0", "50", "--zdiff", "90,100", "--diff-gap", "0.15", "--tier", "extra")
want("fab: 4-layer proposals and outer 50 ohm width computed", rf["outcome"] == "done" and rf["data"]["chosen_stackup"] is not None and len(rf["data"]["layer_impedances"]) == 4, rf)

# Test --write-stackup and --write-dru on a copy of examples/rp2040-dev
rp_copy = os.path.join(work, "rp2040_copy")
shutil.copytree(os.path.join(repo, "examples", "rp2040-dev"), rp_copy, ignore=shutil.ignore_patterns("pcb_work", "order"))
# Add a user rule loosening clearance below 0.15 mm to verify dru-conflict detection & preservation
dru_path = os.path.join(rp_copy, "hw", "rp2040-dev.kicad_dru")
with open(dru_path, "w") as f:
    f.write('(version 1)\n# keep my custom comment\n(rule "user_tight" (constraint clearance (min 0.10mm)))\n')
rf_dru = run("fab", "--project", rp_copy, "--write-dru", "--work", os.path.join(work, "fab_w"))
dru_text = open(dru_path).read()
want("fab: --write-dru merges managed block, keeps user comment and flags dru-conflict",
     rf_dru["outcome"] == "done"
     and "# BEGIN pcb fab profile" in dru_text
     and "# keep my custom comment" in dru_text
     and len(rf_dru["data"]["dru_conflicts"]) == 1
     and any(w["code"] == "dru-conflict" for w in rf_dru["warnings"]),
     (rf_dru, dru_text[:400]))

rf_stk = run("fab", "--project", rp_copy, "--stackup", "JLC04161H-3313", "--write-stackup", "--work", os.path.join(work, "fab_stk"))
rp_pcb_text = open(os.path.join(rp_copy, "hw", "rp2040-dev.kicad_pcb")).read()
want("fab: --write-stackup writes JLC04161H-3313 stackup through DRC gate",
     rf_stk["outcome"] == "done"
     and rf_stk.get("written") is not None
     and "(stackup" in rp_pcb_text
     and "0.0994" in rp_pcb_text,
     rf_stk)

# --- 4. pcb sch: pins, check, build + real kicad-cli sch erc
jlc_sym = os.path.join(repo, "examples", "usb-buck", "hw", "jlc.kicad_sym")
rp_pins = run("sch", "pins", jlc_sym)
want("sch pins: reads jlc.kicad_sym symbols and pin sides", rp_pins["outcome"] == "done" and len(rp_pins["data"]["symbols"]) >= 5, rp_pins)

plan_path = os.path.join(work, "led_plan.json")
expect_path = os.path.join(work, "led_expect.txt")
sch_out = os.path.join(work, "led.kicad_sch")
with open(plan_path, "w") as f:
    json.dump({
        "paper": "auto",
        "title": "LED Indicator",
        "rev": "0.1.0",
        "blocks": [{
            "title": "Power LED",
            "color": "green",
            "parts": [
                {"ref": "R1", "lib": "Device:R_Small", "value": "1k", "at": [0, 0], "fp": "jlc:R0603", "lcsc": "C21190"},
                {"ref": "D1", "lib": "Device:LED_Small", "value": "red", "at": [0, 8], "fp": "jlc:LED0603", "lcsc": "C2286"},
            ],
            "wires": [["R1.2", "D1.1"]],
            "power": [
                {"pin": "R1.1", "net": "+3V3"},
                {"pin": "D1.2", "net": "GND"},
            ],
            "flags": [
                {"pin": "R1.1"},
                {"pin": "D1.2"},
            ],
        }],
        "notes": ["1. Indicator LED on +3V3 rail."],
    }, f)
with open(expect_path, "w") as f:
    f.write("+3V3: R1.1\nGND: D1.2\n-: R1.2 D1.1\n")

rs_chk = run("sch", "check", plan_path, "--expect", expect_path)
want("sch check: clean plan matches expected netlist", rs_chk["outcome"] == "done" and rs_chk["data"]["clean"] is True, rs_chk)

rs_bld = run("sch", "build", plan_path, "--expect", expect_path, "-o", sch_out, "--work", os.path.join(work, "sch_w"))
want("sch build: writes KiCad 10 .kicad_sch with 0 ERC errors",
     rs_bld["outcome"] == "done" and os.path.isfile(sch_out) and rs_bld["data"].get("erc_errors") == 0,
     rs_bld)

# --- 5. pcb sim: measure on waveform file + run --netlist-only + retry ladder & Tian loopgain via mock ngspice
dat_path = os.path.join(work, "rc.dat")
r_val, c_val = 1000.0, 100e-9
fc_exact = 1.0 / (2.0 * math.pi * r_val * c_val)
with open(dat_path, "w") as f:
    for i in range(121):
        fv = 1.0 * (10.0 ** (i / 20.0))
        w = 2.0 * math.pi * fv * r_val * c_val
        d = 1.0 + w * w
        f.write(f"{fv:.6e} {1.0/d:.8e} {-w/d:.8e}\n")

rsim_m = run("sim", "measure", dat_path, "--ac", "--signals", "V(out)", "--measure", "fc=corner V(out)", "--measure", "dc=dc_gain V(out)", "--waves", "20")
got_fc = rsim_m["data"].get("measures", {}).get("fc", 0)
want("sim measure: exact RC -3dB corner and compacted wave",
     rsim_m["outcome"] == "done" and abs(got_fc - fc_exact) / fc_exact < 0.01 and rsim_m["data"]["waves"]["V(out)"]["of"] == 121,
     rsim_m)

cir_path = os.path.join(work, "rc.cir")
with open(cir_path, "w") as f:
    f.write("RC test\nV1 in 0 AC 1\nR1 in out 1k\nC1 out 0 100n\n.end\n")
rsim_nl = run("sim", "run", cir_path, "--analysis", ".ac dec 20 1 1meg", "--signals", "V(out)", "--netlist-only", "--work", os.path.join(work, "sim_nl"))
want("sim run --netlist-only: generates deck without ngspice", rsim_nl["outcome"] == "done" and "wrdata" in rsim_nl["data"].get("deck", ""), rsim_nl)

# Mock ngspice script that fails on baseline and succeeds on `method=gear` to verify the retry ladder
mock_ngs = os.path.join(work, "mock_ngspice.py")
with open(mock_ngs, "w") as f:
    f.write(
        """#!/usr/bin/env python3
import re, sys
deck = open(sys.argv[-1]).read()
m = re.search(r"wrdata\\s+(\\S+)", deck)
if not m:
    sys.exit(1)
out = m.group(1)
if "method=gear" not in deck:
    sys.stderr.write("Error: timestep too small; convergence failed\\n")
    sys.exit(1)
with open(out, "w") as w:
    for i in range(101):
        t = i * 1e-4
        v = 3.3 * (1.0 - (2.718281828 ** (-t / 1e-3)))
        w.write(f"{t:.6e} {v:.6e}\\n")
"""
    )
os.chmod(mock_ngs, os.stat(mock_ngs).st_mode | stat.S_IEXEC)
rsim_retry = run(
    "sim", "run", cir_path, "--analysis", ".tran 100u 10m", "--signals", "V(out)",
    "--measure", "vf=final V(out)", "--ngspice", mock_ngs, "--work", os.path.join(work, "sim_retry"),
)
want("sim run: convergence retry ladder recovers with gear",
     rsim_retry["outcome"] == "done"
     and rsim_retry["data"]["converged_with"] == "gear"
     and len(rsim_retry["data"]["retries"]) == 1
     and abs(rsim_retry["data"]["measures"]["vf"] - 3.3) < 0.05,
     rsim_retry)

# Mock ngspice supporting Tian loopgain (3-pass AC) and parameter sweep
mock_tian = os.path.join(work, "mock_tian.py")
with open(mock_tian, "w") as f:
    f.write(
        """#!/usr/bin/env python3
import math, re, sys
deck = open(sys.argv[-1]).read()
m = re.search(r"wrdata\\s+(\\S+)", deck)
if not m:
    sys.exit(1)
out = m.group(1)
# Parameter sweep check: R1 in out <val>
if "V_tian_inj" not in deck:
    rm = re.search(r"^R1\\s+\\S+\\s+\\S+\\s+(\\S+)", deck, re.M)
    rv = float(rm.group(1)) if rm else 1000.0
    cv = 100e-9
    with open(out, "w") as w:
        for i in range(81):
            fv = 10.0 * (10.0 ** (i / 20.0))
            om = 2.0 * math.pi * fv * rv * cv
            d = 1.0 + om * om
            w.write(f"{fv:.6e} {1.0/d:.8e} {-om/d:.8e}\\n")
    sys.exit(0)
# Tian 3-pass AC: ideal 2-pole loop gain T(s) = 1000 / ((1 + s/w1)(1 + s/w2))
vi = re.search(r"V_tian_inj.*AC\\s+(\\S+)", deck)
ii = re.search(r"I_tian_inj.*AC\\s+(\\S+)", deck)
vi_val = float(vi.group(1)) if vi else 0.0
ii_val = float(ii.group(1)) if ii else 0.0
w1 = 2.0 * math.pi * 100.0
w2 = 2.0 * math.pi * 50000.0
# Two-port feedback loop where Tian's exact formula recovers T(s):
# Pass 0 (0,0) -> (0,0); Pass 1 (vi=1,ii=0) -> v1 = T/(1+T), i1 = 0;
# Pass 2 (vi=0,ii=1) -> v2 = 0, i2 = 1/(1+T) => D = 2*(0 - 0) - v1 + i2 = (1 - T)/(1+T) => (1 - D)/(1 + D) = T
with open(out, "w") as w:
    for i in range(101):
        fv = 10.0 * (10.0 ** (i / 20.0))
        s = 1j * 2.0 * math.pi * fv
        t = 1000.0 / ((1.0 + s / w1) * (1.0 + s / w2))
        if vi_val > 0.5:
            vx = t / (1.0 + t)
            ix = 0.0j
        elif ii_val > 0.5:
            vx = 0.0j
            ix = 1.0 / (1.0 + t)
        else:
            vx = 0.0j
            ix = 0.0j
        w.write(f"{fv:.6e} {vx.real:.8e} {vx.imag:.8e} {fv:.6e} {ix.real:.8e} {ix.imag:.8e}\\n")
"""
    )
os.chmod(mock_tian, os.stat(mock_tian).st_mode | stat.S_IEXEC)

lg_cir = os.path.join(work, "amp.cir")
with open(lg_cir, "w") as f:
    f.write("Opamp loop\nR1 fb_out 0 1k\n.end\n")
rsim_lg = run(
    "sim", "loopgain", lg_cir, "--break", "fb_in,fb_out", "--analysis", ".ac dec 20 10 1meg",
    "--ngspice", mock_tian, "--work", os.path.join(work, "sim_lg"),
)
want("sim loopgain: Tian formula computes unity crossover and phase margin",
     rsim_lg["outcome"] == "done"
     and rsim_lg["data"].get("crossover_hz") is not None
     and rsim_lg["data"].get("phase_margin_deg") is not None
     and 20.0 < rsim_lg["data"]["phase_margin_deg"] < 80.0,
     rsim_lg)

sw_cir = os.path.join(work, "rc_param.cir")
with open(sw_cir, "w") as f:
    f.write("RC sweep\nV1 in 0 AC 1\nR1 in out 1000\nC1 out 0 100n\n.end\n")
rsim_sw = run(
    "sim", "sweep", sw_cir, "--analysis", ".ac dec 20 10 100k", "--signals", "V(out)",
    "--param", "R1", "--values", "1000,2000,5000", "--measure", "fc=corner V(out)",
    "--ngspice", mock_tian, "--work", os.path.join(work, "sim_sw"),
)
rows = rsim_sw["data"].get("rows", [])
want("sim sweep: evaluates 3 R1 values with decreasing RC corner frequency",
     rsim_sw["outcome"] == "done"
     and len(rows) == 3
     and rows[0]["measures"]["fc"] > rows[1]["measures"]["fc"] > rows[2]["measures"]["fc"],
     rsim_sw)

# --- 6. pcb review-packet: evidence extraction + mandatory datasheet page citation enforcement
rp_usb = run("review-packet", "--project", os.path.join(repo, "examples", "usb-buck"), "--work", os.path.join(work, "rp_w"))
want("review-packet: extracts usb-buck ICs/connectors with pin tables and min pitch",
     rp_usb["outcome"] == "done"
     and rp_usb["data"]["review_worthy"] >= 4
     and any(p["reference"] == "U1" and p["pin_count"] >= 8 for p in rp_usb["data"]["parts"]),
     rp_usb)

bad_judged = os.path.join(work, "bad_judged.json")
with open(bad_judged, "w") as f:
    json.dump({"checked": ["U1"], "findings": [{"reference": "U1", "severity": "blocker", "title": "bad", "detail": "no page", "page": "", "confidence": "high"}]}, f)
rp_bad = run("review-packet", "--project", os.path.join(repo, "examples", "usb-buck"), "--record", bad_judged, "--work", os.path.join(work, "rp_w2"))
want("review-packet: refuses judged finding missing datasheet page citation", rp_bad["outcome"] == "refused", rp_bad)

good_judged = os.path.join(work, "good_judged.json")
md_out = os.path.join(work, "gate1_review.md")
with open(good_judged, "w") as f:
    json.dump({"checked": ["U1", "U2"], "unchecked": [], "findings": [{"reference": "U1", "pin": "2", "severity": "note", "title": "VIN cap", "detail": "checked", "page": "p. 18, sec 8.4.1", "confidence": "high"}]}, f)
rp_good = run("review-packet", "--project", os.path.join(repo, "examples", "usb-buck"), "--record", good_judged, "-o", md_out, "--work", os.path.join(work, "rp_w3"))
want("review-packet: records cited findings and writes Markdown",
     rp_good["outcome"] == "done"
     and rp_good["data"]["judged"]["verdict"] == "ok"
     and os.path.isfile(md_out)
     and "p. 18, sec 8.4.1" in open(md_out).read(),
     rp_good)

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
