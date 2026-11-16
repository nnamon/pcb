# usb-buck v0.1.0: Gate 1 findings

16 Nov 2026. Independent schematic review, GUIDELINES checks 1 to 6. The reviewer had the files and no design reasoning.

## Files read

- `README.md`, `docs/design.md`, `pcb.toml`, `NOTES.md`, `scripts/make_schematic.py` (the `PARTS` and `PADS` lists).
- `hw/usb-buck.kicad_sch`, through KiCad's ERC and netlist export (kicad-cli 10.0.8 in `pcb-ci:9-local`, run on a copy).
- `parts/*.jlc.json` and `parts/*.easyeda.json` for all 31 LCSC codes (fetched 2026-11-16).

## Datasheets used

| Part | Document |
| --- | --- |
| U1 TPS54331DR | TI SLVS839H, revised October 2023 (text supplied) |
| U2 CH32V003F4P6 | WCH CH32V003 Datasheet V1.8 (text supplied; the electrical pages are footed V1.7) |
| U3 XC6206P332MR-G | Torex ETR0305_004b, from LCSC's page for C5446 |
| D1 SMF5.0A | Zhuhai Hongjiacheng "SMF Series", Rev 2.2, from LCSC C19077497 |
| D2 USBLC6-2SC6 | TECH PUBLIC "USBLC6-2SC6 Low Capacitance TVS Diode Array", 4 pages, no revision printed, from LCSC C2827654 |
| D3 SS34 | MDD "SS32 thru SS3200", no revision printed, from LCSC C8678 |
| F1 0466002.NRHF | Littelfuse 466 Series, revised 7 July 2009, from LCSC C3105 |
| L1 CKCS6045-6.8uH/M | CENKER CKCS series catalogue, no revision printed, from LCSC C354631 |
| J1 TYPE-C-31-M-12 | HRO drawing TYPE-C-31-M-12, rev A, 2020-12-08, from LCSC C165948 |
| J2 KF301-5.0-2P | KEFA drawing KF301-5.0, rev A, 21.03.13, from LCSC C474881 |
| SW1 TS-1187A-B-A-B | XKB drawing TS-1187A-X-X-X, revision A0, from LCSC C318884 |
| D4, D6 NCD0805R1 | NationStar NCD0805R1, form FGH/BD-0053.01-21B, from LCSC C84256 |
| D5 KT-0805Y | Hubei KENTO 0805 yellow, revision A.0, 2018-12-06, from LCSC C2296 |
| J3 HX PZ2.54-1x4P ZZ | Shenzhen Hanxia drawing, 2022/04/24, from LCSC C32713270 |

LCSC's copies were fetched with a generic browser user agent and the LCSC code only. Torex's own site refused the download, so the XC6206 document is LCSC's copy.

## Scripts

All under `/private/tmp/claude-501/-Users-amon-projects-pcb/a4ecf4e0-8aa0-40f6-95e1-899096d65cba/scratchpad/gate1/`:

- `dump_parts.py`: per part, JLCPCB's data, the EasyEDA symbol's pin names, every pad's position, and the net from `PARTS`.
- `sums.py`: every sum in `docs/design.md`, recomputed from the datasheet equations.
- `netcheck.py`: KiCad's exported netlist against `PARTS` and `PADS`, node by node.
- `erc/erc.rpt`, `erc/netlist.net`: KiCad's outputs. `ds_dl/`: the datasheets above.

## Scope

- Check 1: all 11 rows of the brief and all 41 parts plus 4 test pads.
- Check 2: 41 of 41 parts' pad numbers against the EasyEDA symbol and footprint. Against the maker's document: U1, U2, U3, D1, D2, D3, D4, D5, D6, J1, J2, SW1 (12 of the 13 polarised or multi-pin parts). J3 is a plain 1×4 header, checked for pin count only.
- Check 3: 31 of 31 LCSC codes from the committed `parts/*.jlc.json`. No live JLCPCB query.
- Check 4: every sum in `docs/design.md`, and every pin of U1, U2, U3, D1, D2 against its absolute maximum.
- Check 5: by reading the netlist; nothing simulated.
- Check 6: ERC run; the six acceptance tests and the bring-up table read against the netlist.

## Findings

1. SHOULD-FIX: the output can be 3.111 V, outside the brief's 3.3 V ± 5 % (3.135 V to 3.465 V). Where: R3, R4, U1 pin 5. Evidence: 0.772 V × (1 + 6.8 k × 0.99 / (2.2 k × 1.01)) = 3.111 V, which is −5.7 %; nominal is 3.273 V, 0.8 % low; maximum 3.439 V. `docs/design.md` gives the same 3.11 V and does not compare it with the brief. Acceptance test 1 accepts 3.11 V to 3.44 V while test 2 demands ± 5 %, so one board can pass test 1 and fail test 2 at no load. Fix: use 4.7 kΩ and 1.5 kΩ (nominal 3.307 V, 3.143 V to 3.475 V) and state the tolerance as ± 5.3 % in the brief, or keep the values and change the brief to 3.11 V to 3.44 V. No pair of 1 % resistors fits ± 5 % around a ± 3.5 % reference. Make tests 1 and 2 use one range.

2. SHOULD-FIX: a board with a high-threshold U1 does not start at the brief's minimum input of 4.4 V. Where: R6, R7, U1 pin 3. Evidence: with the 1.35 V maximum enable threshold the start voltage is 4.41 V, and 4.35 V to 4.47 V with 1 % resistors (equations 1 and 2). `docs/design.md` states 4.41 V and the brief states 4.4 V to 5.5 V at the connector. Fix: state "starts by 4.5 V, runs down to 4.4 V" in the brief, or lower the start threshold. R6 = 110 kΩ with R7 = 51 kΩ gives start 3.84 V typical and 4.15 V maximum, with stop at 3.51 V typical, which is at the datasheet's 3.5 V floor for VSTOP. The threshold has no specified minimum, so neither choice has margin on both sides.

3. SHOULD-FIX: the MCU pin on EN can move the lockout thresholds by up to ± 0.36 V. Where: U2 pin 11 (PC1) on net EN. Evidence: PC1 is a 5 V tolerant pin and the CH32V003 datasheet's Table 3-16 gives 3 µA maximum input leakage for those pins. 3 µA through R6 (120 kΩ) is 0.36 V at VIN: start 3.71 V to 4.43 V and stop 3.35 V to 4.07 V at the typical threshold. A stop of 3.35 V is under the datasheet's 3.5 V minimum. `docs/design.md` does not include leakage. Fix: move EN to a standard pin (PC0 or PC3, 1 µA maximum, ± 0.12 V; EN never exceeds 1.78 V, so 5 V tolerance is not needed), or put a small-signal diode between EN (anode) and the pin (cathode) so only the diode's leakage reaches the divider.

4. SHOULD-FIX: the worst-case output capacitance puts the crossover above the datasheet's 25 kHz limit. Where: C4, C5, R5. Evidence: `docs/design.md` takes 33 µF as 44 µF less a quarter for bias and leaves out C45783's ± 20 % tolerance. 44 µF × 0.8 × 0.75 = 26.4 µF, and equation 26 then gives 26.5 kHz; 25 kHz is reached at 28 µF. The bias loss itself is an assumption, not read from Samsung's curve. Fix: R5 = 12 kΩ gives 17.0 kHz at 33 µF and 21.2 kHz at 26.4 µF with 70° of phase margin by equations 21 to 25 (zero 6.0 kHz, pole 133 kHz); or add a third 22 µF.

5. SHOULD-FIX: under load the output leaves regulation before the lockout acts, so "a sagging source turns the output off cleanly" is not met. Where: U1, R6, R7. Evidence: equation 32 with 90 % duty (the Switching Characteristics minimum) needs 4.05 V at VIN for 3.27 V at 1.5 A and 4.24 V for 3.44 V; the stop threshold is 3.66 V to 3.77 V typical. Between them the output sags to about 2.97 V and stays on. When the lockout does trip, the load goes, VIN recovers by the source's drop, and U1 restarts after its 4 ms slow start: with more than 0.27 Ω of source and cable (0.36 V of hysteresis at 1.31 A) it cycles. `docs/design.md` notes the dropout and not the cycling. The MCU has no input on V5, so firmware can see only the output falling. Fix: say in the brief that the clean turn-off under load is firmware's (latch EN low when VOUT_S reads under 3.1 V), or add a divider from V5 to a spare ADC pin (PD4, PD6, PA1 and PA2 are free).

6. SHOULD-FIX: acceptance test 4's limits fail good boards. Where: `README.md`, acceptance test 4. Evidence: the test wants turn-off between 3.7 V and 4.1 V. The typical board stops at 3.711 V and 1 % resistors alone put it at 3.66 V to 3.77 V, before finding 3's leakage. The test also does not say where the voltage is applied or at what load; at 1.5 A the output leaves regulation first (finding 5). Fix: run it at no load from a bench supply on TP1 and TP3, and widen the limits to off between 3.5 V and 4.15 V, on between 3.9 V and 4.5 V, after findings 2 and 3 are settled.

7. SHOULD-FIX: a supply or a charged load on J2 with no USB drives VBUS on J1. Where: J2, L1, U1 pins 8 and 2, F1. Evidence: with V5 at 0 V the path is J2 → L1 → PH → the high-side MOSFET's body diode → VIN → F1 → J1's VBUS pads, with nothing in it but the 2 A fuse. 3.3 V on J2 leaves about 2.7 V on VBUS, which also runs U3 and puts U2 at its 2.5 V reset threshold. A USB host's port then sees voltage on VBUS before it has enabled it. Fix: state in the README that J2 is an output only and name the consequence, or add a series Schottky between F1 and V5 and recompute the 4.4 V minimum with its drop.

8. SHOULD-FIX: the MCU's rail has no test point, and the bring-up table sends a probe to U2 pin 9. Where: net V3V3_MCU; `README.md` Bring-up. Evidence: `PADS` has TP1 (V5), TP2 (V3V3), TP3 (GND), TP4 (EN). U2 is a TSSOP-20 at 0.65 mm pitch, and check 6 asks for tests that need no fine-pitch probing. VBUS in front of the fuse has no pad either; the pre-power check "J1's VBUS to its shell" means J1's 0.6 mm pads. Fix: add a test pad on V3V3_MCU, or name C11 pad 1 and F1 pad 1 in the README.

9. SHOULD-FIX: the CC readings come from 15.1 kΩ, over the 10 kΩ `docs/design.md` gives as the ADC's limit. Where: R9, R10, U2 pins 20 and 19. Evidence: the ADC sees R9 plus R1 in parallel with the source's pull-up, up to 10 k + 5.1 k. Table 3-24 allows 8.5 kΩ at 3 sampling cycles and 28.5 kΩ at 9 cycles at 12 MHz, and Table 3-25's error figures hold under 10 kΩ. `docs/design.md` checks only VOUT_S (5 kΩ). Fix: write the firmware constraint into `docs/design.md` (9 cycles or more on channels A3 and A4), or use 4.7 kΩ for R9 and R10. 1 µA of pin leakage adds 15 mV, against 90 mV between the vRd bands.

10. NOTE: the regulator starts before firmware can read the source's offer. EN is pulled up by R6 and U1 needs no MCU, as the brief asks. U2's power-on reset takes 1 ms to 21 ms (tRSTTEMPO) and U1's slow start 4 ms from 4.07 V, so a 1.5 A load can draw 1.31 A from a source offering 500 mA before firmware runs, and always with a blank MCU. The brief accepts this; the README should say it beside the "Source current" row.

11. NOTE: with a blank MCU, PC0 (BTN) floats, along with the eight unconnected pins. SW1 has no external pull-up and the 35 kΩ to 55 kΩ internal one is off until firmware enables it. EN (1.5 V to 1.8 V) and VOUT_S (1.64 V) sit mid-rail on digital inputs until firmware sets them to analog or open-drain. No rating is exceeded. Firmware must enable PC0's pull-up and set pins 1, 3, 5, 6, 8, 15, 16, 17 to pull-up or analog.

12. NOTE: D2's rail pin on V5 loads the CC lines while the board is unpowered. Before VBUS is on, V5 is at 0 V and D2's upper diode clamps CC to V5 plus a diode drop. A 3 A source (330 µA) needs CC over 0.85 V to see a sink; by estimate about 190 µA charges C1 and CC passes 0.85 V after roughly 17 ms, inside the 100 ms to 200 ms debounce. 1.5 A and default sources are in their band from the start. R9 into U2's clamp diode takes a further 15 µA to 40 µA. Not measured; if a 3 A source fails to attach, leave D2 pin 5 unconnected.

13. NOTE: F1 does not open against a 3 A source. 3 A is 150 % of 2 A, and the 466 series opens in 5 s only at 200 %. It protects against sources that can give 4 A or more. `docs/design.md`'s "a sustained over-voltage opens F1" needs D1 to carry 4 A at about 8 V (32 W in a 200 W-pulse SOD-123FL part): D1 fails short first, which the maker lists as its failure mode, and F1 then opens only if the source gives 4 A.

14. NOTE: D1 and D2 have a 5.0 V stand-off and the brief allows 5.5 V. Breakdown is 6.4 V minimum for D1 (at 10 mA) and 6 V for D2 (at 1 mA), so neither conducts hard at 5.5 V. Leakage there is unspecified, above D1's 400 µA at 5 V. The 30 mA idle limit is set at 5.0 V, so it is unaffected.

15. NOTE: U3's absolute maximum is 7.0 V and D1 clamps at up to 9.2 V. R8 and C9 (22 µs) stand between a hot-plug overshoot on V5 and U3, and a cable ring lasts a few microseconds, so the filter is what protects U3. A sustained input over 6 V is out of the brief's scope. Capacitance on VBUS is 11.1 µF nominal (C1, C2, C9 behind R8) against USB's 10 µF; with C1's bias loss it is under.

16. NOTE: into a short the current limit (3.5 A to 5.8 A) is above L1's 3.9 A saturation and D3's 3 A rating. U1's frequency fold-back and thermal shutdown are the protection. The datasheet's own example has the same ratio (3.84 A inductor, 3 A diode). No output short test is in the acceptance tests.

17. NOTE: J3 has no supply pin, so acceptance test 5 needs USB power at J1; the test does not say so. With no USB, a debugger's SWIO pull-up feeds V3V3_MCU through PD1's clamp diode and back through U3 to V5. The pin table gives PD7 as a plain I/O after reset with NRST as its alternate function, set by the `RST_MODE` option bits, so J3 pin 3 may do nothing on a blank chip. J3's pins go to the MCU with no series resistor.

18. NOTE: ERC reports 0 electrical violations and 90 warnings, all library links (45 `lib_symbol_issues`, 45 `footprint_link_issues`). Every pin in JLCPCB's symbols is typed passive (117 passive, 16 passive with no-connect), so ERC cannot find an undriven supply or two outputs on one net here. The netlist comparison is the stronger check.

19. NOTE: ripple is computed and tested at 1.5 A only, and the brief covers 0 A to 1.5 A. Under about 160 mA peak inductor current U1 skips pulses, and the datasheet gives no ripple figure for that mode. Add a ripple reading at no load and at 50 mA to acceptance test 2.

20. NOTE: the 30 mA idle limit is about three times the sum. MCU 6.4 mA (typical at 48 MHz; the datasheet gives no maximum), buck input 4.1 mA for 3.4 mA of LED and dividers at 60 %, D1 0.4 mA, R6 and R7 0.03 mA: 10.9 mA. `docs/design.md` has no such sum. A limit of 20 mA finds more faults.

21. NOTE: D4 runs at 0.75 mA at the corner of a 3.11 V output and a 2.6 V LED (1.87 mA typical, 2.85 mA maximum). It is dim there, not dark.

22. NOTE: small differences in `docs/design.md`, none changing a part. Input ripple by equation 6 is 73 mV with 10 µF and 117 mV with 6 µF; the document's 120 mV assumes a derating it does not state. Output capacitor RMS current by equation 15 is 0.10 A, not 0.12 A. R1 and R2 dissipate 0.82 mW at 2.04 V, not 0.6 mW. R14's worst case is 7.4 mW (1.5 V LED), not 4 mW. U1's dissipation uses the 115 mΩ typical; with the 200 mΩ maximum it is 0.32 W and 37 °C at 5 V, 0.36 W and 41 °C at 4.4 V.

23. NOTE: the README says Gate 1 ran after layout. GUIDELINES puts Gate 1 before any layout; findings 2, 3, 4, 8 and 9 change parts or nets and so touch the routed board. H1 to H4 are in `pcb.toml` and not in `PARTS`; that is Gate 2's to count.

## Checked and found right

Check 1, requirements trace:

- Function: U1, L1, D3, C1 to C8, R3 to R7, J2. Input: J1, R1, R2. Source current: R9, R10 to PD3/A4 and PD2/A3. Protection: F1, D1, D2, R6, R7. Supervisor: U2, U3, R8, C9, C10, C11, R11, R15, SW1, D5, D6, R13, R14, J3. Indication: D4, R12. Test: TP1 to TP4.
- 41 parts and 4 test pads; none without a requirement. 27 nets, none with one pin.
- README counts: 45 footprints, 39 placed, 2 hand-fitted, 29 assembled BOM lines (22 Basic, 2 Preferred, 5 Extended) all agree with `PARTS` and `parts/*.jlc.json`.

Check 2, pins:

- KiCad's netlist against `PARTS`: 133 of 133 nodes agree (117 on nets, 16 no-connects).
- U1: pins 1 to 8 are BOOT, VIN, EN, SS, VSENSE, COMP, GND, PH in SLVS839H Figure 5-1; nets match. Pad 1 is bottom-left, counting counter-clockwise.
- U2: all 20 pins against the V1.8 pin table (TSSOP20 column). PC1 is FT; PD3 is A4, PD2 is A3, PC4 is A2; PD5 is UTX; PD1 is SWIO; pin 7 VSS, pin 9 VDD.
- U3: SOT-23 pin 1 VSS, 2 VOUT, 3 VIN in ETR0305_004b; nets GND, V3V3_MCU, V5_F. Footprint pads 1 and 2 share a side, pad 3 is alone, counter-clockwise.
- D1: pad 1 cathode on V5, pad 2 anode on GND; the footprint's bar is at pad 1. D3: pad 1 cathode on PH, pad 2 anode on GND; bar at pad 1.
- D2: pins 1 and 6 I/O1 (CC1), 3 and 4 I/O2 (CC2), 2 GND, 5 VBUS (V5), as TECH PUBLIC's page 1.
- D4, D6: pad 1 cathode on GND, pad 2 anode; NationStar's drawing puts the mark at the cathode. D5: pad 1 anode, pad 2 cathode on GND; KENTO's drawing gives terminal 1 as + and marks terminal 2.
- J1: the footprint's pad row is A1B12, A4B9, B8, A5, B7, A6, A7, B6, A8, B5, B4A9, B1A12, the order in HRO's layout. CC1 on A5, CC2 on B5, VBUS on both A4B9 and B4A9, GND on both end pads and the four shell lugs.
- SW1: XKB's drawing joins A to B and C to D. Pads 1 (A) and 4 (D) are on different contacts.
- J2: two pins at 5.0 mm; the footprint's 1.4 mm holes take the 1.0 mm pins (maker asks 1.2 mm).

Check 3, JLCPCB:

- 31 of 31 codes have `componentProductType` 0 (Economic).
- Lowest stock is U2 at 7,147, then L1 at 40,452 and F1 at 51,662. Every line is over 1,000 and over 20 times the need for 5 boards; no buy-ahead line.
- U1 (C9865) and D1 (C19077497) are `expand` with `preferredComponentFlag` true. J1, U2, L1, F1, D2 are `expand`, not preferred, as the README lists. J2 and J3 are `expand` and hand-fitted.

Check 4, sums that agree with `docs/design.md`:

- Inductor: minimum 5.17 µH at 5.5 V in; ripple 0.427 A at 5.5 V and 0.365 A at 5.0 V; peak 1.71 A, RMS 1.51 A. With L −20 % and 456 kHz the peak is 1.77 A against 3.9 A saturation and the 3.5 A minimum limit.
- D3: 0.61 A average and 0.30 W at 5.5 V in; 40 V against 6 V.
- Output ripple at 1.5 A: 1.8 mV by equation 13, 2.8 mV by ILpp/(8·f·C), at 33 µF.
- Slow start 4.0 ms. UVLO 4.071 V and 3.711 V at 1.25 V; 4.406 V and 4.046 V at 1.35 V. EN at 1.63 V (5.0 V in) and 1.78 V (5.5 V in) against 6 V.
- Compensation: zero 4.82 kHz, pole 106 kHz; crossover 21.2 kHz at 33 µF, 15.9 kHz at 44 µF, 31.8 kHz at 22 µF; phase margin 72.6° at 1.5 A and 67.2° at 0.15 A.
- Maximum output by equation 32: 3.63 V at 4.4 V in with 91 % duty, 3.59 V with 90 %.
- U1 dissipation 0.194 W and 23 °C at the typical on-resistance.
- Input current 1.16 A at 5.0 V and 1.31 A at 4.4 V at 85 %. F1 at 66 % of rating; 41 mV across its 31 mΩ; hot-plug I²t 0.0008 A²s against 0.2326.
- Capacitor ratings: C1 25 V on 5.5 V (4.5×), C4 and C5 25 V on 3.44 V (7.3×), C9 and C11 50 V, all 0603 signal capacitors 50 V. Every one is over twice its working voltage.
- Resistors: the largest is 8.8 mW (R8 at 20 mA) against 100 mW.
- LEDs: D4 1.87 mA, D5 2.55 mA, D6 2.77 mA, under the 8 mA pin rating and the LEDs' 25 mA.
- U3: input 5.5 V against 6.0 V operating and 7.0 V absolute; output 3.234 V to 3.366 V; load about 20 mA against 200 mA; 44 mW against 250 mW.
- Absolute maximums at 5.5 V on VBUS with the MCU blank: U1 VIN 5.5 V of 30 V, EN 1.78 V of 6 V, VSENSE 0.83 V of 3 V, SS and COMP have only C8 and the compensation network on them, so U1 alone sets their voltage, BOOT to PH about 5.5 V of 8 V. U2 VDD 3.37 V of 5.5 V; PC1 1.78 V; PC4 1.72 V; PD2 and PD3 2.04 V; all under VDD + 0.3 V. A CC pin shorted to VBUS puts 0.17 mA into PD2 or PD3 through 10 kΩ and 5.9 mW into R1 or R2.
- VOUT_S source impedance 5 kΩ, under Table 3-24's 8.5 kΩ at the shortest sampling time.

Check 5:

- Order at the input is J1, F1, then D1 and D2's rail pin on V5: the clamps are behind the fuse.
- R1 and R2 are 5.1 kΩ from CC1 and CC2 to ground, each line with its own.
- With a blank MCU, PC1 is a floating input and the divider enables U1; TP4 to ground disables it.
- No path from V5 to J2 while U1 is off.

Check 6:

- D4 lights from V3V3 through R12 with no firmware.
- J3 carries GND, SWIO, NRST, UTX. TP3 is ground.

## Not checked

- Whether a Basic or Preferred part exists for J1, U2, L1, F1, D2: no JLCPCB query was made. The assembly page's own BOM match (parts it calls difficult to process) was not run either.
- Stock and library type on the day: the figures are those in `parts/*.jlc.json`, fetched 2026-11-16.
- DC bias of C1, C4, C5, C9, C11: LCSC's Samsung document is the general catalogue with no curve per part. The 25 % loss in `docs/design.md` stays an assumption.
- Loop stability beyond the datasheet's equations: nothing simulated or measured.
- Ripple in pulse-skipping mode, and the hot-plug overshoot on V5: estimated by hand only.
- Finding 12's attach delay: an estimate from diode drops, not a measurement or a simulation.
- `RST_MODE`'s factory setting: the datasheet text names the bit and not its default.
- The WCH-LinkE's SWIO drive, and so the back-power current in finding 17: no WCH-LinkE document was read.
- J2's wire-entry side and J1's overhang: mechanical, Gate 2 and the README's assumptions.
- The board, the Gerbers, the CPL rotations and the firmware: outside Gate 1.
