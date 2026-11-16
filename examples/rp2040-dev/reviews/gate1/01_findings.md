# rp2040-dev 0.1.0: Gate 1 findings

16 Nov 2026. Schematic review against GUIDELINES checks 1 to 6. The layout was not reviewed.

Counts: 0 BLOCKER, 8 SHOULD-FIX, 8 NOTE.

## Files read

- `README.md`, `docs/design.md`, `pcb.toml`, `NOTES.md`, `AGENTS.md`
- `scripts/make_schematic.py` (`PARTS`, `HEADERS`, `PADS`), `hw/rp2040-dev.kicad_sch`, `hw/jlc.kicad_sym`, `hw/rp2040-dev.kicad_pro`
- `parts/*.jlc.json` and `parts/*.easyeda.json`, all 22 codes
- `footprints/*.kicad_mod`, all 3
- `hw/rp2040-dev.kicad_pcb`, only for the position and rotation of J1 to J5 against the board edge

## Datasheets used

| Part | Document | Revision |
| --- | --- | --- |
| U1 | RP2040 Datasheet, datasheets.raspberrypi.com | build-date 2025-02-20, build 3184e62-clean |
| U1 | Hardware design with RP2040, datasheets.raspberrypi.com | Release 2, build date 20/08/2026 |
| U2 | Winbond W25Q128JV | Revision I, 23 Aug 2021 |
| U3 | Torex XC6206 series, the copy LCSC links from C5446 | ETR0305_004b |
| D1 | TECH PUBLIC USBLC6-2SC6, the copy LCSC links from C2827654 | 4 pages, no revision printed |
| J1 | Korean Hroparts TYPE-C-31-M-12 drawing | rev A, drawn 2020.12.08 |
| J2 | JST SH connector catalogue (`eSH.pdf`, jst-mfg.com) | 4 pages, no revision printed |
| Y1 | YXC YSX321SL crystal unit, the copy LCSC links from C9002 | 1 page, no revision printed |
| F1 | LUTE 1206L series PPTC, the copy LCSC links from C7542945 | 10 pages, no revision printed |
| SW1, SW2 | XUNPU TS-1088 drawing | REV A |
| D2, D3 | KENTO KT-0603R specification | A.0, 2018-12-06 |

The brief names ST, Littelfuse and XKB. The parts JLCPCB lists under these codes are made by TECH PUBLIC, LUTE and XUNPU, so their sheets are the ones that apply. ST's USBLC6-2 datasheet did not download (st.com refused the request) and was not used.

## Scope

- Check 1: 12 brief rows and 50 symbols (43 in `PARTS`, 3 headers, 4 test pads) traced both ways.
- Check 2: 108 pins on 11 parts (U1, U2, U3, D1, J1, Y1, J2, D2, D3, SW1, SW2) against the datasheets, pad order of U1, U2, U3, D1, Y1, J1, J2 against the EasyEDA footprints, and 27 header pins against the brief. F1 and the 31 resistors and capacitors have no polarity. The generated schematic was read back: 203 pins on 50 symbols.
- Check 3: 19 of 19 codes in use, from the `parts/*.jlc.json` files fetched 16 Nov 2026. No live query was made.
- Check 4: every row of `docs/design.md` recomputed.
- Check 5: each case in the brief for this review.
- Check 6: test points, access, indicator, the seven acceptance tests, KiCad 9 ERC in `pcb-ci:9-local`.

## Findings

1. **SHOULD-FIX: U3 runs over its dissipation rating at the load the brief requires.** XC6206 ETR0305_004b rates the SOT-23 at 250 mW at 25 °C. At 130 mA the regulator dissipates 254 mW from a 5.25 V bus and 286 mW from 5.5 V (USB-C allows 5.5 V). `docs/design.md` gets 0.25 W and calls that "the SOT-23's rating", which is 100 % of the rating at 25 °C, and the brief asks for 40 °C. Derated linearly to 125 °C (my assumption, the sheet prints no curve) the rating at 40 °C is 212 mW, which allows 109 mA at 5.25 V and 97 mA at 5.5 V. The part has no thermal shutdown. Fix: use the SOT-89 XC6206P332PR (500 mW in the same sheet) or another 3.3 V regulator with at least 0.5 W at 40 °C, or cut the brief's external load so the total stays under 97 mA. Check the replacement with `pcb parts --live`.

2. **SHOULD-FIX: the crystal circuit has about 9 times less start-up margin than the reference circuit, and no document proves it starts.** Y1 is 20 pF, 80 Ω maximum, C0 3 pF maximum (YSX321SL sheet). The reference ABM8-272-T3 is 10 pF, 50 Ω, 3 pF. The transconductance the oscillator must supply, 4·ESR·(2πf)²·(CL+C0)², is 0.96 mA/V for Y1 against 0.19 mA/V, a factor of 5.0. R5 (1 kΩ) with C18 at 33 pF passes 0.37 of XOUT's swing to the crystal against 0.66 with the reference 15 pF, a further 1.78. The RP2040 datasheet publishes no transconductance, so the margin cannot be computed. "Hardware design with RP2040" section 2.3 says any deviation from its crystal circuit needs "extensive testing", and datasheet 2.16.3 says the 1 ms start-up delay is sized for the reference design. The boot ROM uses that delay in BOOTSEL mode and firmware cannot lengthen it there, so acceptance tests 2 and 3 depend on it. Fix: use a 12 MHz crystal that meets datasheet Table 257 (10 pF, 50 Ω maximum, C0 3 pF maximum, 200 µW) with 15 pF capacitors (C1548 is already in `parts/`) and keep R5 at 1 kΩ. If Y1 stays, lower R5 and record the start-up time measured on the first boards at 0 °C and 40 °C before calling the design good.

3. **SHOULD-FIX: the V5 header pin (J3 pin 1) joins the USB bus through F1 alone.** A second 5 V supply on J3 pin 1 while USB is plugged in is tied to the host's VBUS through 0.15 Ω to 0.70 Ω (LUTE Rmin and R1max). A 0.25 V difference drives 0.36 A to 1.67 A and a 0.5 V difference 0.71 A to 3.33 A, into the host port or out of it, and F1 passes anything under 1.0 A for good. USB forbids a device from sourcing VBUS. The README does not say whether V5 is an output, an input or both. Fix: either add a Schottky diode from VBUS to V5 after F1 (the regulator still has headroom on a 4.75 V bus; recheck it at 4.40 V) or state in the README and on the silkscreen that V5 is an output only and must never be fed while USB is connected.

4. **SHOULD-FIX: 3.3 V fed into the board with no USB drives U3 backwards.** J3 pin 3 and J2 pin 2 are both on V3V3. A bench supply on J3 pin 3, or a powered Qwiic host on J2, raises U3's output with its input at 0 V. ETR0305_004b limits VOUT to VIN + 0.3 V as an absolute maximum. Current flows through U3's pass transistor into C1 and C2 (11 µF), the V5 pin and TP1 rise to about 2.7 V, and through F1 so do the USB connector's VBUS contacts. Fix: state in the README that 3V3 is an output and J2 must not be joined to a bus that another board powers, or fit a regulator with reverse-current blocking, or put a Schottky diode from V3V3 to V5 to hold U3 inside its rating.

5. **SHOULD-FIX: the bus sees 11 µF nominal, over USB 2.0's 10 µF limit, with no waiver.** C1 (10 µF) and C2 (1 µF) sit on V5 behind F1; at +10 % they are 12.1 µF. `docs/design.md` records the 1 µF excess but the README carries no waiver. Another 12.9 µF on V3V3 charges through U3 at plug-in. The XC6206 sheet asks for 1 µF at the input, which C2 already supplies. Fix: change C1 to 4.7 µF or remove it. If it stays, write the waiver in the README with the effective capacitance of CL10A106KP8NNNC at 5 V from Samsung's bias curve.

6. **SHOULD-FIX: C1 is rated 10 V on a 5 V rail.** C19702 (CL10A106KP8NNNC, 0603, 10 V) on V5 has 1.90 times the working voltage at 5.25 V and 1.82 times at 5.5 V. GUIDELINES check 4 asks for 2 times. C4, the same part on 3.3 V, has 2.97 times and is fine. Fix: a 16 V or 25 V part for C1 (finding 5 may remove it).

7. **SHOULD-FIX: five Extended parts carry no justification in the README.** J1 (C165948), J2 (C160404), U1 (C2040), D1 (C2827654) and F1 (C7542945) are `componentLibraryType` "expand" with `preferredComponentFlag` false, about $3 each and $15 an order. GUIDELINES check 3 wants each Extended line justified. Fix: add the justification table to the README, and query JLCPCB for a Basic or Preferred USB-C receptacle, ESD array and resettable fuse first.

8. **SHOULD-FIX: `docs/design.md` has no current sum, and two loads have no limit.** The supply section lists the 3.3 V loads but gives no figure for the RP2040 and no total. The brief gives no current for the V5 pin, and it does not say that current sourced by the 17 header GPIOs (up to 50 mA, IIOVDD_MAX, datasheet Table 625) comes out of the same rail as the 30 mA allowed for loads. My sums: 83.8 mA for the board with the datasheet's highest figure (Table 637 "Popcorn" maximum, 16.6 mA + 35.5 mA), the flash at 25 mA, both LEDs and both pull-ups low, and 113.8 mA with the 30 mA of loads. At the pin limits (VREG 100 mA, IOVDD 50 mA) the board alone is 183.7 mA. F1 holds 0.42 A at 40 °C, which leaves 0.29 A for the V5 pin. Fix: write the sum into `docs/design.md`, state in the brief that GPIO source current counts inside the 30 mA, and give the V5 pin a limit (0.25 A fits F1 at 40 °C).

9. **NOTE: R3 and R4 are 22 Ω where the datasheet requires 27 Ω.** RP2040 datasheet 1.4.2 and Table 620 say "27Ω series resistor required for USB operation", and it gives no driver impedance, so the 5 Ω shortfall cannot be placed against USB's 28 Ω to 44 Ω window from documents. GUIDELINES "Part selection" prescribes this substitution. `docs/design.md` records it; add it to the README's assumptions, since only a built board confirms it.

10. **NOTE: D1 is TECH PUBLIC's USBLC6-2SC6, and its working voltage is 5 V.** VBUS may reach 5.25 V (USB 2.0) or 5.5 V (USB-C). TECH PUBLIC gives VRWM 5 V and breakdown 6 V minimum, with leakage specified only at 5 V. The bus stays under breakdown. Name the maker in `docs/design.md`; it says only "USBLC6-2SC6".

11. **NOTE: the I2C figure in `docs/design.md` is wrong.** It says 2.2 kΩ serves fast mode "up to about 200 pF". The 300 ns rise limit gives 300 ns / (0.8473 × 2.2 kΩ) = 161 pF; at 200 pF the rise time is 373 ns. Most Qwiic boards carry their own pull-ups: one more 2.2 kΩ pair makes 1.1 kΩ, and two make 733 Ω, under the 989 Ω that a 3 mA sink at 0.4 V allows. Correct the figure and say how many pulled-up devices J2 takes.

12. **NOTE: the clean ERC proves connectivity only.** KiCad 9 ERC reports 100 warnings, all library links (50 `lib_symbol_issues`, 50 `footprint_link_issues`), and no electrical violation. Every one of the 140 library pins is typed `passive`, so the pin-conflict and undriven-power checks cannot fire. My script found no single-pin net among the 46.

13. **NOTE: acceptance test 1's lower limit for TP2 is the regulator's minimum at one load.** XC6206P332 is 3.234 V to 3.366 V at 30 mA, with up to 60 mV of load regulation from 1 mA to 100 mA, so a good board under load can read 3.17 V. The 3.23 V limit holds only while the board draws less than about 30 mA. Say "in BOOTSEL mode, nothing on the headers" in the test, or widen it to 3.17 V.

14. **NOTE: the acceptance tests lack a supply-current check and a test program.** No test measures the current from VBUS, which the first power-up needs (expect about 15 mA in BOOTSEL mode: 9.4 + 1.2 + 1.4 mA typical from Table 637, plus D3 and the regulator). Test 7 needs a program that toggles 17 pins; `firmware/` is empty and firmware is out of scope, so name where that program comes from. VBUS ahead of F1 has no test pad, so an open F1 and a dead cable read the same at TP1.

15. **NOTE: three fetched parts are used by nothing.** C1548 (15 pF), C1557 (27 pF) and C2296 (KT-0805Y) are in `parts/` and `hw/jlc.kicad_sym` and in no entry of `PARTS`. Remove them, or use C1548 for finding 2.

16. **NOTE: pins that a cable or a person touches without protection.** CC1 and CC2 have only R1 and R2; SDA and SCL on J2 and the header pins go straight to the RP2040 (2 kV HBM, 4 kV on the fault-tolerant pins, Table 623). GPIO26 to 28 are not fault-tolerant (Table 615), so a signal on J4 pins 3 to 5 with the board unpowered feeds IOVDD through the pad. Common practice on a development board; say so in the README.

## Checked and found right

- Generated schematic against the source: 50 symbols, 203 pins, 0 mismatches with `PARTS`, `HEADERS` and `PADS`; 0 wires, 191 labels and 12 no-connects, every one on a pin end; 46 nets, none with one pin. `hw/jlc.kicad_sym` pin numbers and names equal the EasyEDA symbols for all 22 parts, and symbol numbers equal footprint pad names for all 22.
- U1, 57 of 57 pins against datasheet Tables 615 to 621: IOVDD 1, 10, 22, 33, 42, 49; DVDD 23, 50; VREG_VIN 44; VREG_VOUT 45; USB_VDD 48; ADC_AVDD 43; GND 57; TESTEN 19 to ground; XIN 20, XOUT 21; SWCLK 24, SWD 25; RUN 26; USB_DM 46, USB_DP 47; QSPI 51 to 56; GPIO0 to 29 on 2 to 9, 11 to 18, 27 to 32, 34 to 41. The ten unused GPIOs are no-connect and reset to a pull-down.
- U2, 8 of 8 pins against Winbond 3.1: /CS 1, DO (IO1) 2, IO2 3, GND 4, DI (IO0) 5, CLK 6, IO3 7, VCC 8, each on the matching RP2040 QSPI pin (SS 56, SD1 55, SD2 54, SD0 53, SCLK 52, SD3 51). The -IQ part ships with QE = 1, so pin 7 is IO3 and cannot hold the chip.
- U3: VSS 1, VOUT 2, VIN 3 (ETR0305_004b), and the EasyEDA pads put 3 alone on one side with 1 and 2 opposite, in the datasheet's top-view order. The VIN/VOUT swap named in GUIDELINES is not present.
- D1: I/O1 on 1 and 6, GND 2, I/O2 on 3 and 4, VBUS 5 (TECH PUBLIC page 1), D+ through 1 and 6, D− through 3 and 4.
- J1: A6 and B6 are D+, A7 and B7 are D−, A5 CC1, B5 CC2, A4/B9 and B4/A9 VBUS, A1/B12 and B1/A12 ground, SBU open, shell to ground. The EasyEDA pad row (A1B12, A4B9, B8, A5, B7, A6, A7, B6, A8, B5, B4A9, B1A12) is the order on the Hroparts land pattern. On the board J1's shell pads sit at y = 22.6 mm beside the edge at y = 20 mm, mouth outwards.
- J2: pin 1 GND, 2 3.3 V, 3 SDA, 4 SCL, tabs 5 and 6 to ground. The JST catalogue's front view of the side-entry header puts circuit 1 on the left looking into the mouth with the board below; the EasyEDA footprint puts pad 1 at x = −1.5 mm with the tabs (the mouth side) towards the viewer, which is the same end. On the board the tabs sit at y = 66.6 mm beside the edge at y = 68 mm, mouth outwards. This closes the README's assumption about the socket's pin 1.
- Y1: pads 1 and 3 are the crystal, 2 and 4 ground (YSX321SL "Top View Crystal Connection"), and the EasyEDA pads 1 and 3 are diagonal. C17 and C18 sit on the crystal's pads, R5 between XOUT and the crystal.
- D2, D3: pad 1 anode, pad 2 cathode in both the KENTO drawing and the EasyEDA symbol; anodes to the resistors, cathodes to ground.
- J3, J4, J5: 24 header pins carry 5 V, 3.3 V, RUN, four grounds and the 17 GPIOs the brief lists, none twice. J5 is SWCLK, GND, SWDIO. The rows are 20.32 mm apart (x = 22.54 mm and 42.86 mm) with pin 1 at the same end.
- Requirements trace: every brief row has parts (U1, U2, Y1; J1, R1 to R4; U3, F1, C1 to C4; J3 to J5; J2, R11, R12; SW1, SW2, D2, D3, R9, R10; F1, D1). Every part traces to a row or to check 6 (TP1 to TP4) or a datasheet requirement (C5 to C19, R5 to R8). No part does nothing.
- JLCPCB: all 19 codes are `componentProductType` 0 (Economic). 14 are Basic, 5 Extended (finding 7). Lowest stock is F1 at 36,856 for a need of 5; every code is over 1000 and over 20 times the need, so no buy-ahead.
- Regulator input: VBUS 5.5 V maximum against 6.0 V operating and 7.0 V absolute. At a 4.40 V bus V5 is 4.31 V after F1 at 0.70 Ω, against 4.18 V needed (dropout 680 mV maximum at 100 mA, scaled to 130 mA): 0.13 V of margin. CIN and CL of 1 µF match the sheet's application circuit.
- V3V3 range 3.174 V to 3.366 V against IOVDD 3.63 V maximum, USB_VDD 3.135 V minimum and the flash's 2.7 V to 3.6 V.
- Capacitor ratings other than C1: 4.55 times or more on V5 (C2), 2.97 times or more on 3.3 V, 21 times on 1.1 V.
- RP2040 decoupling: 100 nF on each of 6 IOVDD pins, USB_VDD and ADC_AVDD, 100 nF on each DVDD pin, 1 µF at VREG_VIN and VREG_VOUT (datasheet 2.10.1).
- Crystal load: 33 pF / 2 + stray = 19.5 pF at 3 pF stray, 20.0 pF at 3.5 pF, against 20 pF.
- LEDs: 1.5 mA each at 1.8 V, 0.83 mA to 1.78 mA over tolerance, against 25 mA rated. D3 lights from the rail with no firmware; D2 is off at reset (GPIO25 pull-down).
- Pull-ups alone: 1.5 mA per line, inside a 3 mA sink.
- Fuse: 0.50 A hold and 1.00 A trip at 25 °C, 0.42 A hold at 40 °C, 16 V, 0.15 Ω to 0.70 Ω; 91 mV drop at 130 mA.
- Resistor power: the highest is R7 at 11.3 mW with BOOTSEL held, 18 % of 62.5 mW.
- CC: 5.1 kΩ ± 1 % on CC1 and on CC2 separately.
- Flash chip select: R6 holds /CS at VCC during power-up, which Winbond requires ("/CS must track the VCC supply level at power-up", write protection section). With BOOTSEL held QSPI_SS sits at 0.34 V to 0.36 V against VIL 0.8 V.
- RUN: R8 and the internal pull-up hold it high; SW2 pulls it to ground.
- Debug probe on J5 with no USB: SWCLK and SWD are fault-tolerant pins, which take up to 3.63 V with IOVDD at 0 V (Table 614).
- 5 V on J3 pin 1 with no USB: the board runs; VBUS contacts on J1 are live through F1, and D1 is inside its rating.
- Switch: 3.4 mA on SW1 and 0.34 mA on SW2 against 50 mA at 12 V.
- Acceptance test 1's TP4 range of 1.05 V to 1.15 V covers the regulator's 1.067 V to 1.133 V (1.1 V ± 3 %, Table 192). Tests 2 to 6 name parts that exist (SW1, D2, SW2, J5, J2).
- Design for test: pads on V5, V3V3, GND and V1V1; SWD on J5; BOOTSEL and reset buttons; power LED on the rail.

## Not checked

- The RP2040 oscillator's transconductance and the crystal's start-up time: no document gives them (finding 2). Drive level in Y1 was not computed for the same reason.
- DC-bias loss of the Samsung capacitors: the curves were not fetched, so the effective VBUS capacitance in finding 5 is the nominal figure.
- Datasheet Figure 172 (DVDD current against frequency) was not read; the budget uses Table 637.
- ST's USBLC6-2 datasheet (download refused); Littelfuse and XKB sheets (the listed parts are other makers').
- Live JLCPCB stock, price, the assembly page's BOM match, and Basic or Preferred substitutes for the five Extended parts.
- U3's thermal resistance on this board: finding 1 uses the sheet's rating and my linear derating.
- Hot-plug overshoot on V5 was estimated by hand (cable inductance against F1's resistance), not simulated.
- LED and connector orientation on the tape, CPL rotations, the USB-C plug's overmold, the layout, routing and firmware.

## Scripts

All under `/private/tmp/claude-501/-Users-amon-projects-pcb/a4ecf4e0-8aa0-40f6-95e1-899096d65cba/scratchpad/gate1-rp2040/`:

- `dump_parts.py`: JLCPCB data, EasyEDA symbol pins and footprint pads per code.
- `sch_vs_parts.py`: rebuilds the netlist from the `.kicad_sch` and compares it with `PARTS`; compares `jlc.kicad_sym` with the EasyEDA symbols.
- `pin_check.py`: each pin against tables I transcribed from the datasheets; pad order in the footprints.
- `sums.py`: the sums in findings 1 to 8 and in the list above.
- `board_orient.py`: connector pad positions against the board edge.
- `fetch.sh`: downloads one datasheet. `erc.rpt` is KiCad's ERC report; `ds/` holds the datasheets.
