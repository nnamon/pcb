# Changelog

## 0.1.0

- Project created with `pcb new --layers 4`; schematic, placement, routing and release files made with `pcb` 0.12.
- Gate 1 (before routing): Y1 to the reference design's ABM8-272-T3 with 15 pF capacitors; D4 added between the fuse and V5; C1 (10 µF on the bus) removed; the 3.3 V load allowance cut to 20 mA.
- Layout: D1's rail pin left open, for room for its ground via; the second inner layer made a 3.3 V plane.
- Gate 2: every header pin, button and test pad named on the back; thermal spokes on six header pins; copper 0.35 mm from J1's peg holes; U1's paste windows to 60 %; 18 vias moved 0.15 mm clear of pads; marks outside D4 and J2; package documents added.
