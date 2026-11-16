# rp2040-dev: notes

Status per version, order records, bring-up results and lessons.

## Status

| Version | State |
| --- | --- |
| 0.1.0 | Laid out and released as an example; not ordered |

## Route quality

- `power_width_mm` is 0.2, where `pcb new` writes 0.4: the RP2040's pads are 0.2 mm wide on a 0.4 mm pitch, and a wider track cannot enter one. The 3.3 V current runs in the plane.
- `max_segments_per_10mm` is 10, where `pcb new` writes 6: the nets round the RP2040 hop between pads a millimetre apart.
- `max_decap_loop_mm` is 20. `pcb` counts each via as the board's 1.6 mm, and a loop here has four: pin to plane, plane to capacitor, capacitor to ground plane, ground plane to the RP2040's pad. The planes are about 0.2 mm under the outer layers.

## Lessons

- 3.3 V as tracks on the outer layers took the room the signals needed: a third of the signal nets were left open. A power plane with a via at each pad is what a four-layer board is for; `scripts/v0.1.0_fanout.py` places those vias, since `pcb` has no command that does.
- A supply net's `width_mm` wider than the narrowest pad it must enter leaves the whole net unrouted, with no warning that says why.
- The router's first pass left four to six nets open, a different set on every run. Ripping every signal and routing again with six attempts left none.
- `pcb place --suggest` put pull-up resistors and a test pad beside two of the RP2040's supply pins and no capacitor. Each capacitor here was placed by hand.
- A part's silkscreen outline over a neighbour's pad makes `pcb place` reject the placement before `silk_clear` can cut it back; a `[[drc_allow]]` lets the placement through and the next step clears it.
- The ESD array's ground pad and its rail pin are both shut in by the USB tracks round the part, and one via fits between its pad rows.

## Order records

None.

## Bring-up logs

None.
