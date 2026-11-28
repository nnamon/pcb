# am3356-sbc boards

Two layouts of am3356-sbc 0.2.0 (an AM3356 with DDR3 on 6 layers), copied from that project's repository for the
0.13.0 length cases. `v013_cases.py` unpacks them; `groups.toml` holds the groups the project checks.

| File | Commit | What it is |
| --- | --- | --- |
| `fe7216b.kicad_pcb.gz` | fe7216bdeceb0d1db035c7b1ec0b414affb6b1bf | Stage B: DDR3 routed and matched on planar track length. With via barrels counted, 21 nets are outside TI's ±0.635 mm |
| `872e3ab.kicad_pcb.gz` | 872e3abada969b026bb4a4d08c1a801d0312839e | The same nets fixed by the project's scripts: worst 0.548 mm (lane 0, D1), 0.461 mm (lane 1, D11), 0.553 mm (address and control, A4), by its `v0.2.0_pathlen.py` |
| `board.kicad_pro` | both | The board's rules (0.1 mm clearance), the same at both commits |

The board is mid-routing: 443 connections of other nets are open at both commits, so KiCad DRC is not clean, and the
gate compares counts.
