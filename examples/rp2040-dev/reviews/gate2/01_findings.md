# rp2040-dev 0.1.0: Gate 2 findings

16 Nov 2026. Release review of the files in `order/` against GUIDELINES checks 8 to 16 and 18 to 20. Every figure below comes from my own scripts on the released Gerber, drill, BOM and CPL files. The `pcb` binary was not run.

Counts: 0 BLOCKER, 11 SHOULD-FIX, 12 NOTE.

## Files read

- `order/rp2040-dev_v0.1.0_gerbers.zip` (13 files), `order/rp2040-dev_v0.1.0_BOM.csv`, `order/rp2040-dev_v0.1.0_CPL.csv`, `order/CHECKSUMS.txt`, `CHECKSUMS.txt`
- `hw/rp2040-dev.kicad_pcb` (through pcbnew 10.0.8 in `pcb-ci:9-local`), `hw/rp2040-dev.kicad_sch`, `scripts/make_schematic.py` (`PARTS`, `HEADERS`, `PADS`, read with `ast`, not run)
- `parts/*.easyeda.json` and `parts/*.jlc.json`, all 20 codes
- `pcb.toml`, `README.md`, `docs/design.md`, `NOTES.md`, `CHANGELOG.md`, `VERSION`, `TAGS.tsv`, `AGENTS.md`, `scripts/v0.1.0_layout.sh`
- `docs/rp2040-dev_v0.1.0_top.png`, `_bottom.png`, `docs/placement/` sheets 1 to 3
- `reviews/gate1/01_findings.md`, `02_closures.md`

## Documents used

All are the Gate 1 reviewer's copies under `gate1-rp2040/ds/`. I fetched nothing from the web.

| Document | Revision |
| --- | --- |
| Hardware design with RP2040, Raspberry Pi Ltd | Release 2, build date 20/08/2026, build 0444806419d7 |
| Korean Hroparts TYPE-C-31-M-12 drawing | rev A, drawn 2020.12.08 |
| JST SH connector catalogue (`eSH.pdf`), page 3 | no revision printed |

## Scripts

All under `/private/tmp/claude-501/-Users-amon-projects-pcb/a4ecf4e0-8aa0-40f6-95e1-899096d65cba/scratchpad/gate2-rp2040/scripts/`. The unzipped Gerbers are in `../gerbers/`, results and plots in `../out/`, drawing crops in `../ds/`.

- `gerb.py`: RS-274X and Excellon reader. Regions go through an edge arrangement and a nonzero winding test; no `buffer(0)`, no `make_valid`.
- `netlist.py`: the intended netlist from `PARTS`, `HEADERS`, `PADS`.
- `connectivity.py`: islands per layer, joined at plated holes, against the netlist (check 12).
- `dfm.py`: gaps, edge, rings, hole spacing, copper to holes, narrow copper (check 13).
- `silk_mask_paste.py`: silkscreen, mask and paste (checks 13, 14, 15).
- `bom_cpl.py`: BOM, CPL, and each rotation against the EasyEDA footprint (check 16).
- `current_signal.py`: widths, vias, decoupling, crystal, USB, QSPI, planes (check 9).
- `mech.py`: connectors, headers, bodies (check 10).
- `misc.py`, `misc2.py`: board pad nets (check 8), schematic file against BOM, mutation tests of `connectivity.py`, marks, plane connections at header pins.
- `dump_board.py`: board file to JSON with pcbnew. `plot.py`: pictures of pads, silkscreen and bodies.

Coordinates are in the Gerber frame: origin at the board centre, x to the right and y up seen from the top, mm. The CPL uses the same frame.

## Scope

- Check 11: 13 of 13 files in the zip.
- Check 12: 203 of 203 pads, 106 of 106 plated holes, 4 of 4 copper layers. Three mutations (two vias removed, a bridge between pins 46 and 47, a blob on In2 at a ground via) each gave the open or short expected.
- Check 13: every island pair within 0.3 mm on each layer, 108 of 108 holes, both silkscreens, both masks.
- Check 14: 203 of 203 front pads against 171 paste apertures.
- Check 16: 43 of 43 assembled parts, 21 of 21 BOM rows, 20 of 20 codes.
- Check 8: 209 of 209 board pads (203 numbered).
- Check 9: the 5 supply nets, 18 capacitor-to-pin pairs, 3 crystal nets, 4 USB nets, 6 QSPI nets.
- Check 10: 50 of 50 bodies (43 EasyEDA layer-99 outlines, 3 headers as 2.54 mm strips, 4 test pads).
- Checks 19, 20: every statement in the README's summary, ordering steps and bring-up table, and `docs/design.md`'s "Board" section and RP2040 table.

## Findings

1. **SHOULD-FIX: J1 sits 0.51 mm further inside the board than its maker's drawing puts it.** The Hroparts land pattern puts the PCB edge 5.79 mm from the peg-hole centres, and the side view puts the mouth 2.60 mm in front of the front shell tabs, so the shell overhangs the edge by 0.49 mm. On the board the peg holes are at y = 17.704, which puts the drawing's edge at y = 23.494; the board edge is at y = 24.000. The mouth (front slots at y = 21.384, plus 2.60) is at y = 23.984, 0.016 mm inside the edge. JLCPCB's outline tolerance is ±0.2 mm (the placement drawing's own title block), so the board can stand 0.2 mm proud of the mouth and stop a plug's overmold short. The README lists the fit as an assumption; the drawing answers it. Fix: move J1 to y = 19.40 (0.49 mm towards the edge), re-route VBUS, CC and the pair's first millimetre, and change the assembly remark to "J1 overhangs the board edge by 0.5 mm".

2. **SHOULD-FIX: the hand-soldered ground and 3.3 V header pins join their planes with no thermal relief.** A 0.25 mm ring round each pad is 100 % copper on In1 and on B.Cu, and 65 % to 100 % on F.Cu, at J3.2, J3.12, J4.2, J4.12 and J5.2; J3.3 is 100 % on In2. `pcb.toml` sets `connect = "solid"` on all four zones. Five pins each tied solid to three ground layers take the heat of a small iron and leave cold joints. Fix: thermal spokes on the through-hole pads of J3, J4 and J5 (keep the SMD pads and vias solid), or say in README step 7 that the ground pins need a large tip and preheat.

3. **SHOULD-FIX: copper is 0.20 mm from J1's two non-plated peg holes on all four layers.** Holes at (-2.9, 17.704) and (2.9, 17.704), 0.6 mm: ground copper at 0.2002 mm on F.Cu, 0.2001 mm on In1 and B.Cu, and 3.3 V copper at 0.2001 mm on In2. GUIDELINES asks 0.3 mm from a component hole on the inner layers (design to 0.35). Fix: a 0.35 mm keep-out round both holes on every layer, then fill again.

4. **SHOULD-FIX: the RP2040's ground pad gets 50.4 % paste, and its five open vias sit 0.10 mm from the windows.** Pad 57 is 3.10 mm square; four 1.10 mm windows at (±0.8, -0.2) and (±0.8, -1.8) cover 4.84 of 9.61 mm². GUIDELINES check 14 asks about 65 %. The five 0.3 mm vias at (0, -1), (±1.1, -1), (0, 0.1) and (0, -2.1) lie inside the pad's mask opening, unplugged, each with its wall 0.100 mm from two windows, so they take solder from a joint that is the chip's only ground. No hole is under a window. Fix: 1.25 mm windows give 65 % but leave 0.025 mm to the holes, so either move the four outer vias to the pad's corners or edges and widen the windows, or keep this pattern and record a waiver with the reason in the README.

5. **SHOULD-FIX: three via pads touch SMD pads, and six more are within 0.08 mm.** GUIDELINES' layout list asks for no via touching an SMD pad and 0.15 mm between them. Via pad overlapping the SMD pad, drill wall 0.15 mm from it: C2.2 at (2.562, 5.998), C4.1 at (8.35, 4.1), C4.2 at (8.35, 2.7). Via pad to SMD pad under 0.08 mm: C12.1 0.018 mm (3.63, 3.15), J2.2 0.025 mm (-0.5, -19.862), TP2 0.050 mm (-7.8, -21.8), U2.8 0.078 mm (-8.198, 12.743), U2.8 0.080 mm and C19.1 0.082 mm (-8.05, 14.27). The vias are tented, with a mask web under 0.1 mm between hole and paste. Another 18 pad-via pairs sit at 0.08 mm to 0.148 mm; `silk_mask_paste.py` lists all 27. Fix: move the nine vias named here 0.15 mm clear, and set `scripts/v0.1.0_fanout.py` to keep that distance.

6. **SHOULD-FIX: the front silkscreen has no text.** It carries 46 part outlines and marks and nothing else: no designators, no pin names on J3, J4, J5 or J2, no names on TP1 to TP4, no V5 or 3V3 mark. The README's bring-up and acceptance tests name TP1 to TP4, D2, D3 and header pins, and V5 sits two pins from 3V3 on J3. Fix: label the header pins, TP1 to TP4, and the two buttons; add designators where there is room.

7. **SHOULD-FIX: the README's verification record is an empty table.** It has a header row and no entries. GUIDELINES check 19 needs each check, its script or reviewer, the date and the result, the Gate 1 findings with their closures, and each waiver with its reason. `pcb.toml` holds two `[[drc_allow]]` entries and one `[[waiver]]` that the README never mentions, and the departures from the standard (3.3 V on In2, 0.2 mm supply tracks, the loosened `[quality]` limits) are split between the README and `NOTES.md`. Fix: fill the table, list the three waivers, and link `reviews/gate1/02_closures.md`.

8. **SHOULD-FIX: README ordering step 1 tells the orderer to make new order files.** "Run `pcb parts --live`, then `pcb release -o order`" overwrites `order/` before the upload. The Gerbers carry a creation time (`2026-11-16T04:38:23`), so the new zip differs from the one checksummed and reviewed here. Fix: step 1 uploads `order/rp2040-dev_v0.1.0_gerbers.zip` as released; keep `pcb parts --live` as the order-day stock check (check 21) and drop `pcb release`.

9. **SHOULD-FIX: the release is not checksummed at the package root, not tagged and not committed.** `CHECKSUMS.txt` at the project root is 0 bytes, where `AGENTS.md` and GUIDELINES put the SHA-256 of every file in `order/`; the sums are in `order/CHECKSUMS.txt`, inside the folder the README says to upload from. `TAGS.tsv` has its two comment lines and no `v0.1.0` line, and `git status` shows `examples/rp2040-dev/` untracked. Fix: write the three sums to the root file, commit, and add the `v0.1.0` line to `TAGS.tsv` once this gate closes.

10. **SHOULD-FIX: `docs/` lacks the schematic PDF, the assembly drawing and the full BOM, and the placement drawing is still marked as a proposal.** GUIDELINES' package list asks for `rp2040-dev_v0.1.0_schematic.pdf`, `_assembly.pdf` and `_BOM_full.csv`; none exists. All three sheets of `docs/placement/` carry status "PROPOSAL", and sheet 1's note 1 says "PLACEMENT FOR GATE 1 REVIEW; PARTS AND VALUES MAY STILL CHANGE". Its table does equal the CPL (43 of 43 rows). With no text on the board (finding 6) the assembly drawing is the only way to find a part. Fix: add the three files and re-issue the placement drawing as released.

11. **SHOULD-FIX: the version text on the back has gaps and slits under 0.15 mm.** "rp2040-dev v0.1.0" at y = 7.33 to 8.67, cap height 1.05 mm: 10 gaps between glyphs of 0.060 mm to 0.113 mm (the first at x = 5.54 and x = -2.59), and 8 slits inside glyphs under 0.149 mm, the largest 0.039 mm² at (-0.71, 7.89) and 0.032 mm² at (2.77, 8.11). GUIDELINES check 13 counts both. Ink-jet at 0.15 mm closes them and joins neighbouring letters. The "0" after "v" also lies over the via at (-3.695, 8.402). Fix: raise the cap height to about 1.3 mm or add letter spacing until every gap is 0.15 mm, and move the text 0.5 mm off that via.

12. **NOTE: R3 and R4 are 7.2 mm from the RP2040, where "Hardware design with RP2040" asks for them "placed close to the chip".** R3.2 to pin 47 is 7.17 mm (7.39 mm of track), R4.2 to pin 46 7.15 mm (7.19 mm). They sit 3.9 mm to 4.1 mm from D1. `docs/design.md` gives the 7 mm but not that it departs from the guide. The pair is 0.2 mm tracks with a 0.2 mm gap over 0.21 mm of prepreg, about 105 Ω by the usual microstrip formulas (my estimate) against 90 Ω. Neither matters at 12 Mbit/s over 15 mm; say so in the README's assumptions.

13. **NOTE: the crystal's XIN side is twice as long as its XOUT side.** XIN has 8.30 mm of track (pin 20 to Y1.1 5.92 mm, on to C17 1.88 mm); XOUT has 1.14 mm and XOUT_R 3.09 mm. The guide says "keep the layout as short as possible". At about 0.09 pF per mm the difference is 0.4 pF, inside its 3 pF allowance. Turning Y1 by 180° would put pad 3's twin next to pin 20; the crystal is symmetric.

14. **NOTE: `docs/design.md` misstates three decoupling facts.** Its RP2040 table puts C5 to C10 "at each IOVDD pin (1, 10, 22, 33, 42, 49)"; C10 is 1.67 mm from pin 1 and 4.89 mm from pin 49, which shares C11 with pin 48 (as `pcb.toml` says). "Each 3.3 V pad has a via to the plane within 2 mm": C11.1 is 2.43 mm from the nearest 3.3 V via and has none of its own, so the plane feeds pins 48 and 49 first and C11 hangs 1.3 mm behind them. C7 is 4.29 mm from pin 22 with no front-layer copper between them, and C16 is 3.32 mm of track from pin 50. Correct the table and the sentence.

15. **NOTE: J2's mouth is 0.83 mm inside the bottom edge by JLCPCB's body outline.** The EasyEDA layer-99 body spans y = -23.17 to -18.92 (4.25 mm, JST's depth); the edge is at y = -24. `pcb.toml` allows 0.6 mm and gives 0.4 mm as the reason. A JST-SH plug rides above the board, so it mates; correct the figure.

16. **NOTE: the BOM has 21 rows where the README says 20 lines.** C720477 appears twice, once for SW1 ("BOOTSEL") and once for SW2 ("RESET"). JLCPCB takes it; either merge the rows under one comment or say 21 rows, 20 codes.

17. **NOTE: `plot-job.gbrjob` in the zip disagrees with the README's fabrication notes.** It states finish "None", three 0.48 mm dielectrics and 0.035 mm copper on all four layers; the README states lead-free HASL and 0.5 oz inner copper, and `docs/design.md` relies on about 0.2 mm from F.Cu to In1. JLCPCB orders from the web form, not this file. Leave it out of the zip or write the JLC04161H-7628 stack-up into the board.

18. **NOTE: J1's four shell lugs have no paste aperture.** Pads J1.1 to J1.4 are plated slots and JLCPCB's footprint gives them no paste, so the released paste layer has none. The lugs take the plug's insertion force. Unverified: whether Economic assembly solders them. Check the placement preview, or ask in the assembly remark.

19. **NOTE: front silkscreen lines run close to pads and over vias.** No silkscreen lies on a mask opening or a component hole. 23 parts have outline strokes 0.069 mm (C19) to 0.128 mm from a mask opening, 25 gaps between strokes are under 0.15 mm, and strokes cross the tented pads of 40 vias. U1's pin 1 dot at (-4.0, 2.7) lies on the via at (-3.93, 2.7). J2's pin 1 dot at (-2.5, -19.39) is wholly under J2's body. D4's diode symbol is wholly under its body; outside it only the bracket ends differ, 0.096 mm² of ink at each side of the cathode end against 0.038 mm² at the anode end.

20. **NOTE: via antipads merge into slots in the ground plane beside the RP2040.** The largest on In1 are 2.25 mm × 2.54 mm at x = 3.63 to 5.88, y = -4.73 to -2.19 (4 vias, under the GP16 to GP21 fan-out) and 2.62 mm × 1.30 mm at x = -1.72 to 0.90, y = 0.75 to 2.05 (3 vias, under the package). No USB or crystal track crosses either.

21. **NOTE: hole spacing passes the 0.5 mm rule with 0.009 mm to spare.** The closest different-net pair is the GP9 and I2C_SCL vias at (-2.546, -3.521) and (-1.738, -3.544), 0.5085 mm wall to wall; at least five more pairs are under the 0.56 mm design figure (0.513 mm to 0.540 mm).

22. **NOTE: `CHANGELOG.md` has one line.** It names `pcb new` and no Gate 1 change (C1 removed, D4 added, Y1 and C17, C18 changed), which GUIDELINES asks the changelog to list.

23. **NOTE: D1's open rail pin is right on the board and unconfirmed in the maker's sheet.** D1.5 is an island of its own on F.Cu, and the ground via at (0, 13.1) sits between the pad rows, as `docs/design.md` says. That the lines still clamp through the internal diode is how the ST part of this name works; TECH PUBLIC's sheet is a scan and I could not read a statement on an open pin 5.

## Checked and found right

**Gerber set (check 11)**

- 13 files: F_Cu (L1), In1_Cu (L2), In2_Cu (L3), B_Cu (L4), F_Mask, B_Mask, F_Silkscreen, B_Silkscreen, F_Paste, Edge_Cuts, PTH.drl, NPTH.drl, the job file. X2 attributes, format 4.6, mm; drills metric, plated file spans layers 1 to 4.
- Outline: four lines closing at (±12.7, ±24), 25.400 mm × 48.000 mm.
- Origin at the board centre in every file. All 43 CPL positions equal the footprint origins in that frame (0.0000 mm difference), and the 75 vias of the board file equal the 75 holes of 0.3 mm.
- Drills: 75 × 0.3 mm, 27 × 1.0 mm, 4 slots 0.8 mm wide (G85), 2 non-plated 0.6 mm.

**Connectivity (check 12)**

- Islands: F.Cu 109, In1 74, In2 84, B.Cu 53. All four layers are drawn positive; each plane is one region contour (3576 and 4057 vertices) that the winding test turns into one face.
- 0 opens, 0 shorts, 0 islands without a pad. 47 named nets; 13 unconnected pads (U1 pins 13 to 18, 34 to 36, 41; J1 A8, B8; D1.5) each alone on an island.
- Every plated hole touches exactly one island on each of the four layers.
- 3.3 V: 31 pads in one group, 22 vias and J3.3 into one In2 plane of 1026.1 mm². Opened by 0.074 mm the plane stays one piece holding all 23 holes.
- Ground: 55 pads, 24 vias. U1.57 holds five vias into the In1 plane (1054.6 mm², one piece after the same opening).
- The X2 net attribute on each of the 234 pad flashes equals `PARTS` and `HEADERS`.

**DFM (check 13)**

- Tracks: 0.15 mm (421.5 mm), 0.2 mm (112.0 mm), 0.3 mm (18.2 mm), 0.4 mm (30.0 mm). None on the inner layers. No copper feature under 0.148 mm.
- Gap between nets: 0.1517 mm on F.Cu and B.Cu, 0.2005 mm on In1 and In2.
- Copper to edge: 0.3005 mm on all four layers.
- Annular ring: vias 0.149 mm to 0.150 mm (0.6 mm pad, 0.3 mm drill), header pins 0.35 mm, J1 slots 0.20 mm.
- Inner copper to plated holes: vias 0.3499 mm, component holes 0.5505 mm (In1) and 0.4004 mm (In2).
- Mask: 205 front and 33 back openings, every pad opened, narrowest dam 0.1996 mm, vias tented except the five in U1.57.
- Front silkscreen strokes 0.15 mm to 0.30 mm; nearest silkscreen to the board edge 0.200 mm; none outside the outline.

**Paste (check 14)**

- 167 of 167 assembled SMD pads other than U1.57 have an aperture of the pad's own shape at its position. No aperture lies off a pad. None on TP1 to TP4, J3, J4, J5. No plated hole under any aperture.

**BOM and CPL (check 16)**

- 43 designators, each once in both files; J3, J4, J5 and TP1 to TP4 in neither. The 43 LCSC codes and values equal the schematic file's `LCSC` and `Value` properties and `PARTS`. All parts on Top.
- 20 codes: 14 Basic, 6 Extended, all `componentProductType` 0 in the `parts/*.jlc.json` fetched 16 Nov 2026. Y1's stock 222, as the README says.
- Rotation: for 43 of 43 parts the EasyEDA footprint placed at the CPL position and rotation puts every pad on the board pad of the same number, worst offset 0.0000 mm, shapes equal, and no other multiple of 90° fits. Pad counts: 168 SMD pads, 4 slots.
- Pad 1, EasyEDA at the CPL against the Gerber flash:

| Part | EasyEDA pad 1 at CPL | Gerber pad 1 |
| --- | --- | --- |
| U1 | (-3.425, 1.600) | (-3.425, 1.600) |
| U2 | (-7.505, 5.970) | (-7.505, 5.970) |
| U3 | (7.735, 5.450) | (7.735, 5.450) |
| D1 | (-0.950, 11.951) | (-0.950, 11.951) |
| D2 | (6.250, -19.300) | (6.250, -19.300) |
| D3 | (-8.450, -19.000) | (-8.450, -19.000) |
| D4 | (4.900, 13.900) | (4.900, 13.900) |
| Y1 | (-2.800, -9.650) | (-2.800, -9.650) |

- D4, added after Gate 1: EasyEDA's symbol has pin 1 as "-" with the triangle pointing at it, so pad 1 is the cathode; `PARTS` puts V5 on pad 1 and VBUS_F on pad 2. Y1, changed after Gate 1: EasyEDA pads 1 and 3 are diagonal and carry XIN and XOUT_R, pads 2 and 4 ground.
- Board spec: 4 layers, green, lead-free HASL, 1.6 mm, 5 boards, Economic, top side. GUIDELINES' table has Economic taking 4-layer boards in green.

**Netlist (check 8)**

- 203 of 203 numbered board pads carry the net `PARTS`, `HEADERS` and `PADS` give them; 47 nets. The 6 unnumbered pads are J1's two pegs and U1's four paste windows.

**Current, thermal and signal (check 9)**

- VBUS: 0.3 mm, F.Cu only, 11.24 mm and 14.94 mm from the two pad pairs to F1, no via. At 0.4 A the longer run drops 10 mV. VBUS_F: 0.4 mm, 2.51 mm. V5: 0.4 mm, 9.52 mm on F.Cu to U3.3; 15.44 mm to J3.1 through one via at (3.92, 13.747), which carries the pin's 0.25 A.
- V1V1: 0.2 mm; pin 45 to C14 1.10 mm, to pin 23 7.60 mm, to pin 50 4.81 mm through 2 vias.
- 3.3 V: U3.2 has one via 0.75 mm away for 104 mA. Each IOVDD pin reaches a 3.3 V via within 1.21 mm to 2.91 mm of track.
- Capacitor to pin, routed on F.Cu: C5 1.25 mm, C6 1.25, C8 1.25, C9 1.25, C11 1.32 (pin 48) and 1.26 (pin 49), C12 2.16, C13 1.69, C14 1.10, C15 2.05, C16 3.32, C2 to U3.3 1.34 mm. Through the plane: C3 1.03 mm from U3.2, C4 3.25 mm, C19 1.77 mm from U2.8, C7 and C10 as in finding 14. Every capacitor's ground pad has a ground via within 0.66 mm to 0.82 mm.
- Crystal: all on F.Cu, 0.2 mm, no via, wholly over In1 ground. C17 and C18 each have a ground via at 0.75 mm.
- USB: all four nets on F.Cu, 0.2 mm, no via, wholly over In1 ground (0.000 mm² of the widened track footprint off the plane). Connector to chip 14.5 mm to 15.5 mm for D+ and 13.5 mm to 16.6 mm for D-. Gap 0.2 mm along the coupled run.
- QSPI: 5.81 mm (SD2) to 14.42 mm (SD3); SD0, SD1 and SD3 use 2 vias and B.Cu over the 3.3 V plane. The only breaks under them are their own antipads.

**Mechanical (check 10)**

- J3 at x = -10.16, J4 at x = 10.16: 20.32 mm apart (8 × 2.54), 12 pins each from y = 12.70 to -15.24 at 2.54 mm, pin 1 of each at the same y. The 27 holes of 1.0 mm are on the pad centres.
- J2: pads 1 to 4 at x = -1.5, -0.5, 0.5, 1.5, mouth towards the bottom edge. JST's side-entry front view has circuit 1 on the left looking into the mouth, which is x = -1.5: GND, 3V3, SDA, SCL.
- Bodies: no overlap, no body over another part's pad. Smallest gaps: C15 to R5 0.30 mm, C12 to C13 0.45 mm, C15 to Y1 0.47 mm, R11 to R12 0.50 mm. Round Y1: C15 0.47, C18 0.80, J5 0.98, R5 1.05, C17 1.30 mm.
- Buttons: SW1 and SW2 bodies 3.9 mm × 2.93 mm, 0.97 mm from J5's strip, 0.69 mm from R8.

**Silkscreen and renders (check 15)**

- Marks outside the body after the cut-back: U1 dot at (-4.0, 2.7) and corner triangle; U2 dot at (-8.27, 5.97), 0.15 mm from pad 1; D1 dot at (-1.67, 11.80); D2 and D3 chamfered at the cathode end (D4: finding 19); Y1 corner at (-3.45, -10.30) beside pad 1.
- Back: "rp2040-dev v0.1.0", 16 glyphs, mirrored for the back, equal to `VERSION` and the three file names. Nearest mask opening 2.86 mm.

**Release record and package (checks 19, 20)**

- `order/CHECKSUMS.txt` equals `shasum -a 256` of the three files.
- README against the board: 50 footprints, 43 placed, 3 headers, 4 test pads; 25.4 mm × 48 mm; signals, ground, 3.3 V, signals; TP1 on V5, TP2 on V3V3, TP3 on GND, TP4 on V1V1; F1's VBUS pad is the one nearer J1 (y = 13.65); header nets as the brief lists them.
- `docs/design.md` against the board: USB run and gap; C14, C15, C16 on pins 45, 23, 50; vias for pins 22, 48, 49 under the package.

## Not checked

- JLCPCB's rotation of each part on its reel against the EasyEDA footprint. The check places the footprint; the placement preview shows the part.
- JLCPCB's capabilities page and live stock on the day. I used GUIDELINES' table and the 16 Nov 2026 `parts/*.jlc.json`.
- The Qwiic pin order against SparkFun's document, and Abracon's ABM8-272-T3 sheet for Y1's pads. I used the order the brief gives and EasyEDA's symbol.
- IPC-2152 temperature rise; the widths are judged by resistance and voltage drop.
- U3's temperature on this copper (0.20 W, pad 2 on a 1.0 mm² island with one via, pad 1 on the front pour).
- USB impedance with a field solver, crystal start-up, and anything a built board would show.
- Mask slivers against JLCPCB's minimum, beyond the 0.1996 mm dam.
- Whether `scripts/v0.1.0_layout.sh` reproduces the released board, and the `pcb_work/` files.
- A 1:1 print or STEP fit of J1 and J2 with real plugs.
- Firmware: `firmware/` is empty.
