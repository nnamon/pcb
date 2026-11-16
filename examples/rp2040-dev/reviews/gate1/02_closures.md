# rp2040-dev v0.1.0: Gate 1 closures

16 Nov 2026. Each finding of `01_findings.md` with what was done. The review ran on the placed board, before any routing, so the part changes went into the schematic and placement first.

| Finding | Closed by |
| --- | --- |
| 1, U3 over its dissipation rating | The brief's external load is 20 mA, GPIO source current included, and D4 takes 0.3 V off U3's input: 0.20 W at 104 mA from a 5.5 V bus, against about 0.21 W at 40 °C. The SOT-89 XC6206P332PR was tried and does not fit between J4 and the RP2040's capacitors (its courtyard is 5.6 mm square) |
| 2, crystal start-up | Y1 is the reference design's ABM8-272-T3 (C20625731) with 15 pF capacitors; R5 stays 1 kΩ. Its stock is 222: a buy-ahead line in the README |
| 3, V5 pin joins the bus | D4, a B5819W Schottky, between F1 and V5. The brief says V5 gives up to 0.25 A or takes 5 V in |
| 4, 3.3 V back-feed | Stated in the brief and `docs/design.md`: 3V3 is an output only. No part added |
| 5, 11 µF on the bus | C1 removed: 1 µF on the bus side |
| 6, C1 at 10 V | C1 removed |
| 7, Extended parts unjustified | Table in the README. No Basic or Preferred USB-C receptacle, ESD array or resettable fuse came up in `pcb search` |
| 8, no current sum | Sum in `docs/design.md`; the brief counts GPIO source current inside the 20 mA and limits the V5 pin to 0.25 A |
| 9, 22 Ω for 27 Ω | In the README's assumptions |
| 10, D1's maker | Named in `docs/design.md`. D1's rail pin was then left open during layout, for room for its ground via |
| 11, I2C capacitance | Corrected to 161 pF, with how many pulled-up devices J2 takes |
| 12, ERC proves connectivity only | No change: `pcb symbol` types every pin passive |
| 13, TP2's lower limit | Acceptance test 1 is in BOOTSEL mode with nothing on the headers; the bring-up table gives 3.17 V at 100 mA |
| 14, no supply-current check, no test program | Bus current in acceptance test 1 and the bring-up table; test 7 names the Pico SDK's examples; the bring-up says where to measure VBUS ahead of F1 |
| 15, unused parts | Removed from `parts/` and the symbol library |
| 16, unprotected pins | Stated in the brief's protection row |
