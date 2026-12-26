# pcb changelog

The minor version is the milestone (see "Milestones" in `DESIGN.md`): 0.4.0 is M4. A patch is a fix within a milestone. Review reports are in `docs/reviews/`.

## 0.20.0 (26 Dec 2026)

Added automated schematic, BOM, silkscreen, SI/PI, teardrop, mechanical and HyperLynx export capabilities across three tiers: net-label typo detection (`net-typo`), BOM value/package vs. JLCPCB attribute cross-checks (`pcb parts`), silkscreen mirror polarity (`silk-mirror`), `ngspice` in `ci/Dockerfile` (image 10) and `pcb doctor`, DC IR-drop, routed impedance and same-layer crosstalk (`pcb sipi` and `pcb check`), KiCad 10 teardrops (`pcb tidy --teardrops`), 3D Z-height/enclosure checks and STEP export (`pcb mechanical`), HyperLynx `.hyp` ASCII export (`pcb export-hyp`), and JLCPCB BOM grouping by `(LCSC, footprint)` in `pcb release`. A new MINOR because `net-typo`, `silk-mirror` and `pcb parts` BOM value/package checks can fail a board that passed `0.19.0`, `pcb release` changes BOM grouping, and three new commands and schemas are added (`schemas/sipi.json`, `schemas/mechanical.json`, `schemas/export-hyp.json`). A project on `"0.19"` moves its `[project] pcb` pin to `"0.20"` and runs `pcb check` and `pcb parts` again.

- **Tier 1 (`src/circuit.rs`, `src/parts.rs`, `src/check.rs`, `ci/Dockerfile`, `src/doctor.rs`):** added `net-typo` in `circuit` (single-pin named nets within Damerau-Levenshtein distance 1 or confusable match of a multi-pin net, skipping numbered bus siblings); added BOM passive value (`R`/`C`/`L`, voltage rating) and imperial chip package (`0201`..`2512`) cross-checks against cached `parts/<LCSC>.jlc.json` in `pcb parts`; added `silk-mirror` in `pcb check` (un-mirrored `B.SilkS` and mirrored `F.SilkS` text); added `ngspice` to `ci/Dockerfile` (image 10) and optional `ngspice` check (`ngspice-missing` warning) in `pcb doctor`.
- **Tier 2 (`src/si_pi.rs`, `src/tidy.rs`, `src/project.rs`, `src/quality.rs`, `schemas/sipi.json`, `schemas/tidy.json`):** added `pcb sipi` and opt-in `pcb check` findings (`ir-drop`, `impedance`, `crosstalk`) using 70 °C copper path resistance with via barrels and pours, stackup-based single-ended/diff-pair routed impedance (`[nets.<NET>] z0_ohm`, `zdiff_ohm`, `z_tol_pct`, `pair_with`), and same-layer parallel runs under `min(3h, 0.75)` mm (`[quality] max_parallel_mm`); added DRC-gated KiCad 10 teardrop insertion (`pcb tidy --teardrops --teardrop-max-width MM`).
- **Tier 3 (`src/mechanical.rs`, `src/hyp.rs`, `schemas/mechanical.json`, `schemas/export-hyp.json`):** added `pcb mechanical` and opt-in `mechanical` findings in `pcb check` for `[mechanical]` height ceilings, `[[height_keepout]]` zones, `edge_access_refs` (edge distance and taller neighbours), 3D model counts, and `kicad-cli pcb export step` (`--export-step`); added `pcb export-hyp BOARD -o OUT.hyp` emitting HyperLynx BoardSim ASCII `VERSION=2.11`.
- **BOM grouping (`src/release.rs`):** grouped JLCPCB BOM rows by `(LCSC, footprint)` instead of comment (`72a9165`).
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.20"`, and their `layout` gates were passed again with it.
- **Tests:** 179 Rust unit tests total and `tests/cases/v020_cases.py` (new step `v020_cases` in `tests/cases/steps.toml`) covering all three tiers end-to-end with contract schema verification.

## 0.19.0 (19 Dec 2026)

Ported six domain-expert capabilities from `BackplaneWorks/Backplane` and `BackplaneWorks/kistack` (MIT) into `pcb`: pin-centred placement audit and group placement search (`pcb place-audit`), cross-section corridor probing (`pcb corridor`) with oval drill clearance and `--min-width` pad neck-down in `pcb shove`, published JLCPCB stackups with closed-form impedance and managed `.kicad_dru` sync (`pcb fab`), declarative JSON schematic checking and KiCad 10 generation (`pcb sch`), a SPICE simulation harness on `ngspice` and `kicad-cli` (`pcb sim`), and a Gate 1 / Gate 2 datasheet-audit evidence packet with mandatory page-citation checks (`pcb review-packet`). A new MINOR: six new commands and JSON schemas (`schemas/place-audit.json`, `schemas/corridor.json`, `schemas/fab.json`, `schemas/sch.json`, `schemas/sim.json`, `schemas/review-packet.json`), one optional field (`pad_escape_impossible`) in `schemas/shove.json`, one new error code (`ngspice`) and four new warnings (`place-orientation`, `gnd-via-blocked`, `fanout-blocked`, `dru-conflict`) in `docs/codes.md`. Nothing in `pcb check` or `pcb release` changes; a project on `"0.18"` moves its `[project] pcb` pin to `"0.19"`.

- **`pcb place-audit BOARD`** (`src/place_audit.rs`, `schemas/place-audit.json`): audits IC placement from pins outward (pin side classification, reversed decoupling capacitor orientation `place-orientation`, legal ground via site search `gnd-via-blocked`, two-pad crystal symmetry, blocked 0°/±45° escape fronts `fanout-blocked`, RF chain and off-path shunt stub checks), runs a dual-order F.Cu MST + 2-layer edge-escape pre-routing witness (`--route-check`), and searches weighted joint group placements (`--group REF:W,...`) emitting `[[place]]` TOML entries.
- **`pcb corridor BOARD` and `pcb shove` upgrades** (`src/corridor.rs`, `src/shove.rs`, `schemas/corridor.json`, `schemas/shove.json`): `Scene` now models oval and slotted drills as capsule segments (`Shape::Seg`) with dense hole samples; `pcb corridor` sweeps a straight cross-section cut between `--from` and `--to` to report blocking flanks, `available_mm`, `required_mm`, `deficit_mm` and `fits`; `pcb shove --min-width MM` falls back to a narrower trace to escape fine-pitch pads and flags un-escapable pads with `pad_escape_impossible`.
- **`pcb fab`** (`src/stackup.rs`, `src/fab.rs`, `fab/jlcpcb-{2,4,6}layer-1.6mm.toml`, `schemas/fab.json`): adds `[extra_limits]`, `[recommended_limits]` and published JLCPCB `[[stackups]]` to the fab profiles (keeping `[limits]` unchanged); computes Hammerstad-Jensen microstrip, IPC-2141 stripline and edge-coupled differential-pair widths; writes KiCad 10 `(stackup ...)` blocks through the DRC gate (`--write-stackup`); merges managed `# BEGIN pcb fab profile` rules into `<board>.kicad_dru` (`--write-dru`) while preserving user rules and flagging conflicts (`dru-conflict`).
- **`pcb sch pins|check|build`** (`src/sch.rs`, `schemas/sch.json`): inspects `.kicad_sym` pin tables (`pins`), validates declarative 50-mil block JSON schematics offline with DSU netlist comparison (`--expect`), ERC pin-type, `needs-pwr-flag`, overlap and wire-crossing checks (`check`), and builds A4/A3/A2 KiCad 10 `.kicad_sch` files verified by `kicad-cli sch erc` (`build`).
- **`pcb sim run|loopgain|sweep|measure`** (`src/sim.rs`, `schemas/sim.json`): drives stock `ngspice` and `kicad-cli` SPICE export with a 20M-point `.tran` guard, four-step convergence retry ladder (`baseline`, `gear`, `relaxed-tol`, `gear+relaxed`), uneven-timestep waveform measures, peak-preserving min-max compaction (`--waves N`), Tian's (2001) three-pass loop-gain injection (`loopgain --break X,Y`), component sweeps (`sweep --param REF --values ...`), and standalone `.dat` analysis (`measure`).
- **`pcb review-packet`** (`src/review_packet.rs`, `schemas/review-packet.json`): extracts review-worthy parts (ICs, connectors, crystals, regulators and 6+ pad footprints, or `--all`) with pin tables, pad numbers, minimum pitch, mismatches and cached JLCPCB metadata; `--record FILE.json` validates agent-judged findings by refusing any finding without a datasheet `page` citation and exports Markdown with `-o`.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.19"`, and their `layout` gates were passed again with it.
- **Tests:** unit tests across all six new modules (`172` Rust unit tests total) and `24` integration assertions in `tests/cases/v019_cases.py` (new step `v019_cases` in `tests/cases/steps.toml`), covering contract schemas, real KiCad 10 `sch erc`, DRC-gated `--write-stackup`, managed `--write-dru` conflict detection, oval slot corridors, `--min-width` neck-down, mock `PCB_NGSPICE` retry ladder, Tian loop-gain, parameter sweep, and `review-packet` citation enforcement.

## 0.18.0 (5 Dec 2026)

Refuse 6-layer boards under JLCPCB Economic assembly (`fab/jlcpcb-6layer-1.6mm.toml`, `src/fab.rs`, `src/check.rs`), from am3356-sbc 0.2.0 (`aa368a7`), which combined `layers = 6` with `[assembly] service = "economic"` while JLCPCB Standard PCB and Economic PCBA only go up to 4 layers (6-layer boards require Advanced PCB/PCBA). A new MINOR because a 6-layer Economic board that previously passed `pcb check` with a `spec-unchecked` warning now fails `spec`. No schemas or `pcb release` outputs change; a project on `"0.17"` moves its `[project] pcb` pin to `"0.18"`.

- **6-layer Economic assembly refusal (`fab/jlcpcb-6layer-1.6mm.toml`, `src/fab.rs`, `src/check.rs`):** removed `economic_rules_read = false`, added `[[economic_refuses]]` for `layers = 6` (checked on JLCPCB order page, 5 Dec 2026), and added `Fab::economic_layer_refusal` so layer-only refusals fire in `pcb check` even when `[finish]` is omitted.
- **Guidelines and docs (`GUIDELINES.md`, `README.md`, `docs/codes.md`):** documented that JLCPCB Standard PCB and Economic PCBA only go up to 4 layers and 6-layer boards require Advanced PCB/PCBA.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.18"`, and their `layout` gates were passed again with it.
- **Tests:** unit test `six_layer_refuses_economic_assembly` in `src/fab.rs` and integration case `0.18.0 spec_6layer_economic` in `tests/cases/release_cases.py` (refused with and without `[finish]`, no `spec-unchecked` warning, accepted with `service = "standard"`).

## 0.17.0 (5 Dec 2026)

Octilinear (0° / 45° / 90°) track straightening (`pcb tidy`, `src/tidy.rs`, `schemas/tidy.json`) and board `min_hole_clearance` enforcement for pad drill holes, from am3356-sbc 0.2.0 (`9fc7192`), which had 522 unlocked off-45° segments (1,188 mm) left by Freerouting's any-angle pull-tight pass and line-of-sight repair. A new MINOR: one new command and JSON schema (`schemas/tidy.json`, `pcb/tidy/1`). Nothing in `pcb check` or `pcb release` changes; a project on `"0.16"` moves its `[project] pcb` pin to `"0.17"`.

- **`pcb tidy BOARD`** (new command): walks unlocked non-critical degree-2 track chains (skipping mid-segment T-junctions, crossing X-junctions, arcs, locked copper without `--unlock`, critical nets from `--project`, unnetted tracks, unjoined dangling stubs and floating loops) and straightens non-octilinear segments (`>= --min-length`, outside `--angle-tol` of 0° / 45° / 90°) plus grid staircases (`>= 4` segments, strictly monotonic or within 5 % and 0.35 mm of minimal octilinear length, preserving length-matching serpentines) into clean octilinear runs. Tries exact 2-segment and symmetric 3-segment 45° doglegs, falls back to local single-layer 0.05 mm octilinear A* detours with bend minimization (unless `--no-reroute`), then per-segment dogleg and A* fallbacks, across up to 6 fixed-point passes so parallel diagonal bundles peel cleanly into parallel 45° buses. Every candidate is verified with exact floating-point `Scene::track_hits`, outline/bbox containment, foldback/self-overlap checks, same-net self-clearance and `Scene::islands`, emitted as byte-preserving `pcb edit` operations (`--ops-out`, `--dry-run`), verified by `edit::apply`, and written through the KiCad DRC gate.
- **NPTH/PTH `min_hole_clearance` enforcement (`src/shove.rs`, `src/pathfinder.rs`, `src/tidy.rs`):** `Scene` reads `min_hole_clearance` from the companion `.kicad_pro` and enforces it against `pad_holes` and other-net via drills across `Scene::track_hits`, `Scene::via_hits`, `PathGrid`, `PfGrid` and `pcb tidy` A* grids, preventing `hole_clearance` DRC regressions when `min_hole_clearance` exceeds `min_clearance`.
- **Real-board verification (am3356-sbc 0.2.0):** on `9fc7192` (`--layers F.Cu,In2.Cu,B.Cu`), `pcb tidy` reduced unlocked off-45° copper from 522 segments (1,188.12 mm) to 238 segments (364.70 mm, a 69 % length reduction across 223 chains and 988 edit ops in 3 passes) with DRC 53 -> 53 (`0` errors, `0` unconnected, `0` regressions) while leaving all `DDR_*` and `RF_*` nets byte-identical (`2,690` segments, `137` vias) and `In1.Cu`/`In3.Cu`/`In4.Cu` untouched.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.17"`, and their `layout` gates were passed again with it.
- **Tests:** unit tests in `src/tidy.rs` and integration cases in `tests/cases/v017_cases.py` (new step `v017_cases` in `tests/cases/steps.toml`), covering parallel bundle peeling, determinism, `--ops-out` replay through `pcb edit`, octilinear A* detour and `--no-reroute`, NPTH `min_hole_clearance` through KiCad DRC, staircase collapse, locked/critical/T-junction/dangling protection, and CLI numeric/selector refusals.

## 0.16.1 (4 Dec 2026)

Deterministic PathFinder negotiated-congestion rip-up-and-reroute (`src/pathfinder.rs`) and courtyard-conditional `.kicad_dru` `hole_to_hole` evaluation in `pcb shove`, from am3356-sbc 0.2.0 (`cac6703`), where 17 open spans remained after Pass 1 and Pass 2 push-and-shove. A patch: no CLI flags, JSON schemas, `pcb check` rules or `pcb release` outputs change.

- **`pcb shove` Pass 3 (PathFinder negotiated congestion):** when Pass 1 (clean A*) and Pass 2 (local geometric push-and-shove, bounded to 6 nets and depth 6) leave blocked nets without `--waypoints`, Pass 3 runs deterministic McMurchie-Ebeling negotiated congestion on a fixed 0.05 mm grid snapped to 0.05 mm multiples (keeping 0.80 mm BGA channels aligned). Immutable copper (pads, holes, arcs, keep-outs, board edge, locked copper without `--unlock`, `in_pad` escape vias, and `class = "critical"` nets) is reference-counted as hard obstacles; unlocked non-critical neighbors are pulled in lazily and incrementally up to `--max-shoved-nets`, while wide multi-pad power trunks are promoted to hard obstacles instead of ripped. Long cross-board spans (> 20 mm) use a cached 4x (0.20 mm) coarse-to-fine corridor search with a monotonic distance-to-goal field (`corridor_h`) to route cleanly around concave BGA and DDR regions. Every converged iteration is verified with exact floating-point clearance checks (`Scene::track_hits` and `Scene::via_hits`), pruned of dangling stubs, subsumed overlaps, overshoot tails and 1-layer dangling vias before `pcb edit` emission and KiCad DRC gating.
- **Courtyard `.kicad_dru` `hole_to_hole` waivers and exact copper contact:** `pcb shove` and `pcb bottleneck` parse unconditional `hole_to_hole` rules and conditional `intersectsCourtyard('REF')` waivers (`||` and `&&`, exact circle-vs-courtyard intersection) from companion `.kicad_dru` files, applying tighter BGA waivers inside the named courtyard while enforcing the board-wide minimum elsewhere. `Scene::islands` uses exact copper-contact tolerance (`1e-4` mm) uniformly across tracks, pads, vias and arcs so 5 µm air gaps are never treated as connected.
- **Real-board verification (am3356-sbc 0.2.0):** starting from `cac6703` (23 unconnected spans, 6 DRC errors, 69 warnings) on the three signal layers (`F.Cu`, `In2.Cu`, `B.Cu`) with `In1.Cu`/`In3.Cu` GND planes and `In4.Cu` power planes untouched, `pcb shove` closed all 23 open spans to 0 unconnected items and 0 KiCad DRC errors (53 warnings, `track_dangling` reduced from 25 to 9) while keeping all 56 `DDR_*` and `RF_*` nets geometrically identical (`0` diffs).
- **Tests:** added unit tests in `src/pathfinder.rs` (deterministic walled crossing negotiation, critical-wall preservation, empty-layer-anchor safety) and `src/shove.rs` (courtyard `.kicad_dru` parser and waiver semantics), plus integration cases in `tests/cases/v016_cases.py` covering Pass 3 PathFinder negotiation and determinism, courtyard `.kicad_dru` waivers through KiCad DRC, 3 µm air-gap island detection and empty-layer-anchor rejection.

## 0.16.0 (3 Dec 2026)

Cut-capacity diagnosis (`pcb bottleneck`) and transactional push-and-shove routing (`pcb shove`), from am3356-sbc 0.2.0 (`cac6703`), where 23 nets remained open after Freerouting and fixed-obstacle grid routing. A new MINOR: two new commands and JSON schemas (`schemas/bottleneck.json`, `schemas/shove.json`) and one new warning code (`shove-blocked`). Nothing in `pcb check` or `pcb release` changes; a project on `"0.15"` moves its `[project] pcb` pin to `"0.16"`.

- **`pcb bottleneck BOARD`** (new command, read-only): decomposes each open net (or `--net NETS`) into connected copper islands, searches between the closest unconnected pair across `--layers` with weighted penalties on unlocked movable copper and hard penalties on fixed copper, and casts perpendicular rays up to 4 mm across each unlocked track blocker to compute `corridor_mm`, `used_mm`, `spare_mm` and `needed_mm`. Classifies each open net as `clear`, `shoveable`, `rip_or_layer`, `blocked_locked` or `saturated`, and reports a padded `region` for `pcb render --region` plus `suggested_waypoints`.
- **`pcb shove BOARD`** (new command): routes open nets (`--net`, `--all`, optional `--waypoints`), drags an existing track or via (`--drag-track`, `--drag-via` with `--to`), or spreads tracks on a layer to open a clear copper slot (`--open-gap` with `--layer` and `--gap`). Displaces colliding unlocked non-critical tracks in a domino cascade (local 45° bows, mitered corner shifts, or chamfered shifts bounded by `--max-shove-mm` and `--max-shoved-nets`), shifts unlocked non-in-pad vias radially with attached track reconnection, and falls back to a local walkaround or layer hop on perpendicular crossings. Honours stricter `hole_to_hole` minimums parsed from a companion `.kicad_dru`. Refuses `class = "critical"` nets (`critical-net`) and locked copper without `--unlock` (`edit-locked`). Emits byte-preserving `pcb edit` operations (replayable via `--ops-out`), validates every change with `edit::apply`, and writes through the KiCad DRC gate (unless `--dry-run` or `--ops-out`). On a scratch copy of am3356-sbc `cac6703`, `pcb bottleneck` diagnoses all 23 open nets (`7 clear`, `1 shoveable`, `1 rip_or_layer`, `1 blocked_locked`, `13 saturated`) and `pcb shove --all` closes 4 nets (`SYSBOOT8`, `SD_CD`, `V1V8_VRTC`, `V1V8`) with DRC 99 -> 91 and zero regressions.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.16"`, and their `layout` gates were passed again with it.
- **Tests:** unit tests in `src/shove.rs` and integration cases in `tests/cases/v016_cases.py` (new step `v016_cases` in `tests/cases/steps.toml`), covering all five bottleneck verdicts (`clear`, `shoveable`, `rip_or_layer`, `blocked_locked`, `saturated`), Pass 2 automatic route-with-shove without `--waypoints`, single-track and 3-track domino cascades, via shoves, perpendicular crossing layer hops, interactive track/via drags (UUID and coordinate selectors), gap opening, multi-line `.kicad_dru` `hole_to_hole` enforcement, mid-segment T-junction preservation, reversed `--waypoints`, byte-identity of untouched copper, locked and critical-net refusals, numeric flag refusals, `--ops-out` replay through `pcb edit`, and schema validation.

## 0.15.0 (29 Nov 2026)

Review 32's findings on 0.14.0 (`docs/reviews/32_0.14.0.md`): 3 minor, closed there. A new MINOR because the `return-path` via rule below can make a board that passed 0.14.0's `pcb check` fail, which `AGENTS.md` keeps for a MINOR. A project on `"0.14"` moves its `[project] pcb` pin to `"0.15"` and runs `pcb check` again.

These can fail a board that passed 0.14.0's `pcb check`, both in the `return-path` via rule:

- **A via of the plane's own net in a gap of that plane** (review 32, 1): a via excuses the track round it on a reference layer only when some fill of another net lies within `antipad_mm` of its centre, so it has a clearance hole cut there. 0.14.0 excused any via with no fill of its own net at its centre, so a GND via standing in a slot of the GND plane hid the slot: review 30, 9's 0.13.1 board read 0 mm bare, and reads 0.8 mm and a `return-path` finding now. The same rule means that on a reference layer with no fill at all no via excuses anything; that track was bare already.
- **Blind and buried vias** (review 32, 3): a via excuses track only on the layers its span reaches. 0.14.0 excused track round a blind F.Cu to In1.Cu via on every reference layer, In2.Cu too, where it has no hole.

- **`antipad_mm` now has to cover the largest antipad** (review 33, 1, found after release): the other net's fill is looked for within `antipad_mm` of the via's centre, so a via whose clearance hole is wider than `antipad_mm` counts as having none and the whole hole reads bare. 0.14.0 excused the part within `antipad_mm`. A board whose antipads are just over `antipad_mm` can pass 0.14.0 and fail 0.15.0; set `antipad_mm` to at least the largest hole radius (`DESIGN.md`, `[[return_path]]`). Both am3356-sbc boards keep about 0.1 mm of margin at the default 0.45 mm.

Nothing else in 0.15.0 changes what `pcb check` finds: the `pcb tune` change is a case only. No file `pcb release` writes changes. On both am3356-sbc boards the 137 `return_path` rows and the `pcb length` results are the same as 0.14.0's.

- **`return-path`:** the via rule above; `DESIGN.md` (`[[return_path]]`) lists its three conditions.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.15"`, and their `layout` gates were passed again with it.
- **Tests:** `tests/cases/v013_cases.py` has review 32's cases (`# source: review 32, N`): review 30, 9's 0.13.1 board again (0.8 mm bare and a finding), a blind and a through X via in a slot under B.Cu track, and a `pcb tune` pair whose partner has no track (`N has no length, so no coupled gain was tried`, the 0.14.0 message that had no case).

## 0.14.0 (28 Nov 2026)

0.13.1 released as a MINOR, with review 31's findings on it (`docs/reviews/31_0.13.1.md`): 2 should-fix and 4 minor, closed there. A new MINOR because two of 0.13.1's fixes can make a board that passed 0.13.0's `pcb check` fail, which `AGENTS.md` keeps for a MINOR (review 31, 1). A project on `"0.13"` moves its `[project] pcb` pin to `"0.14"` and runs `pcb check` again. 0.13.0 and 0.13.1 were never tagged, pushed or merged; their `TAGS.tsv` lines stay.

These can fail a board that passed 0.13.0's `pcb check`:

- **Arc length** (0.13.1): an arc counts its radius times its angle, where 0.13.0 summed 16 chords. A `[[length]]` member with arcs measures longer, 0.010 mm more on a 2 mm half circle, so it can leave its window (or come into it).
- **The `return-path` via rule** (0.13.1, changed again here): a via joined to a fill of its own net on the reference layer no longer excuses the track round it. 0.13.0 excused every via, so track over a slot with a ground via in it can now be bare.

Nothing else in 0.13.1 or 0.14.0 can: `stackup-missing` in `pcb check` is a warning, the default references (with `layers` left out) are a subset of 0.13.0's, and `pcb tune` does not run in `pcb check`, the gates or `pcb release`. No file `pcb release` writes changes.

- **`return-path`:** a via counts as joined on a layer only where a fill of its own net holds its centre. 0.13.1 dropped the excuse for every via whose net had a fill anywhere on the layer, so on a split plane a via passing through another net's fill, with its antipad there, excused nothing: review 30's slot board plus a small X fill far off in a corner went from 0 to 0.8 mm bare. On both am3356-sbc boards every `return_path` row is still 0 mm bare with no split.
- **`pcb tune` pairs:** when a coupled gain would land both lines but none fits, the member's entry says so, with the gain (`a coupled gain of 1.08 to 1.12 mm lands both it and N; none fits`); 0.13.1 left it empty and the human line read `nothing found that fits`. A partner with no length says that no coupled gain was tried.
- **`pcb tune --ops-out`** with members left outside answers `rejected` (exit 1) and still writes the operations it found; DESIGN.md and `docs/codes.md` (`tune-incomplete`) now say so, and the human line says the operations are partial.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.14"`, and their `layout` gates were passed again with it.
- **Tests:** `tests/cases/v013_cases.py` has review 31's cases (`# source: review 31, N`). Review 30, 9's case gives its ground via the fill it is joined by, since the board it had would now read the via as unjoined.

## 0.13.1 (28 Nov 2026)

Review 30's findings on 0.13.0 (`docs/reviews/30_0.13.0.md`): 4 should-fix and 12 minor, closed there. A patch: no board that passed `pcb check` fails it now, and no file `pcb release` writes changes. `pcb tune`'s exit code does change for a run that leaves members outside, below.

Correction (28 Nov 2026, review 31, 1): "no board that passed `pcb check` fails it now" is wrong. Arc length and the `return-path` via rule below can each fail a board that passed 0.13.0, so these changes are released as 0.14.0.

- **`pcb tune` pairs:** the coupled gain is held to what lands both lines in the window, and the change is kept only when both are in; the partner is measured after it and has an entry of its own. 0.13.0 aimed the gain from the short line alone and pushed a partner near the window's top 1.34 mm over it, reporting `done`.
- **`pcb tune` locks:** a pair partner's locked track is changed only with `--unlock`; 0.13.0 deleted it.
- **`pcb tune` reroute** keeps `tune.clearance_mm` (it kept the board's clearance), and each run and new via is checked off the grid. Each member's entry gives the clearance its group was tuned with (`data.members[].clearance_mm`, new and required in `schemas/tune.json`). On am3356-sbc fe7216b all 21 nets still come in, in 466 operations where 0.13.0 made 465, with DRC 472 before and after.
- **`pcb tune` outcome:** a member left outside its window makes the outcome `rejected` (exit 1) and the result goes to `<board>.rejected.kicad_pcb`, so the board is untouched; 0.13.0 answered `done`.
- **`pcb tune` aim:** a window open on one side (`min_mm` or `max_mm` alone) is aimed `margin_mm` inside its narrowed edge; 0.13.0 aimed at the edge and landed on 31.08 against a bottom of 31.08, then called the member outside.
- **`pcb check`** warns `stackup-missing` when the project has a `[[length]]` group and the board no stackup, and a `length` finding through a via says its barrels are guessed. A warning, as in `pcb length`: an error would fail boards that passed.
- **`pcb length`:** an arc counts its radius times its angle (16 chords read a 2 mm half circle 0.010 mm short). The message for a part with no pad on the net names the part once.
- **`return-path`:** a via of the plane's own net no longer excuses the track round it, and with `layers` left out a signal layer's references are the neighbours that hold a fill.
- **Docs:** "1.1 to 2.0 mm outside TI's window" is corrected to "from their reference": the 21 nets were 0.49 to 1.34 mm beyond the window's edge. `DESIGN.md` says `max_stub_mm` counts a reversible connector's other orientation. `tests/oracles/verify_length.py` and `tests/README.md` say the length oracle shares its method with pcb.
- **Tests:** `tests/cases/v013_cases.py` section 6, one case per finding fixed, each failing on 0.13.0.

Not done: a T-joint off the centre line is still not joined, and a split is still any two plane nets under one net on one layer. Review 30's closures give the reasons.

## 0.13.0 (28 Nov 2026)

Routed length with via barrels, the plane under a track, and length tuning, from am3356-sbc 0.2.0: its DDR3 nets were matched on planar track length, and with the barrels of their vias counted 21 were 1.1 to 2.0 mm from their reference, against TI's ±0.635 mm (0.49 to 1.34 mm beyond the window's edge). A new MINOR: `pcb check` has two new findings, `schemas/quality.json` requires `return_path`, and `schemas/check.json` takes the two new check names. A project moves its `[project] pcb` pin to `"0.13"`. `DESIGN.md`, "Length with via barrels, return paths and `pcb tune`".

- **`[[length]]`** (new section) names nets measured from one part to another, or paths through series parts (`"J1.A6 USB0_DP_C D1 USB0_DP U1"`), a reference, and `max_delta_mm`, `min_mm`, `max_mm` or `max_stub_mm`. **`pcb length`** (new command) gives each member's length pad to pad along its shortest copper path: planar track plus the barrel of each via between the layers it uses, from the board's stackup (warning `stackup-missing` without one), and the copper off that path. Track ends within 5 µm are joined. On am3356-sbc's Stage B board it fails the 21 nets the project's own script failed and no others, and passes every group of the fixed board.
- **`pcb check`:** `length` finds a member outside its window; `return-path` finds a `[[return_path]]` net's track over no plane copper on a reference layer (via clearance holes left out), or over a split. `pcb quality` lists the return paths (`data.return_path`).
- **`pcb tune`** (new command) brings members into their window: it lowers an over-long member's serpentines inside themselves, straightens a run or removes a layer excursion with its two vias, reroutes one stretch on a 0.025 mm grid, or adds 45° serpentines to a short member (coupled bumps for a pair). Every change keeps the clearance to other nets and is measured; the result goes through `pcb edit`'s checks and the gate. `--ops-out` writes the operations instead. On am3356-sbc's Stage B board it brings all 21 nets into the window with no DRC regression and changes no other net.
- **`pcb edit`:** `add_track` and `add_via` take `locked`.
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev` pin `"0.13"`, and their `layout` gates were passed again with it.
- **Tests:** `tests/cases/v013_cases.py` (new step) on four-layer boards built by `tests/lib/length_board.py` and on the two am3356-sbc boards (`tests/boards/am3356-sbc/`); `tests/oracles/verify_length.py`, a pcbnew reading of the same lengths, and its mutations (`tests/mutations/length_mutations.py`). The xtask cache keys on `tests/boards`.

Not done: `pcb tune` does not tune a path through parts or a group with no window, and leaves arcs alone. The decoupling loop and the current checks still count a via as 1.6 mm. No independent review of this version yet.

## 0.12.1 (18 Nov 2026)

Three limits 0.12.0 listed, closed after reading how Backplane (github.com/BackplaneWorks/Backplane and its KiStack skills, read 18 Nov 2026) handles the same things. A patch: no passing board fails, and no file `pcb release` writes changes. `DESIGN.md`, "What reading Backplane found (0.12.1)", has the comparison, what was tried and not kept, and what was left.

- **`pcb place --suggest` places decoupling capacitors first, at supply pads.** A capacitor between an IC's supply net and ground now goes to a supply pad of that IC, or to the output pin of a regulator feeding the net, before any other part, one capacitor to each such pad before any gets a second. Its entry says `decouples U1.5`. A supply net with a zone is followed for these capacitors. Before, a pull-up or a test pad placed first took the supply pin, and a capacitor on a poured supply net got no place. Measured on the suggested places, on copies of the examples with their small parts off the board: on `examples/rp2040-dev` 0.12.0 placed 5 of 17 capacitor pads and 0.12.1 places all 17, the farthest 2.0 mm from an IC pad of its net; on `examples/usb-buck` the farthest of the five decoupling capacitors went from 11.7 mm to 2.9 mm. The other parts are placed by the same rule as before, but after the capacitors, so many land elsewhere (13 on rp2040-dev, 10 on usb-buck). A suggestion is still a start: on the usb-buck copy `pcb place` rejects both versions' suggestions for hole clearance until a part is moved.
- **`pcb place --suggest` reads the netlist**, so with a schematic it writes a scratch netlist under `--work` (it still writes no board). A netlist it cannot read is the warning `decoupling-unread`, and the parts are placed as in 0.12.0.
- **`pcb route` warns `width-over-pad`** when a net it leaves open was laid wider than a pad of that net, naming the pad and its width as a likely reason. Before, `still-open` was all it said.
- **`pcb check --fab` warns `fab-stale`** when the fab file's figures were read from the fab over 120 days ago.
- Review 29 (`docs/reviews/29_0.12.1.md`): 2 blockers, 4 should-fix and 8 minor findings, closed there.

## 0.12.0 (16 Nov 2026)

What laying out two example boards found. A new MINOR: a part's courtyard now holds its body, so a board whose footprints are replaced can fail `courtyards_overlap` or an `[[edge]] from = "body"` rule; `circuit` and `decap-loop` now judge a regulator by its `VIN` and `VSENSE` pins. A project moves its `[project] pcb` pin to `"0.12"` and runs `pcb check` again. `DESIGN.md`, "What two example boards found".

- **Courtyards hold the body.** JLCPCB gives each part's body as a filled outline, which `pcb` did not read: every courtyard was the pads' box. The outline is now drawn on F.Fab and the courtyard goes round it. A USB-C receptacle's courtyard reaches its mouth, 1.7 mm past its pads, and a screw terminal's is 10.2 mm by 7.8 mm where it was 7.4 mm by 2.4 mm.
- **`[nets.<NET>] carries`** (new key) names the parts or pads a net's current flows between. `width-current` and `via-current` then judge only the copper between them, so a sense resistor or an LED on a power rail is not held to `current_a`. On `examples/usb-buck` it clears five `via-current` and four `width-current` findings. Named pads `pcb` finds no copper between are judged on the whole net.
- **`pcb sync --refit`** (new option) replaces, where it stands, each part whose courtyard is not the one its footprint gives now; without it `pcb sync` warns `courtyard-old`. A board made before 0.12.0 needs it to gain the new courtyards.
- **`pcb edit --project DIR`** (new option) accepts a via or track left hanging on a net that has a `[[zone]]`, for ground vias laid before the pour.
- **`circuit`:** `feedback` reads a pin named `VSENSE`; a pin named `VIN`, `PVIN` or `AVIN` is a supply pin, for `decoupling` and the decoupling loop, and an amplifier's `VIN+`, `VIN1-`, `VIN_P` or `VIN_SNS` is not.
- **`pcb check`** ends with what its name-reading checks found to judge and every decoupling loop it measured (`data.read`, new and required in `schemas/check.json`).
- **Examples:** `examples/usb-buck` and `examples/rp2040-dev`, with a test step that runs `pcb sync`, `parts`, `check --fab`, `gate status` and `release` on each.
- **Tests:** `tests/cases/v012_cases.py` (new step): the body outline through `pcb sync` to an `[[edge]]` rule, `carries` with a branch behind a via, `pcb edit --project`, a regulator's `VIN` and `VSENSE`, an amplifier's `VIN+`, and `data.read`.

Not done: no command places the vias a supply plane needs at each pad. A via counts as 1.6 mm in every copper length, whatever layers it joins. `pcb search` finds nothing for some plain descriptions and for LCSC codes. `class = "critical"` still means both "the router leaves it" and "wants ground beneath". `pcb place --suggest` does not put capacitors on supply pins before other parts. `[quality] max_segments_per_10mm` does not allow for a net's pad count. README, "Known limits". Review: `docs/reviews/28_0.12.0.md`.

## 0.11.0 (15 Nov 2026)

What 0.10.0 listed as not done. A new MINOR: a board that passed can fail on `quality` (`decap-loop`, now the worst supply pin's) or `silk-owner` (designators are placed by their real width), and `pcb place` refuses a pad in a cut-out, so a project moves its `[project] pcb` pin to `"0.11"` and runs `pcb check` again. `DESIGN.md`, "The body, the worst pin and the silkscreen".

- **`[[edge]] from = "body"`** (new key) measures from the face of the part's courtyard and pads nearest the edge, so a connector flush with the edge is 0 mm from it. Without the key the distance is from the footprint's origin, as before.
- **`decap-loop`** is measured for each of an IC's supply pins on a net and reports the worst; the finding names the pin. A pin that is on the rail but is no supply pin (an enable, a strap) is not measured. It took the nearest pin of all, so an IC with one capacitor beside one of several supply pins passed. On the paddle-keyer fixture the RP2040's loops read 23.9 mm and 38.9 mm where they read under 11.5 mm. The item is unchanged, so waivers still match.
- **`silk-owner`** takes a designator's width from KiCad's stroke font, letter by letter, and the offset of a top- or bottom-justified one from its height and stroke. Its middle is within 0.05 mm of pcbnew's text box at eleven settings of height, width and stroke from 0.6 to 2 mm; with the old width the same bench gives 0.45 mm at 1 mm text.
- **`pcb place --suggest`** keeps a part's pads off the designators and silkscreen drawings in place, and its own silkscreen off the pads in place. Where that would move it over 3 mm farther from its connections it gives the nearer place and marks it (`over_silk`, new in `data.suggested`; warning `over-silk`). `pcb place` rejects a marked entry until the designator is moved. On the paddle-keyer fixture, whose designators are hidden, the 31 suggested parts add no silkscreen item; 0.10.0 added two. With every designator shown at 1 mm, 17 of 31 are marked and the other 14 place with none added.
- **`pcb place`** refuses a part with a pad in a cut-out of the outline (`off-board`).
- **Courtyards:** a footprint's courtyard box is right for a circle and for a rectangle at any turn; it was two corners of a rectangle and one point of a circle (review 27, 4). `[[edge]] from = "body"`, `--suggest` and `pcb place`'s plated-pad check use it.
- **Tests:** `tests/cases/v011_cases.py` (new step): `[[edge]]` from the body, the loop of an IC with two supply pins, a four-layer board in the copper graph, suggestions and silkscreen, a cut-out drawn before the outline, and `pcb symbol` on a real part of two units (NE5532DR). `route_cases.py` gains a staged run with `--width`, `plane-open`, and a kept track cut by stage 2 against `--max-cross-mm`. `ROUTE_ONLY=name,name` runs chosen route cases alone. The stand-in java takes a session per stage.

Not done: `pcb symbol` pins stay `passive`. `from = "body"` takes the body as a box and judges a part whose origin is in a notch or window as outside. `--suggest` weighs connection, room and silkscreen only, and bold designators are not allowed for. Review: `docs/reviews/27_0.11.0.md`.

## 0.10.0 (15 Nov 2026)

JLCPCB's symbols for KiCad, substitutes for a part short on stock, suggested placements, and the findings reviews 21, 24 and 25 left open. A new MINOR: a board that passed can fail on `drc` (copper near an unplated hole), `edge` (an outline that isn't closed), `via-in-pad`, `silk-owner` or `circuit`, so a project moves its `[project] pcb` pin to `"0.10"` and runs `pcb check` again. `DESIGN.md`, "Symbols, substitutes, place suggestions and the open findings".

- **`pcb symbol [CODES] [--live]`** (new) writes `jlc.kicad_sym` beside the schematic: JLCPCB's symbol for each part, its pins numbered as the footprint's pads and named as `pcb sync` checks them (`[parts.<LCSC>] pins` over JLCPCB's names), with the LCSC code and the footprint set. Every pin is `passive`. Symbols already in the file under other names are kept. A schematic built from the paddle-keyer's 26 symbols gives KiCad the fixture's circuit pin for pin, and `pcb sync` accepts it.
- **`pcb parts --live`** looks for parts that could replace one short on stock: the same JLCPCB category and package, stock for the order, Economic assembly. The `stock` finding names three, each with the attributes in which it differs, and `data.alternatives` has five. The cache gains `<LCSC>.alt.json`, and `<LCSC>.jlc.json` gains `componentTypeEn` and `attributes`.
- **`pcb place --suggest`** (new option) writes nothing and prints a `[[place]]` entry for every part without one: the place it has when it is on the board, else the free place nearest the placed pads it connects to. `pcb place` now takes the outline's largest loop for the board's edge; it took whichever loop the file drew first.
- **`pcb check`:**
  - copper within 0.2 mm of an unplated hole is KiCad's finding (`hole_clearance`); only the Gerber read-back judged it (review 21, 14);
  - with an `[[edge]]` rule, an outline with a gap over 0.01 mm is `edge outline`, and no `[[edge]]` is measured against it (review 24, 9);
  - `via-in-pad` reports a via under a paste window under the pad the window lies on, not under the window's empty number; a windowed pad counts only vias under its windows (review 21, 9);
  - `silk-owner` places top- and bottom-justified designators and ones with keep upright off (review 24, 11);
  - `thermal-vias` counts a via whose ring is on the pad (review 25, 10);
  - `circuit`: `enable-floating` reads `ENA`, `STBY`, `STANDBY`, `ON/OFF`, `EN/SYNC` and `SHDN/RT`, and a pull-up marked DNP holds nothing; `led-resistor` follows a string of LEDs to its resistor; `vref_v` matches an LCSC code in any case (review 25, 7, 2 and 9).
- **`pcb route --staged`** reports both stages' counts, DRC totals and warnings together (the attempts and the router's log stay stage 2's) and gives the runs off the first layer in `data.cross_runs_mm`. A piece of an existing track split by new copper no longer counts against `--max-cross-mm` (review 21, 11). `pcb route` judges vias on pasted pads with `pcb check`'s geometry.
- **Tests:** the image (now 9) has clippy, and the run includes it with `-D warnings`; three findings were fixed. New cases: `tests/cases/v010_cases.py`, the `g_v010` group in `release_cases.py`, a `via-current` waiver and KiCad's ERC warnings in `m4_cases.py`.
- **Fab files:** the comments give JLCPCB's present minimum track and gap (0.10 mm on 1 and 2 layers, 0.09 mm on more; read 15 Nov 2026). No limit changes.

Not done: a staged run with `--width`, `plane-open`, a 4-layer stack in the copper graph and an IC with several supply pins still have no board-level case. A symbol of several units is tested on a made-up record only. Review: `docs/reviews/26_0.10.0.md`.

## 0.9.0 (15 Nov 2026)

Three circuit rules that read values, and a check for thermal pads. A new MINOR: a board that passed can fail on `circuit` or `thermal-vias`, so a project moves its `[project] pcb` pin to `"0.9"` and runs `pcb check` again. Source: the comparison with Copper's design review (14 Nov 2026). `DESIGN.md`, "Values in the circuit, and thermal pads".

- **`circuit` rules:**
  - `led-current`: an LED whose series resistor passes more than 20 mA from a rail of known voltage, taking 1.8 V across the LED. Infrared LEDs are not judged.
  - `enable-floating`: an IC's `EN`, `SHDN` or `CE` pin with nothing on its net, or only capacitors and test points. A no-connect mark on the pin doesn't hide it.
  - `feedback`: a regulator's `FB` pin connected to nothing, or with a resistor to ground and none from the output, or a divider that doesn't set the output rail's voltage.
- **Project file:** `[nets.<NET>] voltage_v` gives a rail's voltage where its name gives none or another. `[parts.<LCSC>] vref_v` gives a regulator's feedback reference, and with it `feedback` checks the set point to 5 %. One that names no net or part of the netlist is warned (`stated-unmatched`).
- **`thermal-vias`:** a finding for an IC's or transistor's thermal pad (4 mm² or more, among the part's other pads) with no via in it.
- **`pcb status`** names every problem when the board file is missing. It named only the missing board.
- **`pcb new`:** the release workflow it writes passes on a `TAGS.tsv` with no version yet.
- **Paddle-keyer:** the board ordered as v1.0.0 has no via in the RP2040's thermal pad, so `thermal-vias U1.57` is a finding on it. Both fixtures waive it; the paddle-keyer project needs the waiver, or vias, when it moves to 0.9.

Not judged: an LED fed from a GPIO with no rail in its path, a string of LEDs, a pin named `ADJ`, a divider fed from two nets, a thermal pad under 4 mm² or with no net, and whether a thermal pad's vias reach copper on the other side. Review: `docs/reviews/25_0.9.0.md`.

## 0.8.0 (14 Nov 2026)

Bottom-side assembly, three of review 21's open findings, and routing attempts that differ. A new MINOR: `pcb release` writes a different CPL rotation for a bottom-side part, and a board that passed can fail on `edge`, `silk-owner` or `paste-unassembled`, so a project moves its `[project] pcb` pin to `"0.8"` and runs `pcb check` again.

- **Bottom-side parts** (`DESIGN.md`, "Bottom-side assembly"):
  - `pcb release` writes a bottom part's CPL rotation as seen from the bottom: 180 minus KiCad's angle, plus the part's `rotation_offset_deg`. It wrote KiCad's angle. A `cpl_offset_mm` with a y part is now applied the right way up on the bottom.
  - `pcb parts` matches bottom-side footprints to JLCPCB's. It skipped them, so a bottom part's footprint and offsets went unchecked.
  - `cpl-bottom` and `bottom-cpl-unverified` stay, reworded: JLCPCB publishes no rule for bottom rotations, so the placement preview is still checked for each order.
- **`[[edge]]`** (review 21, 4) measures to the outline itself, towards the named side, not to its bounding box: on an L-shaped or notched board the bounding box gave a wrong distance. A part outside the outline is a finding. `min_web_mm` is the board left between a hole and the nearest edge of any side; it was measured to the named side only.
- **The outline** now includes a rounded rectangle's corners (KiCad 10's `radius`) and bezier curves. Both were read wrongly or not at all, so on such a board the outline's bounding box, and with it the origin of the Gerbers and the CPL, can move.
- **`silk-owner`** (review 21, 15) judges a designator by the middle of its text, not its anchor, which is one end of a left- or right-justified text. A designator that lies over another part's pad and clear of its own part is a finding.
- **`paste-unassembled`** (review 21, 12) counts paste drawn as footprint graphics or text (item `<REF> drawn`) and pads on `*.Paste`.
- Review 24 (`docs/reviews/24_0.8.0.md`) found no blocker; its eight should-fix findings are closed in this version.
- **`pcb route --attempts N`**: each attempt after the first gives Freerouting the nets in another order, until every order has been used. On a board with no copper laid before the run, Freerouting 2.5.0 left the same nets open in every run, so N attempts gained nothing. On paddle-keyer v1.0.0, stripped, the first order leaves three nets open and the second none (`docs/bench/route-0.8.0.md`). Every attempt can now reach the gate, fewest open nets first; before, only two did, so a clean first attempt could lose to two worse ones. `data.attempts[].net_turn` is new, and `schemas/route.json` no longer caps `attempts` at two entries, which `--attempts 3` already broke.
- Escape stubs at fine-pitch pads were tried and not built: they left more nets open (the same benchmark file).

## 0.7.0 (14 Nov 2026)

The copper graph, the part of M5b that the reviews of the badge carrier did by hand (`DESIGN.md`, "The copper graph"). A new MINOR: a board that passed can fail on `via-current`, and `usb-cc` now reads more schematics, so a project moves its `[project] pcb` pin to `"0.7"` and runs `pcb check` again. Review 23 (`docs/reviews/23_0.6.1_0.7.0.md`) found a fault in 0.6.1 and one in this version's first `via-current`; both are fixed here.

- `pcb check`, new finding `via-current`: a net with `current_a` whose pads are joined only through vias that together carry less than that current.
- `[quality] max_decap_loop_mm`: the copper from an IC's supply pin through its nearest decoupling capacitor and back to its ground pin (`pcb check`, `quality` item `decap-loop U1 +3V3`).
- `[quality] max_unreferenced_mm`: a critical net's outer-layer track with no ground fill on the next layer in. `pcb quality` lists it for every critical net (`data.unreferenced`).
- `circuit` rule `usb-cc` reads pin names with the pin number after them (`CC1_A5`). A schematic made from JLCPCB's symbols names them so, and 0.6.x never judged its CC pins.
- `pcb route --project`, a fault in 0.6.1: with a `critical` net in `pcb.toml`, a run that named no nets still took every net for one the caller named, so no zone kept its net: `--rip all` ripped the zones' vias and the router laid their nets as tracks. A zone's net is now kept unless the caller's own `--nets` or `--rip` names it.
- `pcb route`: a net the caller names is judged as any other net though it has a zone (it stayed out of `still_open` and the gate allowed it any number of open pads). A zone's net with pads its fills do not join is reported: `plane_open`, warning `plane-open`.

## 0.6.1 (14 Nov 2026)

Three faults in `pcb route` that the routing benchmark showed (`docs/bench/route-0.6.1.md`), and the benchmark itself.

- Footprints that share a library name but differ in their pads are no longer routed to each other's pad places. KiCad exports them as `NAME`, `NAME::1`, `NAME::2`, and Freerouting 2.5.0 read them as one footprint: on paddle-keyer v1.0.0, whose capacitors are one name in five sizes, it laid V3V3 across C3's GND pad. The gate rejected the result; now the result is right.
- A net routed at its own width keeps the via-to-via spacing. Its width class carried a copy of the default clearance and so lost the spacing `pcb route` adds for the hole-to-hole rule: two vias came out 0.46 mm apart.
- Zones no longer stand in the router's way. With a zone's outline in what Freerouting was given, some nets of other names found no path: paddle-keyer under its GND pours left two nets open in every run, and routes whole without the outlines. The zones' nets are now net classes the router ignores, so it lays nothing for them, and `--rip all` leaves their tracks and vias. A net named in `--nets` or `--rip` is routed as tracks, zone or not, as before; `--no-zones` still routes every zone's net as tracks.
- `tests/bench/route_bench.py` routes a copy of each board with its tracks and vias taken out (it used `--rip all`, which leaves stitching vias in the router's way), takes `--runs N` and passes arguments on to `pcb route`.

## 0.6.0 (14 Nov 2026)

Source: Copper (`claynicholson/copper-kicad-mcp`), read on 14 Nov 2026 and compared with `pcb` area by area (`DESIGN.md`, "Schematic checks, part search and routing additions"). A new MINOR: a board that passed `pcb check` can now fail on `erc` or `circuit`, so a project moves its `[project] pcb` pin to `"0.6"` and runs `pcb check` again.

- `pcb check`, new findings:
  - `erc`: KiCad's ERC on the schematic. `pcb` ran none, so an open pin or two names on one net reached the board unseen.
  - `circuit`: five rules of thumb over the netlist: `decoupling`, `usb-cc`, `i2c-pullup`, `crystal-load`, `led-resistor`. Each is waivable by its item.
  - Each finding carries `at`, its place on the board, and `fix`, the command or change that clears it, where it has one.
  - Warnings `erc-warnings` and `erc-skipped`.
- `pcb search WORDS [--package P]`: JLCPCB's assembly parts for some words, Basic first, then Preferred, then Extended, with Basic parts in other packages when the asked package has none. Before, an agent found LCSC codes on its own.
- `pcb parts`: a Preferred Extended part is no longer counted as a loading fee in `extended-parts`. The flag was fetched and not read. `data.parts[].preferred` is new.
- `pcb route --project`:
  - lays a net at its `[nets.<NET>] width_mm`, or at the IPC-2221 width for its `current_a` when that is wider than its tracks. `width_mm` was read by no command, and a power net came out at the default width unless `--width` named it.
  - keeps the rest of a result that is worse only where some nets' new copper runs (`dropped_nets`, warning `route-partial`). Before, one badly laid net sent every net's copper to `.rejected`.
- `tests/bench/route_bench.py`: a routing benchmark on the fixture boards; the first run is in `docs/bench/`.
- Review 22 (`docs/reviews/22_0.6.0.md`) found no blocker; its seven should-fix findings are closed in this version.
- Not taken from Copper: its own router (about 97 % of connections on its own benchmark, with up to 2.3 times a human layout's vias), schematic drawing and auto-layout, other fabs' profiles, checkpoints.

## 0.5.1 (13 Nov 2026)

- `pcb parts --live` fetches every part of the schematic that has an LCSC code, with or without a board. Before a board existed it fetched only assembled parts, and `pcb sync` then refused the DNP, BOM-excluded and hand-fitted ones for want of their footprints, so a new project with such a part could not make its first board.
- The 6-layer fab file no longer carries the 4-layer file's Economic refusals, which were keyed to 4 and 2 layers and never applied to a 6-layer board. JLCPCB's assembly capabilities page gives no colour or finish rules for 6 layers, so the file says so (`economic_rules_read = false`) and `pcb check` warns `spec-unchecked` in place of judging the spec.
- `pcb check --fab` keeps its own warnings (`finish-unset`, `spec-unchecked`) beside the read-back's; it replaced them.
- Tests: the read-back's hole mutation drills its hole beside a via whose net has no copper at that spot. It used the first via in file order, which changed with each Freerouting run; when it was a via inside its net's pour, the read-back judged the pair by the same-net limit and the 0.3 mm gap passed (`paddle_keyer_m4: release read-back mutations` failed about one run in three).
- README rewritten for someone using the tool on their own project; `DESIGN.md`'s project file table lists every section.

- Tests: the fixture `badge_r36a`, a layout of the badge carrier, is replaced by `sample_node`, a sample board drawn for the tests (`tests/fixtures/sample_node/README.md`), so the repository holds no real project's design from here on. The old fixture stays in the history. The sample goes through the same flow: import with its mutations, three route cases, four edit cases, zones with a net tie, a keep-out and stitching and their mutations, `pcb check`, and in the cases a whole-board zone run and a release.
  - Not carried over: a DRC kind allowed within a limit on a whole board (the sample needs no allowance; the synthetic zone cases cover the allowance), and a net left open because no path exists at its width (the route edge cases cover a net with no path on the layers allowed, not one that fails for its width). The sample adds a rip that leaves a net cut off at the region's edge, which must be rejected.
- `verify_zones` check J reads every via the base board lacks as a stitching via, whatever net it has now. KiCad gives a via that lands on one net's copper alone that net, so a stitching via moved onto another net's pad inside that net's fill stopped reading as GND and J missed it.

## 0.5.0 (13 Nov 2026): M5a, the checks the badge's reviews did by hand

Proposal: "pcb tool: review and M5 proposal" (Claude doc, 10 Nov 2026). M5a as built; what was left for M5b is listed in `DESIGN.md`.

- **Fab processes are data:** `fab/<name>.toml`, built into the binary. `pcb check` makes its KiCad rules from the file and the release read-back measures against the same numbers (copper to an unplated hole has no KiCad rule; the read-back alone judges it); the rule text in `check.rs` and the `DFM` table in `gerber_helper.py` had drifted. Limits changed with it, from JLCPCB's capabilities page (read 10 Nov 2026): copper to an unplated hole 0.2 mm (was 0.1; paddle-keyer v1.0.0 was made at 0.2); holes of one net no longer exempt from spacing, 0.254 mm (`hole_hole_same`, and a KiCad rule).
- `pcb check`, new findings:
  - `spec`: the board spec (layers, `[finish]`) against what the Economic assembly service takes, unless `[assembly] service = "standard"`. The badge carrier was 4-layer black ENIG from 0.6.0 to 0.7.2.
  - `via-in-pad`: a via's hole on a pasted pad of an assembled part.
  - `paste-unassembled`: paste on a part the CPL leaves out, on a side that gets a stencil.
  - `cpl-bottom`: parts assembled on the bottom; their CPL rotations are not solved or converted.
  - `edge-setting`: an outline with arcs, zones, and a board copper-to-edge setting under 0.35 mm.
  - `silk-owner`: a footprint's designator on the silkscreen nearer another part's pads than its own (GUIDELINES check 15). The badge carrier 0.7.1 had about fifteen. Only KiCad's own reference text is read: designators drawn as `[[text]]` or `[[art]]`, as on the carrier, are not, so a new board should show its footprints' references.
  - `silk`: KiCad's own silkscreen text (visible footprint fields, footprint and board text) under the fab file's text height or stroke, as `[[text]]` already was.
- The write gate's DRC leaves out silkscreen artwork (`pcb:art:` groups; mask and copper artwork stay), except in `pcb art`. Heavy artwork took every gated command past KiCad's listing limit (`drc-truncated`), though only `pcb art` changes it. `pcb check` and `pcb release` still judge the whole board.
- Placement constraints in `pcb.toml`, judged by `pcb check`:
  - `[[near]]`: a part within `max_mm` of a pin (`to = "REF.PAD"`), measured from the pin's pad to the part's nearest pad on the same net. For decoupling and regulator capacitors; the badge carrier 0.6.0 had output capacitors 14 to 18 mm from VOUT.
  - `[[edge]]`: parts within `max_mm` of a named edge of the outline's bounding box, and with `min_web_mm`, that much board between each of their holes and the edge. The badge carrier 0.8.0 left edge parts 10 mm inside a new outline and its lanyard holes 1.4 mm from the edge.
- Routing by importance and by layer (`pcb route`):
  - `[nets.X] class = "critical"` in `pcb.toml`, read with `--project`: the router never rips or lays a critical net (`critical-net`), and does not run while one is open (`critical-open`). Lay them by hand, with `pcb edit` or with `--prewire`.
  - `--staged`: the first layer of `--layers` alone, then every layer for the nets still open. `--max-cross-mm` rejects a result whose longest run off the first layer is over the cap, and puts the output back as it was.
  - A via the router lays on a pasted pad is reported (`via-in-pad` warning, `data.vias_in_pads`); `pcb check` fails on it.
- Route quality (`pcb quality`; `quality` findings in `pcb check`), from a review of the badge carrier 0.8.1's routing against what a person would lay out. Per net: a power net's length under `power_width_mm`, routed length over the shortest path between its pads, vias on a two-pad net, segments per 10 mm, distinct widths, and the length a top track runs directly over a bottom track of another net; per layer, small pieces of a pour. `pcb quality` always reports; a measure fails `pcb check` only under a limit in `[quality]`. On 0.8.1 it lists V3V3 (445 mm at 0.15 mm through 35 pads), LED_A18 (2.61 times its shortest path), four two-pad nets on four vias each, and a top GND pour in 66 pieces.
- `pcb new NAME [--dir] [--layers] [--size WxH] [--mask]`: a new project folder, one repository per project. It writes `pcb.toml` (fab, finish, Economic assembly, an outline, `[quality]` limits, commented `[[near]]`, `[[edge]]` and net class examples), `VERSION`, `README.md`, `NOTES.md`, `CHANGELOG.md`, `CHECKSUMS.txt`, `TAGS.tsv`, `AGENTS.md`, `CLAUDE.md`, `.gitignore`, the tag-and-release workflow, and `hw/`, `parts/`, `docs/`, `reviews/`, `firmware/`, `scripts/`. `order/` is left for `pcb release` to make.
- `[project] pcb = "X.Y"` pins the tool: a build of another MINOR (or, with `"X.Y.Z"`, any other version) is a `config` problem, so a board is judged by the checks it was designed under.
- `pcb status` reads a project's own `TAGS.tsv` with tags `v<x.y.z>` as well as a shared one with `<name>-v<x.y.z>`, and a missing board says that `pcb sync` makes it.
- Review 21 (`docs/reviews/21_m5a.md`), an independent review of these checks: 16 findings, 5 fixed, 6 fixed in part, 4 open, listed there with what is left. Known limits a designer should hold in mind: `[[edge]]` measures to the outline's bounding box, so it is wrong on a notched or L-shaped board; `silk-owner` measures a designator's anchor, not its extent; paste drawn as footprint graphics is not seen; copper to an unplated hole is judged by the read-back (`--fab`, `release`) alone.
- `pcb check --fab`: plots the Gerbers and reads them back as `pcb release` does, without making a release. Each problem is a `fab` finding.
- Read-back: `silk_on_hole` (silkscreen over a hole the mask leaves open); silkscreen over tented vias (`silk-on-via`) and mask openings closer than the fab's solder mask bridge (`mask-dam`) are counted and warned, not refused; Gerber regions are filled by the nonzero winding rule, not repaired with `buffer(0)`.
- The released badge carriers through `pcb check --fab` (from their tags): 0.6.0 to 0.7.2 report `spec`; 0.6.0 and 0.7.0 have silkscreen over drilled holes in 33 and 30 places (measured before tented vias were split off as a warning); 0.6.0 to 0.7.2 report `edge-setting`; 0.8.0 and 0.8.1 report nothing.

## 0.4.4 (10 Nov 2026)

Cleanup after the badge carrier's 0.8.x releases.

- Work folders mark themselves git-ignored: the highest folder a `--work` path makes, and any `pcb_work` above it, gets a `.gitignore` of `*`. The default `pcb_work` sits in the project folder and was one `git add -A` from being committed. The repository's `.gitignore` also ignores `pcb_work/` and a rejected write's side files (`*.rejected.kicad_*`).
- `pcb compare-gerbers`: `data.sets` names the two sets and which is the new one and which the golden; the summary line says so too. Passed the other way round, a hole that moved read as the opposite move.
- `drc-truncated`: the message and `docs/codes.md` say how to quiet a type the design means to break (`ignore` in the board's `.kicad_pro`), and that `pcb check` keeps the fab's kinds as errors.
- Clippy clean, with two lints allowed crate-wide (`too_many_arguments`, `type_complexity`) and a reason at each local allow; dead code removed (`Atom.quoted`, `Edits::is_empty`). `cargo xtask test` runs clippy with `-D warnings` where the toolchain has it; the pinned image's minimal Rust profile does not, so there it is skipped and says so.

## 0.4.3 (6 Nov 2026)

- `[[paste]] no_paste = true`: a pad loses its paste, for test pads and hand-fitted parts, which JLCPCB would otherwise print and reflow into solder bumps (Gate 2 fab finding on the badge carrier).
- `pcb parts`: a pad drawn as a polygon is matched by the middle of its copper on both sides, not by its anchor. The badge's U107 (C236673, SOT-89) had the same copper as JLCPCB's footprint but its tab pad anchored 0.81 mm away, so it failed at 0.54 mm and the solved CPL offset was wrong ([0.815, 0] for [0.545, 0]).
- `pcb drawing placement`: the board note takes the finish from `[finish]` (it said HASL and green mask on a black ENIG board), and the first note and subtitle follow `--status` (a RELEASED sheet said "for Gate 1 review").

## 0.4.2 (6 Nov 2026)

- `[finish]` in pcb.toml: mask colour, silkscreen colour and copper finish, checked against what JLCPCB offers and prints.
- `pcb render --look`: the board as it will look made, by KiCad's raytracer, in the `[finish]` colours. The badge's renders had been made by hand on scratch copies, and KiCad's own black mask rendered brown and HASL as white as silkscreen.
- `pcb release` prints the order options for `[finish]` (`data.order_options`) and warns `finish-unset` without one.

## 0.4.1 (5 Nov 2026)

- `pcb edit`: `set_pad`, `silk_widen`, `silk_clear`, `silk_remove`, `add_slot` and `add_hole`, for the pad, silkscreen and outline changes the badge carrier needed pcbnew scripts for. Cases in `tests/cases/footprint_cases.py`.
- `[[text]] anchor = "left"`: the ink's left edge and the baseline on `at`. Centring each label on its own ink moved a word with an underscore up and its first letter sideways, so a column of labels looked ragged.

## 0.4.0 (5 Nov 2026): M4, netlist and placement

- `pcb parts`: JLCPCB stock, Economic eligibility and library type for every part, from a cache in `parts/`, refreshed with `--live`.
- `pcb sync`: builds the board from a KiCad netlist with JLCPCB's footprints (EasyEDA, converted), checks pin names against the netlist, and carries DNP and BOM flags.
- `pcb place`: places parts from `pcb.toml`, with locks, sides, keep-outs and off-board checks.
- `pcb drawing placement`: three A3 sheets (SVG, PNG, PDF) for assembly.
- `pcb route`: `--attempts`, `--no-zones`, edge inset, via spacing, and plane nets reported as `plane-split`.
- `pcb zone`: `[[stitch]] join`.
- `pcb check` and `pcb release`: stale-input records, circuit and placement drift, two DRC runs (own rules and fab rules), parts re-check.
- Gate run: paddle-keyer from netlist to order with no per-board code; the CPL matches the one v1.0.0 was ordered with. Reviews 18 to 20.
- `pcb --version`.
- `pcb release`: the read-back refuses inner copper of another net under 0.3 mm from a component hole or 0.2 mm from a via (`inner_hole`), and no waiver covers it (review 17, finding 40).
- `pcb check` (and every DRC copy): a reused `--work` folder no longer hides findings. Files left by an earlier run beside the copy (`.kicad_prl`, a project or rules file the board does not have, the old report) are removed first.
- Tests: the steps are data (`tests/cases/steps.toml`), not a list in xtask, and a step whose inputs have not changed is not run again (`--full` runs everything). `cargo xtask test --only` and `--list`. The review probes of reviews 8 to 20 (13 folders, about 770 verdicts) are gone from the suite: each verdict was marked covered, ported to its command's case file, or evidence, in `docs/reviews/audit/`.

## 0.3.0 (4 Nov 2026): M3, check and release

- `pcb check` (fab rule sets, path width, ratings, paste, bring-up), `pcb gate`, `pcb release` (reads its own files back), `pcb compare-gerbers`, `pcb paste`, `pcb art`.
- The tscircuit import covers what paddle-keyer needs, including silkscreen.
- Gate run: the paddle-keyer package matches the files it was ordered with. Reviews 15 to 17.

## 0.2.0 (4 Nov 2026): M2, zones

- `pcb zone`: planes, pours, power fills, keep-outs, net ties, pad overrides and stitching vias. It replaces the spike 3 script.
- Gate run: the spike 3 oracle passes on the result for the badge fixture. Reviews 13 and 14.

## 0.1.0 (30 Oct to 2 Nov 2026): M0 and M1, foundations and explicit edits

- M0: fixtures, oracles and mutations; `cargo xtask test`; the pinned image; `pcb doctor`; JSON schemas; the write gate. KiCad 10.0.8 and Freerouting 2.5.0. Reviews 1 to 7.
- M1: `pcb.toml`, `pcb init`, `pcb status`, `pcb edit` and `pcb diff` through the write gate; `pcb route --width` and `--prewire`. Reviews 8 to 12.
