# usb-buck v0.1.0: Gate 2 findings

16 Nov 2026. Independent release review, GUIDELINES checks 7 to 16 and 18 to 20, on the files in `order/` and `hw/`. The reviewer had the files and no design reasoning, and ran neither `pcb` nor the project's scripts.

## Files read

- `order/usb-buck_v0.1.0_gerbers.zip` (11 files), `order/usb-buck_v0.1.0_BOM.csv`, `order/usb-buck_v0.1.0_CPL.csv`, `order/CHECKSUMS.txt`, `CHECKSUMS.txt`.
- `hw/usb-buck.kicad_pcb` (through pcbnew 10.0.8 in `pcb-ci:9-local`, on a copy), `hw/usb-buck.kicad_sch` (through `kicad-cli sch export netlist`, on a copy), `scripts/make_schematic.py` (`PARTS` and `PADS`, read as literals, not run).
- `parts/*.easyeda.json` and `parts/*.jlc.json` for the 31 LCSC codes in `PARTS`.
- `pcb.toml`, `README.md`, `docs/design.md`, `NOTES.md`, `CHANGELOG.md`, `TAGS.tsv`, `AGENTS.md`, `scripts/v0.1.0_layout.sh`, `reviews/gate1/01_findings.md`, `reviews/gate1/02_closures.md`.
- `docs/usb-buck_v0.1.0_top.png`, `docs/usb-buck_v0.1.0_bottom.png`, `docs/placement/usb-buck_v0.1.0_placement_sheet1.png`.

## Documents used

| Subject | Document |
| --- | --- |
| U1 layout | TI TPS54331 datasheet SLVS839H, revised October 2023, section 8.4 and Figure 8-16 (text supplied) |
| J1 board edge and holes | HRO drawing TYPE-C-31-M-12, rev A, 2020-12-08 (Gate 1's copy from LCSC C165948) |
| J2 body and pin offset | KEFA drawing KF301-5.0, rev A, 21.03.13 (Gate 1's copy from LCSC C474881) |
| Fab limits not in GUIDELINES' table | JLCPCB "PCB Manufacturing & Assembly Capabilities", jlcpcb.com/capabilities/pcb-capabilities, read 16 Nov 2026, no revision printed |
| Track current | IPC-2221 external-layer formula, 1 oz copper (IPC-2152 charts were not used) |

## Scripts

All under `/private/tmp/claude-501/-Users-amon-projects-pcb/a4ecf4e0-8aa0-40f6-95e1-899096d65cba/scratchpad/gate2-usb-buck/`. `gerbers/` holds the unzipped Gerber set, `out/` each script's output and the renders, `ds_img/` the two drawings as images.

- `scripts/g2lib.py`: the reviewer's Gerber and Excellon reader. It fills regions by the nonzero winding rule: it nodes the contour, cuts it into faces and keeps each face whose winding number is not zero. It uses no `buffer(0)` and no `make_valid`.
- `scripts/dump_board.py`: pads, nets, tracks, vias, zones, courtyards and silkscreen fields from the board file, with pcbnew.
- `scripts/connectivity.py`: check 12. `scripts/dfm.py`: checks 11 and 13. `scripts/paste.py`: check 14.
- `scripts/bomcpl.py`: checks 8 and 16. `scripts/schnet.py`: KiCad's netlist against `PARTS` and the board.
- `scripts/power.py`, `scripts/pour.py`: check 9. `scripts/mech_silk.py`, `scripts/silk_detail.py`, `scripts/polmarks.py`: checks 10 and 15.
- `scripts/render.py`, `scripts/render_silk.py`: renders from the Gerbers. `scripts/run.sh`: runs a script inside `pcb-ci:9-local`.

The Gerber frame has its origin at the board centre with y up: Gerber (x, y) = (KiCad x − 44, 35 − KiCad y). Every coordinate below is in that frame, in mm.

## Scope

- Check 11: 11 of 11 files in the zip.
- Check 12: 2 of 2 copper layers, 64 of 64 plated holes, 156 of 156 pad-layer instances (128 with a net).
- Check 13: every island pair on each copper layer, 70 of 70 holes, both masks, both silkscreens.
- Check 14: 119 of 119 SMD pads of the 39 assembled parts, and every pad of J2, J3, TP1 to TP5.
- Check 16: 39 of 39 CPL rows and 29 of 29 BOM lines. J2 and J3 were placed the same way for the body check.
- Check 8: 134 of 134 numbered pads, three ways (board against `PARTS`, schematic against `PARTS`, board against schematic).
- Check 9: every track and via of VBUS, V5, PH, V3V3, GND, V5_F and V3V3_MCU; 35 pad-to-pad distances; the nearest three ground vias of 28 ground pads.
- Check 10: 46 of 46 body pairs, 46 of 46 courtyards, 4 of 4 mounting holes, J1 and J2 against the makers' drawings.
- Check 15: both silkscreen layers; 9 of 9 polarised parts; both project renders.
- Checks 19 and 20: every file in `order/`, both checksum files, and the README, `docs/design.md`, `NOTES.md`, `CHANGELOG.md`, `TAGS.tsv` and `AGENTS.md` against the board.

## Findings

1. SHOULD-FIX: J3's bottom labels run in the reverse order to its pins. Where: B.Silkscreen, the text "GND  SWIO  NRST  TX" (`pcb.toml` `[[text]] name = "j3-pins"`). Evidence: J3 pin 1 (GND, square pad) is at x = −16.81, pin 2 (SWIO) at −14.27, pin 3 (NRST) at −11.73, pin 4 (UTX) at −9.19. In the Gerber the glyph groups sit at x = −18.76 to −17.24 (two glyphs, "TX"), −16.68 to −13.74 ("NRST"), −13.15 to −10.18 ("SWIO") and −9.62 to −7.24 (three glyphs, "GND"). Seen from the bottom, "GND" is over the UTX pin and "TX" beside the GND pin; `docs/usb-buck_v0.1.0_bottom.png` shows the same. A probe wired by the labels puts its ground on PD5 and SWIO on NRST, so acceptance test 5 fails. The text is mirrored for the bottom, which reverses a row label written in top-view order. Fix: write the string as "TX  NRST  SWIO  GND", or place four labels each at its own pin's x, then read the label positions back against the pad positions. J2's two labels are right ("3V3" at y = 1.5 by pin 1, "GND" at y = 6.5 by pin 2).

2. SHOULD-FIX: the README's verification record is an empty table. Where: `README.md`, "Verification record". Evidence: the table has a header row and no rows. Check 19 asks for each check with its script or reviewer, date and result, the Gate 1 findings with their closures, and the waivers with their reasons. The VBUS width waiver and the `silk_edge_clearance` allowance exist only in `pcb.toml`. Fix: fill the table for checks 1 to 16, link `reviews/gate1/` and `reviews/gate2/`, and copy the two waivers with their reasons.

3. SHOULD-FIX: the package's `CHECKSUMS.txt` is empty. Where: `CHECKSUMS.txt` at the project root, 0 bytes. Evidence: GUIDELINES' package layout and this project's `AGENTS.md` both put the SHA-256 of every file in `order/` there. `order/CHECKSUMS.txt` has the three hashes and they match. Fix: write the three hashes to the root file, or delete it and name `order/CHECKSUMS.txt` in `AGENTS.md` and the README.

4. SHOULD-FIX: ordering step 1 tells the reader to make new order files. Where: `README.md`, "Ordering steps", step 1: "Run `pcb parts --live`, then `pcb release -o order`". Evidence: a new release writes new Gerbers, BOM and CPL over the reviewed ones, and nothing in the steps compares them with `order/CHECKSUMS.txt`. Check 12 asks for the connectivity check again after any export. Fix: make step 1 "check `order/` against `order/CHECKSUMS.txt`, then upload `order/usb-buck_v0.1.0_gerbers.zip`", and keep `pcb parts --live` as the stock check of check 21.

5. SHOULD-FIX: the package has no schematic PDF and no assembly drawing, and the board carries no designators. Where: `docs/`. Evidence: `docs/` holds two renders, `design.md` and `placement/`. GUIDELINES lists `<board>_v<x.y.z>_schematic.pdf`, `_assembly.pdf` and `_BOM_full.csv`. The top silkscreen names only TP1 to TP5; the other 41 parts have no reference on either side. The one drawing with designators, `docs/placement/usb-buck_v0.1.0_placement.pdf`, is titled "placement proposal", status "PROPOSAL", note 1 "placement for Gate 1 review; parts and values may still change". The README's tests and bring-up name parts by designator (D4, F1, R12). Fix: export the schematic PDF, reissue the placement drawing as the released assembly drawing with polarity marks, and add the full BOM.

6. SHOULD-FIX: the pin-1 and cathode marks of U1, D1 and D3 are under the parts' bodies. Where: F.Silkscreen at U1, D1, D3. Evidence, against JLCPCB's body outlines (layer 99): U1's dot is at (−3.02, 8.78), inside the body (x −4.0 to 0.0, y 4.5 to 9.5), and the silkscreen left outside the body is the same on both halves (0.46 mm² and 0.46 mm²). D1's bar is inside the body; outside it 0.44 mm² at the cathode half, 0.49 mm² at the other. D3's bar is inside; outside 0.84 mm² and 0.88 mm². Check 15 asks for marks outside the package body. U2 has a second dot outside at (−8.56, −9.87), D2 a dot outside at (−14.80, 3.67), and D4 to D6 a chamfered outline end at the cathode. Fix: add a dot outside U1's body beside pin 1 (left of x = −4.0, clear of the pad at (−4.705, 8.905)), and a mark outside the body at the cathode ends of D1 and D3.

7. NOTE: C2 does not act as a bypass at U1's VIN pin. Where: C2, R6, U1 pin 2. Evidence: C2 pad 1 reaches U1 pin 2 through R6 pad 1 and a tee on the F1 to C1 track: 1.5 mm + 1.6 mm of 0.4 mm track, then 1.2 mm + 3.1 mm of 0.6 mm track, 7.4 mm in all, upstream of C1. C2 pad 2 is 7.0 mm from U1 pin 7 and its nearest ground via is 1.12 mm away. `pcb.toml`'s `near` rule for C2 (6.0 mm) passes on the 5.21 mm centre distance. C1 (10 µF, 3.05 mm from pin 2) does the bypassing.

8. NOTE: copper is 0.200 mm from every non-plated hole, which is JLCPCB's limit with no margin. Where: H1 to H4 (2.7 mm) and J1's two 0.6 mm pegs, both layers. Evidence: the GND pour is 0.200 mm from each of the 6 holes on F.Cu and B.Cu; JLCPCB's capabilities page gives 0.2 mm for NPTH to track. A screw head or a metal standoff sits on solder mask over that pour, which is ground.

9. NOTE: J1's plated slots are shorter than twice their width. Where: `plot-PTH.drl`, tool T2. Evidence: two slots 0.8 mm × 1.2 mm and two 0.8 mm × 1.5 mm, from JLCPCB's own footprint for C165948. JLCPCB's page asks for a slot length of at least twice the width, and HRO's drawing gives 0.6 mm × 1.4 mm and 0.6 mm × 1.7 mm. JLCPCB may send an engineering question. Annular ring at the slots is 0.20 mm against JLCPCB's 0.18 mm minimum.

10. NOTE: the board edge at J1 is 0.52 mm further out than HRO's drawing puts it. Where: J1, left edge. Evidence: HRO's layout gives 5.79 mm from the peg centres to "PCB edge". The pegs are at x = −17.694, so the drawing's edge is x = −23.484; the board's is −24.000. The shell's mouth is at −23.974 by the drawing (2.60 mm in front of the front lugs at −21.374) and −23.994 by JLCPCB's body outline, so the mouth is flush with the edge within 0.03 mm, where HRO has it 0.49 mm past the edge. The README lists the overmold clearance as an assumption. Moving J1 0.5 mm towards the edge would match the drawing.

11. NOTE: the ground pins of the two hand-soldered connectors join both pours with no thermal relief. Where: J2 pin 2 at (20.4, 6.5), J3 pin 1 at (−16.81, −12.6). Evidence: `pcb.toml` `[[zone]] connect = "solid"`, and the Gerbers show no spokes. They take more heat than the other pins.

12. NOTE: silkscreen pieces sit closer than 0.15 mm in places, and the bottom text has strokes under 0.15 mm. Where: both silkscreens. Evidence: closing the top silkscreen by 0.15 mm fills 57 gaps over 0.002 mm², the largest between J2's and R12's outlines at (18.59, −1.19) and between U2's and R13's at (−1.53, −6.00). The same test fills 54 on the bottom, inside and between glyphs. An opening of 0.15 mm removes 12 parts of the bottom text (largest 0.019 mm² at (−7.70, −10.23), in "GND"), an opening of 0.14 mm removes 3 (in the version text), and 0.13 mm removes none. Top silkscreen lines are 0.15 mm or wider. The print stays readable; gaps may fill.

13. NOTE: top silkscreen crosses six tented vias. Where: (18.0, 5.0), (18.0, 9.0), (22.0, 9.0) under J2's outline, (−2.0, 9.0) at U1, (3.375, 2.625) at C6, (−1.681, −5.329) at U2. No silkscreen is over a mask opening or an open hole.

14. NOTE: some ground pads share or lack a via of their own. Where and evidence: C4 pad 2 and C5 pad 2 share the via at (8.6, 3.2), 0.77 mm from each. C11 pad 2 is alone on a 6.7 mm² piece of top pour joined to ground by the one via at (1.5, −14.2); U3 pin 1 is on the main pour with its nearest via 3.45 mm away. C6 pad 2 and R4 pad 2 are on a 17.8 mm² piece joined by the one via at (3.375, 2.625). U2 pin 7 and C10 pad 2 join on the top pour through a neck between 0.4 mm and 0.5 mm wide, with the nearest via 2.76 mm away. All carry milliamps except C4 and C5, whose ground also runs on 1.0 mm track to D3's anode.

15. NOTE: C11 and TP5 are 0.6 mm from the bottom edge. Where: C11's body reaches y = −14.4 and its V3V3_MCU pad copper is 0.55 mm from the edge; TP5's pad is 0.65 mm from it. A ceramic capacitor this near a routed edge can crack if the board is broken from a rail there.

16. NOTE: an M2.5 pan head (5.0 mm) clears J3 and J2 by 0.4 mm to 0.5 mm, and a washer does not fit. Where: H3 and H2. Evidence: H3's centre is 2.92 mm from J3's body and H2's 3.00 mm from J2's. H1 has 5.53 mm to J1 and H4 3.25 mm to TP3's pad.

17. NOTE: three documents disagree with the board or each other. `NOTES.md` gives U1's input loop as 14.9 mm and `docs/design.md` as 11.7 mm. `AGENTS.md` says to install `pcb` 0.11 and `pcb.toml` pins 0.12. `CHANGELOG.md` has one line for 0.1.0 and none of the Gate 1 changes (five values, two MCU pins, TP5), which GUIDELINES asks it to list.

18. NOTE: the release is not tagged. Where: `TAGS.tsv`, whose one data line is "0.1.0" with no commit and no message; `git status` shows `examples/usb-buck/` untracked. Check 19 asks for a tag. `hw/usb-buck.rejected.kicad_pcb` and its two project files are also in `hw/`.

19. NOTE: the Gerber files inside the zip carry no project name or version. Where: `plot-F_Cu.gbr` and the other ten; `plot-job.gbrjob` has ProjectId "plot", revision "rev?". The zip's name and the bottom silkscreen text carry the version. JLCPCB reads the layers from the X2 file functions, which are right.

20. NOTE: the VBUS waiver's wording differs from the copper in two details. Where: `pcb.toml` `[[waiver]] item = "VBUS F.Cu"`. Evidence: the track from pad B4A9 widens to 0.5 mm, not 0.6 mm, for 1.5 mm to its two vias. The two branches are unequal: 4.8 mΩ from A4B9 on the top, about 10 mΩ from B4A9 through four vias and 9.0 mm of bottom track, so copper alone would put about 1.0 A of 1.5 A through A4B9's 0.3 mm neck. Contact resistance evens this out, and 0.3 mm carries 1.0 A at a 10 °C rise, so the waiver stands.

## Checked and found right

Check 11, Gerber set:

- 11 files: `F_Cu`, `B_Cu`, `F_Mask`, `B_Mask`, `F_Silkscreen`, `B_Silkscreen`, `F_Paste`, `Edge_Cuts`, `PTH.drl`, `NPTH.drl`, the job file. No bottom paste, and no part is assembled there.
- Outline: 4 segments, every endpoint used twice, 48.000 mm × 30.000 mm.
- All Gerbers `FSLAX46Y46`, `MOMM`; both drill files `METRIC`. All 64 plated holes fall inside a copper flash on both layers, so the drill and Gerber origins agree. The CPL uses the same origin (check 16).

Check 12, connectivity:

- F.Cu 51 islands, B.Cu 9. The four top pour regions and the bottom pour are single contours with cut-in lines (9 and 12 holes) and fill correctly by winding number.
- 0 opens, 0 shorts across 27 nets. 0 plated holes touching more or fewer than one island per layer. 0 islands without a pad.
- All 128 netted pad instances are at least 98 % covered by one island. 16 pad instances have no net (8 on U2, 8 on J1) and touch no other copper.
- The Gerbers' own `.N` attributes agree with the rebuilt nets on every object.

Check 13, DFM:

- Tracks: 0.15, 0.30, 0.40, 0.50, 0.60, 0.70, 1.00, 1.20 mm; none under 0.15 mm. No copper narrower than 0.15 mm on either layer.
- Gaps: smallest 0.1517 mm on F.Cu (CC1_S to CC2_S at (−7.93, −3.26)), 0.2141 mm on B.Cu (EN to V5). None under 0.15 mm.
- Copper to edge: 0.3005 mm on both layers; no copper outside the outline.
- Annular ring: vias 0.149 to 0.150 mm (54), J1 slots 0.200 mm (4), J3 0.300 mm (4), J2 0.400 mm (2).
- Hole to hole between nets: smallest 0.733 mm (J1 lug slot to J1 peg). Same-net smallest 0.538 mm (the VBUS via pair).
- Via drills within 0.15 mm of an SMD pad: 0. Via pads within 0.10 mm of an SMD pad: 0.
- Mask: every pad fully opened on its side; no via opened; smallest dam 0.200 mm (J1's pad row).
- Silkscreen: over mask openings 0.000 mm²; nearest opening 0.051 mm (R8). Nearest edge 0.163 mm (C11's outline); none outside the outline.

Check 14, paste: 119 apertures, one per SMD pad of the 39 assembled parts, each 1:1 with its pad. None on TP1 to TP5, J2, J3, or J1's four through-hole lugs.

Check 16, BOM and CPL:

- 39 designators, each once in both files; J2, J3, TP1 to TP5 and H1 to H4 absent. 29 BOM lines: 22 Basic, 2 Preferred Extended, 5 Extended, as the README says.
- LCSC code, value and JLCPCB footprint name equal to the schematic's and `PARTS` on all 39.
- CPL position equals the footprint origin in the Gerber frame on all 39 (largest difference 0.0000 mm). All rows "Top".
- Rotation: with JLCPCB's footprint placed at the CPL position and turned counter-clockwise by the CPL rotation, every pad lands on the board pad of the same number, largest error 0.0000 mm, for 39 of 39. For each part only the CPL's rotation of the four fits, the two-pad parts included. J1 has 16 EasyEDA pads against 18 on the board; the other two are its unnumbered pegs.

Pad 1 of the polarised parts, at the CPL rotation and turned a further 180°:

| Part | Board pad 1 | JLCPCB pad 1 at CPL rotation | At CPL + 180° |
| --- | --- | --- | --- |
| U1 | (−4.705, 8.905) BOOT | 270°: (−4.705, 8.905) | (0.705, 5.095) |
| U2 | (−7.925, −9.871) | 0°: (−7.925, −9.871) | (−2.075, −4.129) |
| U3 | (−0.635, −10.650) GND | 180°: (−0.635, −10.650) | (1.835, −12.550) |
| D1 | (−10.635, 2.000) V5 | 0°: (−10.635, 2.000) | (−7.365, 2.000) |
| D2 | (−14.649, 2.950) CC1 | 270°: (−14.649, 2.950) | (−12.351, 1.050) |
| D3 | (4.200, 10.700) PH | 270°: (4.200, 10.700) | (4.200, 6.300) |
| D4 | (14.900, −2.500) GND | 0°: (14.900, −2.500) | (17.100, −2.500) |
| D5 | (2.450, −6.000) LED_A_A | 180°: (2.450, −6.000) | (4.550, −6.000) |
| D6 | (4.600, −3.000) GND | 180°: (4.600, −3.000) | (2.400, −3.000) |

Check 8, netlist: board against `PARTS` 134 of 134 pins; KiCad's netlist of the schematic against `PARTS` 134 of 134; board against that netlist 134 of 134. 27 nets on each side. H1 to H4 are on the board and in neither list.

Check 9, current and layout:

- VBUS (`carries` J1, F1: right). A4B9: 0.78 mm at 0.3 mm, then 6.1 mm at 0.6 mm on the top to F1. B4A9: 0.88 mm at 0.3 mm, 1.5 mm at 0.5 mm, two vias, 9.0 mm at 0.6 mm on the bottom, two vias, 1.8 mm at 0.6 mm. 0.6 mm carries 1.65 A at a 10 °C rise.
- V5 (`carries` F1, C1, U1: right). F1 to C1 2.96 mm and C1 to U1 pin 2 3.13 mm, both 0.6 mm, no via. The 0.4 mm branches go to D1, D2, R6, C2, TP1 and, through one via each end, to R8 (20 mA).
- PH (`carries` U1, D3, L1: right). U1 pin 8 to D3 4.2 mm at 0.7 mm (1.85 A at 10 °C against 1.8 A), D3 to L1 4.0 mm at 1.2 mm, no via. Island area 22.7 mm², of which L1's pad is 12.6 mm². The bottom pour is unbroken under it.
- V3V3 (`carries` L1, C4, C5, J2: right). L1 to C4 5.35 mm, C4 to C5 2.0 mm, C5 to J2 8.6 mm, all 1.0 mm, no via. The 0.4 mm tracks are the branches to R3, R11, R12 and TP2.
- GND (`carries` list: right). D3 anode to U1 pin 7: 3.74 mm of 0.6 mm track plus pour. D3 to C4 and C5: 1.0 mm track with vias at (5.85, 5.35), (7.0, 5.03), (8.6, 3.2). C4 pad 2 to J2 pin 2 on the top pour through necks of 2.0 mm or more. J1's four lugs and J2 pin 2 are plated through both pours.
- Regulator against SLVS839H 8.4.1 (centre to centre): C1 to VIN 3.05 mm; C3 to BOOT and to PH 2.56 mm; D3 cathode to PH 3.93 mm; L1 to PH 7.02 mm; L1 to C4 5.35 mm; C8 to SS 1.60 mm. C1 pad 2 is not next to D3's anode (11.9 mm) or U1 pin 7 (8.5 mm), since VIN and GND are on opposite sides of the SOIC. Its return is a via 0.53 mm and one 0.90 mm from its pad, the bottom pour, and a via 0.53 mm from pin 7, which meets GUIDELINES' via-at-each-end rule. Four vias are under or beside U1 for heat.
- Decoupling: C10 to U2 pin 9 2.33 mm (2.4 mm of 0.15 mm track); C9 to U3 pin 3 2.16 mm; C11 to U3 pin 2 2.06 mm.
- The VBUS waiver: see finding 20.

Check 10, mechanical:

- J1: lugs, pegs and pad row match HRO's layout (pegs 5.80 mm apart, lugs 8.65 mm, rows 4.18 mm). Mouth 0.006 mm inside the left edge by JLCPCB's outline.
- J2: body 16.4 to 24.0 in x, flush with the right edge, pins 3.6 mm from the edge. KEFA's drawing puts the pins 4.0 mm from the back face of a 7.6 mm body, so the 3.6 mm face is the wire entry and it is the one at the edge. The silkscreen's two entry marks face the edge.
- J3: body 1.15 mm from the bottom edge, pins on a 2.54 mm pitch, no other body within 0.5 mm.
- Holes: four 2.7 mm non-plated holes 3.00 mm from both edges, 1.65 mm of board to the edge, on a 42.00 mm × 24.00 mm pitch. Nearest copper that is not ground: 4.95 mm (V3V3 at H2).
- Bodies (JLCPCB layer 99): no two within 0.5 mm; none over another part's pads; none outside the outline. Courtyards: 46, no overlap.

Check 15, silkscreen and renders:

- "usb-buck v0.1.0" on the bottom, 1.03 mm high, mirrored for the bottom, and equal to the version in the file names, `VERSION` and `pcb.toml`.
- TP1 to TP5 labels 0.80 mm high with 0.15 mm strokes, each nearest its own pad (0.12 mm), none over a body.
- D4, D5, D6: the chamfered end of the outline is at the cathode pad on all three. U2 and D2 have a dot outside the body at pin 1.
- `docs/usb-buck_v0.1.0_top.png` and `_bottom.png` agree with the reviewer's renders from the Gerbers.

Checks 19 and 20:

- `order/CHECKSUMS.txt`: three hashes, all equal to `shasum -a 256` of the files.
- README summary: 48 mm × 30 mm, 2 layers, 46 footprints (39 + 2 + 5), 4 holes, 29 BOM lines. All agree with the files.
- `docs/design.md` against the board: R3 4.7 kΩ, R4 1.5 kΩ, R5 12 kΩ, R9 and R10 4.7 kΩ; U2 pin 13 EN, pin 11 LED_B, pin 12 LED_A, and the other seven pins in its table; TP5 on V3V3_MCU; the five layout distances (3.1, 2.6, 3.9, 7.0, 5.3 mm). All agree.
- README ordering steps 2 to 7 name the files that are in `order/`.

## Not checked

- Datasheet pin functions of each part. Gate 1 did; this review only checked that pad numbers and nets carry through.
- Whether JLCPCB places by the EasyEDA footprint's origin and zero rotation. The rotation check assumes it, as the brief states; JLCPCB's placement preview was not seen.
- Live stock, price and library type, and the Economic assembly capabilities table on the day. The figures are those in `parts/*.jlc.json`, fetched 2026-11-16.
- JLCPCB's upload preview and its own DFM.
- IPC-2152. Track currents use the IPC-2221 formula; via current uses GUIDELINES' 1 A per 0.3 mm via.
- Loop stability, ripple, switching spikes, temperatures. Nothing was simulated or measured.
- Which face of the KF301 is the wire entry beyond the drawing's right side view; its two side views are drawn alike. No part was to hand.
- The USB-C plug overmold's clearance at a flush mouth. No Type-C specification figure was read.
- Part heights and 3D clashes. Bodies are JLCPCB's flat outlines.
- Check 17, firmware: there is none. Check 21, order day.
- `pcb_work/`, `hw/usb-buck.rejected.kicad_pcb`, and the output of `pcb check`.
