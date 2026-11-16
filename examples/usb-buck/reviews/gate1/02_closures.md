# usb-buck v0.1.0: Gate 1 closures

16 Nov 2026. Each finding of `01_findings.md` with what was done. The board was already routed when the review ran, so each change below was made on the routed board: `pcb sync --rip`, `pcb route` for the nets that changed, `pcb zone`, then `pcb check --fab` (0 unwaived) and a new `pcb release`.

| Finding | Closed by |
| --- | --- |
| 1, output outside ± 5 % | R3 4.7 kΩ and R4 1.5 kΩ: 3.307 V nominal, 3.14 V to 3.48 V. The brief and acceptance tests 1 and 2 now give that one range |
| 2, start above 4.4 V | The brief says it starts by 4.5 V and runs down to 4.4 V. The divider is unchanged: lowering the start puts the stop on the datasheet's 3.5 V floor |
| 3, EN leakage | EN moved from PC1 (5 V tolerant, 3 µA) to PC3 (standard, 1 µA): ± 0.12 V. LED_B took PC1 |
| 4, crossover over 25 kHz | R5 12 kΩ: 17 kHz at 33 µF, 21 kHz at 26.4 µF |
| 5, no clean turn-off under load | The brief no longer claims it. `docs/design.md` gives the sag, the cycling and the firmware rule (hold EN low under 3.1 V on VOUT_S). No divider on V5 was added |
| 6, acceptance test 4 | Rewritten: no load, bench supply on TP1 and TP3, off between 3.5 V and 4.15 V, on between 3.9 V and 4.5 V |
| 7, back-power from J2 | Stated in the brief and the summary: J2 is an output only, with the consequence. No series diode: its drop would come out of the 4.4 V minimum |
| 8, no test point on the MCU rail | TP5 on V3V3_MCU. The pre-power check names F1's pad for VBUS |
| 9, CC source impedance | R9 and R10 4.7 kΩ: 9.8 kΩ. `docs/design.md` states 9 sampling cycles or more for the two channels |
| 10, starts before firmware | Stated in the brief's "Source current" row |
| 11, floating inputs on a blank MCU | No change; no rating is exceeded. For firmware: enable PC0's pull-up, set pins 1, 3, 5, 6, 8, 15, 16 and 17 to pull-up or analog |
| 12, D2's rail pin loads CC unpowered | No change; the estimate leaves a 3 A source inside its debounce time. If one fails to attach on a built board, leave D2 pin 5 unconnected |
| 13, F1 against a 3 A source | `docs/design.md` now says what F1 and D1 do and do not protect against |
| 14, 5.0 V stand-off at 5.5 V | No change: neither part conducts hard under 6 V |
| 15, U3 behind D1's 9.2 V clamp | No change: R8 and C9 filter a hot-plug ring; a sustained input over 6 V is outside the brief |
| 16, current limit over L1 and D3 | No change, as the datasheet's own example; no short-circuit test is added |
| 17, J3 has no supply | Acceptance test 5 says USB power is needed. NRST on a blank chip is left to bring-up |
| 18, ERC cannot see pin types | No change: `pcb symbol` types every pin passive (`pcb` README, "Known limits") |
| 19, ripple at light load | Acceptance test 2 records it at no load and 50 mA |
| 20, idle limit | 20 mA, with the sum in `docs/design.md` |
| 21, D4 dim at a corner | No change |
| 22, small differences | `docs/design.md` corrected: input ripple, capacitor RMS current, R1, R2, R8 and R14 dissipation, U1's dissipation at the maximum on-resistance |
| 23, Gate 1 after layout | Stated in the README. H1 to H4 are board holes made by `pcb edit`, not parts |
