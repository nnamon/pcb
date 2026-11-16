#!/bin/sh
# Builds hw/rp2040-dev.kicad_pcb again from the schematic and pcb.toml: the layout of v0.1.0, step by step.
# Run it from the project folder with pcb 0.12 on the PATH. It deletes the board first.
# Freerouting does not give the same tracks on every run, so check the result with pcb check and pcb quality.
set -e
B=hw/rp2040-dev.kicad_pcb
rm -f "$B"
pcb sync
pcb place
# the connectors' body outlines off the pads and the edge; the fuse's outline up to 0.15 mm
pcb edit "$B" --ops scripts/v0.1.0_silk.json
# the USB pair and the crystal by hand; the vias in the RP2040's ground pad and one for the ESD array's ground
# pad, which sits between its two rows of pads, ahead of the pours
pcb edit "$B" --ops scripts/v0.1.0_usb.json
pcb edit "$B" --ops scripts/v0.1.0_xtal.json
pcb edit "$B" --ops scripts/v0.1.0_pad_vias.json --project .
# the 3.3 V vias and the supply pins' tracks to their capacitors, worked out from the placed board
python3 scripts/v0.1.0_fanout.py
pcb edit "$B" --ops scripts/v0.1.0_power.json --project .
# the planes and pours before routing, so the router leaves ground and 3.3 V to them
pcb zone
pcb route "$B" --region 20,20,45.4,68 --project . --attempts 4
# a first pass leaves four to six nets open, a different set each time; with every signal ripped and laid again
# round what the first pass showed, the best of six attempts leaves none
pcb route "$B" --region 20,20,45.4,68 --project . --rip all --attempts 6
# the vias Gate 2 found within 0.15 mm of a pad, moved clear (they were placed before the fan-out script kept that
# distance; with the script as it now is this step finds nothing to move and is refused)
pcb edit "$B" --ops scripts/v0.1.0_via_moves.json --project . || true
pcb zone
pcb paste
pcb art
pcb check
