# usb-buck: notes

Status per version, order records, bring-up results and lessons.

## Status

| Version | State |
| --- | --- |
| 0.1.0 | Laid out and released as an example; not ordered |

## Route quality

`[quality] max_segments_per_10mm` is 10, where `pcb new` writes 6. The limit of 6 came from a 100 mm board. Here the 0603 parts sit 1.5 mm apart, a net of five pads is 15 mm to 30 mm long, and each hop between pads takes the router two or three segments under 1 mm. The nets over 6 are CC1, EN and VOUT_S, which carry under 1 mA.

`[quality] max_decap_loop_mm` is 16. U1's loop measures 11.7 mm: an SOIC-8 TPS54331 has VIN and GND on opposite sides of the body, and C1's ground returns through the bottom pour. U2's loop is 4.7 mm and U3's 7.2 mm.

## Lessons

Each of these became a change to `pcb` (0.12.0) or a line in its README:

- JLCPCB gives every part's body as a filled outline, which `pcb` did not read, so J1's and J2's courtyards were their pads and `[[edge]] from = "body"` measured to the pads.
- The feedback check did not know the TPS54331's `VSENSE` pin, and no check knew `VIN` as a supply pin, so the regulator's divider, input capacitor and loop went unjudged.
- `current_a` was held against every branch of a net: the 10 kΩ sense resistors and the LED's resistor on the 1.5 A rails each raised a width or a via finding. `[nets.<NET>] carries` now names the parts the current flows between.
- A ground via laid by hand needs the pour to land on, and the pour's stitching vias then sit where the hand-laid copper goes. `pcb edit --project` accepts the via ahead of the pour.
- Run `pcb zone` before `pcb route`, as the README says. Without the pour on the board the router laid ground as 68 track segments and left other nets open.
- Start and end a hand-laid track on a pad's centre. The router joins a track that stops short of the centre with a stub of its own.
- The MCU's absolute maximum supply equals VBUS's maximum. Read the absolute maximum table before choosing a supply rail.
- U2's supply pins are on the row facing away from where `pcb place --suggest` put its capacitors, since the suggestion followed R8. Check each IC's decoupling by hand after taking the suggestions.

- Text on the bottom silkscreen is mirrored, so a row of labels written in top-view order comes out reversed against its pins. Gate 2 found J3's; write a bottom row right to left, and look at `pcb render --look --side bottom`.
- The pin-1 and cathode marks in JLCPCB's footprints for the SOIC-8, SOD-123FL and SMA parts are under the bodies. `hw/marks.json` adds marks outside them.

## Order records

None.

## Bring-up logs

None.
