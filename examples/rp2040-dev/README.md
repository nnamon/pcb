# rp2040-dev

Status: v0.1.0, an example project in the `pcb` repository. Not ordered and not built; nobody plans to order it.

A small RP2040 board on four layers: USB-C, 16 MB of flash, a 12 MHz crystal, two rows of pin headers on a 20.32 mm spacing for a breadboard, and a four-way JST-SH socket for I2C. It exists to show a four-layer board taken through `pcb` from `pcb new` to `pcb release`.

## Renders

The board as it will look made, from `pcb render --look`: the front, with USB-C at the top, the RP2040 in the middle, the I2C socket at the bottom, and the back, with the labels.

| Front | Back |
| --- | --- |
| ![rp2040-dev front](docs/rp2040-dev_v0.1.0_top.png) | ![rp2040-dev back](docs/rp2040-dev_v0.1.0_bottom.png) |

The copper, from `pcb render`: front tracks in red, back tracks in blue, each pad named with its net.

![rp2040-dev copper](docs/rp2040-dev_v0.1.0_copper.png)

## Requirements brief

| Item | Requirement |
| --- | --- |
| Function | An RP2040 with its flash, crystal and USB, programmable over USB (BOOTSEL) and over SWD |
| USB | USB-C receptacle, USB 2.0 full speed device, 5 V from the bus. 5.1 kΩ on CC1 and CC2 |
| Supply | 3.3 V from the bus by a linear regulator. The board itself draws up to 84 mA; up to 20 mA more is for loads on the 3V3 header pin and the I2C socket and for current the GPIO pins source, all together. The V5 header pin gives up to 0.25 A, or takes 5 V in: a diode keeps it from feeding the USB host. 3V3 is an output only |
| Headers | Two rows of 12 pins, 2.54 mm pitch, 20.32 mm apart: 5 V, 3.3 V, ground, RUN, GPIO 0 to 3, 6 to 9, 16 to 21, 26 to 28. A three-pin SWD header |
| I2C | GPIO 4 (SDA) and GPIO 5 (SCL) on a JST-SH socket in the order ground, 3.3 V, SDA, SCL, with 2.2 kΩ pull-ups |
| Controls and lights | A BOOTSEL button, a reset button, an LED on GPIO 25, an LED on the 3.3 V rail that needs no firmware |
| Protection | A resettable fuse on the bus, ESD protection on D+ and D−. CC1, CC2, the I2C socket and the header pins go to their parts with no protection, as on most development boards: GPIO 26 to 28 are not fault-tolerant, so drive nothing into J4 pins 3 to 5 while the board is unpowered |
| Size | 25.4 mm × 48 mm, no mounting holes (the headers hold it) |
| Board | JLCPCB four layers, 1.6 mm, green, Economic assembly, parts from JLCPCB's library, five boards |
| Environment | Indoors, 0 °C to 40 °C |
| Out of scope | Firmware, a battery input, USB host mode, GPIO 10 to 15, 22 to 24 and 29 (not brought out) |

Acceptance tests, on each built board:

1. With USB connected, BOOTSEL held and nothing on the headers, the bus current is 10 mA to 25 mA, TP2 reads 3.23 V to 3.37 V, TP4 reads 1.05 V to 1.15 V, and D3 lights.
2. Held in BOOTSEL while USB is plugged in, the board appears to a computer as the `RPI-RP2` drive.
3. A UF2 that blinks GPIO 25 loads from that drive and D2 blinks.
4. The reset button restarts the program.
5. A debug probe on J5 reads the RP2040's ID.
6. An I2C device on J2 answers a bus scan. J2 takes one device with its own 2.2 kΩ pull-ups; two more pairs take the bus under the 989 Ω a 3 mA driver allows.
7. Each header GPIO toggles when driven by a test program. None is written: `firmware/` is empty, and any pin-toggling example from the Pico SDK serves.

## Summary

| | |
| --- | --- |
| Size | 25.4 mm × 48 mm, 1.6 mm, 4 layers: signals, ground, 3.3 V, signals |
| Parts | 50 footprints: 43 placed by JLCPCB, 3 pin headers fitted by hand (J3, J4, J5), 4 test pads |
| BOM lines | 20 part codes in 21 rows (the two buttons are one code under two names): 14 Basic, 6 Extended |
| Circuit | RP2040, W25Q128JV flash, 12 MHz crystal, XC6206 3.3 V regulator |

The six Extended parts, each a loading fee of about $3, and why each is here:

| Part | Why no Basic part does |
| --- | --- |
| U1, RP2040 (C2040) | the part the board is for |
| J1, TYPE-C-31-M-12 (C165948) | JLCPCB has no Basic USB-C receptacle |
| Y1, ABM8-272-T3 (C20625731) | the crystal of Raspberry Pi's reference design; the Basic 12 MHz crystal has twice the load and 80 Ω where the RP2040 asks 50 Ω |
| J2, SM04B-SRSS-TB (C160404) | the JST-SH socket Qwiic and STEMMA QT cables fit |
| D1, USBLC6-2SC6 (C2827654, TECH PUBLIC's) | no Basic two-line ESD array |
| F1, 0.5 A resettable fuse (C7542945) | no Basic resettable fuse |

Buy ahead: Y1's stock at JLCPCB was 222 on 16 Nov 2026, under 1000, so buy it into the JLCPCB parts library before ordering.

The board departs from GUIDELINES' default of ground on both inner layers: the second inner layer is a 3.3 V plane, so that every surface pad on 3.3 V reaches it by a via and the outer layers are left for signals. With 3.3 V routed as tracks the router left a third of the signal nets open.

[`docs/design.md`](docs/design.md) gives every value on the schematic and the sum behind it. The schematic is written by [`scripts/make_schematic.py`](scripts/make_schematic.py), whose part list is the readable source of the circuit, and [`scripts/v0.1.0_layout.sh`](scripts/v0.1.0_layout.sh) is every layout step in order.

## Fabrication notes

FR-4 TG135, 1.6 mm, 4 layers, 1 oz outer and 0.5 oz inner copper, lead-free HASL, green mask, white ink-jet silkscreen, IPC-A-610 Class 2. Economic assembly takes four-layer boards in green only.

## Ordering steps

This board is an example and is not for ordering: nobody has checked a built board. If you build it anyway:

1. Check `order/` against `CHECKSUMS.txt` (`sha256sum -c CHECKSUMS.txt` from this folder) and run `pcb parts --live` for stock on the day. Do not run `pcb release` again: it writes new files over the reviewed ones. Upload `order/rp2040-dev_v0.1.0_gerbers.zip`. JLCPCB should detect 4 layers, 25.4 mm × 48 mm.
2. PCB options: Remove Mark. Everything else default.
3. PCB remark: "Please do not add tooling holes, order numbers or marks inside the board outline."
4. Assembly: Economic, top side, 5 boards, Confirm parts placement: Yes.
5. Assembly remark: "J1 (USB-C) sits flush with the board edge; please solder its four shell lugs. Rails outside the outline, no tooling holes inside. J3, J4 and J5 are not to be fitted."
6. Upload `rp2040-dev_v0.1.0_BOM.csv` and `rp2040-dev_v0.1.0_CPL.csv`. In the placement preview check U1, U2, U3, D1, D2, D3, D4 and Y1.
7. Solder J3 and J4 from below and J5 from above, by hand.

## Expected costs

Six Extended parts at about $3 each.

## Verification record

All on 16 Nov 2026. The check numbers are GUIDELINES'. Gate 2 measured the files released before its own findings were fixed; the fixes moved 18 vias, changed the paste windows, pulled copper back from two holes, gave six pads thermal spokes and added the back labels. After them only `pcb check --fab` was run again.

| Check | By | Result |
| --- | --- | --- |
| 1 to 6, schematic | Gate 1 reviewer, own scripts ([`reviews/gate1/`](reviews/gate1/)) | 0 blockers, 8 should-fix, 8 notes; all closed in `02_closures.md`, before routing |
| 6, ERC | `pcb check`, and the Gate 1 reviewer with kicad-cli | 0 electrical violations; every symbol pin is typed passive, so ERC proves connectivity only |
| 7, DRC | `pcb check`, KiCad's DRC with the board's rules and JLCPCB's | 0 violations |
| 8, netlist match | `pcb check` (`stale`); Gate 2 reviewer | board equals schematic; 203 of 203 pads |
| 9, current and layout | `pcb check` (`near`, `quality`, `thermal-vias`); Gate 2 reviewer | every capacitor within its `[[near]]` distance; USB pair 7.2 mm, crystal tracks over unbroken ground |
| 10, mechanical | `pcb check` (`edge`); Gate 2 reviewer against the makers' drawings | header rows 20.32 mm apart on one 2.54 mm grid; J1's mouth flush with the edge (the maker's drawing has it 0.49 mm past) |
| 11 to 13, Gerbers | `pcb check --fab` read-back; Gate 2 reviewer's own rebuild of all four layers | 0 opens, 0 shorts; every 3.3 V pad reaches the plane |
| 14, paste | `pcb check`; Gate 2 reviewer | an aperture on every assembled pad, none on the headers or test pads; U1's pad at 60 % in four windows |
| 15, silkscreen | `pcb check` (`silk`, `silk-owner`); Gate 2 reviewer | the front had no text; pin and test-pad names are now on the back |
| 16, BOM and CPL | `pcb parts`, `pcb release`; Gate 2 reviewer with JLCPCB's footprints | 43 of 43 positions and rotations right; green, the one colour Economic assembly takes on four layers |
| 17, firmware | not applicable | no firmware in this example |
| 18, release review | Gate 2 reviewer ([`reviews/gate2/`](reviews/gate2/)) | 0 blockers, 11 should-fix, 12 notes; closed in `02_closures.md` |
| 19, release record | `scripts/package.py` | `CHECKSUMS.txt` matches `order/` |
| 20, package check | not done | no package zip is built for an example |
| 21, order day | not done | not ordered |

Waivers, allowances and departures:

- `quality segments V1V1` (waiver): seven pads round the RP2040 within 9 mm, joined by short hops.
- `silk_edge_clearance` and `silk_over_copper` (at placement only): the connectors' outlines at the edge and the outlines round the crystal, cut back by `scripts/v0.1.0_silk.json`; none is left on the released board.
- Three tented vias' copper touches a capacitor pad (C2 pad 2, C4 pads 1 and 2), each hole 0.15 mm from the pad, and seven more are 0.07 mm to 0.146 mm from a pad (at C19, C5, C6, C7, C9, C13, U2 pin 8 and C14); GUIDELINES asks 0.15 mm. They are shut in by routed tracks or by a second pad. Acceptable while the vias are tented and the holes stay off the paste; not on a pad under 0402.
- The second inner layer is a 3.3 V plane, not ground. Supply tracks are 0.2 mm where they enter the RP2040's pads. The `[quality]` limits that differ from `pcb new`'s are in `NOTES.md`.
- U1's ground pad has 60 % paste, under GUIDELINES' 65 %: wider windows would put its five vias' holes under paste.

The board has no designators: JLCPCB's footprints hide them and `pcb` has no command that sets them out. [`docs/placement/`](docs/placement/) is the assembly drawing, with every designator and a placement table, and [`docs/rp2040-dev_v0.1.0_schematic.pdf`](docs/rp2040-dev_v0.1.0_schematic.pdf) the schematic. The back carries every header pin's name, the buttons' and test pads' names and the version.

## Assumptions

Only a built board can confirm these:

- USB works with 22 Ω in series with D+ and D−, where the RP2040 datasheet asks 27 Ω.
- USB enumerates with 1 µF on the bus side of the regulator and 11 µF behind it, which charge at plug-in.
- A USB-C plug's overmold clears the board with J1's mouth flush with the edge. The maker's drawing puts the mouth 0.49 mm past the edge.
- JLCPCB solders J1's four shell lugs: its footprint gives them no paste.
- D1 clamps with its rail pin open, as ST's part of that name does; TECH PUBLIC's sheet does not say.
- The USB pair works 7 mm from its series resistors to the chip, where Hardware design asks for them close, and at about 105 Ω where USB asks 90 Ω; at 12 Mbit/s over 15 mm neither should matter.

## Bring-up

Expected values with USB connected, BOOTSEL held and nothing on the headers:

| Point | Expect |
| --- | --- |
| TP1, 5 V behind the fuse and diode | 4.3 V to 5.2 V |
| TP2, 3.3 V | 3.23 V to 3.37 V (down to 3.17 V at 100 mA) |
| TP4, 1.1 V core | 1.05 V to 1.15 V |
| Bus current | 10 mA to 25 mA |

Before first power, with a meter: no short from TP1, TP2 or TP4 to TP3. VBUS ahead of the fuse has no pad: if TP1 reads nothing, measure at F1's pad nearer J1. Then the acceptance tests.

## Errata

None recorded: the board has not been built.
