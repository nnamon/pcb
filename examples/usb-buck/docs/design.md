# usb-buck: design sums

Every value on the schematic and where it comes from. Datasheet references are to the TPS54331 datasheet SLVS839H (October 2023) unless another is named. Nothing here is simulated or measured: the board has not been built.

## Input

| Quantity | Value | Source |
| --- | --- | --- |
| VBUS at J1 | 4.4 V to 5.5 V | 5.5 V is USB's maximum; 4.4 V allows 0.35 V of cable drop under a 4.75 V source |
| Input current at 1.5 A out | 1.16 A at 5.0 V, 1.31 A at 4.4 V | 3.27 V × 1.5 A at 85 % efficiency |
| F1 | 2 A fast, 63 V, 1206 (0466002.NRHF) | 1.5 times the largest input current. It opens within 5 s at 4 A, so it protects against a source that can give 4 A or more, not against a 3 A one |
| D1 | SMF5.0A, 5 V stand-off, 6.4 V minimum breakdown, clamps at 9.2 V | behind the fuse, against hot-plug overshoot. It does not make F1 open on a sustained over-voltage: that needs 4 A through D1, which fails short first |
| D2 | USBLC6-2SC6 on CC1 and CC2, rail pin on V5 | the two lines a cable touches that are not power |
| R1, R2 | 5.1 kΩ, CC1 and CC2 to ground | USB Type-C sink |

The source tells a sink how much it may draw by the voltage it leaves on the connected CC line across the 5.1 kΩ: 0.25 V to 0.61 V for default USB current, 0.70 V to 1.16 V for 1.5 A, 1.31 V to 2.04 V for 3 A (USB Type-C specification, sink vRd thresholds). R9 and R10 (4.7 kΩ) take both lines to MCU ADC inputs so firmware can read it. The ADC sees up to 9.8 kΩ (R9 plus R1), under the 10 kΩ its error figures are given for; with 3 sampling cycles the limit is 8.5 kΩ, so firmware samples these two channels for 9 cycles or more.

## Regulator

U1 is a TPS54331DR: 3.5 V to 28 V in, 570 kHz (456 to 684 kHz), 0.8 V reference (0.772 to 0.828 V), switch current limit 3.5 A minimum. It is a Preferred part at JLCPCB, so it carries no loading fee; a synchronous regulator made for 5 V inputs would need fewer parts and each one found was Extended.

| Part | Value | Sum |
| --- | --- | --- |
| R3, R4 | 4.7 kΩ, 1.5 kΩ | VOUT = 0.8 V × (1 + 4.7/1.5) = 3.307 V; 3.14 V to 3.48 V over the reference's ± 3.5 % and 1 % resistors (equation 5), which is the brief's range. No pair of 1 % resistors holds ± 5 % round a ± 3.5 % reference |
| L1 | 6.8 µH, 3.9 A saturation, 3 A rated, 35 mΩ | Equation 8 with KIND = 0.3 at 5.5 V in: 5.2 µH minimum. Ripple 0.43 A at 5.5 V in, 0.37 A at 5.0 V (equation 9); peak 1.71 A, RMS 1.51 A |
| D3 | SS34, 40 V, 3 A | Reverse voltage over VIN + 0.5 V; average current (1 − D) × 1.5 A = 0.61 A at 5.5 V in; about 0.3 W |
| C1, C2 | 10 µF 25 V X5R 0805, 100 nF 50 V | 10 µF is the datasheet's recommended bypass (8.2.2.4). Ripple by equation 6: 73 mV with 10 µF, 117 mV if bias leaves 6 µF. Rated 4.5 times VBUS's maximum |
| C4, C5 | 2 × 22 µF 25 V X5R 0805, ± 20 % | Taken as 33 µF at 3.3 V bias (a quarter lost; not read from the maker's curve), and 26.4 µF with both at −20 %. Output ripple by equation 13: about 2 mV. Capacitor RMS current 0.10 A. Rated 7 times the output |
| C3 | 100 nF | Bootstrap, the datasheet's value (8.2.2.8) |
| C8 | 10 nF | Slow start 4 ms (equation 3); the datasheet asks 1 ms to 10 ms and under 27 nF |
| R6, R7 | 120 kΩ, 51 kΩ | Under-voltage lockout (equations 1 and 2): starts at 4.07 V and stops at 3.71 V with the 1.25 V typical threshold, 4.41 V and 4.05 V at its 1.35 V maximum. The datasheet recommends the divider when VIN is under VOUT + 2 V. EN sits at 1.63 V at 5.0 V in and 1.78 V at 5.5 V, under its 6 V maximum. The MCU pin on EN (PC3, 1 µA maximum leakage) moves each threshold by up to 0.12 V |
| R5, C6, C7 | 12 kΩ, 2.2 nF, 100 pF | Type II compensation (equations 20 to 28). With 33 µF: crossover 17 kHz (the datasheet's limit is 25 kHz), zero 6.0 kHz, pole 133 kHz, phase margin 70°. With 26.4 µF the crossover is 21 kHz, with 44 µF 13 kHz. 25 kHz is reached at 22.4 µF, half the nominal 44 µF, which is the case to look for if the output rings |

The output the regulator can hold is limited by its 91 % maximum duty (equation 32, with 200 mΩ switch resistance and 0.5 V across D3): 3.63 V at 4.4 V in and 1.5 A. At 1.5 A the output leaves regulation at 4.05 V to 4.24 V in, above the lockout's stop at 3.7 V to 4.05 V: between the two it sags and stays on. When the lockout trips the load goes, the input recovers by the source's drop, and the regulator restarts 4 ms later, so with more than 0.27 Ω of source and cable it cycles. The lockout alone does not turn a loaded output off cleanly; firmware does, by holding EN low once VOUT_S reads under 3.1 V.

Dissipation in U1 at 5 V in and 1.5 A out (8.2.2.11): 0.19 W and 23 °C above ambient with the 115 mΩ typical switch, 0.32 W and 37 °C with the 200 mΩ maximum, at the D package's 116.3 °C/W.

## Supervisor

U2 is a CH32V003F4P6 (datasheet V1.8). Its absolute maximum supply is 5.5 V, the same as VBUS's maximum, so it runs from its own regulator: U3, an XC6206P332MR (3.3 V, 6 V maximum input), fed from V5 through R8 (22 Ω) with 1 µF on each side (C9, C11) and 100 nF at the MCU's VDD pin (C10). U2 is powered whenever VBUS is, whether or not the output is on.

| Pin | Net | Purpose |
| --- | --- | --- |
| 13, PC3 | EN | Open-drain low turns the regulator off. Left as an input (reset state, blank MCU) the divider enables the regulator. PC3 is a standard pin (1 µA maximum leakage); the 5 V tolerant pins leak up to 3 µA, which through R6 would move the lockout by 0.36 V |
| 20, PD3/A4 | CC1_S | CC1 through R9 (4.7 kΩ); at most 2.04 V |
| 19, PD2/A3 | CC2_S | CC2 through R10 (4.7 kΩ) |
| 14, PC4/A2 | VOUT_S | Half the output through R11 and R15 (10 kΩ each): 1.64 V, 5 kΩ source, under the ADC's 10 kΩ limit |
| 12, PC2 | LED_A | D5 (yellow) through R13 (470 Ω): 2.6 mA at 2.1 V |
| 11, PC1 | LED_B | D6 (red) through R14 (470 Ω): 2.8 mA at 2.0 V |
| 10, PC0 | BTN | SW1 to ground; the internal pull-up (35 to 55 kΩ) holds it high |
| 18, PD1 | SWIO | Single-wire debug, J3 pin 2 |
| 4, PD7 | NRST | J3 pin 3 |
| 2, PD5 | UTX | UART transmit, J3 pin 4 |

Pins 1, 3, 5, 6, 8, 15, 16 and 17 are not connected.

D4 (red) lights from the 3.3 V output through R12 (680 Ω): 1.9 mA at 2.0 V, with no firmware.

## Resistor dissipation

The largest is R8 at 9 mW with 20 mA through it, against 100 mW for an 0603; R14 7 mW with a 1.5 V LED, R12 3 mW, R1 and R2 0.8 mW each when the source offers 3 A.

## Idle current

With no load at 5 V in: the MCU 6.4 mA (typical at 48 MHz; its datasheet gives no maximum), the regulator's input 4.1 mA for D4 and the dividers, D1 up to 0.4 mA, R6 and R7 0.03 mA: 10.9 mA. The acceptance limit is 20 mA.

## Layout

After the datasheet's 8.4.1 and Figure 8-16, with these distances as placed (pad centre to pad centre, `pcb check`'s `near` rules):

| From | To | Distance |
| --- | --- | --- |
| C1 | U1 VIN | 3.1 mm |
| C3 | U1 BOOT | 2.6 mm |
| D3 | U1 PH | 3.9 mm |
| L1 | U1 PH | 7.0 mm |
| C4 | L1 | 5.3 mm |

U1 is an SOIC-8 with VIN on pin 2 and GND on pin 7, on opposite sides of the body, so C1's ground cannot reach the ground pin on the top side without passing C3. It returns through a via beside its ground pad, the bottom pour, and two vias under the IC: `pcb check` measures 11.7 mm of copper from VIN through C1 and back to GND. D3's anode joins U1's ground pin by 3.7 mm of 0.6 mm track and runs on to C4 and C5 by 1 mm track, with three vias to the bottom pour along it.
