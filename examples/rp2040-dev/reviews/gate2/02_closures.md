# rp2040-dev v0.1.0: Gate 2 closures

16 Nov 2026. Each finding of `01_findings.md` with what was done. The fixes changed the board (findings 2 to 6 and 11); `pcb check --fab` was run after them (0 unwaived, read-back clean) and the order files released again. Nothing was sent back to the Gate 2 reviewer.

| Finding | Closed by |
| --- | --- |
| 1, J1 0.51 mm inside the maker's drawing | No change: the mouth is flush, which GUIDELINES allows. In the README's assumptions and verification record; moving J1 means laying VBUS, both CC lines and the pair's first millimetre again |
| 2, no thermal relief | `[[pad_override]]` thermal on J3.2, J3.12, J4.2, J4.12, J5.2 and J3.3 |
| 3, copper 0.2 mm from J1's peg holes | Two `[[keepout]]` entries: no pour within 0.35 mm of either hole, on every layer |
| 4, 50 % paste on U1's pad | Windows 1.2 mm on 0.6 mm webs: 60 %, each via's hole 0.15 mm from a window. 65 % would put the holes under paste; stated in the README |
| 5, vias touching or near pads | 18 vias moved 0.15 mm clear (`scripts/v0.1.0_via_moves.json`). Measured again afterwards: at C2 pad 2 and C4 pads 1 and 2 the via's copper still touches the pad, and seven more vias are 0.07 mm to 0.146 mm from a pad (C19 pad 1 the nearest), shut in by tracks or by a second pad on the other side. Stated in the README with what makes it acceptable. `scripts/v0.1.0_fanout.py` now keeps 0.15 mm |
| 6, no text on the front | The names are on the back, where nothing is fitted: all 24 header pins, the SWD pins, both buttons, three test pads, the I2C socket and the version. The front has no room between the parts. No designators; the README says so |
| 7, empty verification record | Filled, with the waivers and departures |
| 8, ordering step 1 | Now checks `order/` against the checksums and does not release again |
| 9, checksums, tag, commit | `CHECKSUMS.txt` written by `scripts/package.py`; tagged with the commit that adds the example to the `pcb` repository |
| 10, schematic PDF, assembly drawing, full BOM | Added; the placement drawing is reissued with status RELEASED |
| 11, version text's gaps | Cap height 1.3 mm, moved to the foot of the back |
| 12, R3 and R4 7 mm from the chip; pair about 105 Ω | In the README's assumptions |
| 13, XIN twice as long as XOUT | No change: 0.4 pF, inside the allowance |
| 14, `docs/design.md` on decoupling | Corrected: where C7, C10 and C11 are and how the plane feeds pins 48 and 49 |
| 15, J2's body 0.83 mm from the edge | The `[[edge]]` rule's limit and reason corrected |
| 16, 21 BOM rows | The README says 20 codes in 21 rows |
| 17, the job file's stack-up | No change: JLCPCB orders from its form. `pcb release` writes the file as KiCad plots it |
| 18, no paste on J1's lugs | Asked for in the assembly remark; in the README's assumptions |
| 19, marks under bodies, silkscreen near pads | Marks added outside D4 and J2 (`hw/marks.json`). The outlines near pads are JLCPCB's footprints' |
| 20, antipads merging beside the RP2040 | No change: no USB or crystal track crosses them |
| 21, hole spacing 0.009 mm over the rule | No change: over JLCPCB's 0.5 mm |
| 22, changelog | Gate 1, layout and Gate 2 changes listed |
| 23, D1's open rail pin | In the README's assumptions |
