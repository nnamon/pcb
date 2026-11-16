# Changelog

## 0.1.0

- Project created with `pcb new`; schematic, placement, routing and release files made with `pcb` 0.12.
- Gate 1 (on the routed board): R3 and R4 to 4.7 kΩ and 1.5 kΩ (output centred at 3.307 V); R5 to 12 kΩ (crossover under 25 kHz at the capacitors' low tolerance); EN from PC1 to PC3 (1 µA leakage, not 3 µA) and LED_B to PC1; R9 and R10 to 4.7 kΩ (ADC source impedance); TP5 on the MCU's rail.
- Gate 2: J3's bottom labels put in pin order; pin-1 and cathode marks outside U1, D1 and D3; thermal spokes on J2's and J3's ground pins; verification record, checksums, schematic PDF, full BOM and released assembly drawing added.
