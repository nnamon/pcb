//! `pcb place`: put parts where `[[place]]` says (milestone M4; DESIGN.md, "Netlist and placement").
//!
//! Each entry gives a part's footprint origin in the board's centred frame (mm, y up, about the outline's
//! centre), its rotation (degrees anticlockwise seen from the top, KiCad's angle) and its side. For a part with
//! JLCPCB's footprint (from `pcb sync`), the origin and rotation are what the CPL lists.
//!
//! Refused, before anything is written:
//! - **locked:** a part locked on the board that the entry would move (lock it with `locked = true`, which writes
//!   `(locked yes)` once it is in place);
//! - **side:** an assembled part (LCSC code, not hand fitted) on a side the assembler does not place;
//! - **off-board:** a pad whose centre is outside the outline;
//! - **keepout:** a part whose pads fall in a `[[keepout]]` that forbids footprints;
//! - **plated-pad:** a part whose pads or courtyard cover a plated through-hole pad of a part on the other side
//!   (the C125-on-J101 case: a back-side part soldered over a connector's pins).
//!
//! `--suggest` writes nothing to the board. For each part with no `[[place]]` it prints an entry: a part inside the
//! outline where it is now, a part beside the board (as `pcb sync` adds it) at the free spot that makes its
//! connections to the parts already placed shortest, with its pads clear of the designators and silkscreen drawings
//! there and its own designator and drawing clear of the pads there. It is a place to start from, found with no knowledge of what the part does:
//! ground and poured nets are not followed, heat, noise and reach are not weighed.
//!
//! Tracks that end on a moved part's pads are removed with every track and via that hangs from them alone, and
//! listed. The board is written through the gate: DRC before and after, with the owner's `[[drc_allow]]`, and the
//! connections the ripped copper made allowed to open.

use crate::board::{rotate, Board, Pad};
use crate::contract::{refused, warn, Warning};
use crate::footprint::{self, Place};
use crate::gate::Gate;
use crate::project::{DrcAllow, Loaded};
use crate::sexpr;
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Serialize, Default)]
pub struct Report {
    pub written: String,
    pub moved: Vec<String>,
    pub unchanged: usize,
    pub locked: Vec<String>,
    pub ripped_segments: usize,
    pub ripped_vias: usize,
    pub ripped_nets: Vec<String>,
    pub unplaced: Vec<String>,
    pub drc_total_before: usize,
    pub drc_total_after: usize,
    pub fixed: Vec<String>,
    pub regressions: Vec<String>,
    pub allowed: Vec<String>,
    /// With `--suggest`: a `[[place]]` entry for each part that has none.
    pub suggested: Vec<Suggested>,
    /// With `--suggest`: parts it found no place for, each with the reason.
    pub unsuggested: Vec<String>,
    /// With `--suggest`: the entries as text for pcb.toml.
    pub toml: String,
    #[serde(skip)]
    pub warnings: Vec<Warning>,
}

#[derive(Serialize, Clone)]
pub struct Suggested {
    pub reference: String,
    /// Centred frame, mm, y up, as `[[place]]` takes it.
    pub at: [f64; 2],
    pub rot_deg: f64,
    pub side: String,
    /// "where it is" for a part already on the board, or the pads it was put near.
    pub basis: String,
    /// True when no place near its pads kept its pads clear of the silkscreen there and its own silkscreen clear of
    /// the pads there: `pcb check` will report silkscreen over copper until a designator is moved.
    pub over_silk: bool,
}

/// A pad's copper outline as a rectangle in its own frame, primitives included.
fn pad_extent(p: &Pad) -> (f64, f64, f64, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (-p.w / 2.0, -p.h / 2.0, p.w / 2.0, p.h / 2.0);
    if let Some((a, b, c, d)) = p.prims {
        (x0, y0, x1, y1) = (x0.min(a), y0.min(b), x1.max(c), y1.max(d));
    }
    (x0, y0, x1, y1)
}

fn pad_contains(p: &Pad, x: f64, y: f64) -> bool {
    let (lx, ly) = rotate(x - p.x, y - p.y, -p.rot);
    let (x0, y0, x1, y1) = pad_extent(p);
    lx >= x0 - 1e-3 && lx <= x1 + 1e-3 && ly >= y0 - 1e-3 && ly <= y1 + 1e-3
}

/// A pad's corners on the board.
fn pad_corners(p: &Pad) -> Vec<(f64, f64)> {
    let (x0, y0, x1, y1) = pad_extent(p);
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].iter().map(|&(a, b)| {
        let (dx, dy) = rotate(a, b, p.rot);
        (p.x + dx, p.y + dy)
    }).collect()
}

fn on_layer(p: &Pad, layer: &str) -> bool {
    p.layers.iter().any(|l| l == layer || l == "*.Cu" || (l == "F&B.Cu" && (layer == "F.Cu" || layer == "B.Cu")))
}

fn point_in_poly(p: (f64, f64), poly: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > p.1) != (yj > p.1) && p.0 < (xj - xi) * (p.1 - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Every loop of the outline as a ring of points, from Edge.Cuts segments joined end to end: the board's edge
/// first (the loop of the largest area), then its cut-outs. A cut-out drawn first in the file was once taken for
/// the board (review 26, 11).
fn outline_rings(b: &Board) -> Vec<Vec<(f64, f64)>> {
    let mut segs: Vec<((f64, f64), (f64, f64))> = b.outline.iter().map(|s| ((s.x0, s.y0), (s.x1, s.y1))).collect();
    let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2;
    let mut rings = vec![];
    while !segs.is_empty() {
        let first = segs.remove(0);
        let mut ring = vec![first.0, first.1];
        loop {
            let last = *ring.last().unwrap();
            let Some(i) = segs.iter().position(|s| close(s.0, last) || close(s.1, last)) else { break };
            let s = segs.remove(i);
            ring.push(if close(s.0, last) { s.1 } else { s.0 });
        }
        rings.push(ring);
    }
    let area = |r: &Vec<(f64, f64)>| (0..r.len()).map(|i| { let (a, c) = (r[i], r[(i + 1) % r.len()]); a.0 * c.1 - c.0 * a.1 }).sum::<f64>().abs() / 2.0;
    rings.sort_by(|a, c| area(c).total_cmp(&area(a)));
    rings
}

/// Parts not where `[[place]]` puts them, for `pcb check` (review 17, 41).
pub fn differences(l: &Loaded, b: &Board) -> Result<Vec<String>> {
    let (bx0, by0, bx1, by1) = b.bbox();
    let (cx, cy) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0);
    let mut d = vec![];
    for r in &l.project.place {
        let Some(f) = b.footprint_by_ref(&r.reference) else {
            d.push(format!("{} is not on the board", r.reference));
            continue;
        };
        let now = footprint::current(&sexpr::parse(&b.src[f.span.0..f.span.1])?);
        let turn = (now.phi - r.rot_deg).rem_euclid(360.0);
        if (now.x - (cx + r.at[0])).abs() > 1e-4 || (now.y - (cy - r.at[1])).abs() > 1e-4 || (turn > 1e-6 && turn < 360.0 - 1e-6) || now.bottom != (r.side == "bottom") {
            d.push(format!("{} is at ({:.3}, {:.3}) {} {}, [[place]] says ({}, {}) {} {}", r.reference, now.x - cx, cy - now.y, now.phi, if now.bottom { "bottom" } else { "top" }, r.at[0], r.at[1], r.rot_deg, r.side));
        }
    }
    Ok(d)
}

pub fn run(l: &Loaded, only: &[String], work: &Path, out_path: &str) -> Result<Report> {
    let p = &l.project;
    let problems = crate::project::check(p);
    if !problems.is_empty() {
        return Err(refused("config", format!("{} problem(s) in {}: {}", problems.len(), l.path.display(), problems.join("; "))));
    }
    crate::gate::check_work(work)?;
    crate::gate::check_out(out_path)?;
    crate::gate::make_work(work)?;
    let board_path = l.board_path().to_string_lossy().to_string();
    let b = Board::load(&board_path)?;
    let mut rep = Report::default();
    for r in only {
        if !p.place.iter().any(|x| &x.reference == r) {
            return Err(refused("unknown-ref", format!("--ref {r}: pcb.toml has no [[place]] for it")));
        }
    }
    let rules: Vec<&crate::project::PlaceRule> = p.place.iter().filter(|x| only.is_empty() || only.contains(&x.reference)).collect();
    let (bx0, by0, bx1, by1) = b.bbox();
    let (cx, cy) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0);
    let asm = p.assembly.as_ref();
    let sides: Vec<String> = asm.map(|x| x.machine_sides.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| vec!["top".into()]);
    let hand: Vec<String> = asm.map(|x| x.hand_fit.clone()).unwrap_or_default();

    // the new text of every footprint that moves, and the board after
    let mut e = sexpr::Edits::default();
    let mut moved: BTreeMap<String, String> = BTreeMap::new();
    let mut problems = vec![];
    for r in &rules {
        let Some(f) = b.footprint_by_ref(&r.reference) else {
            return Err(refused("unknown-ref", format!("[[place]] {}: no such part on the board (run pcb sync first)", r.reference)));
        };
        let text = &b.src[f.span.0..f.span.1];
        let node = sexpr::parse(text)?;
        let now = footprint::current(&node);
        let to = Place { x: cx + r.at[0], y: cy - r.at[1], phi: r.rot_deg.rem_euclid(360.0), bottom: r.side == "bottom" };
        let same = (now.x - to.x).abs() < 1e-6 && (now.y - to.y).abs() < 1e-6 && ((now.phi - to.phi).rem_euclid(360.0) < 1e-6 || (now.phi - to.phi).rem_euclid(360.0) > 360.0 - 1e-6) && now.bottom == to.bottom;
        let is_locked = f.locked || node.find("locked").is_some();
        if !same && is_locked {
            problems.push(format!("locked: {} is locked; its [[place]] would move it", r.reference));
            continue;
        }
        let prop = |k: &str| node.find_all("property").find(|q| q.arg(1) == Some(k)).and_then(|q| q.arg(2)).unwrap_or("").to_string();
        let attrs: Vec<String> = node.find("attr").map(|a| a.items()[1..].iter().filter_map(|x| x.atom().map(String::from)).collect()).unwrap_or_default();
        let assembled = !prop("LCSC").is_empty() && !hand.contains(&r.reference) && !attrs.iter().any(|a| a == "exclude_from_bom" || a == "exclude_from_pos_files" || a == "dnp");
        if assembled && !sides.iter().any(|s| s == &r.side) {
            problems.push(format!("side: {} is assembled, and the assembler places only {}", r.reference, sides.join(", ")));
        }
        let mut new_text = if same { text.to_string() } else { footprint::place(text, now, to)? };
        if r.locked && !is_locked {
            // KiCad 10 writes the lock after the layer
            let nn = sexpr::parse(&new_text)?;
            let at = nn.find("at").map(|a| a.span.1).unwrap_or(nn.span.1 - 1);
            new_text.insert_str(at, " (locked yes)");
            rep.locked.push(r.reference.clone());
        }
        if new_text != text {
            e.replace(f.span, new_text.clone());
            if !same {
                moved.insert(r.reference.clone(), new_text);
            }
        } else {
            rep.unchanged += 1;
        }
    }
    if !problems.is_empty() {
        return Err(refused(problems[0].split(':').next().unwrap_or("place"), format!("{} problem(s): {}", problems.len(), problems.join("; "))));
    }

    // the moved parts as they will be, for the checks
    let mut after = b.footprints.clone();
    for f in after.iter_mut() {
        if let Some(t) = moved.get(&f.reference) {
            let one = Board::from_str(format!("(kicad_pcb (version {}) (generator \"pcb\")\n  {t}\n)\n", crate::board::FORMAT_VERSION))?;
            *f = one.footprints[0].clone();
        }
    }
    let rings = outline_rings(&b);
    let ring = rings.first().cloned().unwrap_or_default();
    let mut bad = vec![];
    for f in after.iter().filter(|f| moved.contains_key(&f.reference)) {
        if ring.len() >= 3 {
            for q in f.pads.iter().filter(|q| q.layers.iter().any(|l| l.ends_with(".Cu"))) {
                if !point_in_poly((q.x, q.y), &ring) {
                    bad.push(format!("off-board: {}.{} at ({:.3}, {:.3}) is outside the outline", f.reference, q.number, q.x, q.y));
                } else if rings[1..].iter().any(|h| h.len() >= 3 && point_in_poly((q.x, q.y), h)) {
                    // a cut-out is not board (0.11.0: a pad in a slot or window was taken as placed)
                    bad.push(format!("off-board: {}.{} at ({:.3}, {:.3}) is in a cut-out of the outline", f.reference, q.number, q.x, q.y));
                }
            }
        }
        for k in &p.keepout {
            if !k.forbid.iter().any(|x| x == "footprint") {
                continue;
            }
            // keep-out rectangles are in KiCad's coordinates, as pcb zone reads them
            let g = k.grow_mm.unwrap_or(0.0);
            let (x0, y0, x1, y1) = (k.rect[0].min(k.rect[2]) - g, k.rect[1].min(k.rect[3]) - g, k.rect[0].max(k.rect[2]) + g, k.rect[1].max(k.rect[3]) + g);
            if f.pads.iter().flat_map(pad_corners).any(|(x, y)| x >= x0 && x <= x1 && y >= y0 && y <= y1) {
                bad.push(format!("keepout: {} has pads in keep-out {}", f.reference, k.name));
            }
        }
        // a part over a plated pad of a part on the other side, either way round
        let bottom = f.layer == "B.Cu";
        let area = |g: &crate::board::Footprint| -> Vec<(f64, f64, f64, f64)> {
            let mut v: Vec<(f64, f64, f64, f64)> = g.pads.iter().filter(|q| q.layers.iter().any(|l| l.ends_with(".Cu"))).map(|q| {
                let c = pad_corners(q);
                let (xs, ys): (Vec<f64>, Vec<f64>) = c.into_iter().unzip();
                (xs.iter().cloned().fold(f64::MAX, f64::min), ys.iter().cloned().fold(f64::MAX, f64::min), xs.iter().cloned().fold(f64::MIN, f64::max), ys.iter().cloned().fold(f64::MIN, f64::max))
            }).collect();
            if let Some(c) = g.courtyard {
                v.push(c);
            }
            v
        };
        let over = |r: (f64, f64, f64, f64), q: &Pad| pad_corners(q).iter().any(|&(x, y)| x > r.0 && x < r.2 && y > r.1 && y < r.3) || (q.x > r.0 && q.x < r.2 && q.y > r.1 && q.y < r.3);
        for g in after.iter().filter(|g| g.reference != f.reference && (g.layer == "B.Cu") != bottom) {
            for q in g.pads.iter().filter(|q| q.kind == "thru_hole") {
                if area(f).into_iter().any(|r| over(r, q)) {
                    bad.push(format!("plated-pad: {} on the {} covers {}.{}, a plated pad soldered from that side", f.reference, if bottom { "bottom" } else { "top" }, g.reference, q.number));
                }
            }
            for q in f.pads.iter().filter(|q| q.kind == "thru_hole") {
                if area(g).into_iter().any(|r| over(r, q)) {
                    bad.push(format!("plated-pad: {} covers {}.{}, a plated pad of the part moved", g.reference, f.reference, q.number));
                }
            }
        }
    }
    bad.sort();
    bad.dedup();
    if !bad.is_empty() {
        return Err(refused(bad[0].split(':').next().unwrap_or("place"), format!("{} problem(s): {}", bad.len(), bad.join("; "))));
    }

    // copper hanging from the moved parts' pads, at their old places
    let old_pads: Vec<&Pad> = b.footprints.iter().filter(|f| moved.contains_key(&f.reference)).flat_map(|f| f.pads.iter()).collect();
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    for (i, t) in b.tracks.iter().enumerate() {
        if t.locked {
            continue;
        }
        if old_pads.iter().any(|q| q.net == t.net && on_layer(q, &t.layer) && (pad_contains(q, t.x0, t.y0) || pad_contains(q, t.x1, t.y1))) {
            gone.insert(i);
        }
    }
    let nets: BTreeSet<String> = gone.iter().map(|&i| b.tracks[i].net.clone()).collect();
    let mut gone_vias: BTreeSet<usize> = BTreeSet::new();
    // what still holds a track end: a pad that stays, a via that stays, another track's end
    let stay_pads: Vec<&Pad> = b.footprints.iter().filter(|f| !moved.contains_key(&f.reference)).flat_map(|f| f.pads.iter()).collect();
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
    loop {
        let mut changed = false;
        for (vi, v) in b.vias.iter().enumerate() {
            if gone_vias.contains(&vi) || v.locked || !nets.contains(&v.net) {
                continue;
            }
            let ends = b.tracks.iter().enumerate().filter(|(i, t)| !gone.contains(i) && t.net == v.net && (near((t.x0, t.y0), (v.x, v.y)) || near((t.x1, t.y1), (v.x, v.y)))).count();
            let on_pad = stay_pads.iter().any(|q| q.net == v.net && pad_contains(q, v.x, v.y));
            if ends == 0 && !on_pad {
                gone_vias.insert(vi);
                changed = true;
            }
        }
        for (i, t) in b.tracks.iter().enumerate() {
            if gone.contains(&i) || t.locked || !nets.contains(&t.net) {
                continue;
            }
            let held = |pt: (f64, f64)| {
                stay_pads.iter().any(|q| q.net == t.net && on_layer(q, &t.layer) && pad_contains(q, pt.0, pt.1))
                    || b.vias.iter().enumerate().any(|(vi, v)| !gone_vias.contains(&vi) && v.net == t.net && near((v.x, v.y), pt))
                    || b.tracks.iter().enumerate().any(|(j, u)| j != i && !gone.contains(&j) && u.net == t.net && u.layer == t.layer && (near((u.x0, u.y0), pt) || near((u.x1, u.y1), pt)))
            };
            if !held((t.x0, t.y0)) || !held((t.x1, t.y1)) {
                gone.insert(i);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for &i in &gone {
        crate::route::remove(&mut e, &b.src, b.tracks[i].span);
    }
    for &i in &gone_vias {
        crate::route::remove(&mut e, &b.src, b.vias[i].span);
    }
    rep.ripped_segments = gone.len();
    rep.ripped_vias = gone_vias.len();
    rep.ripped_nets = nets.iter().cloned().collect();
    rep.moved = moved.keys().cloned().collect();
    let candidate = e.apply(&b.src)?;

    // through the gate, the ripped nets allowed to open
    let mut allow: Vec<DrcAllow> = p.drc_allow.iter().map(|a| DrcAllow { kind: a.kind.clone(), nets: a.nets.clone(), max: a.max, why: a.why.clone() }).collect();
    for n in &rep.ripped_nets {
        allow.push(DrcAllow { kind: "unconnected_items".into(), nets: vec![n.clone()], max: usize::MAX, why: "pcb place ripped its tracks".into() });
    }
    let g = Gate::begin(work, &board_path)?;
    let res = g.finish_allowing(&candidate, out_path, !b.zones.is_empty(), &allow)?;
    rep.written = res.written.clone();
    rep.drc_total_before = res.total_before;
    rep.drc_total_after = res.total_after;
    rep.fixed = res.fixed;
    rep.regressions = res.regressions;
    rep.allowed = res.allowed;
    // parts with no [[place]] still beside the board
    let placed: BTreeSet<&str> = p.place.iter().map(|x| x.reference.as_str()).collect();
    rep.unplaced = b.footprints.iter().filter(|f| !placed.contains(f.reference.as_str()) && f.pads.iter().any(|q| !q.number.is_empty())).map(|f| f.reference.clone()).filter(|r| {
        let f = b.footprint_by_ref(r).unwrap();
        ring.len() >= 3 && !f.pads.iter().any(|q| point_in_poly((q.x, q.y), &ring))
    }).collect();
    if !rep.unplaced.is_empty() {
        rep.warnings.push(warn("unplaced", format!("{} part(s) have no [[place]] and are off the board: {}", rep.unplaced.len(), rep.unplaced.join(", "))));
    }
    if rep.ripped_segments > 0 {
        rep.warnings.push(warn("ripped", format!("{} segments and {} vias of {} removed with the moved parts; route them again", rep.ripped_segments, rep.ripped_vias, rep.ripped_nets.join(", "))));
    }
    Ok(rep)
}

/// True when two rectangles (x0, y0, x1, y1) come within `gap` of each other.
fn rects_touch(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64), gap: f64) -> bool {
    a.0 < b.2 + gap && b.0 < a.2 + gap && a.1 < b.3 + gap && b.1 < a.3 + gap
}

/// True when a segment crosses or lies in a rectangle.
fn seg_in_rect(s: &crate::board::Segment, r: (f64, f64, f64, f64)) -> bool {
    // Liang-Barsky
    let (dx, dy) = (s.x1 - s.x0, s.y1 - s.y0);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-dx, s.x0 - r.0), (dx, r.2 - s.x0), (-dy, s.y0 - r.1), (dy, r.3 - s.y0)] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 { t0 = t0.max(t) } else { t1 = t1.min(t) }
        }
    }
    t0 <= t1
}

/// A footprint's extent on the board: its courtyard, or its pads when it has none.
pub fn extent(f: &crate::board::Footprint) -> Option<(f64, f64, f64, f64)> {
    let mut b = f.courtyard;
    for (x, y) in f.pads.iter().flat_map(pad_corners) {
        b = Some(match b {
            Some(c) => (c.0.min(x), c.1.min(y), c.2.max(x), c.3.max(y)),
            None => (x, y, x, y),
        });
    }
    b
}

/// Points along the arc from `a` through `m` to `c`, eight pieces; the three points when they lie on a line.
fn arc_points(a: (f64, f64), m: (f64, f64), c: (f64, f64)) -> Vec<(f64, f64)> {
    let d = 2.0 * (a.0 * (m.1 - c.1) + m.0 * (c.1 - a.1) + c.0 * (a.1 - m.1));
    if d.abs() < 1e-9 {
        return vec![a, m, c];
    }
    let sq = |p: (f64, f64)| p.0 * p.0 + p.1 * p.1;
    let o = ((sq(a) * (m.1 - c.1) + sq(m) * (c.1 - a.1) + sq(c) * (a.1 - m.1)) / d, (sq(a) * (c.0 - m.0) + sq(m) * (a.0 - c.0) + sq(c) * (m.0 - a.0)) / d);
    let r = (a.0 - o.0).hypot(a.1 - o.1);
    let ang = |p: (f64, f64)| (p.1 - o.1).atan2(p.0 - o.0);
    let tau = std::f64::consts::TAU;
    // the sweep from a to c that passes m
    let (to_m, mut sweep) = ((ang(m) - ang(a)).rem_euclid(tau), (ang(c) - ang(a)).rem_euclid(tau));
    if to_m > sweep {
        sweep -= tau;
    }
    (0..=8).map(|k| { let t = ang(a) + sweep * k as f64 / 8.0; (o.0 + r * t.cos(), o.1 + r * t.sin()) }).collect()
}

/// A footprint's silkscreen drawing as line pieces in its own frame, each with half its stroke and whether it is
/// on the back: lines, rectangles and polygons as drawn, an arc in eight pieces, a circle by the square about it.
fn silk_lines(node: &sexpr::Node) -> Vec<((f64, f64), (f64, f64), f64, bool)> {
    let mut out = vec![];
    for g in node.items() {
        let layer = g.find("layer").and_then(|l| l.arg(1)).unwrap_or("");
        if !(layer.ends_with(".SilkS") || layer.ends_with(".Silkscreen")) {
            continue;
        }
        let back = layer.starts_with('B');
        let half = g.find("stroke").and_then(|s| s.find("width")).and_then(|w| w.num(1)).unwrap_or(0.12) / 2.0;
        let pt = |k: &str| g.find(k).and_then(|a| Some((a.num(1)?, a.num(2)?)));
        let mut ring = |pts: &[(f64, f64)], closed: bool| {
            for w in pts.windows(2) {
                out.push((w[0], w[1], half, back));
            }
            if closed && pts.len() > 2 {
                out.push((pts[pts.len() - 1], pts[0], half, back));
            }
        };
        match (g.head(), pt("start"), pt("end")) {
            (Some("fp_line"), Some(a), Some(c)) => ring(&[a, c], false),
            (Some("fp_rect"), Some(a), Some(c)) => ring(&[a, (c.0, a.1), c, (a.0, c.1)], true),
            (Some("fp_arc"), Some(a), Some(c)) => match pt("mid") {
                Some(m) => ring(&arc_points(a, m, c), false),
                None => ring(&[a, c], false),
            },
            (Some("fp_circle"), _, Some(e)) => {
                if let Some(c) = pt("center") {
                    let r = (e.0 - c.0).hypot(e.1 - c.1);
                    ring(&[(c.0 - r, c.1 - r), (c.0 + r, c.1 - r), (c.0 + r, c.1 + r), (c.0 - r, c.1 + r)], true);
                }
            }
            (Some("fp_poly"), _, _) => {
                let pts: Vec<(f64, f64)> = g.find("pts").map(|p| p.find_all("xy").filter_map(|q| Some((q.num(1)?, q.num(2)?))).collect()).unwrap_or_default();
                ring(&pts, true);
            }
            _ => {}
        }
    }
    out
}

/// Nets a placement does not follow: ground by name, and any net with a zone, which reaches everywhere.
fn everywhere(b: &Board, net: &str) -> bool {
    let u = net.trim_start_matches('/').to_ascii_uppercase();
    net.is_empty() || matches!(u.as_str(), "GND" | "AGND" | "DGND" | "PGND" | "VSS" | "GNDA" | "GNDD" | "EARTH") || b.zones.iter().any(|z| z.net == net)
}

/// `pcb place --suggest`: a `[[place]]` entry for every part without one (or for `only`). Nothing is written.
pub fn suggest(l: &Loaded, only: &[String], work: &Path) -> Result<Report> {
    const GAP: f64 = 0.25;
    const STEP: f64 = 0.5;
    const REACH: f64 = 20.0;
    /// From a part's extent to the board's edge: over JLCPCB's 0.3 mm copper-to-edge with room for the courtyard.
    const EDGE: f64 = 0.5;
    /// Between a pad and a designator's ink.
    const SILK: f64 = 0.15;
    /// A place clear of silkscreen is taken while its pads are no more than this, in total, farther from theirs.
    const SILK_WORTH: f64 = 3.0;
    let p = &l.project;
    let problems = crate::project::check(p);
    if !problems.is_empty() {
        return Err(refused("config", format!("{} problem(s) in {}: {}", problems.len(), l.path.display(), problems.join("; "))));
    }
    let b = Board::load(&l.board_path().to_string_lossy())?;
    let rings = outline_rings(&b);
    let ring = rings.first().cloned().unwrap_or_default();
    if ring.len() < 3 {
        return Err(refused("outline", "the board has no closed outline to place parts in".to_string()));
    }
    // an outline with a gap has no inside (review 26, 11)
    if let Some((x, y)) = crate::check::open_outline_end(&b.outline) {
        return Err(refused("outline", format!("the outline on Edge.Cuts is not closed: a line ends at ({x:.3}, {y:.3}) and nothing joins it")));
    }
    let cutouts = &rings[1..];
    for r in only {
        if b.footprint_by_ref(r).is_none() {
            return Err(refused("unknown-ref", format!("--ref {r}: no such part on the board")));
        }
    }
    let (bx0, by0, bx1, by1) = b.bbox();
    let (cx, cy) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0);
    let has_rule: BTreeSet<&str> = p.place.iter().map(|x| x.reference.as_str()).collect();
    let inside = |f: &crate::board::Footprint| f.pads.iter().any(|q| point_in_poly((q.x, q.y), &ring)) || (f.pads.is_empty() && point_in_poly((f.x, f.y), &ring));
    let wanted = |f: &crate::board::Footprint| !has_rule.contains(f.reference.as_str()) && f.pads.iter().any(|q| !q.number.is_empty()) && (only.is_empty() || only.contains(&f.reference));
    let mut rep = Report::default();
    let side_of = |f: &crate::board::Footprint| if f.layer == "B.Cu" { "bottom" } else { "top" };
    let r3 = |v: f64| (v * 1e3).round() / 1e3 + 0.0;

    // what is in place: every part inside the outline, as (reference, box, bottom side)
    let mut taken: Vec<(String, (f64, f64, f64, f64), bool)> = vec![];
    // plated pads, which no part on either side may cover
    let mut plated: Vec<(f64, f64, f64, f64)> = vec![];
    // placed pads by net: (x, y, "REF.PAD", claimed by an earlier suggestion)
    let mut by_net: BTreeMap<String, Vec<(f64, f64, String, bool)>> = BTreeMap::new();
    // designators in place, as (box, bottom side), the lines of silkscreen drawings in place, and copper pads in
    // place, as (box, on the top, on the bottom)
    let mut silk: Vec<((f64, f64, f64, f64), bool)> = vec![];
    let mut drawn: Vec<(crate::board::Segment, f64, bool)> = vec![];
    let mut coppers: Vec<((f64, f64, f64, f64), bool, bool)> = vec![];
    // decoupling, from the circuit: each capacitor between an IC's supply net and ground, with its pin on the supply
    // net and the supply pads it serves ("U1.5"). These go first and to those pads, whatever else is on the net and
    // whether or not the net is poured (0.12.1; before it a pull-up or a test pad placed first took the supply pin,
    // and a capacitor on a poured supply net got no place at all: rp2040-dev's fifteen)
    let mut decaps: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    if let Some(rel) = p.project.netlist.as_ref() {
        // a netlist that cannot be read costs the order, not the suggestions (review 29, 6)
        match crate::netlist::load(&l.path.parent().unwrap_or(Path::new(".")).join(rel), &work.join("netlist")) {
            Ok(nl) => {
                for d in crate::circuit::decoupling_pairs(&nl) {
                    // the pads the net's capacitors belong at: the IC's supply pins, and the output pin of a
                    // regulator that feeds the net, which wants its capacitor as much (review 29, 3)
                    let mut pads: Vec<String> = d.ic_pins.iter().map(|pin| format!("{}.{}", d.ic, pin)).collect();
                    for x in nl.nets.iter().filter(|n| n.name == d.net).flat_map(|n| &n.nodes) {
                        if (x.reference.starts_with('U') || x.reference.starts_with("IC")) && crate::circuit::output_pin(&x.function, &x.pintype) {
                            pads.push(format!("{}.{}", x.reference, x.pin));
                        }
                    }
                    for (c, sp, _, _) in &d.caps {
                        // a capacitor whose pin on the supply net is no pad of its footprint is placed as any other part
                        // (review 29, 2: it was taken as ready and had nothing to be placed by)
                        if !b.footprint_by_ref(c).is_some_and(|f| f.pads.iter().any(|q| &q.number == sp)) {
                            continue;
                        }
                        let e = decaps.entry(c.clone()).or_insert_with(|| (sp.clone(), vec![]));
                        for name in &pads {
                            if !e.1.contains(name) {
                                e.1.push(name.clone());
                            }
                        }
                    }
                }
            }
            Err(e) => rep.warnings.push(warn("decoupling-unread", format!("[project] netlist {rel} could not be read ({e}), so decoupling capacitors are placed like any other part, not at supply pads first"))),
        }
    }
    // every placed pad by name, and the supply pads a capacitor has been put at
    // (a pin with several pads of one number has several places)
    let mut pad_at: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    let mut served: BTreeSet<String> = BTreeSet::new();
    let bounds = |pts: &[(f64, f64)]| pts.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |a, q| (a.0.min(q.0), a.1.min(q.1), a.2.max(q.0), a.3.max(q.1)));
    // a designator's box: the points of `silk-owner` span 0.8 of the text's height, and KiCad's letters reach 0.67
    // of it above the middle and 0.63 below (review 27, 1: pads 0.15 mm from the shorter box lay on the letters)
    let text_box = |rt: &crate::check::RefText, x: f64, y: f64, rot: f64, extra: f64| {
        let (r, g) = (bounds(&rt.points(x, y, rot, extra).1), 0.3 * rt.height);
        (r.0 - g, r.1 - g, r.2 + g, r.3 + g)
    };
    let pad_box = |q: &Pad| {
        let (xs, ys): (Vec<f64>, Vec<f64>) = pad_corners(q).into_iter().unzip();
        (xs.iter().cloned().fold(f64::MAX, f64::min), ys.iter().cloned().fold(f64::MAX, f64::min), xs.iter().cloned().fold(f64::MIN, f64::max), ys.iter().cloned().fold(f64::MIN, f64::max))
    };
    for f in b.footprints.iter().filter(|f| inside(f)) {
        if let Some(e) = extent(f) {
            taken.push((f.reference.clone(), e, f.layer == "B.Cu"));
        }
        let node = sexpr::parse(&b.src[f.span.0..f.span.1])?;
        if let Some(rt) = crate::check::RefText::of(&node) {
            silk.push((text_box(&rt, f.x, f.y, f.rot, 0.0), rt.back));
        }
        for (a, c, half, back) in silk_lines(&node) {
            let ((ax, ay), (bx, by)) = (rotate(a.0, a.1, f.rot), rotate(c.0, c.1, f.rot));
            drawn.push((crate::board::Segment { x0: f.x + ax, y0: f.y + ay, x1: f.x + bx, y1: f.y + by }, half, back));
        }
        for q in &f.pads {
            if q.layers.iter().any(|x| x.ends_with(".Cu")) {
                coppers.push((pad_box(q), on_layer(q, "F.Cu"), on_layer(q, "B.Cu")));
            }
            if q.kind == "thru_hole" || q.kind == "np_thru_hole" {
                plated.push(pad_box(q));
            }
            if !everywhere(&b, &q.net) {
                by_net.entry(q.net.clone()).or_default().push((q.x, q.y, format!("{}.{}", f.reference, q.number), false));
            }
            if !q.number.is_empty() {
                pad_at.entry(format!("{}.{}", f.reference, q.number)).or_default().push((q.x, q.y));
            }
        }
        if wanted(f) {
            let now = footprint::current(&node);
            rep.suggested.push(Suggested { reference: f.reference.clone(), at: [r3(now.x - cx), r3(cy - now.y)], rot_deg: now.phi, side: side_of(f).into(), basis: "where it is".into(), over_silk: false });
        }
    }
    let keepouts: Vec<(f64, f64, f64, f64)> = p.keepout.iter().filter(|k| k.forbid.iter().any(|x| x == "footprint")).map(|k| {
        let g = k.grow_mm.unwrap_or(0.0);
        (k.rect[0].min(k.rect[2]) - g, k.rect[1].min(k.rect[3]) - g, k.rect[0].max(k.rect[2]) + g, k.rect[1].max(k.rect[3]) + g)
    }).collect();

    // the parts beside the board: each as its pads about its origin with the turn taken out, and its half extent
    struct Loose<'a> {
        f: &'a crate::board::Footprint,
        /// (net, x, y) about the origin, the footprint at angle 0
        pads: Vec<(String, f64, f64)>,
        half: (f64, f64),
        /// Each copper pad's corners about the origin, the footprint at angle 0, with the sides it is on.
        coppers: Vec<([(f64, f64); 4], bool, bool)>,
        /// Its designator, when it shows on the silkscreen.
        text: Option<crate::check::RefText>,
        /// Its silkscreen drawing, in its own frame.
        lines: Vec<((f64, f64), (f64, f64), f64, bool)>,
        /// Tried once and found no room: tried again when the others are placed and it has more pads to go by.
        tried: bool,
    }
    let mut loose: Vec<Loose> = vec![];
    for f in b.footprints.iter().filter(|f| !inside(f) && wanted(f)) {
        let Some(e) = extent(f) else { continue };
        let corners = [(e.0, e.1), (e.2, e.1), (e.2, e.3), (e.0, e.3)].map(|(x, y)| rotate(x - f.x, y - f.y, -f.rot));
        // about the origin, so the box holds the part at any side
        let half = corners.iter().fold((0.0f64, 0.0f64), |a, c| (a.0.max(c.0.abs()), a.1.max(c.1.abs())));
        let pads = f.pads.iter().map(|q| {
            let (x, y) = rotate(q.x - f.x, q.y - f.y, -f.rot);
            (q.net.clone(), x, y)
        }).collect();
        let coppers = f.pads.iter().filter(|q| q.layers.iter().any(|x| x.ends_with(".Cu"))).map(|q| {
            let c = pad_corners(q);
            let turn = |k: usize| rotate(c[k].0 - f.x, c[k].1 - f.y, -f.rot);
            ([turn(0), turn(1), turn(2), turn(3)], on_layer(q, "F.Cu"), on_layer(q, "B.Cu"))
        }).collect();
        let node = sexpr::parse(&b.src[f.span.0..f.span.1])?;
        let (text, lines) = (crate::check::RefText::of(&node), silk_lines(&node));
        loose.push(Loose { f, pads, half, coppers, text, lines, tried: false });
    }
    loose.sort_by_key(|x| natural(&x.f.reference));

    // a decoupling capacitor waits for its IC while the IC is still beside the board
    let mut hold = true;
    while !loose.is_empty() {
        // next: a decoupling capacitor whose supply pad is placed, then the part with the largest share of its pads
        // on nets that have a placed pad
        let share = |x: &Loose| {
            let n = x.pads.iter().filter(|q| by_net.get(&q.0).is_some_and(|v| !v.is_empty())).count();
            (n as f64 / x.pads.len().max(1) as f64, n)
        };
        let ready = |x: &Loose| decaps.get(&x.f.reference).is_some_and(|d| d.1.iter().any(|t| pad_at.contains_key(t)));
        let waits = |x: &Loose| hold && !ready(x) && decaps.get(&x.f.reference).is_some_and(|d| d.1.iter().any(|t| loose.iter().any(|y| t.split_once('.').is_some_and(|(r, _)| r == y.f.reference))));
        let Some((i, _)) = loose
            .iter()
            .enumerate()
            .filter(|(_, x)| ready(x) || (share(x).1 > 0 && !waits(x)))
            .max_by(|a, c| c.1.tried.cmp(&a.1.tried).then(ready(a.1).cmp(&ready(c.1))).then(share(a.1).partial_cmp(&share(c.1)).unwrap()).then(natural(&c.1.f.reference).cmp(&natural(&a.1.f.reference))))
        else {
            // only capacitors waiting for an IC that found no place are left: place them as any other part
            if hold && loose.iter().any(|x| share(x).1 > 0) {
                hold = false;
                continue;
            }
            break;
        };
        let mut x = loose.remove(i);
        let bottom = x.f.layer == "B.Cu";
        // a decoupling capacitor: the index of its pad on the supply net, and the placed supply pads it may serve,
        // the ones no capacitor is at yet when there are any
        let decap: Option<(usize, Vec<(String, (f64, f64))>)> = decaps.get(&x.f.reference).and_then(|d| {
            let k = x.f.pads.iter().position(|q| q.number == d.0)?;
            let all: Vec<(String, (f64, f64))> = d.1.iter().flat_map(|t| pad_at.get(t).into_iter().flatten().map(move |at| (t.clone(), *at))).collect();
            let free: Vec<(String, (f64, f64))> = all.iter().filter(|t| !served.contains(&t.0)).cloned().collect();
            let v = if free.is_empty() { all } else { free };
            (!v.is_empty()).then_some((k, v))
        });
        // the nearest placed pad of a net, one no earlier part was put beside when there is one
        let nearest = |net: &str, at: (f64, f64)| -> Option<(f64, usize)> {
            let v = by_net.get(net)?;
            let free = v.iter().any(|q| !q.3);
            v.iter().enumerate().filter(|(_, q)| !free || !q.3).map(|(k, q)| ((q.0 - at.0).hypot(q.1 - at.1), k)).min_by(|a, c| a.0.partial_cmp(&c.0).unwrap())
        };
        // start where the pads it connects to are, on average
        let targets: Vec<(f64, f64)> = x.pads.iter().filter_map(|q| by_net.get(&q.0).map(|v| (v.iter().map(|t| t.0).sum::<f64>() / v.len() as f64, v.iter().map(|t| t.1).sum::<f64>() / v.len() as f64))).collect();
        let near_pads: Vec<(f64, f64)> = x.pads.iter().filter_map(|q| {
            let v = by_net.get(&q.0)?;
            let c = *targets.first()?;
            nearest(&q.0, c).map(|(_, k)| (v[k].0, v[k].1))
        }).collect();
        let centre = if let Some((_, v)) = &decap { v[0].1 } else if near_pads.is_empty() { targets.first().copied().unwrap_or((cx, cy)) } else { (near_pads.iter().map(|t| t.0).sum::<f64>() / near_pads.len() as f64, near_pads.iter().map(|t| t.1).sum::<f64>() / near_pads.len() as f64) };
        let start = (cx + ((centre.0 - cx) / STEP).round() * STEP, cy + ((centre.1 - cy) / STEP).round() * STEP);
        let turns: Vec<f64> = if bottom { vec![x.f.rot.rem_euclid(360.0)] } else { vec![0.0, 90.0, 180.0, 270.0] };
        let steps = (REACH / STEP) as i32;
        // the part's copper pads and its designator at a place: boxes on the board
        let copper_at = |at: (f64, f64), phi: f64| -> Vec<((f64, f64, f64, f64), bool, bool)> {
            x.coppers.iter().map(|(c, top, bot)| (bounds(&c.map(|q| { let (dx, dy) = rotate(q.0, q.1, phi); (at.0 + dx, at.1 + dy) })), *top, *bot)).collect()
        };
        let text_at = |at: (f64, f64), phi: f64| x.text.as_ref().map(|rt| (text_box(rt, at.0, at.1, phi, phi - x.f.rot), rt.back));
        let lines_at = |at: (f64, f64), phi: f64| -> Vec<(crate::board::Segment, f64, bool)> {
            x.lines.iter().map(|(a, c, half, back)| {
                let ((ax, ay), (bx, by)) = (rotate(a.0, a.1, phi), rotate(c.0, c.1, phi));
                (crate::board::Segment { x0: at.0 + ax, y0: at.1 + ay, x1: at.0 + bx, y1: at.1 + by }, *half, *back)
            }).collect()
        };
        // a pad's box grown by the clearance and half the line's stroke: the clearance is to the line's ink
        let grow = |r: (f64, f64, f64, f64), half: f64| (r.0 - SILK - half, r.1 - SILK - half, r.2 + SILK + half, r.3 + SILK + half);
        let on_board = |r: (f64, f64, f64, f64)| [(r.0, r.1), (r.2, r.1), (r.2, r.3), (r.0, r.3)].iter().all(|&c| point_in_poly(c, &ring) && !cutouts.iter().any(|h| h.len() >= 3 && point_in_poly(c, h)));
        let silk_clear = |at: (f64, f64), phi: f64| {
            // its pads off the designators and drawings in place
            let pads_clear = copper_at(at, phi).iter().all(|(r, top, bot)| {
                let on = |back: bool| if back { *bot } else { *top };
                !silk.iter().any(|(s, back)| on(*back) && rects_touch(*s, *r, SILK)) && !drawn.iter().any(|(s, half, back)| on(*back) && seg_in_rect(s, grow(*r, *half)))
            });
            // its designator on the board, off the pads and designators in place; its drawing off the pads in place
            let text_clear = text_at(at, phi).is_none_or(|(r, back)| on_board(r) && !coppers.iter().any(|(c, top, bot)| (if back { *bot } else { *top }) && rects_touch(*c, r, SILK)) && !silk.iter().any(|(s, b2)| *b2 == back && rects_touch(*s, r, 0.0)));
            let lines_clear = lines_at(at, phi).iter().all(|(s, half, back)| !coppers.iter().any(|(c, top, bot)| (if *back { *bot } else { *top }) && seg_in_rect(s, grow(*c, *half))));
            pads_clear && text_clear && lines_clear
        };
        // the best place clear of silkscreen, and the best of all
        let mut best: Option<(f64, (f64, f64), f64)> = None;
        let mut best_any: Option<(f64, (f64, f64), f64)> = None;
        for ix in -steps..=steps {
            for iy in -steps..=steps {
                let at = (start.0 + ix as f64 * STEP, start.1 + iy as f64 * STEP);
                for &phi in &turns {
                    let (hx, hy) = if (phi / 90.0).round() as i32 % 2 == 0 { x.half } else { (x.half.1, x.half.0) };
                    let bx = (at.0 - hx, at.1 - hy, at.0 + hx, at.1 + hy);
                    // the cost: how far each pad is from the nearest placed pad of its net, a little for the distance
                    // from the start so equal places settle near it
                    let mut cost = 0.001 * (at.0 - start.0).hypot(at.1 - start.1);
                    for (k, q) in x.pads.iter().enumerate() {
                        let (dx, dy) = rotate(q.1, q.2, phi);
                        let here = (at.0 + dx, at.1 + dy);
                        // a decoupling capacitor's supply pad goes to a supply pad of its IC, not to the net's nearest pad
                        if let Some((dk, v)) = &decap
                            && *dk == k
                        {
                            cost += v.iter().map(|t| (t.1.0 - here.0).hypot(t.1.1 - here.1)).fold(f64::MAX, f64::min);
                        } else if let Some((d, _)) = nearest(&q.0, here) {
                            cost += d;
                        }
                    }
                    let (beats, beats_any) = (best.as_ref().is_none_or(|c| cost < c.0), best_any.as_ref().is_none_or(|c| cost < c.0));
                    if !beats && !beats_any {
                        continue;
                    }
                    let grown = (bx.0 - EDGE, bx.1 - EDGE, bx.2 + EDGE, bx.3 + EDGE);
                    // on the board and in none of its cut-outs: a part smaller than a cut-out fits inside one with
                    // no outline line through it (review 26, 6)
                    let fits = [(grown.0, grown.1), (grown.2, grown.1), (grown.2, grown.3), (grown.0, grown.3)].iter().all(|&c| point_in_poly(c, &ring) && !cutouts.iter().any(|h| h.len() >= 3 && point_in_poly(c, h)))
                        && !b.outline.iter().any(|s| seg_in_rect(s, grown))
                        && !taken.iter().any(|t| t.2 == bottom && rects_touch(t.1, bx, GAP))
                        && !plated.iter().any(|t| rects_touch(*t, bx, GAP))
                        && !keepouts.iter().any(|k| rects_touch(*k, bx, 0.0));
                    if !fits {
                        continue;
                    }
                    if beats_any {
                        best_any = Some((cost, at, phi));
                    }
                    if beats && silk_clear(at, phi) {
                        best = Some((cost, at, phi));
                    }
                }
            }
        }
        // silkscreen can be moved and a part's connections cannot: a clear place much farther off loses
        let over_silk = match (&best, &best_any) {
            (Some(c), Some(a)) => c.0 > a.0 + SILK_WORTH,
            (None, Some(_)) => true,
            _ => false,
        };
        let Some((_, at, phi)) = (if over_silk { best_any } else { best }) else {
            if !x.tried {
                x.tried = true;
                loose.push(x);
                continue;
            }
            rep.unsuggested.push(format!("{}: no free place within {REACH} mm of the pads it connects to", x.f.reference));
            continue;
        };
        let (new_coppers, new_text, new_lines) = (copper_at(at, phi), text_at(at, phi), lines_at(at, phi));
        let (hx, hy) = if (phi / 90.0).round() as i32 % 2 == 0 { x.half } else { (x.half.1, x.half.0) };
        taken.push((x.f.reference.clone(), (at.0 - hx, at.1 - hy, at.0 + hx, at.1 + hy), bottom));
        coppers.extend(new_coppers);
        silk.extend(new_text);
        drawn.extend(new_lines);
        // its pads are placed now; the pads it was put beside are spoken for
        let mut beside = vec![];
        let mut add = vec![];
        let mut decouples = None;
        for (k, q) in x.pads.iter().enumerate() {
            let (dx, dy) = rotate(q.1, q.2, phi);
            let here = (at.0 + dx, at.1 + dy);
            if let Some((dk, v)) = &decap
                && *dk == k
            {
                // the supply pad it ended nearest is served, and spoken for among the net's pads
                let t = v.iter().min_by(|a, c| (a.1.0 - here.0).hypot(a.1.1 - here.1).total_cmp(&(c.1.0 - here.0).hypot(c.1.1 - here.1))).unwrap();
                if let Some(j) = by_net.get(&q.0).and_then(|n| n.iter().position(|e| e.2 == t.0)) {
                    beside.push((q.0.clone(), j));
                }
                decouples = Some(t.0.clone());
            } else if let Some((_, j)) = nearest(&q.0, here) {
                beside.push((q.0.clone(), j));
            }
            if !x.f.pads[k].number.is_empty() {
                pad_at.entry(format!("{}.{}", x.f.reference, x.f.pads[k].number)).or_default().push(here);
            }
            if x.f.pads[k].kind == "thru_hole" {
                let q0 = &x.f.pads[k];
                let r = q0.w.max(q0.h) / 2.0;
                plated.push((here.0 - r, here.1 - r, here.0 + r, here.1 + r));
            }
            if !everywhere(&b, &q.0) {
                add.push((q.0.clone(), (here.0, here.1, format!("{}.{}", x.f.reference, x.f.pads[k].number), true)));
            }
        }
        let mut names = vec![];
        for (net, j) in beside {
            let v = by_net.get_mut(&net).unwrap();
            v[j].3 = true;
            if !names.contains(&v[j].2) {
                names.push(v[j].2.clone());
            }
        }
        for (net, q) in add {
            by_net.entry(net).or_default().push(q);
        }
        if let Some(t) = &decouples {
            served.insert(t.clone());
        }
        rep.suggested.push(Suggested { reference: x.f.reference.clone(), at: [r3(at.0 - cx), r3(cy - at.1)], rot_deg: phi, side: side_of(x.f).into(), basis: format!("{}{}", match &decouples { Some(t) => format!("decouples {t}"), None => format!("near {}", names.join(", ")) }, if over_silk { "; over silkscreen: move a designator" } else { "" }), over_silk });
    }
    for x in &loose {
        rep.unsuggested.push(format!("{}: nothing placed connects to it but ground and poured nets", x.f.reference));
    }
    rep.suggested.sort_by_key(|s| natural(&s.reference));
    for s in &rep.suggested {
        rep.toml += &format!("[[place]]  # {}\nref = \"{}\"\nat = [{}, {}]\nrot_deg = {}\nside = \"{}\"\n\n", s.basis, s.reference, s.at[0], s.at[1], s.rot_deg, s.side);
    }
    let over: Vec<&str> = rep.suggested.iter().filter(|s| s.over_silk).map(|s| s.reference.as_str()).collect();
    if !over.is_empty() {
        rep.warnings.push(warn("over-silk", format!("{} part(s) were given a place over silkscreen: {}. pcb place rejects such an entry as a silk_over_copper regression: move the designators there first, or choose another place", over.len(), over.join(", "))));
    }
    if !rep.unsuggested.is_empty() {
        rep.warnings.push(warn("unsuggested", format!("{} part(s) with no suggestion: {}", rep.unsuggested.len(), rep.unsuggested.join("; "))));
    }
    Ok(rep)
}

/// A reference by its letters, then its number: C2 before C10.
fn natural(r: &str) -> (String, u64, String) {
    let i = r.find(|c: char| c.is_ascii_digit()).unwrap_or(r.len());
    (r[..i].to_string(), r[i..].parse().unwrap_or(0), r.to_string())
}
