# rp2040-dev: design sums

Every value on the schematic and where it comes from. "Hardware design" is Raspberry Pi's "Hardware design with RP2040"; "datasheet" is the RP2040 datasheet. Nothing here is simulated or measured: the board has not been built.

## Supply

| Part | Value | Source |
| --- | --- | --- |
| F1 | 0.5 A hold (0.42 A at 40 °C), 1 A trip, 16 V resettable fuse, 0.15 Ω to 0.70 Ω | 0.13 A for the board and its loads and 0.25 A for the V5 pin |
| D4 | B5819W Schottky, 40 V, 1 A, between the fuse and V5 | A second 5 V supply on the V5 header pin cannot feed the USB host. About 0.3 V at 0.1 A |
| U3 | XC6206P332MR (Torex ETR0305): 3.3 V ± 2 %, 200 mA, 6 V maximum input, 250 mW at 25 °C in SOT-23 | Input 5.5 V less D4's drop at most. At 104 mA: 0.20 W from a 5.5 V bus, 0.17 W from 5.25 V, against about 0.21 W at 40 °C with the rating derated in a straight line to 125 °C (the datasheet prints no curve). The SOT-89 version has room to spare and did not fit between the header and the RP2040's capacitors |
| C2 | 1 µF 25 V on 5 V | the XC6206 datasheet's input capacitor; the only capacitance on the bus side, under USB's 10 µF |
| C3, C4 | 1 µF and 10 µF on 3.3 V | 1 µF is the XC6206 datasheet's output capacitor. They charge through U3 at plug-in, limited by its current limit |
| D1 | USBLC6-2SC6 (TECH PUBLIC's, 5 V working, 6 V minimum breakdown) on D+ and D− | the lines a cable touches. Its rail pin is left open: its lines then clamp through its own diode, and the one via that fits between its pad rows goes to its ground pad |
| R1, R2 | 5.1 kΩ, CC1 and CC2 to ground | USB Type-C sink |

Current on 3.3 V, the highest figures:

| Load | mA |
| --- | --- |
| RP2040, the datasheet's highest test case (Table 637, "Popcorn", maximum): 16.6 mA on DVDD through the core regulator and 35.5 mA on IOVDD | 52.1 |
| Flash while programming | 25 |
| D2 and D3 | 2.6 |
| I2C pull-ups, both lines low | 3 |
| The board | 83.8 (the brief says 84) |
| Loads on the 3V3 pin and J2, and current sourced by the GPIO pins | 20 |
| In all | 104 |

3V3 is an output only: 3.3 V fed into the 3V3 pin or J2 with no USB drives U3 backwards, past its limit of VOUT no more than 0.3 V over VIN. Do not join J2 to a bus another board powers unless that board's supply line is left out of the cable.

## RP2040

| Part | Value | Source |
| --- | --- | --- |
| C5 to C10 | 100 nF for the IOVDD pins: C5 at pin 1, C6 at 10, C8 at 33, C9 at 42 on short tracks; C7 4.3 mm from pin 22 through the plane; pin 49 shares C11 with pin 48, and C10 is a second capacitor beside pin 1 | Hardware design, minimal design, which has one at each pin |
| C11, C12 | 100 nF at USB_VDD and ADC_AVDD | the same |
| C13, C14 | 1 µF at VREG_IN (written VREG_VIN in the datasheet) and VREG_VOUT | Datasheet, core supply regulator |
| C15, C16 | 100 nF at each DVDD pin (23, 50) | Hardware design |
| R3, R4 | 22 Ω in series with D+ and D− | The datasheet asks 27 Ω (1.4.2); 27 Ω in 0402 is an Extended part at JLCPCB and 22 Ω is Basic (GUIDELINES, "Part selection"). Only a built board confirms it |
| Y1 | ABM8-272-T3: 12 MHz, 10 pF load, 50 Ω maximum ESR | The crystal of Hardware design's minimal design, which the RP2040 datasheet's Table 257 and its 1 ms start-up delay are written for. JLCPCB's Basic 12 MHz crystal (20 pF, 80 Ω) asks about five times the transconductance |
| C17, C18 | 15 pF | Hardware design |
| R5 | 1 kΩ in series with XOUT | Hardware design |
| U2 | W25Q128JVSIQ, 16 MB | A flash the RP2040's boot ROM reads; JLCPCB Basic part |
| R6 | 10 kΩ, chip select to 3.3 V | holds the flash deselected while the RP2040 is in reset |
| R7 | 1 kΩ from chip select to the BOOTSEL button | Hardware design |
| R8 | 10 kΩ, RUN to 3.3 V | with the reset button to ground |
| R9, R10 | 1 kΩ with a red LED | 1.3 mA at 2.0 V |
| R11, R12 | 2.2 kΩ, SDA and SCL to 3.3 V | 1.5 mA each when low; I2C fast mode's 300 ns rise up to 161 pF. One more device with 2.2 kΩ pull-ups makes 1.1 kΩ; a third makes 733 Ω, under the 989 Ω a 3 mA driver allows |

Pin 57, the pad under the package, is the RP2040's only ground. TESTEN (pin 19) is tied to ground.

## Board

Four layers: signals on the front and back, ground on the first inner layer and poured on both outer layers, 3.3 V on the second inner layer. Each 3.3 V pad or joined group of pads has a via to the plane and each capacitor's ground pad a via to ground, placed by `scripts/v0.1.0_fanout.py`. Pins 22, 48 and 49 have no room for a via beside them and take theirs under the package, between the pin row and the ground pad, so the plane feeds pins 48 and 49 first and C11 hangs 1.3 mm of track behind them. The three 1.1 V pins have a capacitor each (C14 at pin 45, C15 at pin 23, C16 at pin 50).

The USB pair runs 7 mm from the series resistors straight to pins 46 and 47, 0.2 mm tracks 0.2 mm apart, over ground. It is not laid to a 90 Ω differential impedance: at full speed (12 Mbit/s) a run this short does not need it.

`pcb check` reads the decoupling loops as 18.0 mm (3.3 V), 15.6 mm (the flash) and 13.2 mm (1.1 V). Each counts four vias at the board's full 1.6 mm, where the ground plane is about 0.2 mm under the front layer, so the real loops are shorter by several millimetres.
