"""Cases for pcb 0.20.0 (all three tiers of checklist checks and exports):
Tier 1:
  1. `net-typo` circuit check catches 1-char/confusable net-label typos while skipping bus siblings.
  2. `pcb parts` BOM value and imperial package mismatch checks against cached JLCPCB metadata.
  3. `silk-mirror` check catches un-mirrored B.SilkS and mirrored F.SilkS text.
Tier 2:
  4. `pcb sipi` and `pcb check`: DC IR-drop (`ir-drop`), routed impedance (`impedance`), and same-layer crosstalk (`crosstalk`).
  5. `pcb tidy --teardrops`: KiCad 10 teardrops added to fine-trace pads/vias through DRC gate, idempotently.
Tier 3:
  6. `pcb mechanical` & `pcb check`: board-wide height ceiling, `[[height_keepout]]`, `edge_access_refs`, and real `--export-step`.
  7. `pcb export-hyp`: HyperLynx `.hyp` ASCII export on `examples/rp2040-dev`.

Usage: python3 v020_cases.py pcb-binary workdir
"""
import json
import os
import shutil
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


def write_pro(board_path):
    pro = os.path.splitext(board_path)[0] + ".kicad_pro"
    data = {
        "board": {
            "design_settings": {
                "rules": {
                    "min_clearance": 0.15,
                    "min_track_width": 0.15,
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


# --- 1 & 3. Tier 1: net-typo + silk-mirror in pcb check ---
t1_dir = os.path.join(work, "t1")
os.makedirs(t1_dir)
t1_net = os.path.join(t1_dir, "t1.net")
with open(t1_net, "w") as f:
    f.write(
        """(export (version "E")
  (components
    (comp (ref "U1") (value "MCU") (footprint "T:IC"))
    (comp (ref "U2") (value "FLASH") (footprint "T:IC"))
  )
  (nets
    (net (code "1") (name "SPI_MISO")
      (node (ref "U1") (pin "1") (pinfunction "IO1") (pintype "bidirectional"))
      (node (ref "U2") (pin "1") (pinfunction "DO") (pintype "output")))
    (net (code "2") (name "SPI_MIS0")
      (node (ref "U1") (pin "2") (pinfunction "IO2") (pintype "bidirectional")))
    (net (code "3") (name "GPIO1")
      (node (ref "U1") (pin "3") (pinfunction "P1") (pintype "bidirectional"))
      (node (ref "U2") (pin "2") (pinfunction "CS") (pintype "input")))
    (net (code "4") (name "GPIO2")
      (node (ref "U1") (pin "4") (pinfunction "P2") (pintype "bidirectional")))
  )
)
"""
    )

t1_pcb = os.path.join(t1_dir, "t1.kicad_pcb")
with open(t1_pcb, "w") as f:
    f.write(
        """(kicad_pcb (version 20260206) (generator "pcb-test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (36 "B.SilkS" user) (37 "F.SilkS" user) (44 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "") (net 1 "SPI_MISO") (net 2 "SPI_MIS0") (net 3 "GPIO1") (net 4 "GPIO2")
  (gr_rect (start 0 0) (end 40 30) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (gr_text "BACK_BAD" (at 10 10 0) (layer "B.SilkS") (effects (font (size 1 1) (thickness 0.15))))
  (gr_text "FRONT_BAD" (at 20 10 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15)) (justify mirror)))
  (gr_text "BACK_OK" (at 10 20 0) (layer "B.SilkS") (effects (font (size 1 1) (thickness 0.15)) (justify mirror)))
  (footprint "T:IC" (layer "F.Cu") (at 15 15 0)
    (property "Reference" "U1" (at 0 -3 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))
    (property "Value" "MCU" (at 0 3 0) (layer "F.Fab") (hide yes))
    (pad "1" smd rect (at -1 -1) (size 0.5 0.5) (layers "F.Cu") (net "SPI_MISO"))
    (pad "2" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net "SPI_MIS0"))
    (pad "3" smd rect (at -1 1) (size 0.5 0.5) (layers "F.Cu") (net "GPIO1"))
    (pad "4" smd rect (at 1 1) (size 0.5 0.5) (layers "F.Cu") (net "GPIO2"))
  )
  (footprint "T:IC" (layer "F.Cu") (at 28 15 0)
    (property "Reference" "U2" (at 0 -3 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))
    (property "Value" "FLASH" (at 0 3 0) (layer "F.Fab") (hide yes))
    (pad "1" smd rect (at -1 -1) (size 0.5 0.5) (layers "F.Cu") (net "SPI_MISO"))
    (pad "2" smd rect (at -1 1) (size 0.5 0.5) (layers "F.Cu") (net "GPIO1"))
  )
)
"""
    )
write_pro(t1_pcb)
with open(os.path.join(t1_dir, "pcb.toml"), "w") as f:
    f.write(
        """schema = 1
[project]
name = "t1"
version = "0.1.0"
pcb = "0.20"
board = "t1.kicad_pcb"
netlist = "t1.net"
layers = 2
fab = "jlcpcb-2layer-1.6mm"
"""
    )

r_t1 = run("check", "--project", t1_dir, "--work", os.path.join(work, "t1_w"))
findings = r_t1["data"].get("findings", [])
want("tier1 net-typo: flags SPI_MIS0 typo and skips GPIO2 sibling",
     any(f["check"] == "circuit" and f["item"] == "net-typo U1 SPI_MIS0" for f in findings)
     and not any("GPIO2" in f["item"] for f in findings),
     findings)
mirror_hits = [f for f in findings if f["check"] == "silk-mirror"]
want("tier1 silk-mirror: flags un-mirrored B.SilkS and mirrored F.SilkS (and not BACK_OK)",
     len(mirror_hits) == 2
     and any("BACK_BAD" in f["message"] for f in mirror_hits)
     and any("FRONT_BAD" in f["message"] for f in mirror_hits),
     mirror_hits)

# --- 2. Tier 1: BOM value & package mismatch in pcb parts ---
bom_dir = os.path.join(work, "bom")
os.makedirs(os.path.join(bom_dir, "parts"))
bom_net = os.path.join(bom_dir, "bom.net")
with open(bom_net, "w") as f:
    f.write(
        """(export (version "E")
  (components
    (comp (ref "R1") (value "10k") (footprint "Resistor_SMD:R_0402_1005Metric")
      (fields (field (name "LCSC") "C25744")))
    (comp (ref "R2") (value "10k") (footprint "Resistor_SMD:R_0603_1608Metric")
      (fields (field (name "LCSC") "C25804")))
  )
  (nets)
)
"""
    )
with open(os.path.join(bom_dir, "parts", "C25744.jlc.json"), "w") as f:
    json.dump({
        "fetched": "2026-12-20",
        "part": {
            "componentCode": "C25744",
            "componentLibraryType": "base",
            "componentProductType": 0,
            "stockCount": 50000,
            "componentModelEn": "CL10B104KB8NNNC",
            "componentSpecificationEn": "0603",
            "attributes": [{"attribute_name_en": "Capacitance", "attribute_value_name": "100nF"}],
        },
    }, f)
with open(os.path.join(bom_dir, "parts", "C25804.jlc.json"), "w") as f:
    json.dump({
        "fetched": "2026-12-20",
        "part": {
            "componentCode": "C25804",
            "componentLibraryType": "base",
            "componentProductType": 0,
            "stockCount": 50000,
            "componentModelEn": "0603WAF1002T5E",
            "componentSpecificationEn": "0603",
            "attributes": [{"attribute_name_en": "Resistance", "attribute_value_name": "10kΩ"}],
        },
    }, f)
with open(os.path.join(bom_dir, "pcb.toml"), "w") as f:
    f.write(
        """schema = 1
[project]
name = "bom"
version = "0.1.0"
pcb = "0.20"
board = "bom.kicad_pcb"
netlist = "bom.net"
layers = 2
fab = "jlcpcb-2layer-1.6mm"
"""
    )

r_parts = run("parts", "--project", bom_dir, "--work", os.path.join(work, "bom_w"))
p_items = [f["item"] for f in r_parts["data"].get("findings", [])]
want("tier1 bom: flags R1 value and package mismatch against C25744 while R2 passes",
     "R1 value" in p_items and "R1 package" in p_items and "R2 value" not in p_items and "R2 package" not in p_items,
     r_parts["data"].get("findings"))

# --- 4. Tier 2: pcb sipi & pcb check (ir-drop, impedance, crosstalk) ---
si_dir = os.path.join(work, "sipi")
os.makedirs(si_dir)
si_pcb = os.path.join(si_dir, "si.kicad_pcb")
with open(si_pcb, "w") as f:
    f.write(
        """(kicad_pcb (version 20260206) (generator "pcb-test")
  (layers (0 "F.Cu" signal) (1 "In1.Cu" signal) (2 "In2.Cu" signal) (3 "B.Cu" signal) (44 "Edge.Cuts" user))
  (setup
    (pad_to_mask_clearance 0)
    (stackup
      (layer "F.Cu" (type "copper") (thickness 0.035))
      (layer "dielectric 1" (type "prepreg") (thickness 0.2104) (epsilon_r 4.4))
      (layer "In1.Cu" (type "copper") (thickness 0.0152))
      (layer "dielectric 2" (type "core") (thickness 1.065) (epsilon_r 4.6))
      (layer "In2.Cu" (type "copper") (thickness 0.0152))
      (layer "dielectric 3" (type "prepreg") (thickness 0.2104) (epsilon_r 4.4))
      (layer "B.Cu" (type "copper") (thickness 0.035))
    )
  )
  (net 0 "") (net 1 "V5") (net 2 "RF") (net 3 "SIGA") (net 4 "SIGB")
  (gr_rect (start 0 0) (end 65 35) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (footprint "T:P" (layer "F.Cu") (at 5 5 0) (property "Reference" "U1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "V5")))
  (footprint "T:P" (layer "F.Cu") (at 55 5 0) (property "Reference" "U2" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "V5")))
  (segment (start 5 5) (end 55 5) (width 0.2) (layer "F.Cu") (net "V5"))
  (segment (start 5 12) (end 30 12) (width 0.15) (layer "F.Cu") (net "RF"))
  (segment (start 5 20) (end 25 20) (width 0.2) (layer "F.Cu") (net "SIGA"))
  (segment (start 5 20.35) (end 25 20.35) (width 0.2) (layer "F.Cu") (net "SIGB"))
)
"""
    )
write_pro(si_pcb)
with open(os.path.join(si_dir, "pcb.toml"), "w") as f:
    f.write(
        """schema = 1
[project]
name = "si"
version = "0.1.0"
pcb = "0.20"
board = "si.kicad_pcb"
layers = 4
fab = "jlcpcb-4layer-1.6mm"

[nets.V5]
current_a = 1.0
voltage_v = 5.0
max_drop_mv = 100.0

[nets.RF]
z0_ohm = 50.0
z_tol_pct = 10.0

[quality]
max_parallel_mm = 10.0
"""
    )

r_sipi = run("sipi", "--project", si_dir)
want("tier2 sipi: detects ir-drop, impedance, and crosstalk violations",
     r_sipi["outcome"] == "rejected"
     and len(r_sipi["data"]["findings"]) == 3
     and r_sipi["data"]["ir_drop"][0]["drop_mv"] > 130.0
     and not r_sipi["data"]["impedance"][0]["ok"]
     and not r_sipi["data"]["crosstalk"][0]["ok"],
     r_sipi)

r_si_chk = run("check", "--project", si_dir, "--work", os.path.join(work, "si_chk"))
chk_kinds = {f["check"] for f in r_si_chk["data"].get("findings", [])}
want("tier2 check: surfaces ir-drop, impedance, and crosstalk findings",
     {"ir-drop", "impedance", "crosstalk"}.issubset(chk_kinds),
     chk_kinds)

# --- 5. Tier 2: pcb tidy --teardrops through KiCad 10 DRC gate ---
td_pcb = os.path.join(work, "td.kicad_pcb")
with open(td_pcb, "w") as f:
    f.write(
        """(kicad_pcb (version 20260206) (generator "pcb-test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (44 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "") (net 1 "SIG")
  (gr_rect (start 0 0) (end 30 20) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (footprint "T:P" (layer "F.Cu") (at 6 10 0)
    (property "Reference" "P1" (at 0 -2 0) (layer "F.SilkS") (hide yes))
    (pad "1" thru_hole circle (at 0 0) (size 1.2 1.2) (drill 0.6) (layers "*.Cu" "*.Mask") (net "SIG"))
  )
  (via (at 20 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "SIG"))
  (segment (start 6 10) (end 20 10) (width 0.15) (layer "F.Cu") (net "SIG"))
)
"""
    )
write_pro(td_pcb)
r_td1 = run("tidy", td_pcb, "--teardrops", "--teardrop-max-width", "0.25", "--work", os.path.join(work, "td_w1"))
td_text = open(td_pcb).read()
want("tier2 tidy --teardrops: adds KiCad 10 teardrops through DRC gate",
     r_td1["outcome"] == "done" and r_td1["data"].get("teardrops_added") == 2 and "(teardrops " in td_text,
     r_td1)
r_td2 = run("tidy", td_pcb, "--teardrops", "--teardrop-max-width", "0.25", "--work", os.path.join(work, "td_w2"))
want("tier2 tidy --teardrops: second run is idempotent (0 added)",
     r_td2["outcome"] == "done" and r_td2["data"].get("teardrops_added") == 0,
     r_td2)

# --- 6. Tier 3: pcb mechanical (height ceiling, height_keepout, edge_access, real STEP export) ---
m_dir = os.path.join(work, "mech")
os.makedirs(m_dir)
m_pcb = os.path.join(m_dir, "m.kicad_pcb")
with open(m_pcb, "w") as f:
    f.write(
        """(kicad_pcb (version 20260206) (generator "pcb-test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (44 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (gr_rect (start 0 0) (end 40 30) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (footprint "T:CAP" (layer "F.Cu") (at 10 10 0)
    (property "Reference" "C1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "470uF" (at 0 0 0) (layer "F.Fab") (hide yes))
    (property "LCSC" "C99999" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -2 -2) (end 2 2) (layer "F.CrtYd"))
  )
  (footprint "T:SW" (layer "F.Cu") (at 20 15 0)
    (property "Reference" "SW1" (at 0 0 0) (layer "F.SilkS") (hide yes))
    (property "Value" "TACT" (at 0 0 0) (layer "F.Fab") (hide yes))
    (property "LCSC" "C88888" (at 0 0 0) (layer "F.Fab") (hide yes))
    (fp_rect (start -1 -1) (end 1 1) (layer "F.CrtYd"))
  )
)
"""
    )
write_pro(m_pcb)
with open(os.path.join(m_dir, "pcb.toml"), "w") as f:
    f.write(
        """schema = 1
[project]
name = "mech"
version = "0.1.0"
pcb = "0.20"
board = "m.kicad_pcb"
layers = 2
fab = "jlcpcb-2layer-1.6mm"

[parts.C99999]
source = "datasheet"
height_mm = 8.5

[parts.C88888]
source = "datasheet"
height_mm = 2.5

[mechanical]
max_height_mm = 6.0
edge_access_refs = ["SW1"]
edge_access_max_mm = 4.0

[[height_keepout]]
name = "shield"
rect = [5.0, 5.0, 15.0, 15.0]
max_height_mm = 3.0
why = "RF shield can"
"""
    )

step_out = os.path.join(work, "mech_board.step")
r_mech = run("mechanical", "--project", m_dir, "--export-step", step_out)
want("tier3 mechanical: flags height ceiling, keepout, edge access and exports real STEP",
     r_mech["outcome"] == "rejected"
     and len(r_mech["data"]["findings"]) == 3
     and os.path.isfile(step_out)
     and r_mech["data"].get("step_bytes", 0) > 500
     and "ISO-10303-21" in open(step_out).read(200),
     r_mech)

# --- 7. Tier 3: pcb export-hyp on examples/rp2040-dev ---
hyp_out = os.path.join(work, "rp2040.hyp")
r_hyp = run("export-hyp", os.path.join(repo, "examples", "rp2040-dev", "hw", "rp2040-dev.kicad_pcb"), "--project", os.path.join(repo, "examples", "rp2040-dev"), "-o", hyp_out)
hyp_text = open(hyp_out).read() if os.path.isfile(hyp_out) else ""
want("tier3 export-hyp: writes valid HyperLynx VERSION=2.11 file for rp2040-dev",
     r_hyp["outcome"] == "done"
     and r_hyp["data"]["layers"] == 4
     and r_hyp["data"]["devices"] > 10
     and r_hyp["data"]["segments"] > 50
     and hyp_text.startswith("{VERSION=2.11}\n")
     and "{STACKUP\n" in hyp_text
     and "{DEVICES\n" in hyp_text
     and "{PADSTACK=" in hyp_text
     and "{NET=" in hyp_text
     and hyp_text.strip().endswith("{END}"),
     r_hyp)

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
