# usb-buck

Status: v0.1.0, an example project in the `pcb` repository. Not ordered and not built; nobody plans to order it.

A USB-C powered 3.3 V supply for the bench: 5 V in, 3.3 V at up to 1.5 A on a screw terminal, with a CH32V003 that can switch the output, read it, and read how much current the USB source offers. It exists to show a board taken through `pcb` from `pcb new` to `pcb release`, and the files here are the ones those commands made.

## Renders

The board as it will look made, from `pcb render --look`: the front, with USB-C on the left, the regulator along the top, the screw terminal on the right, and the back, with the labels.

| Front | Back |
| --- | --- |
| ![usb-buck front](docs/usb-buck_v0.1.0_top.png) | ![usb-buck back](docs/usb-buck_v0.1.0_bottom.png) |

The copper, from `pcb render`: front tracks in red, back tracks in blue, each pad named with its net.

![usb-buck copper](docs/usb-buck_v0.1.0_copper.png)

## Requirements brief

| Item | Requirement |
| --- | --- |
| Function | Regulate USB 5 V down to 3.3 V for a load on a two-way screw terminal |
| Input | USB-C receptacle, 5 V only, no data. The board asks for 5 V with 5.1 kΩ on CC1 and CC2. It starts by 4.5 V at the connector and runs from 5.5 V down to 4.4 V |
| Output | 3.14 V to 3.48 V (3.3 V −5 %, +5.5 %), 0 A to 1.5 A, ripple under 30 mV peak to peak at 1.5 A. J2 is an output only |
| Source current | 1.31 A at full load from a 4.4 V input, so the source has to offer 1.5 A or 3 A. The MCU can read the offer from the CC lines; enforcing it is firmware's job. The regulator starts 4 ms after the input passes 4.1 V, before any firmware runs, so with a blank MCU a 1.5 A load draws 1.31 A from whatever the source is |
| Protection | A fuse and a clamp at the input, ESD protection on the CC lines, an under-voltage lockout that stops the regulator below 3.7 V to 4.05 V in. Under load the output sags before the lockout acts (`docs/design.md`); turning a loaded output off cleanly is firmware's job |
| Supervisor | An MCU, powered whenever USB is, that can turn the output off, read the output voltage and both CC lines, read a button and light two LEDs. Programmed over a four-pin header |
| Indication | One LED on the 3.3 V output that needs no firmware |
| Size and mounting | 48 mm × 30 mm, four M2.5 holes, connectors on the two short edges |
| Environment | Indoors on a bench, 0 °C to 40 °C |
| Quantity and cost | Five boards, JLCPCB two-layer with Economic assembly, parts from JLCPCB's library |
| Out of scope | Firmware (the board regulates with a blank MCU), an enclosure, USB Power Delivery, any input above 5.5 V |

Acceptance tests, on each built board:

1. With 5.0 V at J1 and no load, J2 reads 3.14 V to 3.48 V and D4 lights, with the MCU blank.
2. With a 2.2 Ω load (1.5 A), J2 stays within 3.14 V to 3.48 V and the ripple is under 30 mV peak to peak. Record the ripple at no load and at 50 mA too: the regulator skips pulses there and its datasheet gives no figure.
3. With TP4 held to ground, the output falls to 0 V; released, it returns.
4. With no load and a bench supply on TP1 and TP3 lowered from 5.0 V, the output turns off between 3.5 V and 4.15 V, and raised again it turns on between 3.9 V and 4.5 V.
5. With USB power at J1 (J3 carries no supply), a WCH-LinkE on J3 reads the MCU's ID.
6. The input current with no load is under 20 mA.

## Summary

| | |
| --- | --- |
| Size | 48 mm × 30 mm, 1.6 mm, 2 layers |
| Parts | 46 footprints: 39 placed by JLCPCB, 2 fitted by hand (J2, J3), 5 test pads; and 4 mounting holes |
| BOM lines | 29: 22 Basic, 2 Preferred Extended, 5 Extended |
| Circuit | TPS54331 buck (5 V to 3.3 V, 570 kHz), CH32V003F4P6 on an XC6206 3.3 V regulator |
| Limits | J2 is an output only: a supply or a charged load on J2 with no USB reaches J1's VBUS at about 2.7 V through U1's switch, and a USB host then sees voltage on a port it has not turned on |

The five Extended parts, each a loading fee, and why each is here:

| Part | Why no Basic part does |
| --- | --- |
| J1, TYPE-C-31-M-12 (C165948) | JLCPCB has no Basic USB-C receptacle |
| U2, CH32V003F4P6 (C5187096) | no Basic MCU in a package this small |
| L1, 6.8 µH 3.9 A (C354631) | no Basic power inductor |
| F1, 2 A 1206 fuse (C3105) | no Basic chip fuse |
| D2, USBLC6-2SC6 (C2827654) | no Basic two-line ESD array |

[`docs/design.md`](docs/design.md) gives every value on the schematic and the sum behind it. The schematic is written by [`scripts/make_schematic.py`](scripts/make_schematic.py), whose part list is the readable source of the circuit, and [`scripts/v0.1.0_layout.sh`](scripts/v0.1.0_layout.sh) is every layout step in order.

## Fabrication notes

FR-4 TG135, 1.6 mm, 2 layers, 1 oz copper, lead-free HASL, green mask, white ink-jet silkscreen, IPC-A-610 Class 2. Nothing differs from JLCPCB's defaults.

## Ordering steps

This board is an example and is not for ordering: Gate 1 ran after the layout (its findings changed five part values, two MCU pins and added a test pad, on the routed board), and nobody has checked a built board. If you build it anyway:

1. Check `order/` against `CHECKSUMS.txt` (`sha256sum -c CHECKSUMS.txt` from this folder) and run `pcb parts --live` for stock on the day. Do not run `pcb release` again: it writes new files over the reviewed ones. Upload `order/usb-buck_v0.1.0_gerbers.zip`. JLCPCB should detect 2 layers, 48 mm × 30 mm.
2. PCB options: Remove Mark. Everything else default.
3. PCB remark: "Please do not add tooling holes, order numbers or marks inside the board outline."
4. Assembly: Economic, top side, 5 boards, Confirm parts placement: Yes.
5. Assembly remark: "J1 (USB-C) sits flush with the board edge. Rails outside the outline, no tooling holes inside. J2 and J3 are not to be fitted."
6. Upload `usb-buck_v0.1.0_BOM.csv` and `usb-buck_v0.1.0_CPL.csv`. In the placement preview check U1, U2, U3, D1, D2, D3 and the three LEDs.
7. Solder J2 (wire entry towards the board edge) and J3 by hand.

## Expected costs

Five Extended parts at about $3 each. No other option differs from the default.

## Verification record

All on 16 Nov 2026. The check numbers are GUIDELINES'. Gate 2 measured the files released before its own findings were fixed; the fixes changed bottom and top silkscreen and gave two ground pads thermal spokes, and after them only `pcb check --fab` was run again.

| Check | By | Result |
| --- | --- | --- |
| 1 to 6, schematic | Gate 1 reviewer, own scripts ([`reviews/gate1/`](reviews/gate1/)) | 0 blockers, 9 should-fix, 14 notes; all closed in `02_closures.md` |
| 6, ERC | `pcb check`, and the Gate 1 reviewer with kicad-cli | 0 electrical violations; every symbol pin is typed passive, so ERC proves connectivity only |
| 7, DRC | `pcb check`, KiCad's DRC with the board's rules and JLCPCB's | 0 violations |
| 8, netlist match | `pcb check` (`stale`); Gate 2 reviewer | board equals schematic; 134 of 134 pins |
| 9, current and layout | `pcb check` (`width-current`, `via-current`, `near`, `quality`); Gate 2 reviewer | one waiver, below. Loops: U1 11.7 mm, U3 7.2 mm, U2 4.7 mm |
| 10, mechanical | `pcb check` (`edge`); Gate 2 reviewer against the makers' drawings | J1's mouth flush with the edge (the maker's drawing has it 0.49 mm past); J2's wire entry faces the edge |
| 11 to 13, Gerbers | `pcb check --fab` read-back; Gate 2 reviewer's own rebuild | 0 opens, 0 shorts on 27 nets; smallest gap 0.152 mm; copper to edge 0.3005 mm |
| 14, paste | `pcb check`; Gate 2 reviewer | 119 of 119 apertures, none on unassembled parts |
| 15, silkscreen | `pcb check` (`silk`, `silk-owner`); Gate 2 reviewer | J3's labels were reversed and three polarity marks were under bodies; both fixed |
| 16, BOM and CPL | `pcb parts`, `pcb release`; Gate 2 reviewer with JLCPCB's footprints | 39 of 39 positions and rotations right |
| 17, firmware | not applicable | no firmware in this example |
| 18, release review | Gate 2 reviewer ([`reviews/gate2/`](reviews/gate2/)) | 0 blockers, 6 should-fix, 14 notes; closed in `02_closures.md` |
| 19, release record | `scripts/package.py` | `CHECKSUMS.txt` matches `order/` |
| 20, package check | not done | no package zip is built for an example |
| 21, order day | not done | not ordered |

Waivers and allowances, from `pcb.toml`:

- `width-current VBUS F.Cu`: the tracks leave J1's two 0.3 mm VBUS pads at 0.3 mm for under 1 mm. The copper alone would put about 1.0 A through the nearer pin, which 0.3 mm carries at a 10 °C rise.
- Warning `carries-unjoined` for GND at J2 pin 2: that pad sits on thermal spokes (four 0.5 mm spokes on each side of the board), which `pcb`'s copper graph does not follow, so `width-current` and `via-current` judge nothing there. By hand: eight spokes make 4 mm of copper width for 1.5 A, where 0.53 mm is enough.
- `silk_edge_clearance` (at placement only): J1's and J2's outlines reach the edge until `scripts/v0.1.0_silk.json` cuts them back; none is left on the released board.

The board carries no designators except TP1 to TP5: JLCPCB's footprints hide them and `pcb` has no command that sets them out. [`docs/placement/`](docs/placement/) is the assembly drawing, with every designator and a placement table, and [`docs/usb-buck_v0.1.0_schematic.pdf`](docs/usb-buck_v0.1.0_schematic.pdf) the schematic.

## Assumptions

Only a built board can confirm these:

- The regulator's loop is stable. The compensation is the datasheet's sums with the output capacitors taken as 33 µF under bias; it is not simulated or measured.
- The screw terminal's wire entry faces the board edge. It is read from the two slots JLCPCB's footprint draws on the silkscreen, not from the maker's drawing.
- A USB-C plug's overmold clears the board with J1's mouth flush with the edge. The maker's drawing puts the mouth 0.49 mm past the edge.
- JLCPCB accepts J1's plated slots (0.8 mm × 1.2 mm and 0.8 mm × 1.5 mm, from its own footprint), which are shorter than the twice-the-width its capabilities page asks.
- SW1's pads 1 and 4 are on different contacts. They are diagonal, which holds whichever pair the switch joins inside.
- JLCPCB places every part the right way round. `pcb parts` matches each footprint to JLCPCB's own, and the placement preview has not been looked at.

## Bring-up

Expected values, with 5.0 V at J1 from a supply limited to 100 mA and no load:

| Point | Expect |
| --- | --- |
| TP1, 5 V behind the fuse | 5.0 V |
| TP2, output | 3.14 V to 3.48 V |
| TP4, enable | 1.5 V to 1.8 V |
| TP5, the MCU's 3.3 V | 3.23 V to 3.37 V |
| Input current | under 20 mA |

Before first power, with a meter: no short from TP1 to TP3, from TP2 to TP3, from TP5 to TP3, or from F1's pad nearer J1 (VBUS) to J1's shell. Then the acceptance tests.

## Errata

None recorded: the board has not been built.
