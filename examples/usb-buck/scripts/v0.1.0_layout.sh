#!/bin/sh
# Builds hw/usb-buck.kicad_pcb again from the schematic and pcb.toml: the layout of v0.1.0, step by step.
# Run it from the project folder with pcb 0.12 on the PATH. It deletes the board first.
# Freerouting does not give the same tracks on every run, so check the result with pcb check and pcb quality.
set -e
B=hw/usb-buck.kicad_pcb
rm -f "$B"
pcb sync
pcb place
pcb edit "$B" --ops scripts/v0.1.0_holes.json
# the connectors' body outlines off the pads and the edge; the fuse's outline up to 0.15 mm
pcb edit "$B" --ops scripts/v0.1.0_silk.json
# the regulator's power copper and VBUS by hand, before the router sees the board
pcb edit "$B" --ops scripts/v0.1.0_power.json
pcb edit "$B" --ops scripts/v0.1.0_vbus.json
# the MCU rail's test pad, which the router leaves open, and a ground via for the strip of pour under its track
pcb edit "$B" --ops scripts/v0.1.0_tp5.json --project .
# ground stubs and vias at the regulator, ahead of the pours they land on (--project accepts them hanging)
pcb edit "$B" --ops scripts/v0.1.0_gnd_vias.json --project .
# the ground pours before routing, so the router leaves ground to them; made after the hand-laid copper, so the
# stitching vias keep clear of it
pcb zone
# the first copper layer alone, then both for what is left: the bottom stays ground
pcb route "$B" --region 20,20,68,50 --project . --staged --attempts 4
# three signal nets again, alone: the first pass laid them as detours and slivers round nets it had still to place
pcb route "$B" --region 20,20,68,50 --project . --rip CC1,EN,VOUT_S --nets CC1,EN,VOUT_S --attempts 3
# again, to stitch round the new tracks
pcb zone
pcb paste
pcb art
pcb check
