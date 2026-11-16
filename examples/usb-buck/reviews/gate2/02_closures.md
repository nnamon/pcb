# usb-buck v0.1.0: Gate 2 closures

16 Nov 2026. Each finding of `01_findings.md` with what was done. The fixes to the board (findings 1, 6, 11) changed silkscreen and two pads' zone connection; `pcb check --fab` was run after them (0 unwaived, read-back clean) and the order files released again. Nothing was sent back to the Gate 2 reviewer.

| Finding | Closed by |
| --- | --- |
| 1, J3's labels reversed | The text is "TX  NRST  SWIO  GND"; the bottom render shows GND at pin 1, the square pad |
| 2, empty verification record | Filled, with the waivers |
| 3, empty `CHECKSUMS.txt` | `scripts/package.py` writes it from `order/CHECKSUMS.txt` |
| 4, ordering step 1 | Now checks `order/` against the checksums and does not release again |
| 5, no schematic PDF, assembly drawing or full BOM; no designators | `docs/usb-buck_v0.1.0_schematic.pdf`, `docs/usb-buck_v0.1.0_BOM_full.csv`, and the placement drawing reissued with status RELEASED. The board still carries no designators; the README says so and points to the drawing |
| 6, marks under bodies | `hw/marks.json`: a dot left of U1's pin 1 and a bar past the cathode ends of D1 and D3, on F.SilkS |
| 7, C2 is no bypass at VIN | No change: C1 does it, 3.05 mm from the pin. `docs/design.md` does not claim more for C2 |
| 8, copper 0.2 mm from the unplated holes | No change: JLCPCB's limit, met. A metal standoff sits on mask over ground |
| 9, J1's slots shorter than twice their width | No change: they are JLCPCB's own footprint. In the README's assumptions |
| 10, board edge 0.52 mm past the maker's drawing | No change: the mouth is flush where the drawing has it 0.49 mm proud. In the README's assumptions and verification record; moving J1 means laying VBUS and both CC lines again |
| 11, no thermal relief on hand-soldered ground pins | `[[pad_override]]` thermal on J2.2 and J3.1 |
| 12, silkscreen gaps and strokes near 0.15 mm | No change: readable; `pcb check --fab` passes its 0.15 mm width rule |
| 13, silkscreen over six tented vias | No change: `pcb` warns of it (`silk-on-via`) |
| 14, ground pads sharing or lacking a via | No change: milliamp parts, except C4 and C5, which also have 1 mm of track to D3's anode |
| 15, C11 and TP5 0.6 mm from the edge | No change: no rail is broken off there (the README asks for rails outside the outline) |
| 16, screw heads near J2 and J3 | No change: an M2.5 pan head clears by 0.4 mm; no washer |
| 17, documents disagree | NOTES.md's loop figure, AGENTS.md's version and CHANGELOG.md corrected |
| 18, not tagged | Tagged with the commit that adds the example to the `pcb` repository; `TAGS.tsv` |
| 19, Gerbers carry no project name | No change: `pcb release` names the zip, not the files in it |
| 20, the VBUS waiver's wording | Reworded for the unequal branches |
