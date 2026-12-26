# pcb

`pcb` is a command-line tool that takes a KiCad project from an empty folder through parts, placement, routing, copper zones and checks to the Gerber, BOM and CPL files JLCPCB makes and assembles a board from. It is written to be driven by an AI agent as much as by a person. An agent can't look at the board, so a regulator wired by the wrong pin numbering, or a part the assembly line turns the wrong way, would show up only in JLCPCB's order preview or on the boards that arrive. `pcb` checks against JLCPCB's own data instead: `pcb sync` refuses a pin whose name differs from JLCPCB's symbol, and `pcb parts` matches each assembled footprint to JLCPCB's to solve the CPL rotation. `pcb edit`, `route`, `shove`, `tidy`, `tune`, `place`, `zone`, `paste` and `art` keep the old board if KiCad's DRC gets worse, and `pcb release` reads the plotted Gerbers back against the board's nets and JLCPCB's limits before anything is ordered.

It works within these limits:
- JLCPCB only, 1.6 mm boards;
- 2 or 4 copper layers for a board `pcb sync` makes;
- assembled parts on the top side;
- boards in KiCad 10's file format, with KiCad 10.0.8 installed;
- tested only in the Ubuntu 24.04 image built from `ci/`.

[`GUIDELINES.md`](GUIDELINES.md) is the standard every board here follows: the stages a board goes through, two independent review gates, the 21 checks before an order, file naming, version numbers, JLCPCB's rules and the first power-up.

## Workflow

These steps take a new board from an empty folder to an order. `pcb route`, `pcb bottleneck`, `pcb shove`, `pcb tidy`, `pcb edit`, `pcb info` and `pcb render` take the board's path; the other commands find `pcb.toml` in the current folder, or in `--project DIR`.

1. Run `pcb new my-board --size 60x40`. It prints:

   ```
   wrote my-board: my-board, 2 layers, 19 files. Next: git init, draw hw/my-board.kicad_sch, pcb parts --live, pcb sync
   ```

   The folder holds `pcb.toml`, the records GUIDELINES asks for (`README.md`, `NOTES.md`, `CHANGELOG.md`, `VERSION`, `TAGS.tsv`, `CHECKSUMS.txt`), `AGENTS.md` and `CLAUDE.md`, a `.gitignore`, a tag-and-release GitHub workflow, and empty folders `hw/`, `parts/`, `docs/`, `reviews/`, `firmware/` and `scripts/`. `--layers` defaults to 2, `--size WxH` (mm) to 50x50, and `--mask` to green, with white silkscreen (black on a white mask). `cd my-board` and run `git init` yourself. Write the requirements brief in `README.md` before choosing any part (GUIDELINES, "Process and gates").
2. Draw the schematic in KiCad 10 at `hw/my-board.kicad_sch`, the path `[project] netlist` names; `pcb` exports the netlist from it with `kicad-cli`. Annotate it: `pcb sync` refuses a reference left as `R?` or used twice. Every part needs one of:
   - a field named `LCSC` (or `LCSC Part #`) holding its JLCPCB part number, such as `C5446`;
   - a Footprint field `LIB:NAME` and a file `footprints/NAME.kicad_mod` beside `pcb.toml`, for a part JLCPCB has no footprint for, such as a test pad. This footprint is used even when the part also has an LCSC code.

   Pin names must match JLCPCB's symbol for the part, or the datasheet names you give in `[parts.<LCSC>] pins`. `pcb symbol C2040 C25744 --live` fetches the parts named and writes `jlc.kicad_sym` beside the schematic (`hw/jlc.kicad_sym` here), a KiCad symbol library with each part's pins numbered and named as `pcb sync` checks them and its LCSC code and footprint set. Add that file to the project's symbol libraries in KiCad and draw with its symbols; run it again with more codes as you choose parts. A run writes the symbols it names again and leaves every other symbol in the file alone; a run with no codes writes every part in `parts/` again, so a pin type or a line you changed by hand in one of those is lost. KiCad's DNP and Exclude from BOM checkboxes keep a part off the BOM and CPL; so does a field named `DNP` or `exclude_from_bom` that is empty or says yes, true, 1 or x.
3. Run `pcb parts --live`. It downloads JLCPCB's footprint, symbol, stock and library type into `parts/`. Commit that folder: every other command reads only the cache. It fetches every part in the schematic that has an LCSC code, assembled or not. Run it again on order day, since stock changes.
4. Run `pcb sync`. It makes `hw/my-board.kicad_pcb` from `[outline]` and the schematic, with JLCPCB's footprints, and puts new parts in a column to the right of the outline (warning `unplaced`). Run it after every schematic change: it adds, replaces, removes and renets footprints, and removes copper left on a net no pad has any more. A change that would leave tracks joining the wrong pads is refused; `--rip` removes those tracks instead. From here `pcb status` works, and it is the first command of every session.
5. Write a `[[place]]` entry for each part you want placed by the file, and run `pcb place`. `pcb place --suggest` prints an entry for every part that has none, to paste into `pcb.toml` and correct: place the connectors and the main ICs yourself first, then let it put the small parts beside the pads they connect to. Parts without an entry can be placed by hand in KiCad. A part with an entry that is then moved in KiCad makes `pcb check` report `stale`. Write a `[[near]]` for each decoupling and regulator capacitor and an `[[edge]]` for each group of parts that belongs at an edge; `pcb check` judges both. `pcb drawing placement -o docs/placement` writes the Gate 1 placement proposal as three A3 sheets (top view, bottom view, placement table) in SVG and PNG, and one PDF.
6. Run `pcb zone` if the board has planes or pours, before routing. The router leaves a net that has a zone to its zone; without the zone it lays the net as tracks.
7. Lay the nets a router shouldn't choose for you (a crystal, a USB pair, a switching regulator's loop) by hand with `pcb edit`, and mark them `class = "critical"`. Start and end each hand-laid track on a pad's centre: the router joins a track that stops short of the centre with a stub of its own. Lay ground vias with `pcb edit --project .` before step 6's `pcb zone`, so the stitching vias keep clear of them. Then route the rest:

   ```
   pcb route hw/my-board.kicad_pcb --region 20,20,80,60 --project .
   ```

   The region is in KiCad's coordinates (see "Coordinates"); `20,20,80,60` is the whole of a 60 × 40 mm board made by `pcb sync`. Everything outside the region stays locked. A net with a zone is left to its fills: the router lays nothing for it and `--rip all` rips nothing of it, unless `--nets` or `--rip` names it or `--no-zones` is given. If such a net has pads its fills don't join, the run warns `plane-open`. With `--project`, a net is laid at its `[nets.<NET>] width_mm`, or at the IPC-2221 width for its `current_a` when that is wider than its existing tracks (the widest any allowed layer needs: 1 A is 0.31 mm on an outer layer and 1.57 mm once an inner layer is allowed, so give such a net a `width_mm`). Any other net is laid at its most common existing track width, or the board's default for a net with no tracks yet. `--width NET=MM` replaces all of these for one run. Also with `--project`, `pcb route` refuses to run while a critical net is incomplete and never rips or lays one. When the result makes DRC worse only where some nets' new copper runs, that copper is dropped, the rest is written, and the dropped nets are named (warning `route-partial`). Without `-o` it overwrites the board. Measure the result with `pcb quality`.
8. Run `pcb zone` again, since new tracks can cut a plane apart (warning `plane-split`), then `pcb paste` and `pcb art`. `pcb paste` applies paste rules: windows on exposed pads, pin-in-paste on plated pads, no paste on test pads. `pcb art` draws artwork from GeoJSON and text in a TrueType font, including the version on the silkscreen. Run each again after changing its settings, or `pcb check` reports it stale.
9. Run `pcb check --fab`. It runs every check below, then plots the Gerbers and reads them back. Fix each finding, or add a `[[waiver]]` with the reason, until nothing unwaived is left.
10. Run `pcb gate pass layout`. It runs `pcb check` without the read-back and, when nothing is unwaived, records the gate in `pcb.toml` with a hash of the board, its `.kicad_pro` and `.kicad_dru`, `pcb.toml` less its `[gates]`, the schematic, and the `[[art]]` files and `[[text]]` fonts. Changing any of them, or `[project] version`, makes the gate stale (`pcb gate status`). This records only that `pcb check` passed; it isn't Gate 2, the independent review in GUIDELINES check 18.
11. Run `pcb release -o order`. It refuses to run without a recorded gate, with a stale one, or into a folder that isn't empty, and writes into `order/`:
    - `my-board_v0.1.0_gerbers.zip`: every copper layer, both masks, silkscreen, the outline, paste for the sides the assembler places, and PTH and NPTH drill files, plotted by `kicad-cli` with the origin at the outline's centre;
    - `my-board_v0.1.0_BOM.csv`, columns `Comment,Designator,Footprint,LCSC Part #`;
    - `my-board_v0.1.0_CPL.csv`, columns `Designator,Mid X,Mid Y,Layer,Rotation`, in mm from the outline's centre, y up;
    - `CHECKSUMS.txt`, with bare file names: check it from inside `order/` with `sha256sum -c CHECKSUMS.txt`.

    It then reads the Gerbers back, re-checks the parts from the cache, and compares the board with the schematic and every `[[place]]`. Any problem moves the folder to `order.rejected` (then `order.rejected.2` and on), so it can't be uploaded by mistake. A clean release ends with the order options for `[finish]`, for example "order with: PCB Color Black, Silkscreen White, Surface Finish ENIG". The tag-and-release workflow publishes the project-root `CHECKSUMS.txt`, so copy the lines there with an `order/` prefix.

`pcb` doesn't make the rest of the package GUIDELINES describes: the package zip (the tag-and-release workflow builds it), the schematic and assembly PDFs, the full BOM, renders from the Gerbers, the bring-up sheet and the 1:1 fit print.

For a board that already exists, `pcb init BOARD` writes a `pcb.toml` beside it with the name, version 0.1.0, the layer count, the fab file and the widths of nets routed wider than usual. It writes no `netlist`, `pcb` pin, `[finish]` or `[quality]`; add those, then continue from step 5.

## The project file

`pcb.toml` holds what the board file can't. `pcb new` writes a starting file with the fab, finish, Economic assembly, the outline and `[quality]` limits. The limits are on from the start, so `pcb check` fails on poor routing from the first route. A misspelt key is refused. A project typically adds sections like these:

```toml
[nets.V3V3]
class = "power"          # held to [quality] power_width_mm
current_a = 0.3          # the width-current check
carries = ["U2", "U1"]   # the parts the current flows between; branches to other pads are not held to current_a
voltage_v = 3.3          # the rail's voltage, where its name gives none or another (circuit checks)

[nets.XTAL_IN]
class = "critical"       # with --project, pcb route never rips or lays it

[[place]]
ref = "U1"
at = [0.0, 2.5]          # footprint origin, mm from the outline's centre, y up
rot_deg = 90             # anticlockwise, seen from the top

[[place]]
ref = "J1"
at = [0.0, -17.0]
locked = true            # later runs never move it

[[near]]
part = "C3"
to = "U2.VOUT"
max_mm = 3.0
why = "LDO output capacitor, datasheet layout section"

[[edge]]
side = "bottom"
parts = ["J1"]
max_mm = 1.0
why = "USB-C mouth at the case wall"

[[length]]
name = "lane0"
nets = ["DDR_D?", "DDR_DQM0", "DDR_DQSn0"]   # * and ? match
from = "U1"
to = "U2"
reference = "DDR_DQS0"
max_delta_mm = 0.635     # TI's 25 mil, via barrels counted from the stackup
pairs = [["DDR_DQS0", "DDR_DQSn0"]]
why = "AM335x DDR3 layout: DQ within 25 mil of DQS"

[[length]]
name = "usb-a"           # one group per plug orientation
paths = ["J1.A6 DP_C D1 DP U1", "J1.A7 DM_C D1 DM U1"]   # connector pad, ESD part, SoC
max_delta_mm = 0.15
why = "USB 2.0 pair skew"

[[return_path]]
nets = ["DDR_*"]
layers = { "F.Cu" = ["In1.Cu"], "In2.Cu" = ["In1.Cu", "In3.Cu"] }
why = "fast signals over unbroken planes"

[[zone]]
net = "GND"
layers = ["F.Cu", "B.Cu"]
clearance_mm = 0.3
thermal = { gap_mm = 0.3, spoke_mm = 0.4 }

[[text]]
name = "version"
text = "my-board v{version}"        # {version} is the project's version
font = "hw/fonts/Inter-ExtraBold.ttf"
cap_mm = 1.0
at = [0.0, 15.0]
frame = "centre"
layer = "F.SilkS"

[[waiver]]
check = "drc"
item = "courtyards_overlap <no net>"
max = 2
why = "J1's shell tabs overlap C1's courtyard by design; checked against the connector drawing"
```

The other sections are `[assembly]` (machine sides, hand-fitted parts, designator renames, boards ordered, the service), `[finish]`, `[outline]` (`rect_mm`, or a GeoJSON `file`), `[[keepout]]`, `[fill]` and `fill_grow_mm`, `[[stitch]]`, `[[net_tie]]`, `[[pad_override]]`, `[[drc_allow]]`, `[[paste]]`, `[[art]]`, `[parts.<LCSC>]`, `[bringup]`, `[drawing]` and `[decisions]`. `[parts.<LCSC>]` holds CPL offsets and datasheet pin names, and needs a `source` saying where they came from. `[decisions]` records owner decisions an agent must not ask about again. The fields of every section are the structs in [`src/project.rs`](src/project.rs); "Project file" in [`DESIGN.md`](DESIGN.md) explains most of them.

`[project] pcb` pins the tool, for example `pcb = "0.12"`. The commands that check the project (`status`, `parts`, `sync`, `place`, `zone`, `paste`, `art`, `check`, `gate pass`, `release`, `drawing`, `render --look`) refuse a build of another MINOR version, and a pin of `"0.9.0"` accepts that version alone. A MINOR release of `pcb` is one that could make a passing board fail or changes a file `pcb release` writes, so a pinned board keeps being judged by the checks it was designed under.

## Coordinates

Three frames are in use, and a value in the wrong one moves a part or a region by half the board.

| Frame | Origin and axes | Used by |
| --- | --- | --- |
| Centred | The outline's bounding-box centre, y up, mm | `[[place]]`, `[outline]` GeoJSON, `[[art]]` and `[[text]]` with `frame = "centre"`, the CPL, the Gerbers |
| KiCad | KiCad's origin, y down, mm | `pcb route --region`, `pcb bottleneck`, `pcb shove`, `pcb tidy`, `pcb edit` points, `[[keepout]] rect`, `[[stitch]] rect`, `frame = "board"`, `pcb render --region`, `pcb info` |
| Datum A | The board's lower-left corner, y up, mm | The placement table of `pcb drawing` |

A board `pcb sync` makes has the outline's top-left corner at KiCad (20, 20). On a board W × H mm, the centred point (x, y) is KiCad (20 + W/2 + x, 20 + H/2 − y): on 60 × 40 mm the centre is KiCad (50, 40) and the whole board is the region `20,20,80,60`. `[[edge]] side` names the edge as the board is drawn, so `top` is the edge at the smaller KiCad y.

## What `pcb` checks

### When the board changes

`pcb edit`, `route`, `shove`, `tidy`, `tune`, `place`, `zone`, `paste` and `art` write through one gate. It runs KiCad's DRC on the board before and after the change. A result with any new violation is written beside the output as `<name>.rejected.kicad_pcb` (for example `hw/my-board.rejected.kicad_pcb`) with the new violations listed, and the board is left as it was. Some growth is accepted:
- `zone`, `place`, `paste`, `art`, `tune`, `shove` and `tidy` accept what a `[[drc_allow]]` entry names, up to its `max` and with a reason;
- `place` accepts unconnected items on the nets whose tracks it removed;
- `route` accepts unconnected items and dangling vias on nets that have a zone, which the next `pcb zone` joins.

A DRC in which KiCad listed only its first 199 violations of a type (499 for clearance) is refused, because past that limit KiCad lists a different set on each run.

`pcb sync` writes the board without the gate. It reads its own result back instead: every pad must carry its net from the schematic.

`pcb edit hw/my-board.kicad_pcb --ops ops.json` (or `--ops -` to read standard input) applies a list of operations, each naming its target and what it expects to find there, in KiCad coordinates:

```json
{"ops": [
  {"op": "add_track", "net": "V3V3", "layer": "F.Cu", "width": 0.4, "points": [[42.0, 30.5], [47.5, 30.5]]},
  {"op": "move_footprint", "ref": "C3", "from": [51.0, 36.0], "to": [49.5, 36.0]}
]}
```

With `--project DIR`, a via or track the edit leaves hanging on a net that has a `[[zone]]` in `pcb.toml` is accepted (mark it `"free": true`, or `"free_end": true` for a track): it is a ground via laid before `pcb zone` has made the pour it lands on. `pcb check` still reports one the pour never reaches.

It refuses the whole list, writing nothing, when no item is where an operation points (`edit-no-target`), when the item is there but differs (`edit-mismatch`), when new copper joins nothing of its net (`edit-unjoined`), or when an item is locked and the operation doesn't say `"unlock": true` (`edit-locked`). The operations are `add_track`, `add_via`, `move_via`, `delete`, `set_width`, `move_footprint`, `set_pad`, `silk_widen`, `silk_clear`, `silk_remove`, `add_slot` and `add_hole`. "Edit language" in `DESIGN.md` gives their fields.

### Building and placing

| Refused by | Condition |
| --- | --- |
| `sync` | A connected pin number the footprint has no pad for |
| `sync` | A pin name that differs from JLCPCB's symbol or `[parts.<LCSC>] pins`. JLCPCB's record for the XC6206 regulator (C5446) carries two pin numberings, and a schematic drawn from the wrong one puts USB power on the regulator's output |
| `sync` | Tracks on a net whose pads change, without `--rip` |
| `sync`, `place` | Removing, replacing or moving a locked part |
| `place` | An assembled part on a side not in `[assembly] machine_sides` |
| `place` | A pad centre off the outline, or pads in a `[[keepout]]` that forbids footprints |
| `place` | A part over a plated through-hole pad of a part on the other side, which is copper on both sides |

`pcb place` removes the tracks ending on a part it moves, with anything that hangs from them alone, and lists them.

`pcb place --suggest` writes no board (with a schematic it writes a scratch netlist under `--work`). A part inside the outline with no `[[place]]` gets an entry for the place it has. A decoupling capacitor beside the board goes first, to a supply pad of its IC or the output pin of the regulator feeding the net, and its entry's comment says `decouples U1.5`. Any other part beside the board gets the free place, on a 0.5 mm grid within 20 mm, where its pads are nearest the placed pads of their nets, at the quarter turn that suits best. It keeps 0.25 mm from other parts' courtyards, 0.5 mm from the board's edge and its cut-outs, and off plated holes and footprint keep-outs. It also keeps the part's pads 0.15 mm clear of the designators and silkscreen drawings already there, and its own designator and drawing clear of the pads there. Where the nearest such place would put its pads over 3 mm farther from theirs in total, it gives the nearer place and marks the entry `over_silk` (the comment says "over silkscreen: move a designator", and warning `over-silk` names the parts). `pcb place` rejects a marked entry as a `silk_over_copper` regression, so move the designator first or change the place; the unmarked entries can go in without it. A board whose outline isn't closed is refused (`outline`). Each entry's comment names the pads it was put near, and a pad one part was put beside is left to that part, so capacitors spread over an IC's supply pins. Ground and nets with a zone are not followed. A part connected only to those, or with no room, gets no entry and is named in warning `unsuggested`.

### Parts

`pcb search WORDS [--package P]` finds a part before it is in the schematic. It asks JLCPCB's parts API and lists Basic parts first, then Preferred, then Extended, the largest stock first, each with its LCSC code, package, stock and price. Parts that need Standard assembly are left out unless `--standard` is given. With `--package` and no Basic or Preferred part in that package, it also lists Basic parts in other packages (warning `basic-other-package`): GUIDELINES asks for the next package size before an Extended part. For example, `pcb search 100nF --package 0201` finds no part Economic assembly takes and lists the Basic 0402 and 0603 ones.

`pcb parts` judges every assembled part from the cache:

| Code | Condition |
| --- | --- |
| finding `missing` | No JLCPCB data, or the part isn't listed |
| finding `stock` | Stock under `[assembly] boards` (default 5) times the part's count. After `--live`, the message names up to three parts of the same kind and package that have the stock, each with the JLCPCB attributes in which it differs (`data.alternatives` has up to five) |
| finding `economic` | JLCPCB marks the part Standard-only (`componentProductType` 2), whatever `[assembly] service` says |
| warning `buy-ahead` | Stock under 20 times the need, or under 1000 |
| warning `extended-parts` | Extended parts that aren't Preferred, each a loading fee, listed. Preferred Extended parts carry no fee; they are named after the others, and `data.parts[].preferred` marks each |
| warning `parts-stale` | Data over 30 days old |

For a part short on stock, `pcb parts --live` searches JLCPCB by the part's manufacturer number and by its value (a resistor's resistance and tolerance, a capacitor's capacitance, voltage and dielectric, an inductor's inductance), and keeps the results in `parts/<LCSC>.alt.json`. A candidate has JLCPCB's own category and package name equal to the part's, stock for the order as it is now, and Economic assembly. "JLCPCB's attributes the same" means every attribute both records give is equal and the candidate gives the part's value attributes; one that leaves a value out is listed with "not given". JLCPCB's attributes are not a datasheet: read the candidate's before changing the LCSC code. An IC has no value to search by, so it gets only parts with the same manufacturer number.

It also matches each assembled top-side part's pads to JLCPCB's footprint over the four quarter turns. JLCPCB's pads must land within 0.05 mm of the board's (0.15 mm for two-pad parts). The turn and origin that fit must equal `[parts.<LCSC>] rotation_offset_deg` and `cpl_offset_mm` (zero when absent), the origin within 0.02 mm (0.1 mm for two-pad parts). A two-pad part matched by shape alone, or a pad pattern that fits at more than one turn, is a finding, because the CPL could place it reversed. Numbering a footprint's pads as JLCPCB's footprint does avoids both.

### `pcb check`

KiCad's DRC runs twice, once with the board's own rules and once with the fab's from `fab/`. Each violation counts at the larger of the two, and unconnected items and shorts are errors whatever the board's settings say. It then runs these checks:

| Finding | Condition |
| --- | --- |
| `erc` | KiCad's ERC on the schematic, when `[project] netlist` is a `.kicad_sch`: each violation type KiCad calls an error, plus `multiple_net_names` and `same_local_global_label`, where a net isn't the net its name says. Other ERC warnings are listed in one warning (`erc-warnings`); library-link warnings are ignored. With a `.net` file it warns `erc-skipped` |
| `circuit` | Eight rules of thumb over the netlist, each waivable where it doesn't apply: an IC supply pin with no capacitor to ground (`decoupling U1 +3V3`); a USB-C receptacle's CC1 or CC2 with no 5.1 kΩ to ground and no controller, the two tied together, or a pull-down of another value (`usb-cc J1 CC1`); an I2C net with no pull-up to a supply (`i2c-pullup U1 SDA`); a crystal terminal with no load capacitor to ground (`crystal-load Y1`); a two-pin LED with no resistor in series on either terminal or further along its string of LEDs (`led-resistor D1`); an LED whose resistor passes more than 20 mA from a rail of known voltage, taking 1.8 V across the LED (`led-current D1`); an IC's enable or shutdown pin with nothing on its net, or only capacitors and test points (`enable-floating U1 EN`); a regulator's feedback pin connected to nothing or with no resistor from the output, or a divider that doesn't set the output rail's voltage (`feedback U1 FB`). They read reference prefixes (`U`, `C`, `R`, `Y`, `D`, `J`), pin names and net names, so a part named otherwise isn't judged |
| `stale` | `pcb zone`, `paste` or `art` hasn't run since its settings or files changed; what `paste` or `art` made is missing from the board; or the board differs from the schematic (parts, values, LCSC codes, flags, every pad's net) or from a `[[place]]` |
| `width-current` | The narrowest track per layer on a net with `current_a`, against IPC-2221 at a 10 °C rise (outer 1 oz, inner 0.5 oz). With `[nets.<NET>] carries`, only the tracks on a path between two of the parts it names |
| `via-current` | A net with `current_a` whose pads are joined only through vias that together carry less: each via carries what its barrel does (IPC-2221 at a 10 °C rise, 18 µm plating: 1.4 A for a 0.3 mm hole). The item names the first via (`V5 via 30.5 44.2`). With `carries`, only vias between two of the parts it names |
| `near` | A part farther than `max_mm` from its pin, pad centre to the nearest pad centre on the same net |
| `edge` | A part farther than `max_mm` from the outline, measured towards its side from its footprint's origin, or with `from = "body"` from the face of its courtyard and pads nearest that edge; a part outside the outline; or a hole with less than `min_web_mm` of board to the nearest edge |
| `spec` | With Economic assembly: a board spec the service refuses (6-layer boards, which require Advanced PCB/PCBA, even without `[finish]`; 4 layers other than green; ENIG other than green; black 2-layer without HASL) |
| `via-in-pad` | A via's hole in a pasted pad of an assembled part, or under a paste window on one; an open drill wicks solder away from the joint |
| `thermal-vias` | A thermal pad with no via in it. A thermal pad is an SMD pad of 4 mm² or more on a part with reference `U`, `IC` or `Q`, sitting among four or more other pads and not at their edge |
| `paste` | An assembled SMD pad with no paste |
| `paste-unassembled` | Paste on a part left out of the CPL, on its pads or drawn in its footprint, which JLCPCB would print and reflow into a solder bump |
| `side` | An assembled part on a side not in `machine_sides` |
| `cpl-bottom` | Any part assembled on the bottom. `pcb release` writes its CPL rotation as seen from the bottom, a rule JLCPCB doesn't publish, so check each in JLCPCB's placement preview and waive this with the date |
| `silk` | Silkscreen lines under 0.15 mm; text under 0.6 mm cap height |
| `silk-owner` | A visible footprint reference whose middle is nearer another part's pads than its own, or that lies over another part's pad and clear of its own part |
| `ring` | Annular rings under 0.13 mm on vias, 0.2 mm on plated pads |
| `edge-setting` | An outline with arcs and zones, and a copper-to-edge setting under 0.35 mm: pours fill to chords of a curve and read back under 0.3 mm |
| `testpoint` | A `[bringup] test_points` reference missing, or with no exposed outer pad |
| `length` | A `[[length]]` member outside its group's window (`lane0 DDR_D4`): its routed length pad to pad, planar track plus the barrel of each via between the layers it uses, from the board's stackup, against the reference and `max_delta_mm`, `min_mm` or `max_mm`; or more copper off its path than `max_stub_mm`. `pcb tune` is the fix |
| `return-path` | A `[[return_path]]` net's track with more than `max_bare_mm` (0.05 mm) over no fill on a reference layer, via clearance holes left out (`DDR_D4 F.Cu bare In1.Cu`), or over fills of two nets (`... split ...`) |
| `quality` | A route measure over its `[quality]` limit: power track width, detour against the shortest path, vias on a two-pad net, segments per 10 mm, distinct widths, length run over another net's track on the other side, small pieces of a pour. Two measures follow the copper: `max_decap_loop_mm`, the copper from an IC's supply pin through its nearest decoupling capacitor and back to its ground pin (`decap-loop U1 +3V3`), and `max_unreferenced_mm`, the outer-layer track of a `critical` net with no ground fill on the next layer in (`unreferenced XIN`); with no ground fill on the board, all of it |

In the JSON output a finding carries `at`, its place on the board in KiCad's coordinates, when it names one part, pad or via or is a DRC kind (the first violation's place), and `fix`, the command or change that clears it, where one does.

`pcb check` exits 1 while any finding is unwaived. A `[[waiver]]` gives the check, the item exactly as `pcb check` prints it, the most it may count, and the reason. Copy the item from the output: a DRC item is the kind followed by the nets involved, such as `courtyards_overlap <no net>`. Waived findings are listed with their reasons, and a waiver that matches nothing is warned. `stale` and `spec` take no waiver; for `spec`, set `[assembly] service = "standard"` if you mean to pay for Standard assembly.

### The Gerber read-back

`pcb release` and `pcb check --fab` plot the Gerbers and drill files and read them back from the files alone. The copper's connectivity is rebuilt from the Gerbers and plated holes, and each pad must sit in its net's island: a net in two islands is open, and an island holding two nets is a short. These limits are measured on the plotted shapes, with the numbers from `fab/`:

- copper at least 0.15 mm wide everywhere, and 0.15 mm from other nets;
- copper 0.3 mm from every ring of the outline, cut-outs included, and none off the board;
- holes of different nets 0.5 mm apart edge to edge, holes of one net 0.254 mm;
- copper 0.2 mm from an unplated hole;
- silkscreen at least 0.15 mm wide, off exposed copper and off open holes;
- on 4 and 6 layers, inner copper of another net 0.3 mm from a component hole and 0.2 mm from a via.

KiCad's DRC judges the board's objects and the read-back judges the plotted shapes. So the read-back finds what the DRC can't: a neck under 0.15 mm left where a pour or artwork meets a track, and copper near an unplated hole, which KiCad has no rule for. A limit finding is waived with `check = "dfm"` and `item = "<rule> <layer>"`, such as `cu_edge F.Cu`. Opens, shorts and inner copper near a hole can't be waived; JLCPCB won't make the last. Mask openings closer than the fab's solder mask bridge, and silkscreen over tented vias, are warned.

### Coverage of GUIDELINES

`pcb` runs all or part of GUIDELINES checks 2 to 4 and 6 to 16, 19 and 21:

| GUIDELINES check | What `pcb` does |
| --- | --- |
| 2 Pins against the datasheet | Pin names against JLCPCB's symbol or your datasheet names; it can't read a datasheet or a connector drawing |
| 3 JLCPCB eligibility and stock | `pcb parts` |
| 4 Ratings and margins | `circuit`: decoupling, USB-C CC resistors, I2C pull-ups, crystal load capacitors and LED resistors are present, enables are tied, and three values are checked (the 5.1 kΩ CC pull-down, an LED's current, a feedback divider's set point); no other value, rating or margin |
| 6 Design for test | `testpoint`, and `erc`: KiCad's ERC |
| 7 DRC | `pcb check`, twice |
| 8 Netlist match | `stale`: the board against the schematic |
| 9 Current, thermal and signal | `width-current`, `via-current`, `thermal-vias`, `near`, `quality` (the decoupling loop and ground under critical nets among its measures), `length` (matched lengths with via barrels), `return-path` (plane copper under the track, no split crossed); not heat, and not a return path's shape beyond plane copper being under the track |
| 10 Mechanical fit | `[[edge]]`, footprint keep-outs, the off-board refusal; not mating parts or enclosures |
| 11 to 13 Gerber set, connectivity, DFM | The read-back |
| 14 Paste layer | `paste`, `paste-unassembled`, `via-in-pad` |
| 15 Renders from the Gerbers | `silk-owner` (designator placement) |
| 16 BOM and CPL | `pcb release`, `pcb parts`, `spec`, `cpl-bottom` |
| 19 Release record | `CHECKSUMS.txt` |
| 21 On order day | `pcb parts --live` re-checks stock |

Checks 1, 5, 17, 18 and 20, and the rest of check 4, are a person's or a reviewer's: the requirements trace, ratings and margins, protection, firmware, the independent Gate 1 and Gate 2 reviews and the package check.

### Known limits

- `[[edge]]` measures from each footprint's origin unless the rule says `from = "body"`. The body is the outline JLCPCB's footprint gives for the part, which `pcb sync` draws on F.Fab and puts the courtyard round. A board made before 0.12.0 keeps courtyards round the pads alone until `pcb sync --refit` replaces its footprints (`pcb sync` warns `courtyard-old` and names them); a body outline with a curve in it is not read, and that part's courtyard stays the pads'. From the body it takes the courtyard and pads as a box and measures along the line through the origin, so a body wider than a notch is judged at its middle, and a part whose origin lies in a notch or window is outside the outline whatever its body. It measures to the outline drawn on the board, cut-outs included; an outline held in a footprint isn't read. With an `[[edge]]` rule, an outline that isn't closed (an end more than 0.01 mm from any other, KiCad's own tolerance) is an `edge outline` finding, and nothing is measured against it; without one, KiCad's `invalid_outline` is the only finding.
- `silk-owner` reads only KiCad's own reference text, in KiCad's stroke font: a designator in another font is placed as if it were in that one. Its middle is within 0.05 mm of pcbnew's text box at the eleven settings measured (0.6 to 2 mm high, strokes of 0.1 to 0.25 of the height); `tests/bench/text_middle.py` measures it. Bold text is not allowed for. A board whose designators are artwork gets no judgement, so the reviewer checks those by eye.
- Paste drawn as footprint graphics counts for `paste-unassembled` only: on an assembled part `paste` still asks for paste on the pads, and the Gerber read-back doesn't judge drawn paste. Draw paste as pads.
- The copper lengths `pcb` measures are lower bounds: a path counts a fill as the straight line between the two things it joins, and a via as 1.6 mm. `via-current` judges a group of vias that is the only copper between some of a net's pads. Without `[nets.<NET>] carries` it holds `current_a` against every branch, so a pull-up behind one via on a 2 A net is a finding; with it, a ring of copper between two of the named parts counts whole, the narrow side with the wide, and when `pcb` finds copper between fewer than two of the named pads (an open net, or a track that ends on the middle of an arc, which it reads as its chord) the whole net is judged, as without `carries`. A named pad joined to none of the others while two or more are joined is named in warning `carries-unjoined`: nothing is judged at it. A connector pad JLCPCB draws as a polygon is such a pad, and so is a pad on thermal spokes whose gap is wider than the pad's edge reaches: the copper graph looks for the fill at the pad's centre and edges. It stays silent where the current is shared between vias that join different pieces of copper. The decoupling loop is measured for each of an IC's supply pins (not an enable or strap pin tied to the rail) to the capacitor that gives it the shortest loop, and the finding is the worst pin's; a pin no copper joins to a capacitor is left to DRC. It is measured only when the netlist names or types the IC's supply pins: `VCC`, `VDD`, `VBAT`, `VIN` and their kin by name, since `pcb symbol` types every pin passive. `pcb check` ends with what it read (`read circuit: ...`, `read decoupling loops: ...`, `data.read`): a rule lists a pin only where it held it against something, so an IC missing from those lines was not judged. An ADC or amplifier input named plain `VIN` is read as a supply pin and wants a `decoupling` waiver; `VIN+`, `VIN1-`, `VIN_P`, `VIN_SNS` and the like are not.
- `class = "critical"` means two things: the router leaves the net alone, and `[quality] max_unreferenced_mm` asks for ground under its outer-layer track. A DC rail laid whole by hand wants the first and not the second; leave it `class = "power"`, since the router lays nothing for a net that is already complete.
- `[quality] max_segments_per_10mm` counts every segment, so a net of five pads among 0603 parts 1.5 mm apart reads 8 to 10 where a long two-pad net reads 2. Loosen it for a small board and say why in `NOTES.md`.
- `pcb place --suggest` puts each decoupling capacitor at a supply pad of its IC, or at the output pin of a regulator feeding the net, before it places anything else, one to each such pad before any gets a second. It knows these pads by KiCad's pin type or by name (`VDD`, `VCC`, `VIN`, `VOUT` and the like), so a pin named otherwise gets no capacitor of its own: the RP2040's `VREG_IN` in JLCPCB's symbol is one. On a rail several ICs share, a capacitor goes to whichever pad is free, not always the IC the schematic draws it beside, and a bulk capacitor is treated like a small one. Placing the capacitors first also moves where the other parts land. Check the result against each IC's datasheet layout.
- A supply plane on an inner layer needs a via at each surface pad of its net, and no `pcb` command places them: `pcb route` leaves a zone's net alone and `[[stitch]]` joins pieces of pour, not pads. `examples/rp2040-dev/scripts/v0.1.0_fanout.py` works them out for that board and lays them with `pcb edit --project`.
- The decoupling loop and the current checks count every via as 1.6 mm, the whole board, so on four layers a decoupling loop through two planes reads about 6 mm longer than the copper is. Set `max_decap_loop_mm` with that in mind. `pcb length` counts only the barrel between the layers a path uses, from the stackup.
- `pcb tune` changes nets, not paths through parts, and needs a window: a group with no reference and no `min_mm` or `max_mm` (a USB pair's skew) is measured and skipped. It leaves arcs and tracks cut by a junction as they are, reroutes only on `[length.tune] layers`, and does not see footprint copper drawn as graphics. When it cannot bring a member in it says what it tried (warning `tune-incomplete`), answers `rejected` and writes the result to `<board>.rejected.kicad_pcb`, leaving the board as it was; move what blocks it or route that stretch by hand. Members' locked copper needs `--unlock`.
- A net wider than the narrowest pad it has to enter is often left open by `pcb route`, which then warns `width-over-pad` and names the pad. The router does not narrow a track at a pad: try the pad's width and widen by hand where there is room. The warning names a likely cause; a net can also be open for want of room.
- On a dense board `pcb route` can leave a few nets open, a different few on each run. Run it again with `--rip all --attempts 6`: every signal is laid again and the run with the fewest open is kept.
- `pcb search` passes its words to JLCPCB's search as they are: "tactile switch", "green LED 0603" and an LCSC code such as `C2297` find nothing, where "tactile", "KT-0603" and a maker's part number do.
- A bottom-side part's CPL rotation follows the rule JLCPCB's importers use (180 minus KiCad's angle, plus the part's offset). No order of ours has proved it, so `cpl-bottom` stays a finding until the placement preview has been checked.
- Most `circuit` rules check that a part is there, not that it is the right value or near enough: a 100 pF capacitor passes `decoupling`, and its distance from the pin is a `[[near]]` rule's. `led-current` judges only a path with a rail whose voltage is in its name or in `[nets] voltage_v`. It takes 1.8 V across the LED, so a blue or white LED within its rating can be reported, and it doesn't judge the current of a string of LEDs. `feedback` checks the set point only with the part's `[parts.<LCSC>] vref_v`; without it, it finds only a divider that would need a reference outside 0.4 V to 1.3 V, and reports a part whose reference really is outside that range. It doesn't read a pin named `ADJ`, a divider fed from two nets, or a net with anything but resistors, capacitors and test points on it. `enable-floating` reads `EN`, `ENA`, `ENABLE`, `SHDN`, `SHUTDOWN`, `CE`, `STBY`, `STANDBY` and `ON/OFF`, alone or sharing a pin with `SYNC`, `RT` or `UVLO`; it doesn't read `RUN`, reset pins, or an enable that shares its pin with anything else. For `thermal-vias` one via is enough; it doesn't check that the via reaches copper on the other side, and it skips a middle pad with no net and any pad under 4 mm². `pcb search` and `pcb parts --live` use JLCPCB's parts API, which is not a published interface and can change.
- `pcb symbol` makes every pin `passive`, so KiCad's ERC reports no pin-type conflict on these symbols: add power flags and set pin types yourself where you want that check. It draws no text from JLCPCB's symbol and no curve but an arc (warning `symbol-partial` names what it left out).
- `pcb place --suggest` knows connections, room and silkscreen, nothing else: not which part is hot, noisy or must be reached by hand. On a crowded board some parts end several millimetres from their pads (the paddle-keyer's 31 resistors, capacitors and LED: all got a place, half with a pad within 1.6 mm of a placed pad of its net, the farthest 11.7 mm). It takes a designator as a box about its text and a silkscreen circle as its square, so a tight fit can be refused that would have cleared, and on a board with large designators many entries are marked `over_silk` (17 of 31 on the paddle-keyer with every designator shown at 1 mm).
- `pcb route` refuses a board with track arcs (`arc-unsupported`): replace them with segments, or route that net by hand. Paste windows work on the top side only, and `add_via` makes through vias only.
- `pcb new --layers 6` is accepted, but `pcb sync` can't make the board, and `pcb check` refuses 6 layers under Economic assembly (`spec`) because JLCPCB Standard PCB and Economic PCBA only go up to 4 layers (6-layer boards require Advanced PCB/PCBA and `[assembly] service = "standard"`). There is no 8-layer fab file.
- Fab files exist for JLCPCB's 1.6 mm 2-, 4- and 6-layer processes. Another process is a new file in `fab/` and a line in `src/fab.rs`. Each file carries the day its figures were read (`checked`); `pcb check --fab` warns `fab-stale` once that is over 120 days ago.

## Commands

`pcb --help` lists every command and `pcb <command> --help` its options; [`DESIGN.md`](DESIGN.md) describes each in full.

| Stage | Commands |
| --- | --- |
| Start | `pcb new`; `pcb init BOARD`; `pcb doctor`; `pcb fab` (published JLCPCB stackups, closed-form impedance widths, tiered limits, `--write-stackup` and `--write-dru`) |
| Parts and circuit | `pcb search WORDS`, `pcb symbol [CODES]`, `pcb sch pins\|check\|build` (declarative JSON schematic planner and KiCad 10 `.kicad_sch` builder), `pcb sim run\|loopgain\|sweep\|measure` (`ngspice` harness with convergence retry ladder and Tian loop-gain), `pcb parts`, `pcb sync` |
| Layout | `pcb place [--suggest]`, `pcb place-audit BOARD` (pin-centred placement audit, dual-order pre-routing witness and weighted group placement search), `pcb corridor BOARD` (cross-section channel clearance probe), `pcb route BOARD`, `pcb bottleneck BOARD` (cut-capacity diagnosis of open nets), `pcb shove BOARD` (push-and-shove routing with `--min-width` pad neck-down, track/via dragging and gap opening), `pcb tidy BOARD` (straightens off-45° tracks into clean 0°/45°/90° routing and adds KiCad 10 `--teardrops`), `pcb edit BOARD`, `pcb tune` (brings `[[length]]` members into their window), `pcb zone`, `pcb paste`, `pcb art` |
| Checks | `pcb check [--fab]`, `pcb quality`, `pcb length` (each `[[length]]` member's routed length pad to pad, via barrels counted), `pcb sipi` (DC IR-drop, routed impedance against stackup and same-layer parallel crosstalk), `pcb mechanical` (Z-height ceilings, regional height keepouts, edge access and `--export-step`), `pcb review-packet` (Gate 1/2 datasheet evidence packet and citation-checked finding recorder) |
| Gates and release | `pcb gate status`, `pcb gate pass NAME`, `pcb release -o DIR`, `pcb compare-gerbers A B` (two Gerber sets compared shape by shape; every difference needs an explanation or the outcome is rejected) |
| Inspection | `pcb status`; `pcb info BOARD` (the board, one part or one net); `pcb diff A B` (two boards or git revisions as `REV:path`: parts moved, copper per net, zones); `pcb render BOARD` (a PNG with nets labelled, or `--look` for the board as it will look made, in the `[finish]` colours); `pcb drawing placement` |
| Import and diagnostics | `pcb import-tscircuit` (a KiCad board from a tscircuit circuit JSON); `pcb export-hyp BOARD -o OUT.hyp` (HyperLynx BoardSim ASCII export); `pcb roundtrip` (a check that pcb's KiCad parser writes a board back unchanged) |

The `pcb route` options a first route needs are `--region`, `--project`, `--width`, `--rip NETS` (clear and re-route a net's copper inside the region) and `--layers`, which defaults to `F.Cu,B.Cu`, so inner layers are routed only when named. `--timeout` is 900 s per Freerouting run, and a route runs Freerouting up to `--attempts` plus one times. When a route leaves nets open, try `--attempts 4`: each attempt after the first gives the router the nets in another order, and the one leaving fewest open is kept. `pcb route --help` lists the rest.

Every command prints a summary and exits with one of these codes:
- 0, done;
- 1, the result was rejected (a DRC regression, unwaived findings, a failed read-back);
- 2, it refused its input (`pcb gate pass` with unwaived findings is a refusal, `gate-check`);
- 3, it failed.

With `--json` it prints one object instead: `schema`, `ok`, `outcome`, `data` and `warnings`, plus `written` when it wrote a file and `error` (`code` and `message`) when it refused or failed. `schemas/<command>.json` describes `data` for each command, and [`docs/codes.md`](docs/codes.md) lists every error and warning code with what to do about it.

Scratch files go under `pcb_work/` in the folder you run from (`--work` sets another). `pcb` marks each folder it creates git-ignored.

## Install

`pcb` is tested against these versions only:

- KiCad 10.0.8, with `kicad-cli` on the path and a `python3` that can import `pcbnew`;
- Freerouting 2.5.0 on Java 25 or later;
- `python3` with shapely, and gerbonara 1.6.3 with click and rtree, for the Gerber read-back;
- `curl` for `pcb parts --live`, `git` for `pcb diff REV:path`, and `sha256sum`;
- Rust 1.97.0 to build it, with clippy for the test run.

`pcb doctor` checks the KiCad, Java and Freerouting versions and the KiCad behaviours `pcb` relies on; nothing checks the Python packages. The image built from `ci/Dockerfile` holds all of the above. Build it and `pcb` from this repository's folder:

```
docker build -t pcb-ci:9-local ci/
docker run --rm -v "$PWD":"$PWD" -w "$PWD" pcb-ci:9-local cargo build --release
```

Then run `pcb` in the image with your project mounted. From the `pcb` folder, for a project in `~/boards/my-board`:

```
docker run --rm -v "$PWD":"$PWD" -v ~/boards:/work -w /work/my-board pcb-ci:9-local "$PWD"/target/release/pcb doctor
```

The container runs as root, so on a Linux host the files it writes are owned by root. The image sets `PCB_FREEROUTING_JAR`. Outside it, set that variable to the jar's path or pass `--freerouting`, and set `PCB_JAVA` if the `java` on the path is older than 25. A board in an older KiCad format is refused with the `kicad-cli pcb upgrade` command to convert a copy; one from a newer KiCad is refused too.

## Tests

Run `cargo xtask test` in the image before every push; GitHub runs no tests. It runs every command on three fixture boards (`sample_node`, and paddle-keyer both imported from tscircuit and built from its netlist) and checks the results with independent oracles. [`tests/README.md`](tests/README.md) explains the layout. Useful flags:
- `--only WORD` runs one group, such as `--only sample_node`;
- `--full` clears the cache, so every step runs (later runs otherwise repeat only the steps whose inputs changed);
- `--fast` skips the Freerouting runs and the mutation suites.

## Examples

Two boards made with `pcb` from `pcb new` to `pcb release`, each with its schematic source, the layout steps as a script, both gate reviews and the order files. Neither is ordered or built. `cargo xtask test` runs `pcb sync`, `parts`, `check --fab`, `gate status` and `release` on a copy of each.

| Folder | Board |
| --- | --- |
| [`examples/usb-buck/`](examples/usb-buck/) | Two layers: USB-C in, a TPS54331 buck to 3.3 V at 1.5 A, a CH32V003 supervisor. Hand-laid power nets with `carries`, `[[near]]` rules from the datasheet's layout section, `[[edge]] from = "body"` |
| [`examples/rp2040-dev/`](examples/rp2040-dev/) | Four layers: an RP2040 with flash, crystal and USB, a ground plane and a 3.3 V plane inside, a via to the plane beside each supply pad |

| usb-buck | rp2040-dev |
| --- | --- |
| ![usb-buck, front](examples/usb-buck/docs/usb-buck_v0.1.0_top.png) | ![rp2040-dev, front](examples/rp2040-dev/docs/rp2040-dev_v0.1.0_top.png) |

## Also in this repository

| Path | What it is |
| --- | --- |
| [`STYLE.md`](STYLE.md) | How the documents, commit messages and reviews in `pcb` and the project repositories are written |
| [`CHANGELOG.md`](CHANGELOG.md) | What changed in each version |
| [`docs/drawing-standard.md`](docs/drawing-standard.md) | The house style `pcb drawing` follows |
| [`fab/`](fab/) | JLCPCB's limits per process, and the board specs its Economic assembly refuses |
| [`schemas/`](schemas/) | The JSON output of each command |
