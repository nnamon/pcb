# Error and warning codes

Every `pcb` error and warning carries one of these codes (see `src/contract.rs` and `schemas/`). A test fails if the code uses a code that is not listed here.

## Errors

| Code | Outcome | Meaning | What to do |
| --- | --- | --- | --- |
| `usage` | refused | The command line is wrong, or names a board, file or git revision that is not there | Read the message and `pcb <command> --help` |
| `refused` | refused | The input has something the command does not handle; the message names it | Change the input, or extend the command with a test |
| `kicad-format` | refused | The board file is not in KiCad 10's format (version 20260206): older, or from a newer KiCad | Older: convert a copy with `kicad-cli pcb upgrade <file>` and check it in KiCad. Newer: test pcb on that KiCad first |
| `drc-truncated` | refused | KiCad listed only its first 199 (clearance: 499) violations of a type, so the DRC is incomplete and changes from run to run | Fix the design rules or the board until every type is under the limit. A type the design means to break (silk_over_copper under artwork) can be set to `ignore` in the board's `.kicad_pro` (`board.design_settings.rule_severities`); `pcb check` keeps the fab's own kinds as errors |
| `exists` | refused | `pcb init` would overwrite a project file, `pcb release` was given a folder that is not empty, or `pcb symbol` was given a file that is not a symbol library | Edit the existing pcb.toml, or move it aside; release into a new folder; name another library with `--out` |
| `config` | refused | pcb.toml does not parse, has an unknown key or another schema, or has values that are wrong (each named in `data.problems` for `pcb status`) | Fix the keys the message names |
| `edit-op` | refused | An edit operation is malformed: not JSON, an unknown operation or field, a missing value, a point off the board, or two operations on one item | Fix the operation the message names |
| `edit-no-target` | refused | No item, or more than one, where an operation points | Check the position with `pcb info --net`, or name the item by uuid |
| `edit-mismatch` | refused | The item is there but not as the operation expects (another net, width or position): the board has changed under the edit | Read the board again and rewrite the operation |
| `edit-locked` | refused | The item is locked | Add `"unlock": true` to the operation if changing it is meant |
| `edit-unjoined` | refused | New copper touches no copper of its net at an end | Fix the point, or mark the end free (`free_start`, `free_end`, `free`) |
| `critical-net` | refused | A net named in `--nets` or `--rip`, or targeted by `pcb shove` or `pcb tidy`, is class `critical` in `pcb.toml` | Lay it with `pcb edit` or `--prewire`; the routers never rip, shove, tidy or lay critical nets |
| `critical-open` | refused | With `--project`: a net of class `critical` is not fully connected before the router runs | Lay the critical nets first, by hand, with `pcb edit` or with `--prewire` |
| `unknown-net` | refused | A net named in `--nets`, `--rip`, `pcb bottleneck`, `pcb shove` or `pcb tidy` is not on the board | Check the name with `pcb info --net` |
| `non-ascii-net` | refused | A net name has non-ASCII characters, which Freerouting cannot take | Rename the net |
| `arc-unsupported` | refused | The board has track arcs, which `pcb route` does not handle yet, or a net `pcb zone` absorbs into a net tie has arcs | Replace the arcs with segments, or route by hand |
| `bad-layer` | refused | A routing layer is not a copper layer of the board | Use the board's copper layer names |
| `tools-mismatch` | refused | `pcb doctor` found a tool version or behaviour other than the pinned one | Install the pinned versions (tools/pcb/ci/Dockerfile) or re-test pcb on the new ones |
| `rejected-onto-input` | refused | A rejected result's file name is the input board | Choose another `--out` |
| `output-in-work` | refused | The output is pcb's own work file | Choose another `--out` |
| `image-too-large` | refused | The render would exceed 200 million pixels (64 million with `--look`) | Lower `--scale`, `--width` or `--height`, or render a region |
| `gerber-set` | refused | `compare-gerbers` cannot compare: a set has no board outline, or an explanation names a zone net and no `--board` was given | Give both sets an Edge.Cuts layer; pass `--board` |
| `gate-check` | refused | `pcb gate pass` found unwaived `pcb check` findings | Fix them, or add a `[[waiver]]` with a reason |
| `gate-missing` | refused | `pcb release` found no gate recorded in pcb.toml | Run `pcb check`, then `pcb gate pass NAME` |
| `gate-stale` | refused | `pcb release` found a gate whose inputs (board, pcb.toml, art and fonts) or version changed since it passed | Check again and pass the gate again |
| `panic` | failed | pcb itself crashed; the message holds where | Report it with the command line |
| `kicad` | failed | KiCad's Python module failed (DSN export, fill, DRC) | Run `pcb doctor`; read the message's KiCad output |
| `freerouting` | failed | Freerouting did not start, or wrote no session | Run `pcb doctor`; read the log in the message |
| `freerouting-settings` | failed | Freerouting logged that it did not apply a setting pcb gave it (and would have routed with its default) | Read the lines in the message; the jar may not be the pinned 2.5.0, or the flag changed |
| `freerouting-timeout` | failed | Freerouting ran past `--timeout`, often stuck on an import dialog | Read the warnings in the message |
| `gerbonara` | failed | The Gerber helper (python3 with gerbonara and shapely) failed | Read the message's traceback |
| `sha256sum` | failed | `sha256sum` could not run for the release checksums | Install coreutils |
| `io` | failed | A file that exists could not be read, or one could not be written | Check the path and permissions |
| `netlist` | refused | The netlist (or the schematic's) cannot be read, or two parts share a reference or one is not annotated | Annotate the schematic; check the file |
| `footprint` | refused | `pcb sync`: a part has neither an LCSC code nor a project footprint (`footprints/NAME.kicad_mod` for its Footprint field `LIB:NAME`) | Give the symbol an LCSC field or a project footprint |
| `pin-missing` | refused | `pcb sync`: the netlist connects a pin number the footprint has no pad for | Fix the symbol's pin numbers to the footprint's pads |
| `pin-name` | refused | `pcb sync`: a connected pin's name differs from JLCPCB's symbol (by the pin number it shows) or `[parts.<LCSC>] pins`; JLCPCB's XC6206 symbol swaps VIN and VOUT | Check the datasheet; fix the schematic, or give the datasheet's names in `[parts.<LCSC>] pins` |
| `sync-copper` | refused | `pcb sync`: tracks or vias of a net whose pads change would be left wrong | Run `pcb sync --rip` and route the nets again |
| `locked` | refused | `pcb sync` or `pcb place` would remove, replace or move a locked part | Unlock it, or change the circuit or the place |
| `unknown-ref` | refused | `pcb place`: a `[[place]]` or `--ref` names a part the board does not have | Run `pcb sync` first; check the reference |
| `side` | refused | `pcb place`: an assembled part placed on a side the assembler does not place | Move it, or change `[assembly] machine_sides` |
| `off-board` | refused | `pcb place`: a pad's centre would be outside the outline, or in a cut-out of it | Change the place |
| `keepout` | refused | `pcb place`: a part's pads would fall in a `[[keepout]]` that forbids footprints | Change the place or the keep-out |
| `plated-pad` | refused | `pcb place`: a part would cover a plated through-hole pad of a part on the other side | Move one of them |
| `parts-cache` | refused | `pcb sync`, `pcb parts` or `pcb symbol`: a part's EasyEDA data is missing from `parts/` or does not convert | Run `pcb parts --live`, or `pcb symbol CODE --live` |
| `outline` | refused | `pcb place --suggest`: the board has no outline, or one with a gap, so there is no inside to place parts in | Draw the outline, or run `pcb sync` to make the board from `[outline]` |
| `symbol` | failed | `pcb symbol`: the symbol it made has another number of pins than the part's pin map | Report the part's LCSC code; draw that symbol by hand |
| `network` | failed | `pcb parts --live` could not reach EasyEDA or JLCPCB, or the reply was not a part | Retry; check the LCSC code |
| `pdf` | failed | `pcb drawing` could not write the PDF | Report it with the SVG sheets |
| `kicad-cli` | failed | kicad-cli could not export the schematic's netlist or run its ERC | Open the schematic in KiCad 10 and check it loads |
| `ngspice` | failed | `pcb sim`: ngspice was not found, failed to converge after the retry ladder, or produced no waveform output | Install ngspice (or set `PCB_NGSPICE`) and check the SPICE deck |
| `sync` | failed | `pcb sync`'s own read-back of the board it wrote found a pad on the wrong net (pcb's bug) | Report it with the board and netlist |

## Warnings

| Code | Command | Meaning |
| --- | --- | --- |
| `source-errors` | import-tscircuit | The circuit JSON has tscircuit error elements (counted by kind) |
| `layer-count` | import-tscircuit | `--layers` differs from the JSON's `num_layers` |
| `cross-net-allowed` | import-tscircuit | A trace allowed by `--allow-cross-net` ends on another net's port |
| `net-renamed` | import-tscircuit | Traces or vias carry a net name the circuit has no net for, and land only on one net's ports; they are written on that net, which the message names |
| `mechanical-pad` | import-tscircuit | A pad with no port was written as mechanical pad MP |
| `no-freerouting` | doctor | No Freerouting jar was given |
| `config-mismatch` | status | pcb.toml names a net, footprint, pad or layer the board lacks, or a different layer count |
| `version-mismatch` | status | pcb.toml's version differs from the project's VERSION file |
| `drc-not-run` | status | KiCad DRC could not be used (for example `drc-truncated`); the message says why |
| `still-open` | route | A requested net is still not fully connected |
| `width-over-pad` | route | A net left open was laid wider than a pad of that net, which the message names with its width. The router cannot bring a track that wide into the pad and does not narrow one, so the width is a likely reason, not a proven one. Try the pad's width and widen by hand where there is room; if the net stays open at that width, lay it with `pcb edit` |
| `pinless-net` | route | A net with copper but no pads was declared to Freerouting |
| `repeated-ref` | diff | A reference appears more than once on a board; repeats are matched in file order |
| `fill-overlap` | zone | Two nets' fills overlap at the same priority, so which keeps the copper follows KiCad's zone order, not a choice; set `fill_priority` on one |
| `stitch-no-fill` | zone | A `[[stitch]]` net has no fill on some copper layer, so it gets no stitching vias; the message names the net and layer |
| `layer-missing` | compare-gerbers | A layer with something on it is in only one of the two sets |
| `waiver-unused` | check | A `[[waiver]]` matched no finding (stale or misspelt), or its finding counts more than its `max` |
| `stale` | check | A finding, not a warning: `pcb zone`, `pcb paste` or `pcb art` has not run since pcb.toml's settings for it, or a file they name, changed. Run it again; no waiver covers it |
| `bottom-cpl-unverified` | release | The CPL has bottom-side parts. Their rotations are written as seen from the bottom, a rule JLCPCB does not publish: check them in the placement preview |
| `silk-on-via` | release, check --fab | Silkscreen crosses tented via holes; the ink dips into each. Move the text or the via if the text matters |
| `via-in-pad` | route | The router laid a via on a pasted SMD pad; `pcb check` reports it as a `via-in-pad` finding. Move the via with `pcb edit`, or pre-wire the net away from the pad |
| `mask-dam` | release, check --fab | Mask openings closer together than the fab's solder mask bridge (fab file `mask_dam_mm`): the fab opens the mask across the gap. Inspect those pads for solder bridges |
| `version-not-on-board` | release | No `[[text]]` entry prints the project version on the board (`{version}`) |
| `finish-unset` | release, render | pcb.toml has no `[finish]`: release has no order options to print, and `render --look` falls back to green mask, white silkscreen, lead-free HASL |
| `drc-allowed` | zone, tune, shove, tidy | A DRC kind grew within its `pcb.toml [[drc_allow]]` allowance; the message names it |
| `second-run-failed` | route | The router's second run (no region keep-outs) failed or timed out; the first run's result stands |
| `join-outside-region` | route | The router joined tracks wholly outside the region in their middle; they were left unsplit |
| `unplaced` | sync, place | Parts added beside the board, or with no `[[place]]` and off the board |
| `courtyard-old` | sync | Parts whose courtyard on the board is not the one their footprint gives now: made before 0.12.0, round the pads alone. `pcb sync --refit` replaces them where they stand, copper kept; edits to their silkscreen are lost |
| `ripped` | place | Tracks and vias on a moved part's pads were removed; route those nets again |
| `over-silk` | place --suggest | Parts given a place where their pads or silkscreen meet silkscreen or pads already there, because every clear place was over 3 mm farther from their connections. `pcb place` rejects such an entry as a `silk_over_copper` regression: move the designators there first, or choose another place |
| `unsuggested` | place --suggest | Parts it found no place for: connected only to ground and poured nets, or with no room within 20 mm of the pads they connect to. Place them by hand |
| `decoupling-unread` | place | `--suggest` could not read `[project] netlist`, so it placed decoupling capacitors like any other part. Fix the path or the file and run it again |
| `symbol-partial` | symbol | A symbol was written without some of JLCPCB's drawing (curves), with pins off KiCad's 1.27 mm grid, or with a pin whose direction was taken from its rotation because JLCPCB's symbol draws no line for it; the pins and names are complete. Tidy it in KiCad's symbol editor |
| `buy-ahead` | parts, release | A part's JLCPCB stock is under 20 times the order's need, or under 1000 |
| `extended-parts` | parts, release | Extended parts that are not Preferred, each a loading fee, listed; Preferred Extended parts carry none and are named after them |
| `parts-stale` | parts, release | JLCPCB data in the cache is over 30 days old |
| `parts-unchecked` | release | The project has no `parts/` cache, so JLCPCB's data was not checked |
| `labels-omitted` | drawing | Designators that would overlap other text were left off a view; the table lists them |
| `plane-split` | route | The new tracks cut a zone net's fills apart (the router leaves zone nets to their zones); run `pcb zone` again |
| `arcs-kept` | sync | The board has track arcs, which `pcb sync --rip` does not remove; check them |
| `silk-filled` | import-tscircuit | A filled silkscreen rectangle was carried over as its outline only |
| `economic-unknown` | parts, release | JLCPCB's record for a part gives no `componentProductType`, so Economic eligibility is unknown |
| `spec-unchecked` | check | A fab file has `economic_rules_read = false`, so the board spec was not judged against Economic assembly. Check JLCPCB's assembly capabilities page before ordering |
| `plane-open` | route | A zone's net has pads its fills do not join. The router lays nothing for a zone's net. Run `pcb zone` (with a `[[stitch]]`), or name the net in `--nets` |
| `route-partial` | route | The result was worse only where some nets' new copper ran; that copper was dropped (`data.dropped_nets`) and the rest written. Route those nets again, or lay them with `pcb edit` |
| `erc-warnings` | check | KiCad's ERC reported warnings on the schematic (counted by type); they do not fail the check |
| `stated-unmatched` | check | A `[nets.<NET>] voltage_v` or `[parts.<LCSC>] vref_v` names no net or part of the netlist, so the circuit checks do not read it. Name the net in full (`/sheet/NET`) and the LCSC code as the schematic writes it |
| `carries-unjoined` | check | Pads a net's `carries` names that `pcb` finds joined to none of the others by copper it reads: `width-current` and `via-current` judge nothing at them. Name the pads the current does flow between, or check that copper by hand |
| `fab-stale` | check | With `--fab`: the fab file's figures were read from the fab over 120 days ago (`checked` in `fab/<name>.toml`). Read the fab's capabilities pages again before ordering. The figures are built into `pcb`: where they differ, use a newer `pcb` or update the file in its source and build it |
| `erc-skipped` | check | `[project] netlist` is a `.net` file, so KiCad's ERC did not run. Run ERC where the schematic is drawn |
| `basic-other-package` | search | No Basic or Preferred part for the words in the asked package; Basic parts in other packages are listed |
| `standard-only` | search | Parts that need Standard assembly were left out; `--standard` lists them |
| `stackup-missing` | length, tune, check | The board has no stackup that gives every copper layer a thickness, so each via barrel is the board's thickness shared evenly between its layers. Set the stackup in KiCad's Board Setup; lengths that rest on barrels are approximate until then. `pcb check` raises it when the project has a `[[length]]` group (0.13.1), and each `length` finding with a via says so |
| `length-unmatched` | length, tune | A `[[length]]` group's net or pattern matches no net on the board: a misspelt name, or a net the board does not have yet |
| `tune-incomplete` | tune | Members still outside their window after every change `pcb tune` tries; the message names them. Each member's `done` says what was tried. From 0.13.1 the outcome is then `rejected` and the result goes to `<board>.rejected.kicad_pcb`, so the board is untouched. With `--ops-out` the outcome is `rejected` too, and the operations file is still written with the changes found; no board is written. Give it room (move what blocks it), widen `[length.tune] max_bump_mm`, or route it by hand |
| `tune-locked` | tune | Members' tracks are locked, and `pcb tune` changed none of them. `--unlock` lets it; what replaces a locked track or via is locked too |
| `shove-blocked` | shove | One or more requested nets, drags or gap openings could not clear fixed barriers or locked copper within `--max-shove-mm` and `--max-shoved-nets`; `data.blocked` and each net's `blockers` name what stopped it. Run `pcb bottleneck` to inspect the cut, raise `--max-shove-mm`, pass `--unlock`, or open room on another layer |
| `place-orientation` | place-audit | One or more small parts have their ground pad closer to the IC pin than their signal or supply pad; rotate 180 degrees |
| `gnd-via-blocked` | place-audit | One or more small-part ground pads have no legal through-via site within `--via-search` mm; open room beside the ground pad |
| `fanout-blocked` | place-audit | One or more escaping IC signal pins have no clear 0 or +/-45 degree channel for `--front` mm; shift blocking passives |
| `dru-conflict` | fab | One or more user rules in `.kicad_dru` specify a minimum looser than the chosen fab tier's floor |
| `ngspice-missing` | doctor | `ngspice` was not found on PATH; install `ngspice` (or use `pcb-ci:10`) to run `pcb sim run`, `loopgain` or `sweep` |
