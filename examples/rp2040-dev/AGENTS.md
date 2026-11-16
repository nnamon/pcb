# AGENTS.md

Instructions for any agent working in this repository. It holds one PCB project, rp2040-dev, made and assembled by JLCPCB.

## Before you start

1. Install `pcb` 0.12 (repository `pcb`) and run `pcb doctor`, then `pcb status`. `pcb.toml` pins the version; another MINOR is refused.
2. Read `GUIDELINES.md` and `STYLE.md` in the `pcb` repository at that version. They are binding: the process gates, the checks before ordering, naming, JLCPCB rules, bring-up, and how to write.
3. Read `README.md` and `NOTES.md` here.

## Layout

```
pcb.toml        the project: fab, finish, assembly, nets, placement, constraints, waivers, gates
VERSION         the current version; equals pcb.toml's
hw/             schematic, board, artwork sources
parts/          JLCPCB's footprint and data per LCSC code, fetched by pcb parts --live and committed
order/          exactly what is sent to JLCPCB; made by pcb release, never by hand
docs/           schematic PDF, drawings, renders
reviews/        gate1/, gate2/, external/: briefs, findings as the reviewer wrote them, closures
firmware/
scripts/        one-off scripts, each named for the version it served
CHECKSUMS.txt   SHA-256 of every file in order/
TAGS.tsv        tag, commit, message for every version; lines are never edited or removed
```

Older versions live in git history under their tags, not in side-by-side folders.

## Hard rules

- Never order, or say the board is ready to order, until every check in GUIDELINES has passed or carries a written waiver in the README.
- `pcb release` reads the Gerbers back; after any change to `order/`, release again.
- Gate 1 and Gate 2 reviewers are fresh agents given the files and the checks they own, not the design reasoning. Save their findings as written.
- Any change to `order/` bumps the version. An ordered version is frozen; the next change starts the next MAJOR.
- Check JLCPCB data with `pcb parts --live`; do not assume stock, Basic or Extended, or Economic eligibility.
- Mains, Li-ion charging, high current and RF transmit paths need review by a qualified person. Say so.
- State what cannot be verified from the files under Assumptions in the README.

## Git

- Commit messages start with the version: `v0.2.0: widen R11 trace for 150 mA`.
- Tags are `v<x.y.z>` (firmware `fw-v<x.y.z>`), annotated, recorded in `TAGS.tsv`, never moved or deleted.
- Work on a branch; merge to `main` when the stage's gate passes. Never force-push `main`.

## When you finish a piece of work

Update `README.md` (verification record, errata), `NOTES.md` and `CHANGELOG.md`. A lesson that would have caught a problem earlier becomes a check in the `pcb` repository.
