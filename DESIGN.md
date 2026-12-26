# pcb design

One Rust command-line tool, `pcb`, that takes a board from a readable design file to a JLCPCB order and a bench test sheet. KiCad files are the source of truth for the layout. Freerouting does the routing, only inside regions the tool unlocks. Every command prints JSON with `--json`, so an agent reads results instead of scraping logs.

Owner decisions, 30 Oct 2026:
- KiCad files plus a Rust tool; new projects start from a KiCad schematic.
- Freerouting, region-locked.
- nandynarwhals-defcon-sg-2027-badge 0.5.0 is the first board ported.
- Outputs:
  - an interactive assembly page;
  - a bring-up checklist;
  - the JLCPCB order pack;
  - a 1:1 fit print.

## Why

The badge carrier 0.5.0 cost a day on tooling, not circuit:

| Problem in the tscircuit pipeline | What `pcb` does instead |
| --- | --- |
| Moving a few parts meant a full re-route; seeding from an old run kept wires to removed or moved parts (4 of 7 runs shorted or left opens) | Routes are KiCad tracks. Everything outside the region named in `pcb route --region` is locked and goes to Freerouting as protected wiring; only the region is re-routed |
| A packer re-placed free parts whenever an anchor changed | Placement is the KiCad file. Nothing moves unless a command names it |
| Copper pours, planes, thermal reliefs and power fills were hand-written scripts, each a source of DRC bugs | KiCad zones: fills, clearances and thermal reliefs come from KiCad's zone filler |
| Checks spread over 20 Python scripts, each with its own output | `pcb check` runs them all and returns one JSON report with a pass/fail per GUIDELINES check |
| Wrong 2-layer attributes in Gerbers, stale version on the silkscreen | `kicad-cli` writes the Gerbers; `pcb` sets the version text and checks the layer set |
| Part data (Basic/Extended, stock, rotation) fetched ad hoc | One cached parts database, refreshed on demand |

## Workflow

As built (0.5.0). The first plan, a `design.toml` the tool turned into a board, was replaced on 30 Oct 2026 by a KiCad schematic for the circuit and `pcb.toml` for everything else; the sections below record each milestone as it was built.

```
schematic ──kicad-cli──▶ project.netlist ─┐
pcb.toml (placement, zones, rules) ───────┼─▶ board.kicad_pcb ──pcb check──▶ pcb gate pass ──▶ pcb release ──▶ order/
parts/ (JLCPCB footprints and data) ──────┘        ▲
                                    pcb sync, place, route, zone, paste, art, edit
```

1. **Circuit.** A KiCad schematic, exported as a netlist. `pcb parts --live` fetches JLCPCB's footprint, symbol, stock and library type for each LCSC code into `parts/`.
2. **Sync.** `pcb sync` adds, replaces and removes footprints so the board matches the netlist, and checks each connected pin's name against JLCPCB's symbol.
3. **Place.** `pcb place` puts parts where `[[place]]` says. `[[near]]` and `[[edge]]` state what the placement must keep (a capacitor by its pin, a connector at its edge); `pcb check` judges them.
4. **Route.** Critical nets are laid by hand (`pcb edit`, `--prewire`). `pcb route --region` gives the rest to Freerouting with everything outside the region locked; `--staged` tries one layer first. `pcb quality` measures the result.
5. **Copper and surface.** `pcb zone` (pours, planes, fills, stitching), `pcb paste`, `pcb art`.
6. **Check.** `pcb check`: KiCad DRC under the fab file's rules, then the project's own checks. `--fab` also plots the Gerbers and reads them back. A finding fails unless a `[[waiver]]` with a reason names it.
7. **Gate and release.** `pcb gate pass` records a gate when nothing is unwaived. `pcb release` writes the order files, reads the Gerbers back against the board's nets and the fab file's limits, and writes checksums.

Every command that writes the board goes through the write gate: KiCad DRC before and after, and a result with a new violation goes to `<out>.rejected.kicad_pcb` instead. From 0.5.0 that DRC leaves out silkscreen artwork, except for `pcb art`, the one command that changes it.

## Board model

| File | Owner | Content |
| --- | --- | --- |
| schematic, `project.netlist` | person or agent, in KiCad | Parts, values, LCSC codes, connections |
| `pcb.toml` | agent | What the board file cannot hold: fab, finish, assembly service, net currents and classes, placement, zones, paste, artwork, constraints, waivers, gates (table under "Project file") |
| `board.kicad_pcb` | `pcb` and KiCad | Placement, tracks, vias, zones, silkscreen. The source of truth for the layout |
| `fab/<name>.toml` | the tool, built in | A fab process's limits and what its Economic assembly refuses |
| `parts/` | `pcb parts` | JLCPCB's footprint, symbol and parts record per LCSC code, committed with the project |

## Commands

Every command takes `--json` and then prints one object, `{ schema, ok, outcome, data, error, warnings }`; `schemas/<command>.json` describes each, and `docs/codes.md` lists every error and warning code. `pcb --help` is the list of commands; the ones a session uses most:

| Command | Does |
| --- | --- |
| `pcb doctor` | Checks the pinned KiCad, Freerouting and Java, and the behaviours the tool relies on. Run first on a new machine |
| `pcb status` | The project, the board's counts, its KiCad DRC, gates and decisions. Run first in a session |
| `pcb symbol`, `parts`, `sync`, `place` | JLCPCB's symbols for the schematic, then netlist to a placed board |
| `pcb route`, `edit`, `zone`, `paste`, `art` | Copper and surface, each through the write gate |
| `pcb check [--fab]`, `pcb quality`, `pcb length` | Findings and measures |
| `pcb tune` | Length tuning of `[[length]]` groups, through pcb edit's checks and the write gate |
| `pcb gate status\|pass`, `pcb release`, `pcb compare-gerbers` | Gates and the order files |
| `pcb info`, `diff`, `render`, `drawing` | Looking at a board |

## Outputs

- **`order/`:** the Gerber and drill zip (`kicad-cli`), and JLCPCB's BOM and CPL with each rotation solved against JLCPCB's own footprint.
- **`CHECKSUMS.txt`:** SHA-256 of every file in `order/`.
- **Drawings and renders:** `pcb drawing placement` (A3 sheets and a PDF), `pcb render` (nets labelled, or `--look` in the finish colours).
- **Not built:** the interactive assembly page, the generated bring-up sheet and the 1:1 fit print of the first plan. Projects write these by hand for now.
- **Scratch files** go to the command's `--work` folder, `pcb_work/<command>` beside the project by default. The highest folder a run creates, and any `pcb_work` above the work folder, gets a `.gitignore` of `*` (0.4.4), so scratch files never reach a commit.

## Testing and contract (milestone M0)

- **The suite:** `cargo xtask test` (see `tests/README.md`), run locally in the pinned image (`ci/Dockerfile`, published to GHCR by `.github/workflows/pcb-ci-image.yml`) before every push. The CI test workflow was deleted on 5 Nov 2026 (owner): it repeated the local run and spent paid Actions minutes.
- **Output contract:** every command keeps it (`src/contract.rs`, `schemas/`, `docs/codes.md`).
- **One write path for edits:** every command that changes an existing board writes through `src/gate.rs` (DRC before and after; a worse result goes to `.rejected`). Commands that make a new file have nothing to compare against and write directly: `import-tscircuit` (checked by `verify_import`) and `render` (review 5, 15).
- **KiCad calls:** all go through `src/kicad.rs`.
- **Pinned tools:** `pcb doctor` checks the versions and the KiCad behaviours pcb works around.

### Test method (owner, 5 Nov 2026)

Reviews 8 to 20 left a suite per review: each with its own builders, library and runner, and each confirmation review re-checking the last. The run grew to about 50 minutes, two-thirds of it review probes re-building boards that the cases and fixtures already build. The method from here:

1. **Findings as cases.** Each command has one case file, `tests/cases/<command>_cases.py`: each case names its input (a builder in `tests/lib/` with parameters, or a fixture product), the command, the outcome and codes it must give, and its `source` (for example "review 15, finding 7"). A reviewer delivers new findings as cases in that file against the shared builders, so the reviewer still writes the input and the verdict. Their probe scripts are evidence and stay with the report in `docs/reviews/`; they do not run in the suite. A confirmation review re-runs the finding's case and adds a row only for a new finding.
2. Each fixture's products are built once per run. The imported, zoned, routed and released boards are made once; cases, oracles and mutations read them. Synthetic boards come from the shared builders in `tests/lib/`, cached by their parameters.
3. Every step is cached by its inputs. A step's key is the hash of its script, its input files and the `pcb` binary; a mutation suite tests an oracle, so its key holds the oracle, not the binary. A step whose key passed before is not run again.
4. Independent steps run in parallel.
5. **Two tiers.** `cargo xtask test` after each change; `cargo xtask test --full` (no cache) before a milestone gate or a release.

Reviews 8 to 20's probe folders were audited on 5 Nov 2026 and removed: each verdict is marked covered (by a named case), ported (a case in its command's file) or evidence (it tested a review's premise, not pcb), in `docs/reviews/audit/`. The probes are in git history at e17bfac (`tests/regressions/`).

## Project file and explicit edits (milestone M1)

Built by the end of M3: `roundtrip`, `info`, `import-tscircuit`, `render`, `doctor` (M0); `route` (spike 2, hardened in M0 and M1); `init`, `status`, `edit`, `diff` (M1); `zone` (M2); `paste`, `art`, `check`, `gate`, `release`, `compare-gerbers` (M3, in progress).

### Project file

`pcb.toml` holds what a project knows that the board file cannot (`src/project.rs`). It is read strictly: an unknown key, a missing `schema` key or another schema number is refused (`config`), so a misspelt setting is never silently ignored.

| Key | Holds | Used by |
| --- | --- | --- |
| `schema` | `1` | every reader; checked first |
| `[project]` | `name`, `version` (MAJOR.MINOR.PATCH), `board` (relative to `pcb.toml`), `netlist` (the schematic or `.net`), `layers` (2, 4, 6 or 8), `fab` (rule-set name), `pcb` (the tool pin, `X.Y` or `X.Y.Z`) | `status`; `netlist` by sync, check, release; `pcb` by every command that checks the project |
| `[gates.<name>]` | `version`, `passed` (YYYY-MM-DD), `inputs` (`sha256:...`) | written by `pcb gate pass` (M3), never by hand |
| `[decisions.<key>]` | `text`, `date`: owner decisions an agent must not ask about again | `status` |
| `[assembly]` | `machine_sides` (`top`, `bottom`), `hand_fit` (references), `pin_in_paste`, `designators` (board reference to BOM and CPL designator), `boards` (boards ordered assembled, default 5), `service` (`economic`, the default, or `standard`) | M3 check, release; `boards` by parts; `service` by check's `spec` |
| `[nets.<NET>]` | `current_a`, `width_mm`, `fill_grow_mm`, `fill_priority`, `class` (`critical`, `power`, `signal`), `voltage_v` (0.9.0), `carries` (0.12.0: the parts the current flows between, as REF or REF.PAD) | M2 zones, M3 width and rating checks; `class` by route `--project` and `[quality]`. `pcb route --project` lays a net at its `width_mm` (`pcb init` writes it), or at the IPC-2221 width for its `current_a` when that is wider than its tracks; `--width` replaces either (0.6.0) |
| `[[keepout]]` | `name`, `rect` (x0, y0, x1, y1 mm), `grow_mm`, `layers` (`"all"` or a list), `forbid` (`pour`, `track`, `via`, `footprint`) | M2 |
| `[[zone]]` | `net`, `layers`, `clearance_mm`, `thermal = { gap_mm, spoke_mm }`, `priority`, `min_width_mm`, `connect` (`thermal`, `solid`, `none`) | M2 |
| `[fill]` | `layers`, `clearance_mm`, `min_width_mm`, `priority`: the power fills grown from each `fill_grow_mm` net | M2 |
| `[[pad_override]]` | `pad` (`REF.PAD`), `zone_connection` (`solid`, `thermal`, `none`) | M2 |
| `[[net_tie]]` | `footprint`, `pads` (two or more), `absorb_net`, `absorb_vias_net` | M2 |
| `[[stitch]]` | `net`, `pitch_mm`, `size_mm`, `drill_mm`, `margin_mm` (default 0.3), `rect`, `join` | M2; `join` M4 |
| `[[drc_allow]]` | `kind` (a KiCad DRC type), `nets`, `max`, `why` | M2 zone; the gate's allowance |
| `[[paste]]` | `pad` (`REF.PAD`), `windows`, `size_mm`, `web_mm`, `pin_in_paste`, `no_paste` | M3 paste; `no_paste` 0.4.3 |
| `[[art]]` | `name`, `file` (GeoJSON), `key`, `frame` (`centre`, `board`), `layers`, `net` | M3 art |
| `[[text]]` | `name`, `text`, `font`, `cap_mm`, `at`, `anchor` (`centre`, `left`), `frame`, `rot_deg`, `layer`, `grow_mm`, `net` | M3 art; `anchor` 0.4.1 |
| `[parts.<LCSC>]` | `rotation_offset_deg`, `cpl_offset_mm`, `source` (required), `pins` (pad number to datasheet name), `vref_v` (0.9.0) | M3 release (M4 parts solves them); `pins` by sync; `vref_v` by the `feedback` circuit rule |
| `[[waiver]]` | `check`, `item`, `max`, `why` | M3 check, gate |
| `[bringup]` | `ammeter_break` (nets), `test_points` (reference to what it measures) | M3 bring-up sheet |
| `[outline]` | `rect_mm`, or `file` (GeoJSON, mm, y up about the outline's centre) and `key` | M4 sync, for a new board |
| `[[place]]` | `ref`, `at` (centred frame, mm, y up), `rot_deg`, `side` (default `top`), `locked` | M4 place; check's `stale` |
| `[[near]]` | `part`, `to` (`REF.PAD`), `max_mm`, `why` | M5a check |
| `[[edge]]` | `side` (`top`, `bottom`, `left`, `right`, as drawn), `parts`, `max_mm`, `min_web_mm`, `from` (`origin`, the default, or `body`), `why` | M5a check |
| `[quality]` | `power_width_mm`, `max_detour`, `max_vias_two_pad`, `max_segments_per_10mm`, `max_widths`, `max_broadside_mm`, `max_small_pour_pieces`, `max_decap_loop_mm`, `max_unreferenced_mm` | M5a quality, check |
| `[finish]` | `mask`, `silk`, `copper` | 0.4.2 release, render `--look`; check's `spec` |
| `[drawing]` | title block and notes, `[[drawing.leader]]`, `[[drawing.outline]]`, `[drawing.section]` (`docs/drawing-standard.md`) | M4 drawing |
| `[[length]]` | `name`, `nets`, `from`, `to`, `paths`, `reference`, `max_delta_mm`, `min_mm`, `max_mm`, `max_stub_mm`, `pairs`, `tune = { layers, margin_mm, clearance_mm, max_bump_mm }`, `why` | 0.13.0 length, tune, check |
| `[[return_path]]` | `nets`, `layers`, `antipad_mm`, `max_bare_mm`, `why` | 0.13.0 check, quality |

- **`pcb init BOARD`** writes a starter file, with `board` relative to the file's own folder (climbing with `..` when it must): the name (the board's stem unless `--name`), version 0.1.0, the layer count and `jlcpcb-<n>layer-1.6mm`, an empty `[decisions]`, and a `[nets.<NET>] width_mm` for every net whose most common track width is above the board's usual one. It never overwrites a file (`exists`), refuses to write one `status` would refuse (`config`), and checks that the board is found from the written file.
- **`pcb status [--project DIR|FILE]`** is the first command of a session. It reports the project, the board's counts, its KiCad DRC (`--no-drc` skips it), gates and decisions. It compares the version with a `VERSION` file beside `pcb.toml` or one folder up (`version-mismatch`), and looks for the tag `<name>-v<version>` in the nearest `TAGS.tsv` above. Problems inside the file (bad version, layer count, dates, ranges, names) make the outcome `refused` with every problem listed in `data.problems`; a file that does not parse is refused the same way, its parse message the one problem. Dates must be real calendar days, and ranges are checked (a keep-out's `grow_mm` 0 or more, thermal gap and spoke above 0). A board the file names that is not there is refused (`config`). Names the board lacks (nets, references, pads, layers) are `config-mismatch` warnings, since the board may be mid-change.

### Edit language

`pcb edit BOARD --ops FILE` (`src/edit.rs`) applies a JSON list of operations, `{"ops": [...]}` or a bare list, in order. Each names its target and what it expects to find there; when the board differs, the whole edit is refused and nothing is written.

| `op` | Fields | Target and expectation |
| --- | --- | --- |
| `add_track` | `net`, `layer`, `width`, `points` (two or more), `free_start`, `free_end`, `locked` (0.13.0) | One segment per pair of points. Both ends must join copper of the net on the edited board (a pad on that layer, a via, a track or track arc within half its width, or a fill of the net on that layer, footprint zones included; a zone never filled counts by its outline, its holes left out), unless marked free |
| `add_via` | `net`, `at`, `size`, `drill`, `free`, `locked` (0.13.0) | A through via, F.Cu to B.Cu. It must join copper of its net on some layer, a fill included, unless `free` |
| `move_via` | `net`, `at`, `to`, `unlock` | The via of that net at `at`; its tracks are not moved, so it must still join at `to` |
| `delete` | `what` (`via`, `track`), `net`, then `uuid`, or `at` for a via, or `layer`, `start`, `end` for a track; `unlock`, `all` | Exactly that item. With a uuid and a position both given, they must name the same item (`edit-mismatch`); a field that does not apply (`at` for a track, `layer` for a via) is refused (`edit-op`). When a position names several (a duplicate track), the edit is refused unless `all` is set, which deletes every one; boards imported from tscircuit have no uuids to tell duplicates apart |
| `set_width` | `net`, `layer`, `start`, `end`, `from`, `to`, `unlock` | The track with those ends, now `from` mm wide |
| `move_footprint` | `ref`, `from`, `to`, `unlock` | The footprint now at `from`; its pads, graphics and own zones (rule areas, which KiCad stores in board coordinates) move with it, rotation and side kept. Tracks do not move, so the gate sees any that no longer reach a pad |
| `set_pad` | `ref`, `pad`, `at`, `to`, `size`, `drill`, `unlock` | The pad of that number now centred at `at` (board coordinates): moved to `to`, resized to `size` (its own frame), its round drill set to `drill`; at least one change. Tracks do not move |
| `silk_widen` | `min`, `refs` | Every footprint silkscreen line, arc, circle, rectangle and polygon outline under `min` mm becomes `min` wide; a circle whose hole would then be under `min` (a pin-1 mark) is filled |
| `silk_clear` | `pads`, `edge`, `refs` | Footprint silkscreen lines cut back from every pad and hole on their side (`pads` plus half the line) and from the board's bounding edge (`edge` plus half the line); only what crosses goes, pieces under 0.2 mm are dropped. Arcs, circles, rectangles and polygons are not cut; each that crosses is named in the report |
| `silk_remove` | `refs` | The footprints' own silkscreen shapes, for a board whose legend comes from `[[art]]`; text fields stay |
| `add_slot` | `from`, `to`, `width` | A milled slot on Edge.Cuts, `width` wide with round ends, between the two centres |
| `add_hole` | `ref`, `at`, `drill` | A non-plated drilled hole: a hole footprint named `ref` (a new reference), not placed and not in the BOM |

The footprint operations exist because silkscreen and pad fixes on the badge carrier had to be pcbnew scripts (5 Nov 2026). Silkscreen is judged by the gate like copper: widening lines that then touch pads or each other is rejected, so clear first and widen after. Cases: `tests/cases/footprint_cases.py`, read back with pcbnew.

- Positions match within 5 µm. Unknown fields are refused, so a typo cannot pass as an omitted option. New points must lie on the board (`edit-op`).
- A locked item is refused (`edit-locked`) unless the operation says `unlock`. The item stays locked after the change.
- One item cannot be the target of two operations (`edit-op`). Joins are checked on the edited board, so an end may rely on copper any other operation in the same edit adds.
- Each connected piece of new or changed copper must reach the board's own copper (a pad, a fill, or a track or via the edit left as it was), unless one of its ends is marked free. A track that loops back onto itself, a triangle of new tracks or two stacked new vias are refused (`edit-unjoined`).
- "On the board" means inside the outline's bounding box; a point in a cut-out passes this check and is left to the gate's DRC (copper to edge).
- Codes: `edit-op` (a malformed or contradictory list), `edit-no-target`, `edit-mismatch` (found, but not as stated), `edit-locked`, `edit-unjoined`, plus `unknown-net` and `bad-layer`.
- The output path must be a file in a folder that exists, and `--work` must not be a file; both are checked before any work (`usage`). A zone with no outline polygon is refused, since KiCad would drop it.
- The result goes through the write gate. With no new DRC violation it is written to `-o` (default: the input); otherwise to `<out>.rejected.kicad_pcb`, and the outcome is `rejected` with the regressions listed.
- On a board with zones (footprint zones included) the gate fills a copy and carries back only the new `filled_polygon` blocks into the candidate's own zones. In the copy sent to pcbnew every zone carries a marker uuid of its own, and the fills come back by marker, since pcbnew keeps zone uuids but reorders zones and footprints, and matching on anything else failed for duplicate or never-filled zones (reviews 9 to 11). Everything else is written as the command produced it, byte for byte, and the same edit gives the same file every time (review 8, 3).

### Diff

`pcb diff A B` compares two boards, each a file or a git revision as `REV:path` (`HEAD~1:design/board.kicad_pcb`). It reports:
- footprints by reference: moved, turned (270° and −90° are the same turn), flipped, pads changed (number, position in the footprint, size, turn, shape, kind, drill, layers or net; compared only when the side is unchanged), locked, unlocked, value changed, edge cuts changed (the footprint's own Edge.Cuts graphics), added, removed. Pad layers compare as a set, since KiCad's save orders them its own way; a pad's zone connection, clearance and thermal settings, and the footprint's own zone connection and clearance, count as a pad change; a footprint's own copper graphics, text and properties on copper report "copper graphics changed", compared the same way as board graphics. A reference that appears more than once is matched in file order and warned (`repeated-ref`);
- copper per net: tracks and track arcs added and removed with their lengths, vias added and removed (a via's layers are part of it), and locks changed on tracks, arcs and vias; a track whose width alone changed counts as one removed and one added;
- nets added and removed; zones added and removed, board zones and footprint zones (in the footprint's frame), each compared as canonical text: every setting, the outline and its holes, no uuid, no fill and not whether it is filled now, KiCad's defaults written out where a file leaves them, so a KiCad re-save compares equal; board items on copper layers that are not tracks, vias or zones (`gr_poly`, `gr_text`, dimensions, targets) added and removed, each compared whole (geometry, width, fill, net, font, justification, knockout) with KiCad's re-save spellings read alike; and the zone count on each side; whether the board outline changed.

`identical` is true when none of these differ; `same_text` when the files are byte for byte the same. A missing file or git revision is refused (`usage`).

`--png FILE` also draws the second board with the changed nets highlighted.

### Routing additions

- **`--width NET=MM`** routes one net at a width other than its usual one: the owner's choice for one link. A width must be above 0 and at most 25 mm; a net named twice, or one this run does not route, is refused (`usage`). The net goes to Freerouting in a class of its own at that width; the gate still judges the result against the board's rules.
- **`--prewire FILE`** applies `pcb edit` operations before routing: parts moved, or copper laid where the router cannot find room. They are checked as an edit would be. Their copper (every track and via whose text the input does not hold, so a track they widened too) is never ripped, even on a net named in `--rip`, and never pruned, except a prewire stub laid with a free end and joined by the router partway along (inside a segment or at an inner corner): from the join out to the free end, and no further. The stub is walked from its free end and ends at the board's own copper, at a junction of three or more prewire tracks, or at a change of layer, so a stub the router never joined is kept even when it shares an anchor with one it did, and the whole change, prewire plus routing, is gated once against the input. The prewired board is written to the work folder as `prewired.kicad_pcb`.
- **Second router run.** When named nets are left open, the router runs again with no region keep-outs and copper outside the region is still dropped (Engineering choices, Freerouting traps). The run leaving fewer named nets open goes to the gate first; if it makes the board worse and the other run does not, the other is kept. If the second run fails or times out, the first run's result stands (`second-run-failed`). The report lists both runs in `attempts` and the one kept in `attempt_used`. The count of open nets reads the input's zone fills, which routing makes stale; it only picks the order, and KiCad's DRC is the judge. Worst case, a route takes twice `--timeout`.

## Zones (milestone M2)

`pcb zone [--project DIR] [-o OUT] [--work DIR]` (`src/zone.rs`) builds every zone `pcb.toml` asks for and writes the result through the write gate. It replaces the spike 3 script (`phase0/spike3.py`, removed; in git history at 1afa4bb); the badge fixture's `pcb.toml` gives the same zones, and `verify_zones.py` passes on the result.

In order:
1. **Earlier work.** Zones whose name starts `pcb:` and stitching vias whose uuid still matches their net and place are removed. A zone or via the owner made, or a stitching via moved by hand, has no such name or uuid and stays.
2. **Pad overrides** set `zone_connect` on the named pads (`solid` 2, `thermal` 1, `none` 0). The footprint keeps the pads' own settings in a hidden property, `pcb:pad_override` (`NUM:CODE;...`, −1 for none; pads sharing a number as `NUM#K`), so a later run without the entry puts them back.
3. **Net ties.** The footprint gets `net_tie_pad_groups` for `pads`. With `absorb_net`, that net's vias become plated pads of the footprint on `absorb_vias_net`, numbered on from its highest pad, in x then y order. Each run of the net's tracks between pads and vias becomes footprint copper (`fp_line`) when its ends meet different nets, and is retyped to that net when both ends meet one. The net then leaves the board. A run's ends are found on its own layer, so a pad on another layer does not cut it. Refused (`config`): an `absorb_vias_net` the board lacks; an absorbed net with pads; a run ending at a junction or a free end; tie copper whose ends are not both at the tie footprint's pads or its via pads, which would short other parts. A net with track arcs is refused (`arc-unsupported`). On a second run the absorbed net is gone; when the footprint already has the tie group, absorption is skipped; when it has not, the tie is refused (`config`).
4. **Keep-outs** become rule areas, `pcb:keepout:<name>`, over `rect` grown by `grow_mm`, on the named layers, forbidding what `forbid` lists (never empty). A pour keep-out also cuts the fills on its own layers.
5. **Zones** (`[[zone]]`): one zone per layer over the board's bounding box, `pcb:zone:<net>:<layer>`, with its clearance, thermal relief, priority, minimum width and pad connection.
6. **Fills** (`[fill]` and `fill_grow_mm`): each net's copper on each layer (tracks and pads, pads as their bounding rectangles), grown by `fill_grow_mm`, clipped to the board and less the pour keep-outs, simplified at 0.01 mm. Each piece is a zone `pcb:fill:<net>:<layer>:<i>` connecting solid. Its priority is the net's `fill_priority`, else `[fill] priority`, else 2. Where two nets' copper overlaps at one priority (fills, `[[zone]]` pours and the board's own zones), KiCad's zone order alone would decide which keeps it, so the run warns `fill-overlap` and names both; a priority of its own on one settles it (P27: a fill once starved VBOOST).
7. **Stitching vias** (`[[stitch]]`): a copy is filled, and a via goes on each grid point (pitch from the corner of `rect` or the board) that sits inside the net's fill on every copper layer, at least `margin_mm` from the fill's edges, from every pad's outline (a custom pad's primitives included), from other vias (an earlier entry's included), and outside keep-outs that forbid vias: pcb.toml's, and rule areas on the board or in footprints. A net with no fill on some copper layer gets none, with a `stitch-no-fill` warning. A pitch below `size_mm + margin_mm`, or a grid of more than a million points, is refused (`config`). Each via's uuid comes from its net and place.
8. **The gate.** With `[[drc_allow]]`, a DRC kind (type and nets) may grow up to `max` over the input; such growth is listed in `allowed` and warned (`drc-allowed`) instead of rejecting the result. Every allowance needs a `why`. How it counts:
   - `max` is growth over this run's input, not a count on the board, so runs in a row can each add up to `max`. The badge oracle's `drc_allowed` reads `max` as a count over the base board instead, which is the stricter reading.
   - An entry applies to each kind and net set apart. With `nets` left out it covers every net set of that kind, each up to `max`.
   - The kind and nets are not checked against KiCad's list; a misspelt one matches nothing and allows nothing. An allowance that matches nothing is not reported.

- Numbers in zone settings must be finite, names (zone net and layer, keep-out name) unique, and a layer listed once (`config`).
- Zone uuids come from zone names, so the same `pcb.toml` on the same board writes the same bytes, and running `zone` on its own output gives the same file again.
- Names in `pcb.toml` the board lacks (nets, references, pads, layers) are refused here (`config`), unlike `status`, which only warns: a zone on a missing net would be built wrong. The one exception is a tie pad the absorbed vias will make.
- The fill flag (`(fill yes ...)`) follows pcbnew's after the gate's fill, so KiCad does not treat the carried-back fills as stale. The copy the gate fills gives its zones marker uuids that sort as their own uuids do, so the fills written are the ones a KiCad refill makes (review 13, 1).
- From 13 Nov 2026 the whole-board fixture is `sample_node`, a sample board drawn for the tests; the next entry describes the badge layout it replaced, which is in the history.
- **The badge (fixture `badge_r36a`).** `pcb zone` gives the zones spike 3 gave, with every overlapping pair of fills at its own priority, plus 203 GND stitching vias on a 5 mm grid; KiCad DRC goes from 144 to 27 violations (189 to 72 once the import carried silkscreen over in M3, which adds 45 silkscreen items to both). verify_zones checks the stitching (check J) and passes on the file as written and after a KiCad refill. J102 pad 4 and J701 pad 2 get one top-layer spoke each. Turning J102 pad 4's spokes 45° or narrowing its gap still gives one, and a solid pad override removes the reliefs its plated hole needs on the GND planes (verify_zones check D catches it). Both stay allowed in the fixture until the badge's design work after M4.
- Cases: `tests/cases/zone_cases.py` on a synthetic board (each feature, 23 refusals, the allowance within and over `max`, determinism, a second run, a changed stitching pitch, a dropped override, P27 overlaps warned and settled, P28 a fill cutting off pads of the pour's net, P29 no floating via, stitching beside a via keep-out and pads); the badge fixture, with verify_zones, its mutations (a refilled unmutated control, the stitching, a solid override on J102 pad 4) and a second run; review 13's probes (`tests/review13/`).

## Check and release (milestone M3)

Gate: the paddle-keyer package built by `pcb release` matches the files it was ordered with (`paddle-keyer/order/`, v1.0.0), every difference explained in the test; badge 0.5.0 checked through `pcb check`.

The flow, from a board to the order files: `import-tscircuit` (or, for new projects, the KiCad schematic in M4), `zone`, `paste`, `art`, `check`, `gate pass`, `release`. Each step that writes the board goes through the write gate.

### Import additions

- Ports a part joins inside itself (`source_component_internal_connection`, a USB-C shell's two holes per pin) are one net.
- A trace or via `net_name` the circuit has no net for (an older router's name, cut short) takes the one net its traces' ends land on (a port, or anywhere on a pad's copper), warned `net-renamed`; landing on two nets is a short and refused.
- Silkscreen paths, lines, rectangles (as outlines) and circles, on footprints and on the board, are carried over. Text is not: tscircuit draws text with strokes too thin to print, so labels come from `[[text]]`.
- A renamed trace is judged by its ends. One whose middle crosses another net's pad is imported, and KiCad DRC's `shorting_items` stops it at `pcb check` (review 16, 38).

### `pcb paste`

`[[paste]]` rules for named pads (`REF.PAD`, every pad of that number), applied in the footprints:
- `windows = [columns, rows]`, `size_mm`, `web_mm`: the pad loses its own paste opening and the footprint gains paste-only aperture pads centred on it (an exposed pad that would float on a full sheet of paste). Top side only for now.
- `pin_in_paste = true`: a plated pad gains its side's paste layer, so the opening is the pad's own shape.
- `no_paste = true`: the pad loses its paste layer, for a pad nothing is placed on (a test pad, a part fitted by hand), which JLCPCB would otherwise print and reflow into a solder bump. It takes no `windows` and no `pin_in_paste` (`config`).

The footprint records the pads' own layers in a hidden property `pcb:paste`, and aperture pads carry name-derived ids, so a later run restores the footprint first: dropping a rule undoes it, and a run gives the same bytes every time.

### `pcb art`

`[[art]]` entries are GeoJSON polygons (`file`, `key` for one geometry of an object, `frame` "centre" or "board") on silkscreen, mask or copper (with `net`); exposed copper art is copper plus a mask opening. `[[text]]` entries are text in a TrueType font (`font`, `cap_mm`, `at`, `rot_deg`, `layer`, `grow_mm`; `{version}` in the text is the project's version), drawn by pcb as polygons: glyphs by advance width, the bounding box centred on `at` (or, with `anchor = "left"`, the ink's left edge and the baseline on `at`, so labels in a column line up whatever their letters), grown, turned, and mirrored on the bottom so it reads from below. No font has to be installed where KiCad runs. KiCad's polygons have no holes, so a polygon with holes is cut into strips through each hole. Each entry's shapes sit in a group `pcb:art:<name>`, which a later run removes first.

### `pcb check`

KiCad DRC twice, on copies: once with the board's own rules, once with the fab's rule set (`project.fab`: `jlcpcb-2layer-1.6mm`, `jlcpcb-4layer-1.6mm`, `jlcpcb-6layer-1.6mm`, from GUIDELINES.md's JLCPCB table) in their place. KiCad lets the later of two custom rules win, so one file holding both would let the fab's 0.15 mm replace a board's stricter clearance (review 16, 28); each kind and its nets counts the larger of its two counts. The fab copy's zones are filled with the board's own rules first and judged as they are, since those are the fills the release plots (review 17, 40). In both copies the fab's kinds, `unconnected_items` and `shorting_items` are errors whatever the project file says (review 16, 37), and a rule set for another layer count is refused (`config`). Plus checks KiCad lacks:
- **stale:** `pcb zone`, `pcb paste` and `pcb art` each record on the board (a text on the comments layer, `pcb:inputs:<command> <hash>`, which KiCad keeps through a save) a hash of the pcb.toml settings and files they read, `{version}` included where a label prints it. A setting changed but not applied (a new version, a moved label, a dropped paste rule) is a finding no waiver covers, so the gate cannot pass (review 16, 25 and 29). The board must also still carry their output: pcb paste and pcb art are run on it without writing, and what they would write must hold the same pads and graphics (to the micrometre, a point KiCad drops on a save aside), so paste windows lost to a footprint update, or a deleted label, are stale (review 17, 39). And the board must match the circuit (`project.netlist`: parts, values, LCSC codes, flags both ways, every pad's net) and every `[[place]]` (review 17, 41; review 20, 59). The schematic is a gate input, and release refuses a board that differs from the circuit or its places (review 20, 61). Zones are judged by the DRC on fresh fills.
- **width-current:** on each net with `current_a`, the narrowest track or arc per layer against the IPC-2221 width at a 10 °C rise (outer 1 oz, inner 0.5 oz). GUIDELINES check 9 names IPC-2152; IPC-2221 is the more conservative and is what pcb computes.
- **silk:** silkscreen lines under 0.15 mm, one finding per width (a footprint library draws at one width); `[[text]]` under 0.6 mm cap height.
- **ring:** annular rings under 0.13 mm on vias and 0.2 mm on plated pads.
- **side:** an assembled part (LCSC code, not hand fitted, not excluded) on a side not in `[assembly] machine_sides`.
- **paste:** an SMD pad of an assembled part with no paste opening and no paste window on it.
- **testpoint:** a `[bringup] test_points` reference missing, or with no exposed outer pad.

A `[[waiver]]` (check, item as check names it, `max`, why) covers a finding up to `max`; waived findings are listed with their reason, and a waiver that matches nothing, or whose finding counts more than `max`, is warned `waiver-unused` (`dfm` waivers are release's). Any unwaived finding makes the outcome rejected.

### Fab files and M5a's checks (0.5.0)

The fab's limits are one TOML file per process in `fab/`, built into the binary (`src/fab.rs`): `[limits]` (the project's design values, each with the fab's own figure and the day it was read beside it) and `[[economic_refuses]]` (board specs the Economic assembly service does not take). `pcb check` writes its KiCad rules from `[limits]`; `pcb release` and `pcb check --fab` pass the same limits to the Gerber read-back. A new process is a new file and a line in `fab.rs`.

`pcb check` also reports: `spec` (layers and `[finish]` against `[[economic_refuses]]`, unless `[assembly] service = "standard"`); `via-in-pad` (a via's hole on a pasted pad of an assembled part); `paste-unassembled` (paste on a part left out of the CPL, when the board has any assembled part); `cpl-bottom` (parts assembled on the bottom: their CPL rotation is converted by a rule JLCPCB does not publish, see "Bottom-side assembly", so the placement preview is still the proof); `edge-setting` (an outline with arcs, zones, and `min_copper_edge_clearance` under `cu_edge_arcs_mm`). `[[near]]` and `[[edge]]` are placement constraints (`near`, `edge` findings): a part within `max_mm` of a pin, pad centre to the nearest pad centre on the same net; parts within `max_mm` of the outline, measured from the footprint's origin straight towards the named side (so on an L-shaped or notched board it is the edge the part faces, and a cut-out counts as an edge; lines, arcs, circles, polygons, rounded rectangles and bezier curves drawn on the board are read, an outline held in a footprint is not, and an outline that is not closed gives findings with wrong reasons), with `min_web_mm` of board between their holes and the nearest edge of any side. A part outside the outline is a finding. They do not yet check that a capacitor's ground pad is on the same copper as the IC's ground pin; that needs the copper graph (M5b).

Routing (M5a): `pcb route --project` reads net classes. A `critical` net is the designer's: the command refuses to name one in `--nets` or `--rip`, checks with KiCad's DRC that every critical net is connected on the board the router starts from (after the prewire), and leaves them out of "every net". `--staged` is two `route::run` calls from `main.rs`: the first layer alone into the output, then all layers for `still_open`, with its own work folders (`stage1`, `stage2`); the runs laid off the first layer are measured per net from the segments stage 2 added, and a run over `--max-cross-mm` moves the result to `.rejected` and restores the output. Staged routing cannot yet prefer the first layer within one run, or measure ground under a track; both are M5b.

Route quality (`src/quality.rs`) works from the board's lists of tracks, vias, pads and zone fills; it needs no copper graph. Without one it cannot see whether a track has ground beneath it, or whether tracks sit at minimum spacing where there was room to spread.

Silkscreen (M5a): `silk-owner` takes each footprint's visible Reference on a silkscreen layer, at the footprint's position plus the field's offset turned by the footprint's angle, and compares the gap to its own pads with the gap to every other part's pads on that side; 0.05 mm nearer another part is a finding. From 0.8.0 the gap is measured from the text's middle, not its anchor (a justified text runs from its anchor, the other way when mirrored on the back, and KiCad draws it upright; measured against pcbnew 10.0.8), and a text that lies over another part's pad while clear of its own part's pads is a finding too. The text's width was taken as one character width per letter until 0.11.0, which takes it from the stroke font's letters. Until 0.10.0 two cases were not told apart: a text with "keep upright" off, which can run the other way from its anchor, and a top- or bottom-justified text, whose middle is half its height off (review 24, 11). Hidden references are skipped, so a board whose designators are artwork gets no judgement here: its reviewer still checks them by eye. KiCad's own text is also held to the fab file's height and stroke.

The write gate (`src/gate.rs`) judges a copy of the board without the silkscreen shapes of `pcb:art:` groups (`art::without_surface_art`), before and after. `pcb art` uses `Gate::begin_with_art` and judges the board as it is. Mask and copper artwork always stay, since new copper is judged against both (review 21, 1).

Left for M5b: of review 21's open findings (`docs/reviews/21_m5a.md`), `[[edge]]` on outlines that are not rectangles, a designator's extent and paste drawn as graphics were closed in 0.8.0; a KiCad rule for copper to unplated holes is open; `[[near]]` is not yet required for each regulator (the tool does not know which parts are regulators without a part class in the netlist); the copper graph and what depends on it.

`pcb check --fab` runs `release::read_back` in `<work>/fab` and lists each problem as a `fab` finding; `[[waiver]] check = "dfm"` entries apply to it as they do to a release.

### `pcb gate status|pass NAME`

A gate's inputs are the board file, pcb.toml's content without its `[gates.*]` tables (parsed and written back as canonical TOML, so comments and layout do not count and a header-shaped line inside a string stays a string; review 16, 33), the board's `.kicad_pro` and `.kicad_dru` when present, and every file pcb.toml names (art, fonts), hashed with SHA-256 in that order. `pass` runs `check` and records `[gates.NAME]` (version, date, inputs) only when nothing is unwaived (`gate-check`). `status` says which gates are stale and why.

### `pcb release`

Refuses a designator rename onto a reference the board has, or two onto one (`config`); with no gate recorded (`gate-missing`) or any stale (`gate-stale`); and into a folder that is not empty (`exists`). Then:
- Gerbers (every copper layer, masks, silkscreen, outline, and paste for the sides the assembler places) and PTH and NPTH drill files by `kicad-cli`, plotted from a drill/place origin set at the outline's centre on a copy of the board, so every file shares the CPL's frame (centre at the origin, y up; GUIDELINES checks 11 and 16). Zones are filled again by KiCad on that copy, as `pcb check` judged them, so stale stored fills never reach the files (review 16, 30). Zipped with sorted names and a fixed date;
- JLCPCB BOM (grouped by LCSC code, value and footprint) and CPL (centre of the outline as origin, y up, with `[parts.<LCSC>]` rotation and centre offsets), from parts with an LCSC code that are not excluded, not hand fitted and on a machine side; designators follow `[assembly] designators`;
- the files read back as the fab will read them, in that frame: copper connectivity rebuilt from the Gerbers and plated holes alone, each board pad found in its island (a net in two groups is open; a group with two nets is a short, unless they are one net-tie footprint's), and DFM against GUIDELINES.md's JLCPCB table: no copper narrower than 0.15 mm anywhere (what an opening removes: a narrow track joined to wide copper too), 0.15 mm between nets, 0.3 mm to every ring of the outline (cut-outs too), no copper off the board, 0.5 mm between holes of different copper (slots as stadiums), silkscreen no narrower than 0.15 mm and off exposed copper, no copper within 0.1 mm of an unplated hole. Narrow features are found by an opening of 0.1495 mm in place of 0.15 mm; necks shorter than about their width are below its reach, and KiCad DRC's track width covers tracks (review 16, 32). A finding a `[[waiver]]` (check `dfm`, item "<rule> <layer>") does not cover makes the outcome rejected, and the folder moves aside to `<out>.rejected` (or `.rejected.2` and on, so an earlier one is kept; review 16, 35) so it cannot pass for an order (P14, P30). Release warns `version-not-on-board` when no `[[text]]` prints the version. `tests/mutations/verify_mutations.py` shows each rule fires;
- `CHECKSUMS.txt`.

The read-back also measures inner copper of another net against each plated hole: under 0.3 mm from a component hole or 0.2 mm from a via is `inner_hole`, JLCPCB's multilayer limit. No waiver covers it (owner, 5 Nov 2026; review 17, finding 40): it is outside what JLCPCB will make.

KiCad stamps a creation date in each Gerber, so two releases of one board differ in those lines only.

The summary ends with the order options for `[finish]` ("order with: PCB Color Black, Silkscreen White, Surface Finish ENIG"; `data.order_options`), so the mask colour, silkscreen and copper finish come from pcb.toml and not from memory or a README. With no `[finish]`, release warns `finish-unset`.

### `[finish]` and `pcb render --look`

`[finish]` records the order's finish: `mask` (green, purple, red, yellow, blue, white, black), `silk` (white, or black on a white mask, as JLCPCB prints) and `copper` (hasl, hasl-lead-free, enig). Other names, or a pairing the fab does not print, are refused (`config`).

`pcb render BOARD --look [--side top|bottom] [--width] [--height]` renders the board with KiCad's raytracer on a copy whose stackup carries those colours (any stackup the board has is replaced on the copy; the board is not touched). The colours are pcb's, not KiCad's presets: KiCad's "Black" mask is translucent and renders brown over copper, and HASL renders about as white as silkscreen. Mask is drawn as the fab's looks under light (matte black nearly opaque, so copper under it all but disappears, as it does on the board), and ENIG as gold, so exposed copper art reads apart from silkscreen. `--region`, `--highlight` and `--no-labels` belong to the plain render and are refused with `--look` (`usage`). Without `[finish]` it renders green, white, lead-free HASL and warns `finish-unset`. Cases in `tests/cases/finish_cases.py`.

### `pcb compare-gerbers A B [--explain FILE] [--board BOARD]`

Two fabrication sets (folders or zips) compared as shapes, layer by layer (found by X2 file function or name). They must share a frame (outline centres within 0.05 mm), as the fab and the assembler read them together; `--align` moves A onto B by their outline centres instead. A layer with content in one set only differs as a whole unless an entry with `whole = true` explains it; sets sharing no layer are refused. Compared and hole by hole (place, size, slot length and direction, plating; Excellon read by pcb, since gerbonara reports a slot's start as a hole too; slots written as G85, as KiCad writes them by default and pcb's releases do; routed slots (M15/M16) are not read, review 19, 42). Pieces under 0.01 mm² or thinner than 0.02 mm are rounding. Every other piece must be explained by an `[[explain]]` entry, or the outcome is rejected:
- `layer` (or `*`), `side` ("a", "b" or "both"), `why`;
- and one of: `rect` (in B's frame), `whole = true`, `thinner_than_mm` (only pieces no wider than that; with `rect`, inside it), or `zone_net` (A's copper that is wholly a zone fill of that net on `--board`). Unknown keys and entries with no place are refused (`gerber-set`), and so is a set holding a Gerber no layer was read from, or two files for one layer (review 16, 34).

### The golden test

`tests/fixtures/paddle_keyer_v1` holds the final circuit JSON, a pcb.toml, the art data, the font, the ordered files and `explain.toml`. The suite imports, runs zone, paste, art and `gate pass layout`, releases, and compares:
- **drill:** all 65 holes the same;
- **F.Mask, B.Mask, F.Paste, B.Cu art:** no difference;
- **copper:** everything only in pcb's set is GND pour (KiCad's pour reaches further than the old script's), plus one 0.016 mm² sliver of the old pour, explained by its own rectangle;
- **silkscreen:** text redrawn from the font differs from matplotlib's by under 0.1 mm at glyph edges;
- **BOM and CPL:** the same designators, LCSC parts, places and rotations (`verify_release.py`).

Two inputs come from the order's own pipeline, so they match it by construction: the connector CPL offsets (J1, J2) came from the order's CPL (jlc_files.py solved them against JLCPCB's footprints; M4's `pcb parts` will solve them), and the label places and the Morse and pin-1 marks (`art/silk_marks.json`) were recorded once from its silk_text.py run. The rest of the CPL, and every Gerber layer, is pcb's own.

### The badge through `pcb check` (4 Nov 2026)

On the zoned badge fixture with the 4-layer JLCPCB rules, `pcb check` finds what the badge's open design work says it should: PMUX_ILM and VBUS_F unconnected (the ILM and VBUS_F links), the LED_A4 via too close to BAT_RAW copper (4 clearance, 8 hole clearance), U501 pad 21 unconnected to GND and one dangling GND via, three starved GND thermals (J102 pad 4, J701 pad 2 and one more), the coil's 0.075 mm clearance at L601 pad 3, 7 courtyard overlaps, 45 silkscreen DRC items (32 overlaps, 8 over copper, 5 at the edge), its footprints' silkscreen lines at 0.10 mm (819) and 0.12 mm (142), under the 0.15 mm floor, and 0.2 mm rings on L601's via pads 3 and 4. None is waived: they are the badge's work after M4. The suite holds this: the fixture lists the findings, and `pcb check` must find exactly them. The release read-back on the badge's files takes about 5 s; it finds the three opens and the LED_A4 via's 0.021 mm gap to BAT_RAW on every layer.

### Still to do for M3

The CI image with gerbonara (image 8) is built by the image workflow when this branch is pushed; the same layer on image 7 passes the whole suite locally.

## Netlist and placement (milestone M4)

The flow for a new board, every step pcb's: `parts --live` (once, and again before ordering), `sync`, `place`, `route`, `zone`, `paste`, `art`, `check`, `gate pass`, `release`, `drawing placement`.

### `pcb parts [--live]`

The cache is `parts/` beside pcb.toml, committed with the project: `<LCSC>.easyeda.json` (the EasyEDA component, JLCPCB's footprint and symbol, from lceda.cn, which serves the same library when easyeda.com refuses) and `<LCSC>.jlc.json` (`fetched` date and the JLCPCB parts record: library type, `componentProductType`, stock). `--live` fetches every part the board or the netlist has; without it nothing reads the network, so every test runs from the cache. The checks: a part with no data or not listed (`missing`), stock under `[assembly] boards` (default 5) times the part's count (`stock`), `componentProductType` 2 (`economic`, Standard assembly only). Warnings: stock under 20 times the need or 1000 (`buy-ahead`), Extended parts (`extended-parts`), data over 30 days old (`parts-stale`).

With a board, each assembled top-side part's pads are matched to JLCPCB's footprint over the four quarter turns, by pad number when the numbers are the same and by shape otherwise. The turn and where JLCPCB's origin lands are the rotation and CPL offsets; they must equal `[parts.<LCSC>]` (zero when there is none), and the pads must land within 0.05 mm (0.15 mm for two-pad parts). A two-pad part matched by number must have the exact turn, so a diode cannot pass reversed (review 18, 5). A part matched by shape only whose turn is not certain is a finding: two pads (`polarity`, review 19, 48), or more pads in a pattern that fits at more than one turn, such as an SOIC with an exposed pad (`turn`, review 20, 58). Number the footprint's pads as JLCPCB's footprint does. A pad drawn as a polygon (a custom pad on the board) is placed by the middle of its copper on both sides, not by its anchor, which is wherever the drawing put it (the badge's U107 SOT-89 tab, 6 Nov 2026). On paddle-keyer v1.0.0's tscircuit board this reproduces the offsets its order was solved with: J1 [0, 0.125] and J2 [-0.1, 0], and none for the RP2040's QFN-56, the SOT-23s and the passives (P8).

`pcb release` runs the same checks from the cache when `parts/` exists: findings are release problems, warnings the release's (P9); without a cache it warns `parts-unchecked`.

### `pcb sync`

The circuit is `project.netlist`: a KiCad schematic (exported with `kicad-cli sch export netlist`) or a `.net`. Each part's footprint:
- with an LCSC code, JLCPCB's own, converted from the cache (`src/easyeda.rs`: rectangle, oval, polygon and turned pads, plated holes and slots (along EasyEDA's hole points, review 18, 3; a slot off its pad's centre puts the pad at the hole and moves the copper by the drill's offset, review 19, 47; a slot in a polygon pad or one off a quarter turn is refused), unplated holes, silkscreen lines, arcs and circles, a courtyard round the pads and the body outline). Its origin is JLCPCB's placement point, so the CPL needs no offsets;
- a Footprint field `LIB:NAME` with `footprints/NAME.kicad_mod` beside pcb.toml: that footprint (test pads, for example).

Every connected pin must be a pad of the footprint (`pin-missing`), and its name must match JLCPCB's symbol, keyed by the pin number the symbol shows (which is the footprint pad's; EasyEDA also stores a spice pin number, which can differ), with `[parts.<LCSC>] pins` (from the datasheet) over it pin by pin (`pin-name`). Names match ignoring case and punctuation, keeping a sign and an active-low mark (D+ and D-, CS and CS#: review 18, 2), a number that only tells repeated pins apart (DVDD1 and DVDD), the `_<pin>` KiCad's netlist adds, and the usual synonyms (VSS and GND, anode and A, cathode and K, + and POS, - and NEG); a name that is only the pin number is not compared. On paddle-keyer's XC6206 (P7), C5446's spice numbers put VIN on 2 and VOUT on 3, its shown numbers (and the Torex datasheet) VOUT on 2 and VIN on 3. A schematic numbered the first way (as tscircuit's import numbered paddle-keyer's) would put VBUS on the regulator's output; sync refuses it (review 18, 1).

A part not on the board is added beside the outline for `pcb place`; a part whose footprint, LCSC code, value or flags changed is replaced where it stands (review 18, 4), its copper kept when the footprint and its pads' nets are the same (review 19, 55); a part the schematic marks DNP gets `dnp`, `exclude_from_bom` and `exclude_from_pos_files`, and one marked not in the BOM `exclude_from_bom` (a field with no value, or yes, true, 1, x; review 19, 49 and review 20, 60); a part the circuit dropped is removed (refused when locked). Each pad gets its pin's net; a pin alone on its net gets none. Copper on a net whose pads change is refused (`sync-copper`) unless `--rip`, which removes and lists it. A new board gets `[outline]` (a GeoJSON polygon about its own centre, or `rect_mm`) and a project file whose DRC ignores silkscreen touching silkscreen (cosmetic, and dense boards pass KiCad's listing limit with it). The written board is read back: every pad must carry the circuit's net.

`src/footprint.rs` places a footprint's text: pad and text angles are absolute in KiCad 10, so a turn adds to them; the back is the library footprint mirrored in y (local y, angles and F/B layers), then turned, as `pcb doctor` checks KiCad does.

### `pcb place`

`[[place]]` entries give each part's footprint origin in the board's centred frame (mm, y up), its rotation (KiCad's angle) and side; for a JLCPCB footprint these are exactly the CPL's numbers. Refused before anything is written: moving a locked part (`locked = true` locks it once placed), an assembled part on a side the assembler does not place (`side`, P17), pads off the outline (`off-board`), pads in a keep-out that forbids footprints (`keepout`), and a part covering a plated through-hole pad of a part on the other side (`plated-pad`, the C125-on-J101 case, P16). Tracks ending on a moved part's pads are removed with every track and via that hangs from them alone, and listed (P18). The board goes through the gate with the owner's `[[drc_allow]]`, the ripped nets allowed to open.

### Routing additions

- `pcb route --attempts N` runs Freerouting N times and keeps the run with fewest nets open. From 0.8.0 each run after the first lists the nets in another order ("Routing attempts").
- With no nets named, every net with pads in the region (but the plane nets) is judged open or not, and listed in `still_open`.
- Zone nets are plane nets to the router: a fill its tracks cut apart, or a stitching via they cut off, is reported `plane-split` and left to the next `pcb zone`, and does not count as a regression. `--no-zones` hides the zones from the router so it routes their nets as tracks.
- The DSN gains a via-to-via clearance from the board's hole-to-hole minimum (Freerouting knows no hole rule) and a boundary drawn in by the copper-to-edge minimum less the router's own clearance. Without the boundary inset Freerouting left paddle-keyer with five to seven connections open; with it, the whole board routes in one run.

### `[[stitch]] join`

Besides the grid, a via wherever one fits in two of the net's fill pieces that its pads, tracks and vias do not already join (candidates on a 0.25 mm grid, held 0.05 mm inside the fills).

### `pcb drawing placement`

The Gate 1 placement proposal in the house style (`docs/drawing-standard.md`): three A3 sheets as SVG (true size), PNG previews at 150 dpi and one PDF (svg2pdf, a page per sheet, 420 x 297 mm). Sheet 1: the top view at the largest of 5:1, 4:1, 2:1, 1:1, 1:2 and 1:5 that fits, every top part (pads, courtyard, pin-1 mark, designator), plated pads of bottom parts, keep-outs hatched, overall dimensions, ordinates from datum A for `[drawing] ordinates` (default: connectors, switches and mounting holes), leader notes (`[[drawing.leader]]`), legend and numbered notes. Sheet 2: the bottom view seen from below, top-side plated pads in grey, and the stack-up section. Sheet 3: the placement table (REF, X, Y from datum A, ROT, SIDE, LCSC, MPN from the cache). Text never overlaps: ordinates and leaders are spread, and a designator that would cross other text is drawn smaller down to 0.6 mm, then left off the view (`labels-omitted`; the table lists it). The outcome is rejected if any two texts overlap.

### The M4 gate: paddle-keyer from netlist to order

Fixture `paddle_keyer_m4`: a KiCad schematic of paddle-keyer (made once by `make_fixture.py` from its v1.0.0 netlist with the netlist's pin names; tscircuit's own KiCad export lost 31 of 45 nets), the parts cache, two test-pad footprints, the outline and pcb.toml with v1.0.0's places. The suite runs the flow above on a copy with no per-board code and checks:
- `verify_sync.py`: every pad on its netlist net, every JLCPCB pad where JLCPCB's footprint puts it, every part at its `[[place]]`;
- `verify_release.py` against v1.0.0's ordered BOM and CPL: the same LCSC part for every designator, and every part at the same CPL place and rotation, within 1 um (the CPL is v1.0.0's, to the digit);
- `verify_against_v1.py`: the release's component holes, paste openings (pin-in-paste on J1's shell legs included) and mask openings against v1.0.0's ordered Gerbers, read with gerbonara alone (review 18, 6: the CPL comparison is circular, since the places come from v1.0.0's CPL);
- the read-back mutations on the released Gerbers, and `verify_drawing.py` (sheet sizes, the table against the CPL, ordinates against the board, no text overlapping).

The routing is Freerouting's and differs from v1.0.0's; pcb check finds the DRC items v1.0.0 went out with (courtyards and silkscreen against JLCPCB's footprints), waived in the fixture with v1.0.0's reasons.

## Schematic checks, part search and routing additions (0.6.0)

Source: a comparison with Copper (`claynicholson/copper-kicad-mcp`, read 14 Nov 2026), an MCP server that draws schematics, picks parts and routes with its own router. `pcb` was stricter about the board and the files ordered; Copper checked the circuit, searched for parts and gave each finding a place and a fix. 0.6.0 takes those.

### `erc` and `circuit` in `pcb check`

- **`erc`** (`src/erc.rs`): `kicad-cli sch erc --format json --severity-all` on `[project] netlist` when it is a `.kicad_sch`. Each type KiCad reports as an error is one finding, counted, with the first violation's text and place on the sheet. `multiple_net_names` and `same_local_global_label` are warnings in KiCad and findings here: each means a net is not the net its name says. Other warnings go in one `erc-warnings` warning. The library-link types (`lib_symbol_issues`, `lib_symbol_mismatch`, `footprint_link_issues`, `footprint_filter`) are left out, since `pcb` takes footprints from JLCPCB's data and not from KiCad's library tables: the paddle-keyer schematic has 112 of them and no other violation. A `.net` netlist has no schematic to check (`erc-skipped`).
- **`circuit`** (`src/circuit.rs`): five rules of thumb over the netlist (eight from 0.9.0: "Values in the circuit, and thermal pads"). Each finding's item is `<rule> <reference> [<net or pin>]`, and a `[[waiver]]` takes it.

| Rule | Finding | How it decides |
| --- | --- | --- |
| `decoupling` | A supply pin of a part with reference `U` or `IC` on a net with no capacitor to ground | Supply pin: pin type `power_in`, or with no type (or `passive`) a pin named `VDD`, `VCC`, `VBAT`, `AVDD` and the like (not `VIN`: `VIN+` is an amplifier's input). Capacitor: reference `C` with another pin on a ground net, on the supply net or one ferrite bead, inductor or link of 1 Ω or less away |
| `usb-cc` | A receptacle's CC pin with no pull-down and no controller; CC1 and CC2 on one net; a pull-down that is not 5.1 kΩ ± 6 % | Receptacle: a connector with pins named `CC1` and `CC2`, or with those as the first word (`CC1_A5`, as a schematic made from JLCPCB's symbols names them; 0.6.x read only the bare names and so never judged such a schematic). Reference prefixes `J`, `P`, `CN`, `USB`, `USBC` and `X` are read. A part with reference `U`, `IC` or `Q` on the net or behind one series resistor, or a resistor to a supply, counts as a controller or a source |
| `i2c-pullup` | An I2C net with no resistor to a supply | I2C: a pin of an IC or connector named only `SDA`, `SCL` (with a digit or an `I2C`/`TWI` prefix), or a net with `SDA` or `SCL` as a word of its name (`SENSOR_SDA`). A pin named `GPIO4/I2C0_SDA/UART1_TX` does not make a net I2C |
| `crystal-load` | A terminal of a part with reference `Y` with no capacitor to ground | Only a part with exactly two signal nets and no supply or output pin, so an oscillator is not judged |
| `led-resistor` | A two-pin LED with no resistor on a terminal net that is neither ground nor a supply | LED: reference `LED`, or `D` with `LED` as a word of its value or starting a word of its footprint. A resistor elsewhere on ground or the rail does not count |

  Net names are read by their last path part, so a sheet named `pwr` makes no net a supply. Ground is a net with `GND` in a word of its name, or `VSS`, `0V`, `EARTH`. A supply is a net with a `power_in` or `power_out` pin, or named like `+3V3`, `5V`, `VBUS`, `VCC`; a name with `EN`, `DET`, `SENSE`, `PG` or `FAULT` as a word is a signal. A part marked DNP counts as present. With no `[project] netlist`, neither `erc` nor `circuit` runs. The rules check that a part is present, not its value (but for the CC pull-down) or its distance: `[[near]]` holds the distance. The paddle-keyer schematic gives no finding.

### A finding's place and fix

A `pcb check` finding carries `at` (KiCad mm) when its item names a part, a pad (`REF.PAD`) or a via, or when it is a DRC kind (the place of its first violation, from the run with the board's own rules when both runs report the kind), and `fix` where one command or kind of change clears it (`pcb zone` for a stale zone, a `[[paste]]` rule for `paste-unassembled`). An agent renders the place with `pcb render --region` without reading the message for coordinates. A `width-current` finding has no place: its item is a net.

### `pcb search`

`pcb search WORDS [--package P] [--standard] [--limit N]` asks JLCPCB's parts API (the endpoint `pcb parts --live` uses) three times: Basic parts (`componentLibraryType: "base"`), Preferred parts (`preferredComponentFlag: true`) and all parts, each for the words and, with `--package`, `componentSpecification`. The hits are merged: none twice, none out of stock, Basic then Preferred then Extended, the largest stock first. Parts with `componentProductType` other than 0 are left out and counted (`standard-only`) unless `--standard`. With `--package` and no Basic or Preferred hit, a fourth question lists Basic parts in any package (`basic-other-package`): GUIDELINES check 3 asks for the next package size before an Extended part. Nothing is cached; the part enters the project's cache when it is in the schematic and `pcb parts --live` runs. The tests read recorded replies (`PCB_SEARCH_REPLIES`, `tests/lib/search/`).

`pcb parts` reads `preferredComponentFlag` too: a Preferred Extended part carries no loading fee and is no longer counted in `extended-parts` (0.5.1 counted it).

### Routing additions

- **Widths from `pcb.toml`.** With `--project`, a net the run routes is laid at its `width_mm`; a net with `current_a` and no `width_mm` at the IPC-2221 width (10 °C rise, rounded up to 0.01 mm) for the layer that needs the widest among `--layers`, when that is wider than its existing tracks. With an inner layer among `--layers` that is the inner-layer width on every layer (1 A: 1.57 mm against 0.31 mm), so give such a net a `width_mm`. `--width` replaces either. Critical nets are not the router's, so they take none. Before, a power net was laid at the board's default width unless `--width` named it, and `width-current` then failed it.
- **Partial keep.** When the gate finds the result worse, and the regressions name some but not all of the nets the run laid copper for, that copper is dropped and the rest gated again. If it passes it is written: `dropped_nets` lists the nets, and the run warns `route-partial`. A dropped net keeps its input copper, less any tail the run pruned as dangling. If it is still worse, the whole run goes to `.rejected` as before. A net that was ripped and then dropped would be left open where the input had it connected, which the gate counts as worse, so such a run is still rejected.
- **`tests/bench/route_bench.py`** takes the tracks and vias out of a copy of a routed board, routes it and reports the nets left open, the vias and the track length against the layout the board had. `docs/bench/` holds the runs.
- **What Freerouting is given (0.6.1).** Three changes to the DSN, each from a fault the benchmark showed:
  - Footprint variants (`NAME::1`) are renamed without `::`. Freerouting 2.5.0 read the variants of one name as one footprint and routed to another variant's pad places.
  - A width class carries its width alone. With a clearance of its own it lost the board's via-to-via spacing.
  - Zone outlines (`plane`) are left out, and the zones' nets go into classes the router ignores (`pcb_plane_<i>`). With the outlines in, some nets of other names found no path. A zone's net is the zone's: the router lays nothing for it and `--rip all` rips nothing of it. A net the caller names in `--nets` or `--rip` is routed and judged as any other net. A zone's net with pads its fills do not join is reported (`plane_open`, warning `plane-open`), from 0.7.0.

## The copper graph (0.7.0, from M5b)

`src/copper.rs` builds one net's copper as a graph. Its pads, tracks (arcs by their chords) and vias are the nodes, joined where they touch, and each filled piece of a zone joins everything inside it. A track is first cut wherever another track's end, a via or a pad meets its middle. A track end then joins a pad it lies in, a track end it meets and a via whose pad it lies in; a via joins a pad it stands in, on the layers its barrel reaches; a fill joins every pad, via and track end inside it on its layer, each pair by the straight line between them. A pad on thermal spokes has no fill at its centre, so the middles of its edges are tried too. The three measures below need to know how a net's copper is joined, which DRC's "connected" does not say.

A path's length is the parts of tracks it uses, plus 1.6 mm for each via and the straight lines across fills. It is a lower bound on the copper the current follows.

| Measure | Where | What it judges |
| --- | --- | --- |
| `via-current` | `pcb check`, a finding of its own | For each net with `current_a`: the vias are grouped by the two pieces of copper they join (the pieces left when every via is taken out). A group whose removal parts the net's pads is the only copper between them, so all the current between those pads crosses it. A fill counts as a piece of copper, so a supply that goes down one via into a pour is judged. The group carries the sum of its vias: IPC-2221 at a 10 °C rise for a wall of the hole's circumference by 18 µm of plating (1.41 A for a 0.3 mm hole). Less than `current_a` is a finding at the first via. `current_a` is held against every branch of the net, so a pull-up reached through one via on a 2 A net is a finding to waive |
| Decoupling loop | `pcb check`, `quality` item `decap-loop <IC> <NET>`, limit `[quality] max_decap_loop_mm` | For each IC supply net with capacitors to ground on it (the `decoupling` rule's reading of the netlist): for each of the IC's supply pins on the net, the least over those capacitors of the path from the capacitor's supply pad to that pin plus the path from its ground pad to the IC's nearest ground pin. The net's loop is its worst pin's (0.11.0; before, the nearest pin of all was taken). On paddle-keyer as `pcb` laid it the loops are 9.2 mm (U2), 23.9 mm (U1's DVDD, pin 23) and 38.9 mm (U1's V3V3, pin 48); by the nearest pin they read 9.5 to 11.5 mm |
| Unreferenced | `pcb quality` (`data.unreferenced`), `quality` item `unreferenced <NET>`, limit `[quality] max_unreferenced_mm` | For each net of class `critical`: its track on the front and back layers, sampled every 0.25 mm, and the length with no fill of a ground net on the next layer in. On a board with no ground fill all of it counts. A critical net with no outer-layer track is not listed |

Not judged: current shared between groups of vias that join different pieces of copper (two paths of one via each pass, since neither alone parts the pads), heat, and how far a return current must go round a gap. A capacitor of another IC on the same net can be a pin's nearest. An IC is not measured, and nothing says so, when the project has no netlist, the netlist gives no pin names or types, its capacitor's ground net is not one of its own ground nets, or the copper is not joined.

## Values in the circuit, and thermal pads (0.9.0)

Source: the comparison with Copper's design review (14 Nov 2026), whose list of faults agents leave in a design has four that 0.6.0 did not take: an LED's resistor value, an enable left floating, a regulator's feedback set point, and a thermal pad with no vias. Three are `circuit` rules and one is a check of the board.

| Rule | Finding | How it decides |
| --- | --- | --- |
| `led-current` | An LED that gets more than 20 mA | A two-pin LED (as `led-resistor` reads one) with exactly one two-pin resistor on a terminal that is neither ground nor a supply. The path's two ends are the LED's other terminal and the resistor's far net. Ground is 0 V; with a voltage at both ends the difference counts, and with one end unknown (a pin or a transistor that sinks the LED) the rail's whole voltage counts, unless that end carries another diode, LED or a pin named anode or cathode: a string of LEDs is not judged. Current is (voltage − 1.8 V) / R: 1.8 V is the least a visible LED drops, so the figure is the most the LED can get, and a blue or white LED within its rating can be reported. An LED whose value says `IR`, `IR333` and the like, `INFRARED`, `940nm` or `850nm` is not judged, since those are pulsed at more. A resistor marked DNP is not in the path. With no rail of known voltage in the path (an LED from a GPIO to ground) nothing is judged |
| `enable-floating` | An IC's enable with nothing to set its level | A pin of a part with reference `U` or `IC`, not an output or supply by type, whose name is `EN`, `nEN`, `ENB`, `ENABLE`, `SHDN`, `nSHDN`, `SHUTDOWN` or `CE` (with `CHIP`, `UVLO`, `N` or `B` beside it, a channel digit, or the pin number after it, as in `EN_1`). Its net holds nothing else, or only capacitors and test points. KiCad's ERC reports a pin left open, but not one with a no-connect mark or a capacitor on it. Not read: `RUN` and reset pins (the RP2040's `RUN` is pulled up inside and the paddle-keyer leaves it open). 0.10.0 added `ON/OFF`, `STBY`, `ENA`, `EN/SYNC` and `SHDN/RT`. At 0.9.0 a pull-up marked DNP counted as fitted; from 0.10.0 it holds nothing |
| `feedback` | A feedback divider half missing or set wrong | A pin named `FB`, `VFB` or `VSENSE` (0.12.0) of a part with reference `U` or `IC`, on a net that is neither ground nor a supply and holds only resistors, capacitors and test points. A pin connected to nothing is a finding. Resistors to ground are the lower leg and the rest the upper, each leg in parallel; a resistor marked DNP is in neither. A lower leg with no upper is a finding: the pin reads 0 V. With one output net of known voltage, the set point is Vref × (1 + upper / lower). With `[parts.<LCSC>] vref_v` it must be within 5 % of the rail's voltage. Without it, the reference the rail's voltage implies must lie between 0.4 V and 1.3 V, which finds swapped resistors and not a wrong set point. Without `vref_v`, a part whose reference is outside that range is reported as if swapped (a UC3843 at 2.5 V, a charger at 2.1 V), and so is a fixed-output part with a small resistor from its output to `FB`; `vref_v` clears the first two |

A rail's voltage is `[nets.<NET>] voltage_v`, or else read from its name: `3V3`, `+3.3V`, `1V8`, `V5`, `V3V3`, `VBUS` (5 V). `VBAT`, `VCC`, `V33`, `V12` (1.2 V where `V33` is 3.3 V), `3_3V` and a negative rail give none. A `voltage_v` or `vref_v` that names no net or part of the netlist is warned (`stated-unmatched`): a net is named in full, with its sheet path. The badge carrier's `V5` is held at 3.91 V by a 150 kΩ over 22 kΩ divider on a TPS63802 (0.5 V reference). By its name alone that divider passes (5 V would need 0.64 V). With `vref_v = 0.5` it is a finding until `[nets.V5] voltage_v = 3.91` says what the rail is. The carrier's schematic gives no finding from the three rules as it stands (checked on a copy, 15 Nov 2026). That says little of `led-current`: neither the carrier nor the keyer has a two-pin LED with a rail of known voltage in its path.

**`thermal-vias`** (`check.rs`) is a finding for a thermal pad with no via of its net inside it. A thermal pad is taken to be: on a part with reference `U`, `IC` or `Q`; SMD, with a net; 4 mm² or more, summed over the pads of one number; among four or more other pads, with its middle inside the box of their centres and clear of the box's sides by a fifth of its size, in the footprint's own frame. So a QFN's or SOIC's exposed pad is one, and a DPAK's or SOT-223's tab is not. Below 4 mm² (a 3 mm QFN's pad) nothing is judged. A pad split into several of one number counts a via in the gap between them. A middle pad with no net is not judged, which is what a symbol with no exposed-pad pin leaves; a MOSFET's drain pad between two rows of pins is judged. The check doesn't look for copper on the other side, and counts one via as enough.

The paddle-keyer was ordered as v1.0.0 with no via in the RP2040's 9.6 mm² pad, so both paddle-keyer fixtures carry a waiver for `thermal-vias U1.57`, and the paddle-keyer project needs the same waiver, or vias, when it moves to 0.9. The carrier has no pad of 4 mm². Vias in the pad sit between its paste windows, which `via-in-pad` does not report: it judges holes against pasted pads, and a windowed pad carries no paste of its own.

`pcb status` on a project with no board now gives every problem in its message. 0.8.0 named only the missing board there and left a wrong version pin to the JSON. `pcb new`'s release workflow passes on a `TAGS.tsv` with no version: `grep` prints nothing and exits 1, which failed the first run under `pipefail` (the badge repository, 13 Nov 2026). A missing `TAGS.tsv` (exit 2) still fails.

Cases: `rail_voltages_from_names`, `led_current_from_a_known_rail`, `enable_pins_left_floating` and `feedback_dividers` in `src/circuit.rs`; the cases under "0.9.0" in `tests/cases/m4_cases.py`; `0.9.0 thermal_vias` and `m5a new` in `tests/cases/release_cases.py`.

## Symbols, substitutes, place suggestions and the open findings (0.10.0)

Source: the three smaller items of the comparison with Copper (14 Nov 2026), and the findings reviews 21, 24 and 25 left open.

### `pcb symbol [CODES] [--live] [-o FILE]`

`pcb sync` refuses a schematic whose pin names are not the pin map's, and a hand-drawn symbol meets that refusal after the schematic is drawn. `pcb symbol` writes the symbol from the data `pcb sync` checks against (`src/symbol.rs`): EasyEDA's symbol for the part, with `[parts.<LCSC>] pins` over its names. Each symbol has the pin numbers of the footprint's pads, the fields `LCSC` and `Footprint` (`jlc:<package>`, the footprint `pcb sync` fits), the manufacturer's number as its value, and EasyEDA's source statement in its description, which EasyEDA's library licence asks for.

- **Geometry:** pins where EasyEDA draws them. Its unit is 10 mil, so they land on KiCad's 1.27 mm grid; a pin that doesn't is named in warning `symbol-partial`. The pin's direction comes from its drawn line, whichever end it is drawn from; a pin with no line takes its side from EasyEDA's rotation and is named in `symbol-partial`. A pin's name is the pin map's, so a number EasyEDA puts on two pins has one name in both. Rectangles, polylines, polygons, circles, ellipses and arcs are converted; text and other curves are not. A symbol with nothing drawn gets a box through its pins' inner ends.
- **Pin types:** every pin is `passive`. EasyEDA's types are not kept: the RP2040's ground is "I/O" there, and a wrong type makes ERC pass or report the wrong thing. The `circuit` rules read pin names, so they work on these symbols.
- **The library:** one file, `jlc.kicad_sym` beside the schematic unless `-o` names another. A run writes the symbols of the codes it is given, or of every part in `parts/` when given none. A symbol already in the file under the name the run gives one (`<number>_<LCSC>`) is replaced where it stands, hand edits included; a new one goes at the end; every other symbol and the file's header stay as they are, so a library KiCad has saved, or one with the owner's own symbols, loses nothing (review 26, 1). A file that is not a symbol library is refused (`exists`). `--live` fetches the named parts first, which is how a project with no schematic yet gets its symbols.
- **Units:** a part whose EasyEDA record has sub-parts becomes a symbol of several units. No fixture part has any, so this is tested on a made-up record only.

Proof (`tests/cases/v010_cases.py`): a schematic is built from the 26 symbols of the paddle-keyer's parts, each pin joined by a label at its end to the net the fixture's own schematic gives it. KiCad's netlist of it has the fixture's circuit pin for pin, `pcb sync` accepts it with all 185 pin names checked, and each symbol names the footprint `pcb sync` fits.

### Substitutes for a part short on stock

`pcb parts --live` now keeps `componentTypeEn` and `attributes` in `<LCSC>.jlc.json`. For a part with stock under the order's need it asks JLCPCB twice, with the package as a filter: for the manufacturer's number, and for the part's value (resistance and tolerance; capacitance, voltage rating and temperature coefficient; inductance). A candidate has the same `componentTypeEn` and package name, stock of at least the need, and `componentProductType` 0. Each lists the attributes whose values differ from the part's, and the part's value attributes it does not give at all ("not given"). `pcb parts` reads the list against the need of the day: a candidate without stock for it is left out. Order: no difference first, then Basic, Preferred, Extended, then stock. Five are kept in `<LCSC>.alt.json`; the `stock` finding names three. A part back in stock loses its file at the next `--live`.

The attributes are JLCPCB's, typed in by hand per part, and are not a datasheet: "the same" means only that every attribute both records carry is equal. An IC has no value attribute, so only its own number is searched. Run live on 15 Nov 2026: C115324 (a 10 kΩ ±1 % 0603 with 1 in stock, 5 needed) gave five 0603 10 kΩ ±1 % parts with the same attributes, the Basic part C25804 first.

### `pcb place --suggest`

Writes no board (from 0.12.1 a scratch netlist under `--work`, when the circuit is a schematic); prints `[[place]]` entries (`data.suggested`, `data.toml`). A part inside the outline with no entry gets the place it has. For the parts beside the board:

1. **Order:** the part with the largest share of its pads on nets that already have a placed pad goes first, so a part is placed after the parts it hangs from.
2. **Cost:** the sum over its pads of the distance to the nearest placed pad of the pad's net. A placed pad that an earlier part was put beside is left to that part while the net has another, so the capacitors of one rail spread over the IC's supply pins.
3. **Search:** every point of a 0.5 mm grid within 20 mm of the middle of those nearest pads, at the four quarter turns (a bottom-side part keeps its turn). The cheapest place that fits wins.
4. **Fit:** the part's extent (courtyard and pads, taken about its origin so it holds at any turn) keeps 0.25 mm from every placed part's extent on its side, 0.5 mm from the board's edge (the outline's largest loop) and from its cut-outs (the other loops), inside of none of them, and stays off plated and unplated holes and `[[keepout]]`s that forbid footprints. An outline that is not closed is refused (`outline`).

From 0.12.1 a decoupling capacitor goes first and to a supply pad of its IC ("What reading Backplane found"). For every other part: Ground by name and any net with a zone are not followed. A part with no other connection, or with no room on a first and a second try, is named in warning `unsuggested`. It weighs connection, room and silkscreen (0.11.0, below), nothing else: the result is a first layout to correct, not one to order. On the paddle-keyer with its 31 resistors, capacitors and LED unplaced, all 31 got a place and `pcb place` took them with no DRC regression and no new silkscreen item (0.10.0 left two `silk_over_copper`). Half the parts had a pad within 1.6 mm of a placed pad of its net (the farthest 11.7 mm, on a 15 mm wide board that is nearly full).

### Findings closed

| Finding | Change |
| --- | --- |
| Review 21, 9 | A via under a paste window is `via-in-pad` under the copper pad the window lies on; it was item `U1.`, the window's empty number. A window is any pad with paste and no copper, whatever its number. A pad with windows counts only vias on it and under a window, since that is where its paste is. `pcb route` judges its new vias with the same function (`check::vias_on_paste`); its own copy knew rectangles only |
| Review 21, 11 | A staged run's report is both stages': counts summed, the DRC total from before stage 1, stage 1's vias on pads, dropped nets and a failed second run kept. `attempts`, `attempt_used` and the Freerouting log stay stage 2's own. `data.cross_runs_mm` gives the longest run off the first layer per net. A piece of an existing track, cut where new copper joins its middle, no longer counts as new copper against `--max-cross-mm` |
| Review 21, 14 | The fab's limit for copper to an unplated hole (`npth_copper_mm`, 0.2 mm) is a KiCad rule (`hole_clearance` against `NPTH, mechanical` pads), so plain `pcb check` reports it; only the read-back did |
| Review 24, 9 | With an `[[edge]]` rule, an outline with an end nothing joins within 0.01 mm (KiCad 10.0.8's tolerance: it accepts a 0.009 mm gap and reports 0.02 mm) is the finding `edge outline`, and no `[[edge]]` is measured against it |
| Review 24, 11 | `silk-owner` places a top- or bottom-justified designator (its middle 0.622 of its height from the anchor) and one with keep upright off (`(unlocked yes)`: drawn at its own angle). Against pcbnew's text box the middle is within 0.26 mm for text up to 1 mm (392 designators at 0.6 mm by `tests/bench/text_middle.py`; 1,728 at 1 mm by review 26), and 0.37 mm at 1.5 mm: the error is in the text's width, taken as one letter width per letter |
| Review 25, 7 | `enable-floating` reads `ENA`, `STBY`, `STANDBY`, `ON/OFF`, `EN/SYNC` and `SHDN/RT`, and a pull-up marked DNP holds nothing |
| Review 25, 9 | `[parts.<LCSC>] vref_v` matches the schematic's LCSC code whatever its case |
| Review 25, 10 | A via whose ring is on a thermal pad counts for `thermal-vias` |
| Review 25, 2 | `led-resistor` follows a string of LEDs and diodes to its resistor; it reported the second and third LED. Two are in series when the net between them holds their two pins and nothing else, so an LED beside another LED's resistor is still reported |

Also: the test image (9) has clippy, and `cargo xtask test` runs it with `-D warnings`. The fab files' comments give JLCPCB's present minimum track and gap (0.10 mm on 1 and 2 layers, 0.09 mm on more, at 1 oz; read 15 Nov 2026). The project's limit stays 0.15 mm.

Not closed in 0.10.0, closed in 0.11.0 (next section): a `[[edge]]` distance from the footprint's origin only; no board-level case for a staged run with `--width`, a net with a zone left open by the router (`plane-open`), a 4-layer stack in the copper graph or an IC with several supply pins.

## The body, the worst pin and the silkscreen (0.11.0)

What 0.10.0 listed as not done. Source: review 26 and README's known limits. A new MINOR: `decap-loop`, `silk-owner` and `pcb place` can judge a board differently.

### `[[edge]] from = "body"`

`from = "origin"` (the default) measures from the footprint's origin, as before. `from = "body"` measures from the face of the part's extent nearest the named edge: the extent is the box about its courtyard and pads, and the distance is the origin's distance less how far the box reaches towards the edge, never under 0. A body that reaches or overhangs the edge is 0 mm from it. A part whose origin is past the board's outer edge is still on the board while its body reaches back over the edge by more than that; an origin in a window or notch is outside the outline, whatever the body. The ray is the one through the origin, so on a notched outline a wide body is judged at its middle.

### The decoupling loop, per supply pin

`copper::decap_loops` measures each of an IC's supply pins on a net to its nearest capacitor and reports the worst pin; the finding names the pin when the IC has more than one supply pin on the net. The supply pins are the ones that make the net a supply by the `decoupling` rule (type `power_in`, or a supply name); an enable or strap pin tied to the rail is not measured (review 27, 3). "Nearest" is the capacitor of least supply path plus ground return. Before, the nearest pin of all was taken, so an IC with a supply pin on each side and one capacitor beside the first passed. A pin of several pads is its nearest pad. A pin no copper joins to any capacitor is not measured: that is DRC's `unconnected_items`. The item stays `decap-loop <IC> <NET>`, so a waiver still matches.

### Designator width and height

`silk-owner` took a designator's width as one width setting per letter, and the middle of a top- or bottom-justified one as 0.622 of its height from the anchor. Both now follow pcbnew's text box:

- **Width** (`check::text_width`): KiCad's stroke font advances each letter by its own width (`I` 10/21 of the width setting, `W` 24/21, a digit 20/21). The table of the 95 ASCII advances was measured with pcbnew 10.0.8 as the width of `AxxA` less `AxA`, and review 27 found all 95 the same. The box is the advances plus three strokes less a fifth of the width setting.
- **Height:** the middle of a top- or bottom-justified text is 0.442 of its height plus 1.2 strokes from its anchor, which is 0.622 of the height at a stroke of 0.15 of it.

Against pcbnew's text box (`tests/bench/text_middle.py`, seven seeds on paddle-keyer v1.0.0's 56 parts, 392 designators at each setting), the worst distance from the rule's middle to the box's centre:

| Height, width, stroke (mm) | 0.10.0's rule | 0.11.0 |
| --- | --- | --- |
| 0.6, 0.6, 0.09 | 0.27 mm | 0.01 mm |
| 1, 1, 0.15 | 0.45 mm | 0.02 mm |
| 1, 1, 0.10 | not measured | 0.02 mm |
| 1, 1, 0.20 | not measured | 0.02 mm |
| 1, 1, 0.25 | not measured | 0.02 mm |
| 1, 2, 0.15 | not measured | 0.02 mm |
| 2, 1, 0.15 | not measured | 0.05 mm |
| 1.5, 1.5, 0.15 | not measured | 0.03 mm |
| 1.5, 1.5, 0.225 | 0.67 mm | 0.03 mm |
| 2, 2, 0.30 | not measured | 0.04 mm |
| 2, 2, 0.20 | not measured | 0.05 mm |

The 0.10.0 column is review 27's run of this bench with the old width line. Review 26's 0.24 mm and 0.37 mm were from another sample. A designator in another font (`face`), or in bold, is placed as if in the plain stroke font: pcbnew's box of bold 1 mm text is 0.15 mm wider (review 27, not followed up).

### `pcb place --suggest` and the silkscreen

A place is clear of silkscreen when, with 0.15 mm between:

- none of the part's copper pads touches the box of a designator in place on its side, or the ink of a line of a silkscreen drawing in place on its side;
- the part's own designator is on the board and touches no pad or designator in place, and its own drawing touches no pad in place.

A designator is the box about the text `silk-owner` reads (`check::RefText`), grown by 0.3 of the text's height: the points span 0.8 of the height, and KiCad's letters reach 0.67 of it above the middle (review 27, 1: with the shorter box, pads lay on the letters of 1 mm designators). Drawings are the footprint's `fp_line`, `fp_rect` and `fp_poly` as drawn, an arc in eight pieces and a circle by the square about it, each with half its stroke. Parts suggested earlier in the run count as in place.

The search keeps two best places, the best clear one and the best of all. The clear one wins unless it puts the part's pads more than 3 mm farther from theirs in total. Then the nearer place is given, `over_silk` is true, the entry's comment says to move a designator, and warning `over-silk` names the parts. `pcb place` rejects such an entry as a `silk_over_copper` regression unless the project allows that kind, so the designator is moved first or the place changed; the unmarked entries can be pasted and placed without them.

On the paddle-keyer fixture as it is (every designator hidden) no entry is marked and no silkscreen kind grows. With every designator shown at 1 mm above its part, 17 of 31 entries are marked; the 14 that are not were placed with no `silk_over_copper` added (`v010_cases.py`).

`pcb place` itself now refuses a pad in a cut-out of the outline (`off-board`): only the board's own loop was tested, so a part in a slot or window was taken as placed.

### Courtyards

A footprint's courtyard box (`Footprint.courtyard`, used by `[[edge]] from = "body"`, `--suggest` and `pcb place`'s plated-pad check) took a rectangle as two opposite corners and a circle as one point of its rim. A rectangle is now its four corners and a circle the square about it, so the box is right at any turn (review 27, 4: a 7 mm circle read 8.0 mm from one edge and 14.5 mm from the opposite one).

### What was tested for the first time

| Path | Case |
| --- | --- |
| A staged route with `--width` | `route_cases.py`, `staged_width` (Freerouting) |
| `plane-open` | `route_cases.py`, `plane_open_reported` and `plane_closed_silent` |
| A kept track cut by stage 2 against `--max-cross-mm` | `route_cases.py`, `staged_kept_piece_is_not_a_cross_run` (14.2 mm; with the rule off it reads 28.2 mm and is rejected) and `staged_cross_run_over_cap` |
| A 4-layer stack in the copper graph | `v011_cases.py`: a path over In1 between two vias, and vias that stop at In1 not joining In2; unit test `a_via_joins_only_the_layers_its_barrel_reaches` |
| An IC with several supply pins | `v011_cases.py` and unit test `the_decoupling_loop_is_the_worst_supply_pins` |
| A cut-out drawn before the outline, for `pcb place` | `v011_cases.py` |
| A real part of several units | `v011_cases.py` on NE5532DR (C7426, fetched 15 Nov 2026, saved in `tests/lib/symbol/`): two units, the supply pins in the first; a schematic with both units gives KiCad one part of eight pins, and `pcb sync` takes it |

Of eight common multi-unit ICs fetched that day (LM324 twice, 74HC00 twice, LM339, 74HC14, TL074, NE5532), JLCPCB draws only the NE5532 as units; the others are one drawing of 14 pins.

Not done: `--suggest` still knows nothing of heat, noise or reach. `from = "body"` uses a box, so a round or L-shaped body is measured by its box. `pcb symbol` pins stay `passive`. Review 27's findings and what was done about each are in `docs/reviews/27_0.11.0.md`.

## Length with via barrels, return paths and `pcb tune` (0.13.0)

Source: am3356-sbc 0.2.0, an AM3356 with DDR3 on six layers. Its DDR3 nets were matched on planar track length, which leaves out each via's barrel between the layers the signal uses. With the barrels counted, 21 nets were 1.1 to 2.0 mm from their reference, against TI's ±0.635 mm window, so 0.49 to 1.34 mm beyond its edge (am3356-sbc fe7216b). The project fixed them with its own scripts (872e3ab): a pad-to-pad length with barrels, a reference-plane check, a survey of serpentines, a fixer, a tuner and a grid router. 0.13.0 is those scripts made general and driven from `pcb.toml`. Both boards are in `tests/boards/am3356-sbc/`.

### `[[length]]` and `pcb length`

A group names its members and what they are held to:

| Key | Holds |
| --- | --- |
| `name`, `why` | The group's name (findings carry it) and the reason |
| `nets`, `from`, `to` | Nets measured from one part to another (`REF`, every pad of the part on the net, or `REF.PAD`); `*` and `?` match in net names |
| `paths` | Paths through series parts, `END NET END [NET END ...]`: `"J1.A6 USB0_DP_C D1 USB0_DP U1"` is J1's pad A6 to D1 on `USB0_DP_C`, then D1 to U1 on `USB0_DP`, summed. Each orientation of a reversible connector is its own group |
| `reference` | The member every other is held to: a net of `nets` (or another net, which joins the group) or one of `paths` |
| `max_delta_mm` | Most a member may differ from the reference; with no reference, from every other member (the spread) |
| `min_mm`, `max_mm` | Absolute limits: a series resistor within 5 mm of its driver is `paths = ["U1 EMMC_CLK R41"]`, `max_mm = 5` |
| `max_stub_mm` | Most copper of a member's nets off its path (a stub or a branch). On a reversible connector the other orientation's track counts as off the path: am3356-sbc's `usb0-a` members have 6.386 mm off it and `usb0-b`'s 3.917 mm, so leave it off such a group |
| `pairs` | Nets that are one differential pair; `pcb tune` lengthens them together |
| `tune` | `layers`, `margin_mm` (0.08), `clearance_mm`, `max_bump_mm` (1.2): see below |

`src/length.rs` builds each net's copper as a graph of its own; `copper.rs`'s graph, which the current and decoupling checks use, still counts a via as 1.6 mm. The nodes are track ends, a node per pad per copper layer it is on, and a node per via per layer its barrel reaches:

- **Track ends** within 5 µm on one layer are one node. am3356-sbc's router writes 54.2 against 54.200096 for one point; a join tolerance of 0 split those nets.
- **Barrels:** a via's (or plated hole's) nodes on neighbouring layers are joined by the distance between those layers' copper, from the board's `(setup (stackup ...))`: each copper layer sits at the middle of its copper, counting every layer's thickness from the top of F.Cu. Without a stackup that gives every copper layer, the board's thickness (1.6 mm if absent) is shared evenly and `pcb length`, `pcb tune` and `pcb check` (for a project with a `[[length]]` group, 0.13.1) warn `stackup-missing`; each `length` finding through a via then says its barrels are guessed. It stays a warning: an error would fail boards that passed, which a patch may not do, and the even share is an estimate of the barrels, not a fault in the copper.
- **Joins:** a track end joins a pad it lies in and a via whose pad it lies in; a via in a pad joins that pad on the layers both reach (a BGA ball with a via in its pad and no track on the ball's layer). A track is cut where another track's end, a via's centre or a pad meets its middle, so a path counts only the part it uses. A track that passes beside a via, its centre line off the via's centre, is not joined to it there; cutting at any via whose pad the track crosses counted 0.035 mm less than am3356-sbc's script on its USB paths.
- **Arcs** count their radius times their angle, from their first, middle and last points (0.13.1; 0.13.0 summed the 16 chords `board.rs` draws, 0.010 mm short on a 2 mm half circle).
- **Fills** of the net join what lies in them by straight lines, as in `copper.rs`.

A member's length is the shortest path from one of its start pads to one of its end pads (Dijkstra), as planar length plus barrels; its stub is the net's track not on that path. Nothing flags two track ends that only touch: am3356-sbc's first check for that gave 313 findings, every one the two ends of a real 0.1 mm segment.

`pcb length` prints each group, each member's length, its planar and barrel parts, its vias, the copper off its path and its difference from the reference; it is rejected when a member is outside its window. `pcb check` makes each such member a `length` finding, item `<group> <member>`, waivable, with `pcb tune` as its fix. On am3356-sbc fe7216b `pcb length` fails exactly the 21 nets the project's script failed; on 872e3ab every group passes, worst 0.549, 0.461 and 0.552 mm against the script's 0.548, 0.461 and 0.553 (the script's layer heights are rounded to 0.1 µm). Its USB paths agree with the script's to 0.001 mm.

### `[[return_path]]`

`nets` (patterns allowed), `layers` (for each signal layer, its reference layers; default the copper layers next to it that hold a fill, or both if neither does: 0.13.0 took a signal layer as a reference), `antipad_mm` (0.45), `max_bare_mm` (0.05). Every track and arc of those nets is sampled each 0.05 mm, leaving out, on each reference layer, samples within `antipad_mm` of the centre of a via that has a clearance hole in that layer, and each sample is looked up in the fills on each reference layer. A net, layer and reference layer with more than `max_bare_mm` of track over no fill is a `return-path` finding (`<NET> <LAYER> bare <REF>`); one whose samples fall in fills of more than one net crosses a split (`<NET> <LAYER> split <REF>`). A via counts as joined on a layer when a fill of its net there holds its centre; KiCad pours its fill over a via it joins, and on both am3356-sbc boards all 176 GND vias lie in a GND fill on In1.Cu and In3.Cu. A joined via has no clearance hole and excuses nothing. 0.13.0 excused every via. 0.13.1 excused none whose net had a fill anywhere on the layer, so on a split plane a via passing through another net's fill, with its antipad there, excused nothing; 0.14.0 reads the via's own fill (review 31, 2). On am3356-sbc's In4.Cu (six nets) the only such vias near DDR track are 17 V1V5_DDR vias in their own fill, so 0.13.1 and 0.14.0 agree there. A via has a clearance hole in a layer when all of these hold (0.15.0):

- it reaches the layer: a blind or buried via is judged only on the layers between its two (review 32, 3);
- some fill of another net lies within `antipad_mm` of its centre, the copper its hole is cut from. A via of the plane's own net standing in a gap of that plane, with only its own net's fill near it, has no hole, and the gap is bare (review 32, 1). On a layer with no fill no via excuses anything, and the track there is bare anyway;
- no fill of its own net holds its centre.

`antipad_mm` must be at least the largest clearance-hole radius of any via near the nets judged. The other net's fill that marks a via as holed is looked for within `antipad_mm` of the via's centre, and that fill only starts at the hole's edge, so a via whose hole is wider than `antipad_mm` counts as having none and excuses nothing: the whole hole reads bare, not only the part beyond `antipad_mm`. 0.14.0 excused the part within `antipad_mm` (review 33, 1). The default 0.45 mm covers a 0.40 mm via with 0.12 mm zone clearance (radius 0.32 mm) with room to spare; raise it for larger vias or clearances.

0.14.0 excused a via with no own-net fill at its centre, so a stitching via dropped in the gap between two pours of its own net hid the gap. On both am3356-sbc boards the 137 rows are the same as 0.14.0's, to the micrometre. Fills are read as the board holds them: refill before judging. Large planes are bucketed by y in 0.5 mm bands, so a 100,000-point GND fill costs a few edges per lookup. `pcb quality` lists each in `data.return_path`. On both am3356-sbc boards: no bare track and no split, as the project's script found.

### `pcb tune`

`src/tune.rs`. Each member of a group with a window (a reference and `max_delta_mm`, or `min_mm` or `max_mm`) that is outside it, the window narrowed by `margin_mm` at each side, is changed; the reference and its pair partner are never changed, and neither are paths through parts. Every member that is too long is done first, then every one that is too short, as the project did. A long member aims halfway between the reference and the window's top, a short one halfway to the bottom; a window open on one side (`min_mm` or `max_mm` alone) is aimed `margin_mm` inside its narrowed edge (0.13.1: 0.13.0 aimed at the edge and could land just outside it).

1. **Lower serpentines.** A bump is a run of the path's vertices between two segments in line with the chord between them and going its way, all on one side of it (am3356-sbc's survey). Its vertices' offsets from the chord are scaled by k, found by bisection for the length to remove, so the new bump lies inside the old one. While the new copper is too near another net's, k is raised by 0.05; a bump that stays blocked is passed for the next, largest excess first. A lowered bump drops vertices within 5 µm of the one before and vertices in line with their neighbours: left in, they read as a junction and stopped the next bump on am3356-sbc's A4.
2. **Shortcut.** One straight track in place of part of a run on one layer, or in place of a layer excursion (a run, a via, a run on another layer, a via, a run on the first), which removes the two vias and their barrels. A via in a pad, or one that joins anything but the path, is not removed. Candidates landing in the window are tried nearest the aim first, 400 at most.
3. **Local reroute.** One stretch of the path between two of its vertices is taken up and routed again by A* on a 0.025 mm grid over the tune layers (`tune.layers`, else the layers the group's tracks use), 3 mm round the stretch. A step costs its length, a via 2 mm plus its barrel. Other nets' copper keeps `tune.clearance_mm` plus 0.012 mm (the grid's rounding), and each run and new via of the route is checked against `tune.clearance_mm` off the grid before it is kept (0.13.1: 0.13.0 kept the board's clearance here), and a new via keeps the hole-to-hole rule from every hole. The member's own copper left in place keeps 0.15 mm, except within 0.3 mm of the stretch's ends. The route is pulled straight by line of sight on the same grid. The smallest stretch that could give enough goes first, 400 at most. A 0.05 mm grid with a 0.03 mm margin closed legal corridors on am3356-sbc; a whole-net reroute gave detours under the BGA there, so only stretches are rerouted.
4. **Add serpentines.** The path's straight segments, longest first, become 45° chamfered bumps, scaled to the track's width: on a 0.1 mm track 0.4 mm across, 0.2 mm apart, with 0.1 mm chamfers, up to `max_bump_mm` high and 0.25 mm clear of each end. Bump counts and heights that add the aim exactly are tried first, lowest first, then any that land in the window, then smaller gains for the next segment to finish. A pair in `pairs` gets coupled bumps: the partner's parallel segment, 0.1 to 0.4 mm away and sharing over 1 mm, becomes the miter offset of the first line at the pair's spacing, with chamfers of 0.6 times the spacing. Under 0.586 times the spacing the inner line folds back on itself; the offset is rejected if any of its segments runs against its source, and both lines must gain the same to 5 µm. The gain is held to what lands both lines in the window, the change is kept only when both are in, and the partner is measured after it and has an entry of its own; a locked partner track is changed only with `--unlock` (0.13.1: 0.13.0 aimed the gain from the short line alone, pushed a partner near the top 1.34 mm over it, and changed a locked partner without `--unlock`).

New copper keeps `tune.clearance_mm` from other nets' tracks, arcs, vias, pads (circles, ovals as capsules, others as their rotated rectangle, a custom pad as its primitives' box) and holes; the default is the larger of the `.kicad_pro`'s `min_clearance` and its Default class clearance, plus 0.01 mm (0.11 on am3356-sbc). It keeps `min_copper_edge_clearance` (0.3 mm by default) from the outline, stays out of rule areas that forbid tracks, and keeps 0.15 mm from the member's own copper away from where it joins. Zone fills of other nets are not obstacles: the gate refills them. Each change is measured with `length.rs` and kept only when it lands in the window, except step 1, which may stop short and leave the rest to steps 2 and 3. Every other member's obstacles are its tuned copper from then on.

Locked tracks and vias of a member are changed only with `--unlock`; what replaces locked copper is locked (`add_track` and `add_via` take `locked`). The result is a list of `pcb edit` operations (`delete` by uuid, or by layer and ends; `add_track`; `add_via`), applied by `edit::apply` with all its checks (targets, locks, every new end joined) and written through the gate. A member left outside its window makes the outcome `rejected` and the result goes to `<board>.rejected.kicad_pcb`, so the board is untouched and a script that reads the exit code does not take it as done (0.13.1). `--ops-out FILE` writes the operations and stops; `pcb edit` of that file gives the same board byte for byte. With members left outside, the outcome is still `rejected` (exit 1) and the file is still written, holding the changes that were found: no board is written with `--ops-out`, so the board is untouched either way, and the partial file is kept for you to apply or extend by hand. A script that reads the exit code should take exit 1 as "partial", and read `data.members[].ok` before it applies the file (0.14.0, review 31). Iteration is in fixed orders and new points are rounded to 1 nm, so the same input gives the same operations.

On am3356-sbc fe7216b, `pcb tune --unlock` brings all 21 nets into the window: 14 by lowering serpentines alone, D11, A4, A6, A12 and BA2 by lowering and then a local reroute, D5 and D7 by added serpentines. 466 operations (465 on 0.13.0, whose reroute kept the board's 0.1 mm plus the grid's 0.012 where 0.13.1 keeps 0.11 plus 0.012); KiCad DRC 472 before and after (443 unconnected items of nets not yet routed, 29 silkscreen); only those 21 nets' copper changes. The project's own script, unchanged, finds every DDR group of the result in its window, and its plane script finds no bare track.

Not done: a path through parts is measured and not tuned; a group with no reference and no absolute limit (a USB pair's skew) has no window and is skipped. Arcs and tracks cut by a junction are left as they are. A member's copper on a layer outside `tune.layers` is never rerouted. Footprint copper drawn as graphics (an antenna) is not an obstacle; the gate's DRC is the check on it. A track end on another track's copper but over 5 µm from its centre line is not joined to it, so the member has no length (`no copper joins`), as in the project's script and the oracle. A `return-path` split is two plane nets anywhere under one net on one layer, not a crossing found along the path. Review 30 (`docs/reviews/30_0.13.0.md`) has both.

## What reading Backplane found (0.12.1)

Backplane (github.com/BackplaneWorks/Backplane, commit 52f56eb, and its KiCad skills in BackplaneWorks/kistack, commit dd6852f; both read on 18 Nov 2026, not run) is a workspace in which agents edit KiCad boards through a fork of KiCad. Most of it is the workspace: viewers, threads, phones, ordering. Read for what bears on `pcb`: its design review (`docs/design-review.md`), fab profiles (`docs/fab-profiles.md`), routing benchmark (`docs/kicad-route-bench.md`), edit tool (`docs/kicad-edit.md`), routing plan (`docs/floorplanner.md`), the headings of its simulation benchmark, and KiStack's placement, layout, schematic, BOM, panel and review skills. Not read: its source code, the KiCad fork, and the rest of its 140 documents.

### Taken

- **Decoupling capacitors first** (`src/place.rs`). KiStack's placement skill places parts "in order of how little distance each connection tolerates": decoupling capacitors at their pins before pull-ups and anything that can sit farther off. `pcb place --suggest` took parts by the share of their pads already connected, so a pull-up could take the supply pin, and it followed no net with a zone, so a capacitor on a poured supply net got no place. Now `circuit::decoupling_pairs` gives each capacitor its pin on the supply net and the supply pads of its ICs, and `circuit::output_pin` adds the output pin of a regulator on that net (review 29: without it the regulator's own capacitor went to a load 5.7 mm away). Such a capacitor is placed as soon as one of those pads is placed, ahead of every other part; its supply pad's cost is the distance to the nearest of those pads no capacitor is at yet (to any of them once all have one); and it waits while its IC is still beside the board, unless the IC finds no place. The other pads of a capacitor and every other part are placed by the rule they were, after the capacitors. A capacitor whose pin is no pad of its footprint, and every capacitor when the netlist cannot be read (warning `decoupling-unread`), is placed like any other part.
- **The pad a wide net cannot enter** (`route::wider_than_pads`). Backplane's router takes a least track width so a net can narrow at a pad; its benchmark closed 6 more of 47 connections with it. `pcb route` now names, for each net it leaves open, the narrowest pad that the net's width is wider than; the width is the one it routed the net at, or the board's default track width. It is a likely reason and the warning says so: on rp2040-dev the 1.1 V net routed alone into the finished board stays open at 0.2 mm too, for want of room.
- **Old fab figures** (`check::FAB_MAX_AGE_DAYS`). Backplane dates every fab value and notes the ones read over 120 days ago. A fab file here already carries `checked`; `pcb check --fab` now warns when it is over 120 days old. `PCB_TODAY=YYYY-MM-DD` stands in for today in the tests.

### Tried and not kept: `pcb route --neck`

Freerouting's automatic neckdown, which narrows a track at a pad. On `examples/rp2040-dev` with the 1.1 V net at 0.3 mm into the RP2040's 0.2 mm pads: routing that net alone, 2 segments and 5 connections open without it, 35 segments and 2 open with it, in one attempt and in four. Routing the whole board with it, the 1.1 V net closed, but the router also narrowed 0.15 mm signals to 0.1124 mm, under the board's 0.15 mm minimum, at 47 segments. Raising those to the minimum left two clearance errors, so the result was rejected either way. The neckdown is global in Freerouting 2.5 and cannot be kept to one net. The advice in the warning is what laid that board: route the net at the pad's width.

### Already here

Stock against the order's quantity (`pcb parts`, with substitutes), the Gerbers exported again and compared (`pcb release`, `pcb compare-gerbers`), DRC before and after every edit with only the new findings failing (`src/gate.rs`), fab limits written as KiCad rules.

### Left, with the reason

- **Vias from surface pads to an inner plane.** Still no command (README, known limits). Backplane's router places a via in or beside a pad as part of routing; `pcb` would need a fan-out step of its own. The largest gap left.
- **Trace widths for an impedance from the stackup.** Backplane estimates them from the fab's published stackups. `pcb` has no stackup data; GUIDELINES leaves impedance to JLCPCB's calculator.
- **Part lifecycle** (not recommended for new designs, end of life). JLCPCB's parts API gives stock and library, not lifecycle.
- **Datasheet checks with a page and a confidence**, as a recorded finding. Here Gate 1's review does this by hand.
- **Simulation.** Backplane drives ngspice for filter corners, regulator loops and divider tolerances. `examples/usb-buck/docs/design.md` does those sums by hand.
- **A routing plan a person approves**, panels (KiKit), 3D checks: outside what `pcb` does.

## What two example boards found (0.12.0)

`examples/usb-buck` and `examples/rp2040-dev` were laid out with 0.11.0 to find what a board new to the tool runs into. Each change here came from a finding on one of them, and `tests/cases/v012_cases.py` holds a case for each.

### The body outline

JLCPCB's footprint gives a part's body as one filled outline on layer 99 (`SOLIDREGION~99~~M x y L x y ... Z`). `src/easyeda.rs` read lines, arcs and circles on that layer and never a region, so on all 78 part records in the repository the courtyard was the pads' box plus 0.1 mm; on 28 of them the body reaches past the pads and the courtyard now grows. A TYPE-C-31-M-12 receptacle's body reaches 5.09 mm from its origin towards its mouth and its pads 3.37 mm; a KF301 screw terminal's body is 10 mm by 7.6 mm about two pads. `region_points` takes the outline's corners (a path with a curve in it is left out), the converter draws it on F.Fab at 0.1 mm and grows the courtyard to hold it. `[[edge]] from = "body"`, `pcb place --suggest`, `pcb place`'s plated-pad check and KiCad's `courtyards_overlap` all read the courtyard. Only a `solid` region is taken, and a path of several outlines is each of them. `pcb sync` writes the new footprint for a part only when it replaces that part, so a board made before 0.12.0 keeps its courtyards: `pcb sync` warns `courtyard-old` for each part whose courtyard differs in size from what its record converts to, and `pcb sync --refit` replaces those where they stand, their copper kept (review 28, 6).

### `[nets.<NET>] carries`

`width-current` took the narrowest track anywhere on a net and `via-current` any via between any two pads, so on a 1.5 A rail a 10 kΩ sense resistor's 0.2 mm track and the one via to it were both findings. `carries` names the parts (`"U1"`, every pad of U1 on the net) or pads (`"U1.2"`) the current flows between, and both checks then judge only the copper on a path between two of them.

`Graph::core` finds that copper. The graph's frame has a node per pad, via, track and fill, and one per point where track ends meet, so three tracks meeting at a point form a star about it and a branch hangs from the trunk by that one node. A track end on a pad or via is that pad or via, so a track that starts and ends on one pad hangs from it. The frame's biconnected parts (Tarjan, iterative) and the nodes that join them form a tree; cutting back every end of the tree that holds no named pad leaves the copper between the named pads. A ring on the way stays whole, the narrow side with the wide, because the current splits round it; that is the one case where `carries` still reports copper a person would pass.

`pcb check` refuses a `carries` entry with no pad on the net, entries that name one pad between them, and `carries` without `current_a` (`config`): an entry that named nothing would drop out and leave its copper unjudged. When the frame joins fewer than two of the named pads (`Graph::joins`) there is nothing between them, so the net is then judged whole, as without `carries`; a named pad joined to none of the others while two or more are joined is named in warning `carries-unjoined` (`Graph::unjoined`); the frame reads an arc as its chord, so a track ending on the middle of an arc is such a case (review 28, 1 and 2).

### `pcb edit --project`

A ground via laid by hand lands on a pour that `pcb zone` has yet to make, and the gate rejects it as `via_dangling`. Running `pcb zone` first puts the stitching vias where the hand-laid copper is about to go. With `--project`, `pcb edit` lets `via_dangling`, `track_dangling` and `unconnected_items` grow on nets that have a `[[zone]]` in `pcb.toml`, as `pcb route` already does for nets with a zone on the board. Any other net is gated as before.

### Names the circuit rules read

`pcb symbol` types every pin passive, so the `circuit` rules and the decoupling loop go by name. Two names were missing, both on the TPS54331: `VSENSE`, its feedback pin, and `VIN`, its supply pin. `supply_pin` now takes `VIN`, `PVIN` and `AVIN` (with a digit after, or `_n` as KiCad writes a pin number), and not an amplifier's or a sense input: a sign or bracket after `VIN` and its digit (`VIN+`, `VIN1-`, `VIN(+)`), a word after it (`VIN_P`, `VIN_N`, `VIN_SNS`), or `VINP` and `VINN`. `VSENSE` is taken whole: `VSENSE+` and `VSENSE1` are a current-sense amplifier's (review 28, 3 and 9).

A rule that reads nothing of a part passes it in silence, which is how both went unseen. `circuit::run_noting` returns, beside the findings, each thing a rule held against something, as the item a finding on it would carry; a feedback pin whose net the rule gives up on, or whose output has no voltage, is not listed (review 28, 4). `pcb check` prints them (`read circuit: decoupling U1 V5, U2 V3V3; feedback U1 VSENSE; ...`) and every decoupling loop it measured with its length, and both are in `data.read`. The loop was measured only against `[quality] max_decap_loop_mm` and shown only when over it.

## Bottom-side assembly (0.8.0)

Source: M5 proposal, assumption 1. Until 0.8.0 `pcb release` wrote a bottom part's CPL rotation as KiCad's board angle, `pcb parts` skipped bottom footprints, and `cpl-bottom` said so.

KiCad keeps a flipped footprint mirrored top to bottom in its own frame: a pad at local (2, 1) is stored at (2, −1), whichever way the part was flipped (pcbnew 10.0.8, both flip directions). So:

- **`pcb parts`** mirrors a bottom part's pads back before it matches them to JLCPCB's footprint. A part solves to the same `rotation_offset_deg` and `cpl_offset_mm` on either side, and one `[parts.<LCSC>]` entry serves both.
- **`pcb release`** writes Mid X and Mid Y as seen from the top, as before, with the offset's y negated for a bottom part. The rotation is the turn of JLCPCB's footprint seen from the bottom, the board turned over left to right: 180 minus KiCad's angle, plus the offset (`release::cpl_rotation`). A top part at 30° that is flipped left to right looks the same from the bottom, and its CPL rotation does not change.

JLCPCB publishes no rule for bottom rotations; its CPL page says only that positive is anticlockwise. The rule here is the one kicad-jlcpcb-tools writes (its `fabrication.py`, read 14 Nov 2026), and KiBot's notes say JLCPCB has changed its reading more than once. No order of ours has a bottom part. So `cpl-bottom` stays a finding and `bottom-cpl-unverified` a warning: the placement preview is checked for each order, and the waiver carries the date.

Cases: `0.8.0 cpl_bottom_rotation` (the footprint's x axis as pcbnew flips it, seen from the bottom, against the CPL) and `r15 release cpl_offsets` in `tests/cases/release_cases.py`; "bottom-side parts solve to the offsets they have on the top" in `tests/cases/m4_cases.py`. The 0.7.0 oracle for `cpl_offsets` put the origin on after the flip, which is right only for an offset with no y part; it now goes on before.

## Routing attempts (0.8.0)

Source: the routing benchmark (`docs/bench/route-0.8.0.md`). `--attempts N` was written when Freerouting 2.5 gave a different result each run. On a board with no copper laid before the run it now leaves the same nets open every time: paddle-keyer v1.0.0, stripped, left DIT, TONE_PWM and XOUT_R open in every run, four attempts included. With tracks already on the board its runs still differ.

Which nets Freerouting leaves open depends on the order the DSN lists them in. On that board six orders left 3, 0, 1, 3, 3 and 0 nets open; on the two boards that route whole, every order routed whole. So attempt k (from 0) turns the DSN's net list round by 7k places (`route::net_turn`, `route::nets_turned`). When the net count shares a factor with 7 the step is the next of 11, 13, 5, 3 and 1 that shares none, so no order comes twice, and the attempts end when every order has been used. The first attempt is the file as KiCad exported it, so a run with `--attempts 1` is unchanged. The runs go to the gate in order of fewest open nets, the first on a tie, until one passes, so a later attempt that closes more nets and makes the board worse does not cost the first attempt its result (review 24, 2: only two runs used to reach the gate). The run without region keep-outs (a run that names nets) keeps the first order. Each attempt's `net_turn` is in the report.

Escape stubs at fine-pitch pads were tried first and not built. A stub from each RP2040 signal pad, 0.15 to 0.5 mm past the pad, left more nets open than no stubs in eight of eleven runs; stubs of 0.3 mm and longer did worse than 0.15 mm (the benchmark file has the figures).

## Planning drawings

`pcb drawing placement` writes the Gate 1 placement proposal in the house drawing style, written down in `docs/drawing-standard.md` from the badge's NNDC27-CAR-PLC-001 (A3 at 1:1, zoned frame, title block, datum A ordinates, leaders, mirrored bottom view with a stack-up section, placement table). All its facts come from the board and `pcb.toml [drawing]`. Built in M4: see "Netlist and placement".

## Engineering choices

- **Rust crate:** `tools/pcb`, a single binary.
  - KiCad S-expressions are parsed and written by the crate itself (lossless round trip, so hand edits survive).
  - Gerber and Excellon reading for the fabrication checks is in Rust.
  - Geometry uses the `geo` crate (polygons, buffers, distances).
- **KiCad 10 (10.0.8, from the KiCad PPA)** for the operations only KiCad does well:
  - zone fill, through its Python module (`pcbnew`);
  - DRC, through `kicad-cli pcb drc --format json`;
  - Specctra DSN export, through `pcbnew`.

  KiCad 10 replaced 7.0.11 on 30 Oct 2026. What changed for `pcb`:
  - **File format.** Version 20260206. Nets are named on each pad, track, via and zone (`(net "VBAT")`), with no net table. Locks are `(locked yes)`. Copper layer ids are F.Cu 0, B.Cu 2, In1.Cu 4, In2.Cu 6, listed in stack order. Footprint text is `(property "Reference" ...)`. `pcb` reads and writes only this format; an older file is refused (`kicad-format`) with the `kicad-cli pcb upgrade` command to convert a copy, and so is a newer one.
  - **DRC.** `pcbnew.WriteDRCReport` asserts outside the KiCad application, so DRC runs through `kicad-cli`, whose JSON has a published schema (`drc.v1`). The helper checks the schema and that kicad-cli's own totals equal what it read. Each item's net is matched against the board's net names, so `D[0]` and `D[0]x` stay apart, and keys quote names with spaces or brackets (review 6, K3).
  - **DRC listing limits.** KiCad lists at most 199 violations of a type (499 for clearance and unconnected items with `--all-track-errors`). Past the limit, which violations it lists changes from run to run on KiCad 10; KiCad 7 listed the same incomplete set each time. A DRC with any type at its limit is refused as `drc-truncated`, because no comparison can rest on it (review 6, K1). `pcb doctor` checks both limits. Imported boards turn off the footprint-library checks, which every imported footprint fails.
  - **Rules files.** The gate checks a result by the board's `.kicad_pro` and `.kicad_dru`, copied beside it (review 6, K4).
  - **Project files.** `pcbnew.BOARD()` has no project, so `SaveBoard` writes no `.kicad_pro` and design rules set from Python are lost. Boards made in Python start from `pcbnew.NewBoard(path)`.
  - **Python API.** `PAD.SetPos0` is gone (use `SetFPRelativePosition` after adding the pad); `Flip` takes `FLIP_DIRECTION_TOP_BOTTOM`; `FP_SHAPE` is `PCB_SHAPE`; `PCB_VIA.GetWidth` and `PAD.GetSize` take a layer; rule areas use `SetDoNotAllowZoneFills`; `GetBoardPolygonOutlines` needs `aInferOutlineIfNecessary`; footprint fields are read with `GetFieldText`.
  - **Unchanged and checked by `pcb doctor`:** pad angles still include the footprint's rotation; a flipped footprint's pad lands where it did on 7.0.11; a zone given two outlines from Python still saves only the first.
  - **Stricter DRC.** Copper inside a net-tie footprint is now checked against the footprint's own pads, which exposes review 4's Z6 (the coil turn 0.075 mm from its inner via).
  - **CI image** (`ci/Dockerfile`, image 9: image 8 with clippy). Ubuntu packages come from the live archive and KiCad is pinned by version; every package version in an image is listed in `/opt/pcb-ci/packages.txt`, and a published tag is never overwritten. Image 6 read Ubuntu's snapshot service instead, which served GitHub's runners at about 270 kB/s: the build took 32 minutes, against about 4, and Actions is billed by the minute. Layers are cached in GitHub's Actions cache. The test workflow skips pushes that change only Markdown or only `ci/`; the "tests after a new image" trigger (`workflow_run`) fires only from the default branch, so on a branch run `pcb tests` by hand after an image build. A local image build adds this workspace's proxy CA, so certificate problems show only on GitHub.
  - **Checked against 7.0.11.** The old CI image (KiCad 7.0.11) run on the last KiCad 7 commit gives the same 34 power fills per net and layer as KiCad 10. Fill areas differ between runs on either version, because the prototype's overlapping fills share one priority (review 4, Z11).

  Phase 0 (`phase0/probe.py`, KiCad 7.0.11, removed; in git history at bd895cc) showed all three working, with locked tracks exported as `(type fix)`, which Freerouting keeps. KiCad 7's `ImportSpecctraSES` imports only into the GUI's open board, so `pcb` writes the session's wires and vias into the board file itself. The probe does the same in Python and confirms the units: `(resolution um N)` and y negated.

  `pcb` runs a fixed helper script (`src/kicad_helper.py`, embedded in the binary) with python3 and reads its JSON; the agent never calls KiCad directly.

  Each DRC run is in its own process. In one process with two boards loaded, the first board's DRC was seen to skip the clearance tests.
- **`kicad-cli`** for the Gerber, drill, position and PDF exports.
- **Freerouting** stays a Java jar, run headless. Freerouting 1.9 traps found in spike 2, each handled by `pcb route`:
  - any import warning (a non-ASCII character, a net with copper but no pads) opens a dialog that waits for a click, so the run hangs. `pcb` writes ASCII values, declares pinless nets in the DSN, and stops Freerouting after `--timeout`;
  - a `wire_keepout` on a layer also blocks vias, so a layer the router must not use is marked a plane layer instead;
  - the router joins tracks in their middle and leaves dangling ends; `pcb` splits the joined tracks and prunes the ends;
  - copper is ripped only 1 mm inside the region, so the ends the router must reach are clear of the keep-outs.

  Freerouting 2.5.0 (Java 25, 30 Oct 2026) replaces 1.9. It runs with `--gui.enabled=false`, so there are no dialogs, and it has new traps, each handled in `src/freerouting.rs` or `pcb route`:
  - its fanout pre-pass lays 0.25 mm vias and may rip existing traces, so it is off (`--router.fanout.enabled=false`);
  - automatic neckdown narrowed a 0.4 mm class to 0.3 mm, so it is off (`--router.automatic_neckdown=false`);
  - its default plane nets are GND and VCC whatever the board has, so `--router.plane_nets` lists the board's zone nets;
  - a DSN `(type power)` layer without a plane is turned back into a signal layer and routed on, so marking a layer as a plane no longer keeps the router off it. `pcb route` passes `--router.layers.routable` in DSN layer order instead. The route case `layers_outer_only` caught N routed on In2.Cu before this;
  - it tries every open connection on the board, including the ones walled off outside the region. On the badge that ran for over 9 minutes where 1.9 took 29 s. `pcb route` moves every net it is not routing into a copy of that net's class (same rule) and passes the copies as `--router.autorouter.ignore_net_classes`; the badge reroute then takes 16 s. With `--rip all` every net is routed and nothing is skipped: 435 s on the badge, against the 900 s default `--timeout` (review 6, K6). Freerouting still counts the skipped nets as unrouted, so it skips its optimizer. A setting it logs as not applied fails the run (`freerouting-settings`, review 6, K5);
  - its "before" statistics count fixed wiring through a via as not connected. The first pass then finds the net complete without adding copper, so the count is wrong and the routing is not. `pcb` reads connectivity from KiCad's DRC, not from Freerouting's statistics;
  - it can find a path and then fail to insert it ("insert trace failed", seen only in its debug log), and whether that happens depends on how the region's keep-outs divide the board into rooms. On the badge, PMUX_SS beside U106 (0.15 mm gaps) failed with the keep-outs on every attempt and routed without them, with no other change. So when named nets are left open, `pcb route` runs the router a second time with no region keep-outs, still dropping any copper outside the region, and keeps the run that leaves fewer named nets open (first on a tie). It decides that from the laid copper's own connectivity (`open_nets`); KiCad's DRC still judges the result. The report lists both runs (`attempts`, `attempt_used`), and the badge fixture case `reroute_pmux_ss` holds the case;
  - it reads router and DRC settings from `freerouting.json` in its user-data directory, which its GUI writes, so a run could depend on whoever last used the GUI on that machine. Every run gets a fresh user-data directory in the work directory, named after its session file (`--user_data_path`).
- **EasyEDA footprints:** converted to `.kicad_mod` by `pcb`, cached under `parts/`, and checked against the pin names in `design.toml` at sync. A pin-name mismatch is an error, which closes the XC6206 trap.
- **Determinism:** the same inputs give byte-identical outputs, so a diff shows exactly what a command changed. The write gate never writes the file pcbnew saves (it reorders items and gives new ones random uuids); it carries only zone fills back.

## Phases

The original six phases became five milestones in the proposal ("pcb tool: proposal and feature design", Claude doc), each closed by a gate:

| Milestone | Delivers | Gate |
| --- | --- | --- |
| M0 Foundations | Fixtures, oracles and mutations in the repository; `cargo xtask test`; CI image; `pcb doctor`; JSON schemas; the write gate in core | CI green on every push; the review oracles in the suite; `pcb doctor` passes |
| M1 Project file and explicit edits | `pcb.toml`, `init`, `status`; `edit` and `diff` through the write gate; `route --width`, `--prewire` | Every M1 command passes its cases, oracles and mutations; review closed and confirmed |
| M2 Zones | `pcb zone`: planes, pours, power fills, keep-outs, net ties, pad overrides, stitching vias | The spike 3 oracle passes on the Rust version; the badge's J102 thermal and GND vias as cases; review closed and confirmed |
| M3 Check and release | `pcb check` (fab rule sets, path width, ratings, paste, bring-up), `pcb gate`, `pcb release` | The paddle-keyer package matches the files it was ordered with; badge 0.5.0 checked through `pcb` |
| M4 Netlist and placement | `pcb sync` with pin-name checks, `pcb parts`, `pcb place`, `pcb drawing`, locks | paddle-keyer from netlist to order with no per-board code (see "Netlist and placement") |

**M5, proposed 10 Nov 2026** ("pcb tool: review and M5 proposal", Claude doc, https://claude.ai/artifact/2CZ7UCHgbVxiMMJH7Yfwjk; owner: write it up and prepare to implement). M5a: one fab data file, the checks the badge's reviews did by hand, placement and edge constraints, net classes and top-first routing. M5b: a copper graph, current paths, route quality limits. Branch `pcb-0.5.0`.

**Repository split, decided 13 Nov 2026** (owner). `claude-pcb` is split after pcb 0.5.0 lands: this tool, its fab files, tests and the standards (`GUIDELINES.md`, `STYLE.md`) go to a repo `pcb`; each project gets its own repo with its history kept (`paddle-keyer`, `quansheng-paddle-adapter`, `nightjar`, `nn-dcsg-2027-carrier` for the badge carrier as ordered); the final badge is a new repo, `nn-dcsg-2027-badge`, made by `pcb new`; `claude-pcb` is archived. Each project pins the pcb version it was checked with, and tags become `v<x.y.z>`. `pcb new` (`src/scaffold.rs`, with the workflow in `src/templates/`) writes a project in that shape; the pin is `[project] pcb`, checked in `project::check`, so every command that loads a project refuses under another version.

**The tool before the boards** (owner, 4 Nov 2026). Every gate is judged on the tool alone. Real boards are fixtures, and their hard spots become cases, but no board's design work (the badge's ILM, VBUS_F and J102 fixes, its release) is done until M4 closes.

The project's Python scripts stay in the repository until `pcb` replaces their use.

## Spike 2: region routing on r36a (30 Oct 2026)

Exit criteria: VBUS_F and U106's ILM pin connected; nothing outside the region changed; no new KiCad DRC violation; time recorded; checked by `tests/verify_route.py`, whose sensitivity is shown by `tests/route_mutations.py` (12 of 12 caught after review 3).

| Run | Region | Ripped | Result | Time |
| --- | --- | --- | --- | --- |
| A | 40,20.5,60,36 | none | VBUS_F connected; DRC 336 → 335; no regression | 28 s |
| E | same | USB_SENSE | rerouted; no change in DRC | 36 s |
| G | 44,25,54,35 | USB_SENSE, GND | rerouted; 4 dangling GND vias fixed | 36 s |
| F | 40,20.5,60,36 | USB_SENSE, GND | ILM connected, but GND split into 3 more groups; refused | 77 s |

- **VBUS_F: withdrawn after review 3.** Run A laid VBUS_F at the default 0.15 mm; its tracks are 0.3 mm. With nets now routed at their own width, the router finds no path in that region, and `pcb route` reports VBUS_F under `still_open`.
- **ILM: not met.** U106 pin 10 is boxed in on the top layer by C116 pad 1, a GND via and the USB_SENSE via, with no room for a via of its own. The only routes Freerouting found need GND re-routed as tracks, which splits GND elsewhere. `pcb route` refused those results itself. This moves to spike 3: with GND as a plane, its vias stitch to the plane instead of needing tracks, and the area can be re-routed.

After review 3, on the spike 3 board (GND planes and pours), ripping GND and USB_SENSE lets the router join ILM, but the ripped GND vias leave 14 GND pads unconnected, because Freerouting treats the pour outline as already connecting them. The refused results went to `.rejected` files. What is left needs a hand edit (moving the GND via at 49.55, 27.80 that boxes in U106 pin 10) and the VBUS_F link at 0.3 mm. Both need a `pcb` command for explicit track and via edits, checked by the same DRC gate.

## Spike 3: KiCad zones and the coil as a net tie (30 Oct 2026)

Prototype: `phase0/spike3.py` (pcbnew; removed, in git history at 1afa4bb), then `kicad_helper.py fill` in a fresh process. Checked by `tests/oracles/verify_zones.py`, whose sensitivity is shown by `tests/mutations/zone_mutations.py`.

- **NFC coil:** the 49 spiral segments became copper inside L601, a net tie for pads 1 and 3. The two coil vias became L601 pads 3 and 4, and the bottom bridge and top link stay NFC_AC1 tracks. The coil copper is unchanged (same ends and widths). KiCad DRC's 4 coil clearance errors and 2 mask bridges are gone.
- **Zones:** keep-out rule areas over the coil (plus 3.5 mm) and the Lyra antenna; solid GND planes on In1 and In2 (0.35 mm clearance, thermal reliefs on plated GND holes); 34 power fills grown from each power net's copper (35 in the first run, before later import changes); GND pours on both outer layers. Copper areas differ from the old scripts' pours by up to −47 % (BAT_RAW top) and +71 % (VBAT bottom); the top GND pour is 21 % smaller (review 4, Z3). The bottom-layer exclusion under the power stage is missing (Z4).
- **KiCad DRC:** 335 → 215 violations (the KiCad-saved base). Dangling vias 115 → 1, clearance 8 → 4 (the LED_A4 via at BT101, known), GND unconnected 2 → 1 (U501 pad 21, known), plus ILM. One new item: a starved thermal on J102 pad 4, which needs a pad override or a design-rule exception.
- **Fill time:** about 2 s.
- **KiCad traps found:** zones created and filled in one process kept islands that DRC then calls isolated, so filling is a separate step; a zone given several outlines from Python saved only the first, so each polygon is its own zone; footprint pads and shapes need their local positions set; rule areas must name only the board's own copper layers.

Review 4 found that verify_zones.py would pass a short across the net tie (Z1), and missing fills or thin spokes (Z2); the coil's inner via is 0.075 mm from the next turn (Z6). These went into M2; `pcb zone` (Zones, milestone M2) replaced the prototype.

## Cut-capacity diagnosis and push-and-shove routing (0.16.0, PathFinder in 0.16.1)

Source: am3356-sbc 0.2.0 (`cac6703`), which had 23 open nets left after Freerouting and fixed-obstacle grid routing. Two commands in `src/shove.rs` replace manual KiCad PNS edits:

- **`pcb bottleneck`** (`schemas/bottleneck.json`, `pcb/bottleneck/1`) is read-only. For each open net (or `--net NETS`) it builds the net's connected copper islands across pads, tracks, arcs, vias and zones, then runs a multi-layer A* search (0.05 mm pitch, bounded cell count and expansion limit) between the closest unconnected pair across `--layers`: free cells pay step distance, unlocked movable copper pays a barrier penalty, and fixed copper (pads, holes, keep-outs, board edge, arcs, locked tracks/vias and `critical` nets from `--project`) pays a hard penalty so the path crosses fixed obstacles only when no unlocked cut exists. At each unlocked track blocker, perpendicular rays cast up to 4 mm to fixed walls measure `corridor_mm`, `used_mm`, `spare_mm` and `needed_mm = width + clearance`. Each open net gets a verdict (`clear`, `shoveable`, `rip_or_layer`, `blocked_locked` or `saturated`), a padded `region` for `pcb render --region`, and `suggested_waypoints`.
- **`pcb shove`** (`schemas/shove.json`, `pcb/shove/1`) operates on a mutable geometric copy of the board with atomic snapshot rollback:
  - **Route mode** (`--net NETS`, `--all`, optional `--waypoints`): connects unconnected islands via a clean zero-shove A* pass (Pass 1), a weighted local push-and-shove pass (Pass 2, capped at 6 neighbor nets and depth 6), and, when blocked nets remain without `--waypoints`, a deterministic PathFinder negotiated-congestion pass (Pass 3, `src/pathfinder.rs`). Collisions in Pass 2 are resolved vias first, then tracks longest first so mitering a trunk updates its attached stubs cleanly.
  - **Negotiated-congestion rip-up-and-reroute (Pass 3)**: runs McMurchie-Ebeling negotiated congestion on a 0.05 mm grid snapped to 0.05 mm multiples (aligned to 0.80 mm BGA channels). Fixed obstacles (pads, holes, arcs, keep-outs, board edge, locked copper without `--unlock`, `in_pad` escape vias and `critical` nets) are reference-counted as hard barriers; unlocked non-critical neighbors are pulled in lazily and incrementally up to `--max-shoved-nets`, while wide or high-fanout power trunks are promoted to hard barriers instead of ripped. Long spans (> 20 mm) run a cached 4x (0.20 mm) coarse corridor search and guide the fine A* search downhill along the corridor's distance-to-goal field (`corridor_h`). Exact floating-point clearance verification (`Scene::track_hits` and `Scene::via_hits`) gates convergence, followed by dangling-stub, subsumed-segment, overshoot-tail and 1-layer via cleanup before `pcb edit` emission.
  - **Domino track shove**: shifts a colliding unlocked track away from the aggressor by the clearance required (trying a local 45° bow that keeps endpoints fixed, a whole-segment shift with mitered plain corners, a 45° chamfer, and pad-inset bows), recursively shoving colliding unlocked neighbours up to depth 6, `--max-shove-mm` and `--max-shoved-nets`.
  - **Via shove**: shifts an unlocked non-in-pad via radially in rings up to `--max-shove-mm`, honouring `hole_to_hole` against every drill on the board (taking the strictest unconditional `hole_to_hole` minimum across `.kicad_pro` and `.kicad_dru`, and applying conditional `intersectsCourtyard('REF')` waivers inside the named footprint courtyard), and reconnects attached tracks straight or with a 45° dogleg. New vias avoid same-net SMD pads and via-forbidding rule areas, and check all copper layers on through-via spans even when `--layers` is an inner subset.
  - **Crossing walkaround**: when a parallel shift cannot clear a perpendicular crossing, lifts a short window (up to 3 plain segments per side, within 3 mm) and routes around the protected copper on the same layer or across `--layers` via two vias.
  - **Interactive modes**: `--drag-track TARGET --to x,y`, `--drag-via TARGET --to x,y` and `--open-gap x,y --layer L --gap MM [--axis x|y|auto]` expose the same domino engine for explicit local edits.
  - **Protection and write gate**: nets marked `class = "critical"` in `pcb.toml` are never routed, dragged or displaced (`critical-net`). Locked non-critical copper requires `--unlock` (`edit-locked`). All changes are emitted as minimal byte-preserving `pcb edit` operations (`Delete`, `MoveVia`, `AddVia`, coalesced `AddTrack`), validated by `edit::apply`, and written through the KiCad DRC gate (unless `--dry-run` or `--ops-out`). Any incomplete target emits warning `shove-blocked`.

Not done: differential pair coupled shoving (pairs are still laid as critical nets and tuned with `pcb tune`), track arc shoving (arcs are treated as fixed barriers), and blind/buried via insertion (new vias are through vias).

## Octilinear track straightening (0.17.0)

Source: am3356-sbc 0.2.0 (`9fc7192`), which had 522 unlocked off-45° segments (1,188 mm) left by Freerouting's any-angle pull-tight pass and line-of-sight repair, plus a `hole_clearance` catch beside mounting hole `H2` where `min_hole_clearance` (0.20 mm) exceeded `min_clearance` (0.10 mm).

- **`pcb tidy BOARD`** (`src/tidy.rs`, `schemas/tidy.json`, `pcb/tidy/1`) runs on the same `Scene` / `edit::apply` / `Gate` stack as `pcb shove`:
  - **Chain extraction:** groups movable same-net, same-layer, same-width, same-lock degree-2 segments containing off-45° segments (`>= --min-length`, outside `--angle-tol` of 0° / 45° / 90°) or collapsible octilinear staircases (`>= 4` segments, strictly monotonic or within 5 % and 0.35 mm of minimal octilinear length, preserving length-matching serpentines), stopping at pads, vias, arcs, junctions and locked/critical boundaries. Segments with interior same-net taps (T-branches, crossing X-junctions, mid-segment vias/pads), unnetted tracks, floating loops and chains with unjoined dangling endpoints are left untouched.
  - **Multi-pass straightening:** up to 6 fixed-point passes (longest off-45° chains first, then longest collapsible staircases) try exact 2-segment and symmetric 3-segment 45° doglegs, local single-layer 0.05 mm octilinear A* detours with bend minimization and two-tier grid inflation (`0.50` then `0.20` pitch, disabled with `--no-reroute`), and per-segment dogleg/A* fallbacks. Multi-pass peeling straightens parallel diagonal bundles from the outside in into parallel 45° buses.
  - **Protection and verification:** every candidate passes exact floating-point `Scene::track_hits` (including NPTH/PTH and via-drill `min_hole_clearance` from `.kicad_pro`), outline/bbox containment, foldback/self-overlap checks, same-net self-clearance and `Scene::islands` preservation. Critical nets are skipped by default and refused (`critical-net`) when named in `--net`; `--unlock` preserves `locked` on replacement tracks. Emits byte-preserving `pcb edit` operations (`--ops-out`, `--dry-run`) and gates writes through KiCad DRC.

## Backplane domain-expert ports (0.19.0)

Six techniques from `BackplaneWorks/Backplane` and `BackplaneWorks/kistack` (MIT, read Dec 2026) are built directly into `pcb` without replacing KiCad, `pcb.toml` or the DRC gate:

- **Pin-centred placement audit and group search (`pcb place-audit`, `src/place_audit.rs`, `schemas/place-audit.json`):** inspects footprints with more than 4 pads (or `--ic REF`) from the IC's pins outward. For each IC it classifies pin sides, flags decoupling capacitors whose ground pad sits nearer the IC supply pin than the rail pad (`place-orientation`), searches within `--via-search` (default 1.2 mm) for a legal ground via site beside each ground pad (`gnd-via-blocked`), checks two-pad crystal symmetry (`pairs`), tests 0° and ±45° escape corridors ahead of each signal pin (`fanout-blocked`), checks `--chain` RF paths for off-path shunt stubs, runs a dual-order (normal and reversed) F.Cu MST + 2-layer edge-escape pre-routing witness (`--route-check`), and runs a weighted joint grid search (`--group REF:W,...`) that outputs ready-to-paste `[[place]]` TOML entries.
- **Corridor probing, pad neck-down and oval drill clearance (`pcb corridor`, `src/corridor.rs`, `src/shove.rs`, `schemas/corridor.json`):** `Scene` models oval and slotted NPTH/PTH drills as capsule segments (`Shape::Seg`) with dense circle samples in `pad_holes`, so both `pcb shove` and `pcb corridor` enforce clearance along the full slot major axis. `pcb corridor` sweeps a straight cross-section cut between `--from` and `--to`, reporting the blocking flanks, `available_mm`, `required_mm`, `deficit_mm` and `fits` for single traces or differential pairs. `pcb shove --min-width MM` falls back to a narrower trace when the nominal width cannot exit a fine-pitch pad and marks an un-escapable pad with `pad_escape_impossible` in `schemas/shove.json`.
- **Published JLCPCB stackups, closed-form impedance and managed `.kicad_dru` sync (`pcb fab`, `src/stackup.rs`, `src/fab.rs`, `fab/*.toml`, `schemas/fab.json`):** `fab/jlcpcb-{2,4,6}layer-1.6mm.toml` carry `[extra_limits]` (paid tier), `[recommended_limits]` and published JLCPCB `[[stackups]]` plies while leaving `[limits]` untouched. `pcb fab` solves single-ended microstrip (Hammerstad and Jensen), stripline (IPC-2141) and edge-coupled differential-pair widths by bisection, ranks stackups against `--z0` and `--zdiff`, writes KiCad 10 `(stackup ...)` blocks through the DRC gate (`--write-stackup`), and merges a `# BEGIN pcb fab profile` ... `# END pcb fab profile` section into `<board>.kicad_dru` (`--write-dru`) while preserving user rules and flagging any user constraint looser than the fab floor (`dru-conflict`).
- **Declarative JSON schematic planner and KiCad 10 builder (`pcb sch`, `src/sch.rs`, `schemas/sch.json`):** `pcb sch pins LIB` inspects `.kicad_sym` libraries and reports pin positions and sides. `pcb sch check PLAN.json` validates a 50-mil block schematic offline (built-in compact passives and power symbols plus custom `.kicad_sym` libraries), extracts the DSU netlist against `--expect`, and runs ERC pin-type, `needs-pwr-flag`, overlap and wire-crossing checks. `pcb sch build` packs blocks onto A4/A3/A2 paper, adds a netclass legend and notes, writes a KiCad 10 `.kicad_sch` and reads it back through `kicad-cli sch erc`.
- **SPICE harness on stock `ngspice` and `kicad-cli` (`pcb sim`, `src/sim.rs`, `schemas/sim.json`):** exports `.kicad_sch` via `kicad-cli sch export netlist --format spice` (or reads `.cir`/`.spice`), guards `.tran` decks against accidental >20M-point runs, retries convergence failures through a four-step ladder (`baseline`, `gear`, `relaxed-tol`, `gear+relaxed`), evaluates uneven-timestep waveform measures (`dc_gain`, `corner`, `unity_gain_freq`, `phase_margin`, `gain_margin`, `mean`, `rms`, `ripple`, `overshoot`, `settling`, `final`, `min`, `max`), compacts waveforms with peak-preserving min-max envelopes (`--waves N`), measures feedback loop gain with Tian's (2001) three-pass injection (`pcb sim loopgain --break X,Y`), and sweeps component values (`pcb sim sweep --param REF --values ...`). `pcb sim measure` runs the same waveform engine directly on `.dat` files without `ngspice`.
- **Gate 1 / Gate 2 datasheet evidence packet (`pcb review-packet`, `src/review_packet.rs`, `schemas/review-packet.json`):** collects every review-worthy part (ICs, connectors, crystals, regulators and parts with 6+ pads, or all parts with `--all`) with schematic pin tables, board pad numbers, minimum pad pitch, pin-pad mismatches and cached `parts/<LCSC>.jlc.json` metadata. `--record FILE.json` validates agent-judged datasheet findings, refusing any finding that omits a datasheet `page` citation, and writes a Markdown review sheet with `-o`.

## Checklist, SI/PI, teardrops, mechanical and HyperLynx export (0.20.0)

Closes the remaining automated verification gaps across schematic, BOM, silkscreen, SI/PI, manufacturing polish, 3D enclosure fit and external EM tool interop:

- **Net-label typo detection (`net-typo` in `src/circuit.rs`):** flags named single-pin nets within Damerau-Levenshtein distance 1 (or case/separator/confusable `0`/`O`, `1`/`I`/`L` match) of a multi-pin net, while ignoring numbered bus siblings that differ only in digits (`GPIO1` vs `GPIO2`).
- **BOM value and package cross-check (`src/parts.rs`):** compares schematic `Value` (resistance, capacitance, inductance and rated voltage) and imperial SMD package (`0201`..`2512`) against cached `parts/<LCSC>.jlc.json` attributes (`<REF> value`, `<REF> package`).
- **Silkscreen mirror polarity (`silk-mirror` in `src/check.rs`):** flags visible `B.SilkS` text missing `(justify mirror)` and visible `F.SilkS` text carrying `(justify mirror)`.
- **CI `ngspice` support (`ci/Dockerfile`, `src/doctor.rs`):** adds `ngspice` to image `10` in `ci/Dockerfile`; `pcb doctor` reports `ngspice` when on PATH and warns `ngspice-missing` when absent.
- **Signal and power integrity (`pcb sipi`, `src/si_pi.rs`, `schemas/sipi.json`):** computes worst-case DC path resistance (70 °C copper resistivity with stackup copper thickness, 18 µm via barrels and pour sheet resistance), voltage drop (`drop_mv`, `drop_pct`) and Joule loss (`power_mw`) on nets with `current_a`, checks routed single-ended and edge-coupled differential impedance (`z0_ohm`, `zdiff_ohm`, `z_tol_pct`, `pair_with`) against the board or fab stackup, and measures same-layer parallel crosstalk runs closer than `min(3 * h, 0.75)` mm. Violations of opt-in limits (`max_drop_mv`, `max_drop_pct`, `z0_ohm`, `zdiff_ohm`, `[quality] max_parallel_mm`) also surface as `ir-drop`, `impedance` and `crosstalk` findings in `pcb check`.
- **KiCad 10 teardrops (`pcb tidy --teardrops`, `src/tidy.rs`):** attaches KiCad 10 `(teardrops ...)` parameters idempotently to copper pads and vias connected to tracks at or below `--teardrop-max-width` (default 0.25 mm), gated through KiCad DRC.
- **3D mechanical checks and STEP export (`pcb mechanical`, `src/mechanical.rs`, `schemas/mechanical.json`):** resolves part heights from `[parts.<LCSC>] height_mm`, cached JLCPCB height attributes or standard SMD chip defaults, checks `[mechanical] max_height_mm` / `bottom_max_height_mm`, regional `[[height_keepout]]` boxes and `edge_access_refs` (distance to board edge and taller neighbours), reports 3D `(model ...)` coverage, and wraps `kicad-cli pcb export step` (`--export-step`). Opt-in limits also surface as `mechanical` findings in `pcb check`.
- **HyperLynx `.hyp` export (`pcb export-hyp`, `src/hyp.rs`, `schemas/export-hyp.json`):** writes BoardSim ASCII `VERSION=2.11` (`UNITS=ENGLISH LENGTH`) files with `{BOARD}`, `{STACKUP}`, `{DEVICES}`, `{PADSTACK}`, and `{NET}` pins, segments, arcs, vias and filled copper pours.
