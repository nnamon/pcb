//! `pcb tune`: bring the members of `[[length]]` groups into their windows (0.13.0).
//!
//! Source: am3356-sbc 0.2.0, whose DDR3 nets were 1.1 to 2.0 mm from their reference, against TI's ±0.635 mm,
//! once via barrels were counted (`length.rs`). Its scripts fixed 21 nets; this is those scripts made general.
//! Each member outside its group's window, the window narrowed by `tune.margin_mm`, is changed in this order:
//!
//! 1. **Lower serpentines** (too long). A bump is a run of the path's vertices between two collinear segments going
//!    the same way, all on one side of the line between them. Its vertices' offsets from that line are scaled by k
//!    (bisection for the length to remove), so the new bump lies inside the old one; k is raised while the new copper
//!    is too near another net's, and a bump that stays blocked is passed for the next.
//! 2. **Shortcut** (too long). A straight track in place of part of a run on one layer, or in place of a layer
//!    excursion (a run on one layer, a via, a run on another, a via, a run on the first), which also removes the two
//!    vias and their barrels. Candidates whose predicted length lands nearest the aim are tried first.
//! 3. **Local reroute** (too long). One stretch of the path is taken up and routed again on a 0.025 mm grid over the
//!    tune layers (A*, a via costing 2 mm plus its barrel), then straightened by line of sight. The smallest stretch
//!    that can give enough goes first, up to 400. A whole-net reroute is not tried: on am3356-sbc it gave detours
//!    under the BGA, and only local ones were good.
//! 4. **Add serpentines** (too short). A straight segment of the path becomes 45° chamfered bumps; a differential
//!    pair in `pairs` gets coupled bumps, the partner drawn as the miter offset of the first line at the pair's
//!    spacing, with chamfers of 0.6 times the spacing so the inner line never folds back on itself. Both lines gain
//!    the same, so the gain is held to what lands both in the window, and the partner is measured after and given
//!    a result of its own (0.13.1). A locked partner track needs `--unlock`, as the member's own do.
//!
//! Every change is measured, and kept only when it lands in the window (lowering a bump may stop short and leave the
//! rest to the next step). New copper keeps `clearance_mm` from other nets' tracks, vias, pads and holes, the
//! board edge's clearance from the outline, out of rule areas that forbid tracks, and 0.15 mm from the member's
//! own copper away from where it joins. Nothing of another net is moved. The result is a list of `pcb edit`
//! operations, applied with pcb edit's checks and written through the gate.

use crate::board::Board;
use crate::contract::refused;
use crate::length::{self, dist, Copper, Graph, Group, Seg, Stack, ViaC, P};
use crate::route::{in_pad, point_in_poly, point_seg_dist};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

/// Grid pitch for a local reroute, mm. 0.05 mm closed legal corridors on am3356-sbc (off-grid copper rounds nearer).
const GRID: f64 = 0.025;
/// Extra clearance on the grid for rounding to it.
const GRID_MARGIN: f64 = 0.012;
const VIA_PENALTY: f64 = 2.0;
const SELF_CLEAR: f64 = 0.15;
const REROUTE_TRIES: usize = 400;

pub(crate) fn round6(p: P) -> P {
    ((p.0 * 1e6).round() / 1e6, (p.1 * 1e6).round() / 1e6)
}

// --- distances

pub(crate) fn seg_seg(a: P, b: P, c: P, d: P) -> f64 {
    if segs_cross(a, b, c, d) {
        return 0.0;
    }
    point_seg_dist(a, c, d).min(point_seg_dist(b, c, d)).min(point_seg_dist(c, a, b)).min(point_seg_dist(d, a, b))
}

fn orient(a: P, b: P, c: P) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

pub(crate) fn segs_cross(a: P, b: P, c: P, d: P) -> bool {
    let (d1, d2, d3, d4) = (orient(c, d, a), orient(c, d, b), orient(a, b, c), orient(a, b, d));
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn point_box(p: P, hx: f64, hy: f64) -> f64 {
    let dx = (p.0.abs() - hx).max(0.0);
    let dy = (p.1.abs() - hy).max(0.0);
    dx.hypot(dy)
}

/// Distance from a segment to a box of half sizes hx, hy centred at the origin.
fn seg_box(a: P, b: P, hx: f64, hy: f64) -> f64 {
    // the segment clipped to the box: any part inside is a touch
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    let mut inside = true;
    for (p, d, h) in [(a.0, b.0 - a.0, hx), (a.1, b.1 - a.1, hy)] {
        if d.abs() < 1e-12 {
            if p.abs() > h {
                inside = false;
            }
            continue;
        }
        let (mut u0, mut u1) = ((-h - p) / d, (h - p) / d);
        if u0 > u1 {
            std::mem::swap(&mut u0, &mut u1);
        }
        t0 = t0.max(u0);
        t1 = t1.min(u1);
    }
    if inside && t0 <= t1 {
        return 0.0;
    }
    let corners = [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)];
    let mut m = point_box(a, hx, hy).min(point_box(b, hx, hy));
    for c in corners {
        m = m.min(point_seg_dist(c, a, b));
    }
    m
}

#[derive(Debug, Clone)]
pub(crate) enum Shape {
    /// A track (or an oval pad): the segment and half its width.
    Seg(P, P, f64),
    Circle(P, f64),
    /// Centre, rotation (degrees, KiCad's), half sizes.
    Rect(P, f64, f64, f64),
}

impl Shape {
    pub(crate) fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            Shape::Seg(a, b, r) => (a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r),
            Shape::Circle(c, r) => (c.0 - r, c.1 - r, c.0 + r, c.1 + r),
            Shape::Rect(c, _, hx, hy) => {
                let r = hx.hypot(*hy);
                (c.0 - r, c.1 - r, c.0 + r, c.1 + r)
            }
        }
    }
    /// Distance from the shape's copper to a segment's centre line.
    pub(crate) fn to_seg(&self, a: P, b: P) -> f64 {
        match self {
            Shape::Seg(p, q, r) => seg_seg(a, b, *p, *q) - r,
            Shape::Circle(c, r) => point_seg_dist(*c, a, b) - r,
            Shape::Rect(c, rot, hx, hy) => {
                let la = crate::board::rotate(a.0 - c.0, a.1 - c.1, -rot);
                let lb = crate::board::rotate(b.0 - c.0, b.1 - c.1, -rot);
                seg_box(la, lb, *hx, *hy)
            }
        }
    }
    pub(crate) fn to_point(&self, q: P) -> f64 {
        self.to_seg(q, q)
    }
}

struct Ob {
    net: String,
    shape: Shape,
}

/// Every copper item of the board as a shape per layer, in a 1 mm grid for nearby lookups; the board edge; rule
/// areas that forbid tracks; and every hole, for new vias.
pub struct World {
    layers: Vec<(Vec<Ob>, HashMap<(i32, i32), Vec<usize>>)>,
    /// Items of each net by layer, for replacing a net's copper as it changes.
    by_net: BTreeMap<String, Vec<(usize, usize)>>,
    edge: Vec<(P, P)>,
    keepouts: Vec<(Vec<usize>, Vec<P>)>,
    /// (centre, hole radius, net) of every via and drilled pad.
    holes: Vec<(P, f64, String)>,
}

const CELL: f64 = 1.0;

fn cells(bb: (f64, f64, f64, f64)) -> impl Iterator<Item = (i32, i32)> {
    let (x0, y0, x1, y1) = ((bb.0 / CELL).floor() as i32, (bb.1 / CELL).floor() as i32, (bb.2 / CELL).floor() as i32, (bb.3 / CELL).floor() as i32);
    (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
}

pub(crate) fn pad_shape(p: &crate::board::Pad) -> Shape {
    let c = (p.x, p.y);
    match p.shape.as_str() {
        "circle" => Shape::Circle(c, p.w.max(p.h) / 2.0),
        "oval" => {
            let (long, short) = if p.w >= p.h { (p.w, p.h) } else { (p.h, p.w) };
            let half = (long - short) / 2.0;
            let d = if p.w >= p.h { crate::board::rotate(half, 0.0, p.rot) } else { crate::board::rotate(0.0, half, p.rot) };
            Shape::Seg((c.0 - d.0, c.1 - d.1), (c.0 + d.0, c.1 + d.1), short / 2.0)
        }
        "custom" => match p.prims {
            Some((x0, y0, x1, y1)) => {
                let (hx, hy) = (x0.abs().max(x1.abs()).max(p.w / 2.0), y0.abs().max(y1.abs()).max(p.h / 2.0));
                Shape::Rect(c, p.rot, hx, hy)
            }
            None => Shape::Rect(c, p.rot, p.w / 2.0, p.h / 2.0),
        },
        _ => Shape::Rect(c, p.rot, p.w / 2.0, p.h / 2.0),
    }
}

impl World {
    pub fn build(b: &Board, st: &Stack) -> World {
        let mut w = World { layers: (0..st.layers.len()).map(|_| (vec![], HashMap::new())).collect(), by_net: BTreeMap::new(), edge: vec![], keepouts: vec![], holes: vec![] };
        for t in &b.tracks {
            if let Some(l) = st.index(&t.layer) {
                w.add(l, &t.net, Shape::Seg((t.x0, t.y0), (t.x1, t.y1), t.width / 2.0));
            }
        }
        for a in &b.arcs {
            if let Some(l) = st.index(&a.layer) {
                for s in a.pts.windows(2) {
                    w.add(l, &a.net, Shape::Seg(s[0], s[1], a.width / 2.0));
                }
            }
        }
        for v in &b.vias {
            let ends: Vec<usize> = v.layers.iter().filter_map(|l| st.index(l)).collect();
            let (lo, hi) = (ends.iter().copied().min().unwrap_or(0), ends.iter().copied().max().unwrap_or(st.layers.len() - 1));
            for l in lo..=hi {
                w.add(l, &v.net, Shape::Circle((v.x, v.y), v.size / 2.0));
            }
            w.holes.push(((v.x, v.y), v.drill / 2.0, v.net.clone()));
        }
        for f in &b.footprints {
            for p in &f.pads {
                let sh = if p.kind == "np_thru_hole" { Shape::Circle((p.x, p.y), p.drill.map(|d| d.0.max(d.1)).unwrap_or(p.w) / 2.0) } else { pad_shape(p) };
                for (l, name) in st.layers.iter().enumerate() {
                    if p.kind == "np_thru_hole" || crate::route::pad_on_layer(p, name) {
                        w.add_fixed(l, &p.net, sh.clone());
                    }
                }
                if let Some(d) = p.drill {
                    w.holes.push(((p.x, p.y), d.0.max(d.1) / 2.0, p.net.clone()));
                }
            }
        }
        w.edge = b.outline.iter().map(|s| ((s.x0, s.y0), (s.x1, s.y1))).collect();
        for z in b.zones.iter().filter(|z| z.forbids_tracks && z.outline.len() >= 3) {
            let ls: Vec<usize> = (0..st.layers.len()).filter(|&k| z.layers.iter().any(|l| l == &st.layers[k] || l == "*.Cu")).collect();
            w.keepouts.push((ls, z.outline.clone()));
        }
        w
    }

    /// Adds a track or via (`replace` swaps them for a net's new copper); a pad goes in with `add_fixed`.
    fn add(&mut self, layer: usize, net: &str, shape: Shape) {
        let k = self.add_fixed(layer, net, shape);
        self.by_net.entry(net.to_string()).or_default().push((layer, k));
    }

    fn add_fixed(&mut self, layer: usize, net: &str, shape: Shape) -> usize {
        let (obs, grid) = &mut self.layers[layer];
        let k = obs.len();
        for c in cells(shape.bbox()) {
            grid.entry(c).or_default().push(k);
        }
        obs.push(Ob { net: net.to_string(), shape });
        k
    }

    /// Replace a net's tracks and vias with its copper as it now is (its pads stay).
    fn replace(&mut self, c: &Copper, st: &Stack) {
        let old = self.by_net.remove(&c.net).unwrap_or_default();
        for (l, k) in old {
            // a removed item stays in the list and leaves the grid
            let bb = self.layers[l].0[k].shape.bbox();
            for cl in cells(bb) {
                if let Some(v) = self.layers[l].1.get_mut(&cl) {
                    v.retain(|x| *x != k);
                }
            }
        }
        for s in &c.segs {
            if let Some(l) = st.index(&s.layer) {
                match &s.arc {
                    Some(pts) => {
                        for w in pts.windows(2) {
                            self.add(l, &c.net, Shape::Seg(w[0], w[1], s.width / 2.0));
                        }
                    }
                    None => self.add(l, &c.net, Shape::Seg(s.a, s.b, s.width / 2.0)),
                }
            }
        }
        for v in &c.vias {
            for l in v.lo..=v.hi {
                self.add(l, &c.net, Shape::Circle((v.x, v.y), v.size / 2.0));
            }
        }
    }

    /// Whether a segment of half width `hw` on a layer keeps `clr` from every other net's copper (`skip` nets
    /// aside), the edge's clearance from the outline, and out of rule areas that forbid tracks.
    fn clear(&self, a: P, b: P, hw: f64, layer: usize, skip: &[&str], clr: f64, edge_clr: f64, partner: Option<(&str, f64)>) -> bool {
        let (obs, grid) = &self.layers[layer];
        let reach = hw + clr.max(partner.map(|p| p.1).unwrap_or(0.0));
        let bb = (a.0.min(b.0) - reach, a.1.min(b.1) - reach, a.0.max(b.0) + reach, a.1.max(b.1) + reach);
        let mut seen = BTreeSet::new();
        for c in cells(bb) {
            for &k in grid.get(&c).map(|v| v.as_slice()).unwrap_or(&[]) {
                if !seen.insert(k) {
                    continue;
                }
                let o = &obs[k];
                if skip.contains(&o.net.as_str()) {
                    continue;
                }
                let need = match partner {
                    Some((pn, pc)) if pn == o.net => pc,
                    _ => clr,
                };
                if o.shape.to_seg(a, b) - hw < need - 1e-9 {
                    return false;
                }
            }
        }
        if self.edge.iter().any(|(p, q)| seg_seg(a, b, *p, *q) - hw < edge_clr - 1e-9) {
            return false;
        }
        for (ls, poly) in &self.keepouts {
            if ls.contains(&layer) && (point_in_poly(a, poly) || point_in_poly(b, poly) || (0..poly.len()).any(|i| seg_seg(a, b, poly[i], poly[(i + 1) % poly.len()]) < hw)) {
                return false;
            }
        }
        true
    }
}

/// Clearances and via sizes the tuner works to.
#[derive(Debug, Clone, Serialize)]
pub struct Rules {
    /// The board's own clearance (its rules), mm.
    pub board_clearance_mm: f64,
    /// What new copper keeps from other nets: the group's `tune.clearance_mm`, or the board's plus 0.01.
    pub clearance_mm: f64,
    pub edge_mm: f64,
    pub hole_to_hole_mm: f64,
    pub via_mm: f64,
    pub drill_mm: f64,
}

/// The board's own rules from its `.kicad_pro`: clearance (the larger of the rule and the Default class), copper to
/// edge, hole to hole, the Default class's via.
pub fn board_rules(board_path: &std::path::Path) -> Rules {
    let pro = std::fs::read_to_string(board_path.with_extension("kicad_pro")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let rule = |k: &str| pro.as_ref().and_then(|p| p["board"]["design_settings"]["rules"][k].as_f64());
    let class = |k: &str| pro.as_ref().and_then(|p| p["net_settings"]["classes"].as_array()?.iter().find(|c| c["name"] == "Default")?[k].as_f64());
    let clr = rule("min_clearance").unwrap_or(0.0).max(class("clearance").unwrap_or(0.0));
    let clr = if clr > 0.0 { clr } else { 0.2 };
    Rules {
        board_clearance_mm: clr,
        clearance_mm: clr + 0.01,
        edge_mm: rule("min_copper_edge_clearance").filter(|x| *x > 0.0).unwrap_or(0.3),
        hole_to_hole_mm: rule("min_hole_to_hole").filter(|x| *x > 0.0).unwrap_or(0.5),
        via_mm: class("via_diameter").filter(|x| *x > 0.0).unwrap_or(0.6),
        drill_mm: class("via_drill").filter(|x| *x > 0.0).unwrap_or(0.3),
    }
}

// --- the path as runs

/// A stretch of the path on one layer: its vertices and, between each two, the seg of `Copper::segs` it is (None
/// for part of a track or an arc, which the tuner leaves alone).
#[derive(Debug, Clone)]
struct Run {
    layer: usize,
    pts: Vec<P>,
    segs: Vec<Option<usize>>,
}

impl Run {
    fn regular(&self) -> bool {
        self.segs.iter().all(|s| s.is_some())
    }
}

fn polylen(p: &[P]) -> f64 {
    p.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn runs_of(c: &Copper, st: &Stack, g: &Graph, path: &length::Path) -> Vec<Run> {
    let mut runs: Vec<Run> = vec![];
    for (k, fwd) in &path.pieces {
        let pc = &g.pieces[*k];
        let s = &c.segs[pc.seg];
        let (a, b) = if *fwd { (pc.a, pc.b) } else { (pc.b, pc.a) };
        let l = st.index(&s.layer).unwrap_or(usize::MAX);
        let id = (pc.whole && s.arc.is_none()).then_some(pc.seg);
        match runs.last_mut() {
            Some(r) if r.layer == l && dist(*r.pts.last().unwrap(), a) <= length::JOIN_MM => {
                r.pts.push(b);
                r.segs.push(id);
            }
            _ => runs.push(Run { layer: l, pts: vec![a, b], segs: vec![id] }),
        }
    }
    runs
}

/// A member's copper and how to measure it.
struct Member<'a> {
    hop: length::Hop,
    c: Copper,
    b: &'a Board,
    st: &'a Stack,
}

impl Member<'_> {
    fn path(&self) -> Option<(Graph, length::Path)> {
        let g = Graph::build(&self.c, self.st, self.b);
        let p = g.shortest(&self.c, &length::end_pads(&self.c, &self.hop.from), &length::end_pads(&self.c, &self.hop.to))?;
        Some((g, p))
    }
    fn length(&self) -> Option<f64> {
        self.path().map(|(_, p)| p.mm)
    }
    fn runs(&self) -> Vec<Run> {
        match self.path() {
            Some((g, p)) => runs_of(&self.c, self.st, &g, &p),
            None => vec![],
        }
    }
    /// What meets a point on a layer: own track ends, vias and pads.
    fn degree(&self, q: P, layer: usize) -> (usize, usize, usize) {
        let name = &self.st.layers[layer];
        let segs = self.c.segs.iter().filter(|s| &s.layer == name && (dist(s.a, q) <= length::JOIN_MM || dist(s.b, q) <= length::JOIN_MM)).count();
        let vias = self.c.vias.iter().filter(|v| v.lo <= layer && layer <= v.hi && dist((v.x, v.y), q) <= v.size / 2.0 + 1e-3).count();
        let pads = self.c.pads.iter().filter(|p| p.on.contains(&layer) && in_pad(&self.b.footprints[p.fp].pads[p.pad], q)).count();
        (segs, vias, pads)
    }
    /// A vertex the path passes through with nothing else there: two tracks meet and nothing more.
    fn plain(&self, q: P, layer: usize) -> bool {
        self.degree(q, layer) == (2, 0, 0)
    }
    fn via_in_pad(&self, v: &ViaC) -> bool {
        self.c.pads.iter().any(|p| in_pad(&self.b.footprints[p.fp].pads[p.pad], (v.x, v.y)))
    }
}

/// Own copper of a member a new track must keep `SELF_CLEAR` from: everything but what joins at its two ends.
fn clear_of_self(c: &Copper, st: &Stack, b: &Board, pts: &[P], layer: usize, hw: f64, ends: (P, P), skip: &BTreeSet<usize>) -> bool {
    let near_end = |q: P| dist(q, ends.0) <= 0.06 + hw || dist(q, ends.1) <= 0.06 + hw;
    for w in pts.windows(2) {
        for (k, s) in c.segs.iter().enumerate() {
            if skip.contains(&k) || st.index(&s.layer) != Some(layer) || near_end(s.a) || near_end(s.b) {
                continue;
            }
            if seg_seg(w[0], w[1], s.a, s.b) - hw - s.width / 2.0 < SELF_CLEAR - 1e-9 {
                return false;
            }
        }
        for v in c.vias.iter().filter(|v| v.lo <= layer && layer <= v.hi) {
            if near_end((v.x, v.y)) {
                continue;
            }
            if point_seg_dist((v.x, v.y), w[0], w[1]) - hw - v.size / 2.0 < SELF_CLEAR - 1e-9 {
                return false;
            }
        }
        for p in c.pads.iter().filter(|p| p.on.contains(&layer)) {
            let pad = &b.footprints[p.fp].pads[p.pad];
            if near_end((pad.x, pad.y)) || in_pad(pad, ends.0) || in_pad(pad, ends.1) {
                continue;
            }
            if pad_shape(pad).to_seg(w[0], w[1]) - hw < SELF_CLEAR - 1e-9 {
                return false;
            }
        }
    }
    true
}

// --- serpentine survey (am3356-sbc's v0.2.0_meander_survey.py)

/// Bumps on a run: (i, j, excess) for vertices i..j over the chord from i to j, all on one side of it, between
/// segments in line with the chord going its way.
fn bumps(pts: &[P]) -> Vec<(usize, usize, f64)> {
    let n = pts.len();
    let dirn = |a: P, b: P| {
        let l = dist(a, b);
        (l > 1e-6).then(|| ((b.0 - a.0) / l, (b.1 - a.1) / l))
    };
    let mut out = vec![];
    let mut i = 0;
    while i + 1 < n {
        let d0 = if i > 0 { dirn(pts[i - 1], pts[i]) } else { dirn(pts[i], pts[i + 1]) };
        let mut found = None;
        for j in (i + 2)..n.min(i + 40) {
            let d1 = if j + 1 < n { dirn(pts[j], pts[j + 1]) } else { None };
            let (Some(chord), Some(d0)) = (dirn(pts[i], pts[j]), d0) else { continue };
            let par = |d: (f64, f64)| (d.0 * d0.1 - d.1 * d0.0).abs() <= 1e-3 && d.0 * d0.0 + d.1 * d0.1 >= 0.0;
            if !par(chord) || d1.is_some_and(|d| !par(d)) {
                continue;
            }
            let offs: Vec<f64> = pts[i + 1..j].iter().map(|p| (p.0 - pts[i].0) * -chord.1 + (p.1 - pts[i].1) * chord.0).collect();
            let (mn, mx) = offs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, c), o| (a.min(*o), c.max(*o)));
            if offs.is_empty() || mn.abs().max(mx.abs()) < 0.05 || (mn < -1e-4 && mx > 1e-4) {
                continue;
            }
            found = Some((i, j, polylen(&pts[i..=j]) - dist(pts[i], pts[j])));
            break;
        }
        match found {
            Some(f) => {
                out.push(f);
                i = f.1;
            }
            None => i += 1,
        }
    }
    out
}

/// A bump's vertices with their offsets from its chord scaled by k.
fn scaled(pts: &[P], i: usize, j: usize, k: f64) -> Vec<P> {
    let (a, c) = (pts[i], pts[j]);
    let l = dist(a, c);
    let (ux, uy) = ((c.0 - a.0) / l, (c.1 - a.1) / l);
    let mut out: Vec<P> = vec![];
    for p in &pts[i..=j] {
        let t = (p.0 - a.0) * ux + (p.1 - a.1) * uy;
        let f = (a.0 + ux * t, a.1 + uy * t);
        out.push(round6((f.0 + k * (p.0 - f.0), f.1 + k * (p.1 - f.1))));
    }
    *out.first_mut().unwrap() = a;
    *out.last_mut().unwrap() = c;
    simplify(&out)
}

/// A polyline without points within 5 µm of the one before (they would read as a junction) or on the line
/// between their neighbours; its ends kept.
fn simplify(pts: &[P]) -> Vec<P> {
    let mut v: Vec<P> = vec![pts[0]];
    for (k, p) in pts.iter().enumerate().skip(1) {
        if dist(*v.last().unwrap(), *p) > length::JOIN_MM || k == pts.len() - 1 {
            if k == pts.len() - 1 && v.len() > 1 && dist(*v.last().unwrap(), *p) <= length::JOIN_MM {
                v.pop();
            }
            v.push(*p);
        }
    }
    let mut out: Vec<P> = vec![v[0]];
    for k in 1..v.len() {
        if k + 1 < v.len() && point_seg_dist(v[k], *out.last().unwrap(), v[k + 1]) < 1e-4 {
            continue;
        }
        out.push(v[k]);
    }
    out
}

// --- serpentines to add (am3356-sbc's v0.2.0_ddr_tune.py)

/// A polyline from p0 to p1 with k chamfered bumps of height h starting t0 along it, each a wide at the top with gb
/// between bumps, on side ±1.
fn bump_poly(p0: P, p1: P, t0: f64, k: usize, h: f64, a: f64, gb: f64, side: f64, ch: f64) -> Vec<P> {
    let l = dist(p0, p1);
    let (ux, uy) = ((p1.0 - p0.0) / l, (p1.1 - p0.1) / l);
    let (nx, ny) = (-uy * side, ux * side);
    let at = |t: f64, o: f64| round6((p0.0 + ux * t + nx * o, p0.1 + uy * t + ny * o));
    let mut pts = vec![p0];
    let mut t = t0;
    for _ in 0..k {
        pts.extend([at(t, 0.0), at(t + ch, ch), at(t + ch, h - ch), at(t + 2.0 * ch, h), at(t + a, h), at(t + a + ch, h - ch), at(t + a + ch, ch), at(t + a + 2.0 * ch, 0.0)]);
        t += a + 2.0 * ch + gb;
    }
    pts.push(p1);
    pts.dedup_by(|x, y| dist(*x, *y) < 1e-6);
    pts
}

/// The miter offset of a polyline by d, left of its direction positive.
fn offset_poly(pts: &[P], d: f64) -> Vec<P> {
    let segs: Vec<(P, P)> = pts.windows(2).map(|w| {
        let l = dist(w[0], w[1]);
        let (nx, ny) = (-(w[1].1 - w[0].1) / l, (w[1].0 - w[0].0) / l);
        ((w[0].0 + nx * d, w[0].1 + ny * d), (w[1].0 + nx * d, w[1].1 + ny * d))
    }).collect();
    let mut out = vec![segs[0].0];
    for w in segs.windows(2) {
        let ((a1, a2), (b1, b2)) = (w[0], w[1]);
        let (dax, day, dbx, dby) = (a2.0 - a1.0, a2.1 - a1.1, b2.0 - b1.0, b2.1 - b1.1);
        let den = dax * dby - day * dbx;
        if den.abs() < 1e-12 {
            out.push(a2);
            continue;
        }
        let t = ((b1.0 - a1.0) * dby - (b1.1 - a1.1) * dbx) / den;
        out.push((a1.0 + dax * t, a1.1 + day * t));
    }
    out.push(segs[segs.len() - 1].1);
    out.into_iter().map(round6).collect()
}

/// Bump counts and heights for `usable` mm of straight track: first those that add `aim` mm exactly, lowest bumps
/// first; then any that add between `least` and `most` (the member lands in its window), nearest `aim` first; then
/// any that add less than `least`, largest first, for another segment to finish.
fn options(usable: f64, least: f64, aim: f64, most: f64, a: f64, gb: f64, ch: f64, hmin: f64, hmax: f64) -> (Vec<(usize, f64)>, f64) {
    let pitch = a + 2.0 * ch + gb;
    let kmax = ((usable + gb) / pitch).floor().max(0.0) as usize;
    let corr = ch * (8.0 - 4.0 * 2f64.sqrt());
    let (mut full, mut within, mut part) = (vec![], vec![], vec![]);
    for k in (1..=kmax).rev() {
        let h = (aim / k as f64 + corr) / 2.0;
        if hmin <= h && h <= hmax {
            full.push((k, h, aim));
        }
        let mut hh = hmax;
        while hh >= hmin - 1e-9 {
            let g = k as f64 * (2.0 * hh - corr);
            if least <= g && g <= most {
                within.push((k, hh, g));
            } else if (0.15..least).contains(&g) {
                part.push((k, hh, g));
            }
            hh -= 0.05;
        }
    }
    full.sort_by(|x, y| x.1.total_cmp(&y.1));
    within.sort_by(|x, y| (x.2 - aim).abs().total_cmp(&(y.2 - aim).abs()));
    part.sort_by(|x, y| y.2.total_cmp(&x.2));
    (full.into_iter().chain(within).chain(part).map(|o| (o.0, o.1)).collect(), pitch)
}

// --- the grid router (am3356-sbc's v0.2.0_ddr_reroute.py)

struct Grid {
    x0: f64,
    y0: f64,
    nx: usize,
    ny: usize,
}

impl Grid {
    fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Grid {
        Grid { x0, y0, nx: ((x1 - x0) / GRID).ceil() as usize + 1, ny: ((y1 - y0) / GRID).ceil() as usize + 1 }
    }
    fn ij(&self, p: P) -> (usize, usize) {
        (((p.0 - self.x0) / GRID).round().clamp(0.0, (self.nx - 1) as f64) as usize, ((p.1 - self.y0) / GRID).round().clamp(0.0, (self.ny - 1) as f64) as usize)
    }
    fn xy(&self, i: usize, j: usize) -> P {
        (self.x0 + i as f64 * GRID, self.y0 + j as f64 * GRID)
    }
    /// Marks every cell whose centre is nearer than `r` to the shape's copper.
    fn mark(&self, m: &mut [bool], s: &Shape, r: f64) {
        let bb = s.bbox();
        let i0 = (((bb.0 - r - self.x0) / GRID).floor().max(0.0) as usize).min(self.nx);
        let i1 = (((bb.2 + r - self.x0) / GRID).ceil().max(0.0) as usize + 1).min(self.nx);
        let j0 = (((bb.1 - r - self.y0) / GRID).floor().max(0.0) as usize).min(self.ny);
        let j1 = (((bb.3 + r - self.y0) / GRID).ceil().max(0.0) as usize + 1).min(self.ny);
        for j in j0..j1 {
            for i in i0..i1 {
                if !m[j * self.nx + i] && s.to_point(self.xy(i, j)) < r {
                    m[j * self.nx + i] = true;
                }
            }
        }
    }
}

/// A route found on the grid: runs of (layer index into the tune layers, points).
type Route = Vec<(usize, Vec<P>)>;

struct Router<'a> {
    g: Grid,
    /// Per tune layer, cells a track's centre may not be on.
    trk: Vec<Vec<bool>>,
    via: Vec<bool>,
    layers: &'a [usize],
    st: &'a Stack,
}

impl Router<'_> {
    fn search(&self, src: &[(usize, (usize, usize))], dst: &[(usize, (usize, usize))]) -> Option<Vec<(usize, usize, usize)>> {
        let (nx, ny, nl) = (self.g.nx, self.g.ny, self.layers.len());
        let nyx = nx * ny;
        let mut d = vec![f64::INFINITY; nl * nyx];
        let mut par = vec![u32::MAX; nl * nyx];
        let goal: BTreeSet<usize> = dst.iter().map(|(l, (i, j))| l * nyx + j * nx + i).collect();
        let (tx, ty) = (dst[0].1.0 as f64, dst[0].1.1 as f64);
        let h = |i: usize, j: usize| {
            let (dx, dy) = ((i as f64 - tx).abs(), (j as f64 - ty).abs());
            (dx.max(dy) + (2f64.sqrt() - 1.0) * dx.min(dy)) * GRID
        };
        let mut heap = BinaryHeap::new();
        for (l, (i, j)) in src {
            let k = l * nyx + j * nx + i;
            d[k] = 0.0;
            heap.push(std::cmp::Reverse((h(*i, *j).to_bits(), k)));
        }
        let zl: Vec<f64> = self.layers.iter().map(|l| self.st.z[*l]).collect();
        let nb: [(i64, i64, f64); 8] = [(1, 0, 1.0), (-1, 0, 1.0), (0, 1, 1.0), (0, -1, 1.0), (1, 1, 2f64.sqrt()), (1, -1, 2f64.sqrt()), (-1, 1, 2f64.sqrt()), (-1, -1, 2f64.sqrt())];
        let mut hit = None;
        while let Some(std::cmp::Reverse((_, k))) = heap.pop() {
            if goal.contains(&k) {
                hit = Some(k);
                break;
            }
            let (l, r) = (k / nyx, k % nyx);
            let (j, i) = (r / nx, r % nx);
            let dk = d[k];
            let mut relax = |kk: usize, nd: f64, ii: usize, jj: usize, heap: &mut BinaryHeap<std::cmp::Reverse<(u64, usize)>>| {
                if nd < d[kk] {
                    d[kk] = nd;
                    par[kk] = k as u32;
                    heap.push(std::cmp::Reverse(((nd + h(ii, jj)).to_bits(), kk)));
                }
            };
            for (dx, dy, c) in nb {
                let (ii, jj) = (i as i64 + dx, j as i64 + dy);
                if ii < 0 || jj < 0 || ii >= nx as i64 || jj >= ny as i64 {
                    continue;
                }
                let (ii, jj) = (ii as usize, jj as usize);
                let rr = jj * nx + ii;
                if !self.trk[l][rr] {
                    relax(l * nyx + rr, dk + c * GRID, ii, jj, &mut heap);
                }
            }
            if !self.via[r] {
                for m in 0..nl {
                    if m != l && !self.trk[m][r] {
                        relax(m * nyx + r, dk + VIA_PENALTY + (zl[l] - zl[m]).abs(), i, j, &mut heap);
                    }
                }
            }
        }
        let mut k = hit?;
        let mut out = vec![];
        loop {
            let (l, r) = (k / nyx, k % nyx);
            out.push((l, r % nx, r / nx));
            if par[k] == u32::MAX {
                break;
            }
            k = par[k] as usize;
        }
        out.reverse();
        Some(out)
    }

    fn los(&self, l: usize, a: (usize, usize), c: (usize, usize)) -> bool {
        let n = ((a.0 as i64 - c.0 as i64).abs().max((a.1 as i64 - c.1 as i64).abs()) * 2 + 1) as usize;
        (0..=n).all(|s| {
            let t = s as f64 / n as f64;
            let i = (a.0 as f64 + (c.0 as f64 - a.0 as f64) * t).round() as usize;
            let j = (a.1 as f64 + (c.1 as f64 - a.1 as f64) * t).round() as usize;
            !self.trk[l][j * self.g.nx + i]
        })
    }

    /// The grid path as runs per layer, each pulled straight where the line of sight is clear.
    fn smooth(&self, path: &[(usize, usize, usize)]) -> Route {
        let mut runs: Vec<Vec<(usize, usize, usize)>> = vec![];
        for p in path {
            match runs.last_mut() {
                Some(r) if r[0].0 == p.0 => r.push(*p),
                _ => runs.push(vec![*p]),
            }
        }
        runs.into_iter().map(|run| {
            let l = run[0].0;
            let pts: Vec<(usize, usize)> = run.iter().map(|p| (p.1, p.2)).collect();
            let mut keep = vec![pts[0]];
            let mut i = 0;
            while i + 1 < pts.len() {
                let mut j = pts.len() - 1;
                while j > i + 1 && !self.los(l, pts[i], pts[j]) {
                    j -= 1;
                }
                keep.push(pts[j]);
                i = j;
            }
            (l, keep.into_iter().map(|q| round6(self.g.xy(q.0, q.1))).collect())
        }).collect()
    }
}

// --- the tuner

/// What was done to one member.
#[derive(Debug, Clone, Serialize)]
pub struct MemberResult {
    pub group: String,
    pub member: String,
    pub before_mm: Option<f64>,
    pub after_mm: Option<f64>,
    /// The window it was aimed into (the group's, narrowed by the margin).
    pub window_mm: (f64, f64),
    /// What its new copper keeps from other nets' copper: its group's `tune.clearance_mm`, or `rules.clearance_mm`.
    pub clearance_mm: f64,
    pub done: Vec<String>,
    /// In the window now.
    pub ok: bool,
}

#[derive(Debug, Serialize)]
pub struct Report {
    /// The board's rules; each member's `clearance_mm` is what its group was tuned with.
    pub rules: Rules,
    pub members: Vec<MemberResult>,
    /// Members still outside their window.
    pub outside: Vec<String>,
    /// Members left alone and why (paths through parts, groups with no reference or window).
    pub skipped: Vec<String>,
    pub ops: Vec<crate::edit::Op>,
    pub edit: Vec<String>,
    pub fixed: Vec<String>,
    pub regressions: Vec<String>,
    pub allowed: Vec<String>,
    pub drc_total_before: usize,
    pub drc_total_after: usize,
    pub written: Option<String>,
}

pub struct Opts<'a> {
    pub nets: &'a [String],
    pub unlock: bool,
}

struct Tuner<'a> {
    b: &'a Board,
    st: &'a Stack,
    world: World,
    rules: Rules,
    unlock: bool,
    /// Each member's copper as tuned so far, by net.
    tuned: BTreeMap<String, Copper>,
}

impl<'a> Tuner<'a> {
    fn member(&self, hop: &length::Hop) -> Member<'a> {
        let c = self.tuned.get(&hop.net).cloned().unwrap_or_else(|| Copper::of(self.b, self.st, &hop.net));
        Member { hop: hop.clone(), c, b: self.b, st: self.st }
    }

    fn keep(&mut self, m: &Member) {
        self.world.replace(&m.c, self.st);
        self.tuned.insert(m.c.net.clone(), m.c.clone());
    }

    fn may_change(&self, m: &Member, segs: &[usize], vias: &[usize]) -> bool {
        self.unlock || (segs.iter().all(|s| !m.c.segs[*s].locked) && vias.iter().all(|v| !m.c.vias[*v].locked))
    }

    fn clear_poly(&self, pts: &[P], layer: usize, hw: f64, net: &str, clr: f64) -> bool {
        pts.windows(2).all(|w| self.world.clear(w[0], w[1], hw, layer, &[net], clr, self.rules.edge_mm, None))
    }

    /// Replace segs (indexes into the member's copper) by a polyline on a layer.
    fn replace_segs(m: &mut Member, gone: &[usize], gone_vias: &[usize], pts: &[P], layer: &str, width: f64, locked: bool) {
        let mut gs: Vec<usize> = gone.to_vec();
        gs.sort();
        gs.dedup();
        for k in gs.into_iter().rev() {
            m.c.segs.remove(k);
        }
        let mut gv: Vec<usize> = gone_vias.to_vec();
        gv.sort();
        gv.dedup();
        for k in gv.into_iter().rev() {
            m.c.vias.remove(k);
        }
        for w in pts.windows(2) {
            if dist(w[0], w[1]) > 1e-6 {
                m.c.segs.push(Seg { a: w[0], b: w[1], layer: layer.to_string(), width, arc: None, track: None, locked });
            }
        }
    }

    /// Lower the member's bumps by `remove` mm; returns what was removed.
    fn shrink(&mut self, m: &mut Member, remove: f64) -> f64 {
        let mut done = 0.0;
        let mut blocked: BTreeSet<(usize, (i64, i64), (i64, i64))> = BTreeSet::new();
        let key = |p: P| ((p.0 * 1e4).round() as i64, (p.1 * 1e4).round() as i64);
        while remove - done > 0.01 {
            let mut best: Option<(Run, usize, usize, f64)> = None;
            for run in m.runs() {
                if !run.regular() {
                    continue;
                }
                for (i, j, ex) in bumps(&run.pts) {
                    if blocked.contains(&(run.layer, key(run.pts[i]), key(run.pts[j]))) {
                        continue;
                    }
                    let segs: Vec<usize> = run.segs[i..j].iter().map(|s| s.unwrap()).collect();
                    if !(i + 1..j).all(|v| m.plain(run.pts[v], run.layer)) || !self.may_change(m, &segs, &[]) {
                        continue;
                    }
                    if best.as_ref().is_none_or(|b| ex > b.3) {
                        best = Some((run.clone(), i, j, ex));
                    }
                }
            }
            let Some((run, i, j, ex)) = best else { break };
            let old = polylen(&run.pts[i..=j]);
            let want = (remove - done).min(ex);
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..40 {
                let k = (lo + hi) / 2.0;
                if old - polylen(&scaled(&run.pts, i, j, k)) > want { lo = k } else { hi = k }
            }
            let segs: Vec<usize> = run.segs[i..j].iter().map(|s| s.unwrap()).collect();
            let (w, locked) = (m.c.segs[segs[0]].width, segs.iter().any(|s| m.c.segs[*s].locked));
            let mut k = hi;
            let mut got = None;
            while k < 0.999 {
                let poly = scaled(&run.pts, i, j, k);
                if self.clear_poly(&poly, run.layer, w / 2.0, &m.c.net, self.rules.clearance_mm) {
                    got = Some(poly);
                    break;
                }
                k += 0.05;
            }
            let Some(poly) = got else {
                blocked.insert((run.layer, key(run.pts[i]), key(run.pts[j])));
                continue;
            };
            let gain = old - polylen(&poly);
            let layer = self.st.layers[run.layer].clone();
            Self::replace_segs(m, &segs, &[], &poly, &layer, w, locked);
            done += gain;
            if gain < 0.01 {
                break;
            }
        }
        done
    }

    /// One straight shortcut that lands the member in [lo, hi], nearest `aim` first.
    fn shortcut(&mut self, m: &mut Member, lo: f64, hi: f64, aim: f64) -> Option<(f64, String)> {
        let l0 = m.length()?;
        let runs = m.runs();
        // (predicted length, run a, vertex i, run c, vertex j)
        let mut cands: Vec<(f64, usize, usize, usize, usize)> = vec![];
        for (ri, r) in runs.iter().enumerate().filter(|(_, r)| r.regular()) {
            let mut cum = vec![0.0];
            for w in r.pts.windows(2) {
                cum.push(cum.last().unwrap() + dist(w[0], w[1]));
            }
            for i in 0..r.pts.len() {
                for j in i + 2..r.pts.len() {
                    let red = (cum[j] - cum[i]) - dist(r.pts[i], r.pts[j]);
                    if red > 0.02 {
                        cands.push((l0 - red, ri, i, ri, j));
                    }
                }
            }
        }
        for ra in 0..runs.len().saturating_sub(2) {
            let (a, bb, c) = (&runs[ra], &runs[ra + 1], &runs[ra + 2]);
            if a.layer != c.layer || a.layer == bb.layer || !a.regular() || !bb.regular() || !c.regular() {
                continue;
            }
            let barrel = 2.0 * self.st.gap(a.layer, bb.layer);
            let mid = polylen(&bb.pts) + barrel;
            for i in 0..a.pts.len() {
                for j in 0..c.pts.len() {
                    let red = polylen(&a.pts[i..]) + mid + polylen(&c.pts[..=j]) - dist(a.pts[i], c.pts[j]);
                    cands.push((l0 - red, ra, i, ra + 2, j));
                }
            }
        }
        cands.retain(|c| lo + 0.03 <= c.0 && c.0 <= hi - 0.03);
        cands.sort_by(|x, y| (x.0 - aim).abs().total_cmp(&(y.0 - aim).abs()).then((x.1, x.2, x.3, x.4).cmp(&(y.1, y.2, y.3, y.4))));
        for (_, ra, i, rc, j) in cands.into_iter().take(REROUTE_TRIES) {
            let (a, c) = (&runs[ra], &runs[rc]);
            let (p, q) = (a.pts[i], c.pts[j]);
            let mut segs: Vec<usize> = vec![];
            let mut vias: Vec<usize> = vec![];
            let mut inner: Vec<(P, usize)> = vec![];
            if ra == rc {
                segs.extend(a.segs[i..j].iter().map(|s| s.unwrap()));
                inner.extend((i + 1..j).map(|v| (a.pts[v], a.layer)));
            } else {
                let bb = &runs[ra + 1];
                segs.extend(a.segs[i..].iter().map(|s| s.unwrap()));
                segs.extend(bb.segs.iter().map(|s| s.unwrap()));
                segs.extend(c.segs[..j].iter().map(|s| s.unwrap()));
                inner.extend((i + 1..a.pts.len() - 1).map(|v| (a.pts[v], a.layer)));
                inner.extend((1..bb.pts.len() - 1).map(|v| (bb.pts[v], bb.layer)));
                inner.extend((1..j).map(|v| (c.pts[v], c.layer)));
                // the two vias of the excursion, neither in a pad nor joining anything else
                let at = |q: P| m.c.vias.iter().position(|v| dist((v.x, v.y), q) <= v.size / 2.0 + 1e-3);
                let (Some(v1), Some(v2)) = (at(*a.pts.last().unwrap()), at(c.pts[0])) else { continue };
                if v1 == v2 || m.via_in_pad(&m.c.vias[v1]) || m.via_in_pad(&m.c.vias[v2]) {
                    continue;
                }
                let only_path = |v: usize| {
                    let vv = &m.c.vias[v];
                    m.c.segs.iter().filter(|s| dist(s.a, (vv.x, vv.y)) <= vv.size / 2.0 + 1e-3 || dist(s.b, (vv.x, vv.y)) <= vv.size / 2.0 + 1e-3).count() == 2
                };
                if !only_path(v1) || !only_path(v2) {
                    continue;
                }
                vias.extend([v1, v2]);
            }
            if !inner.iter().all(|(q, l)| m.plain(*q, *l)) || !self.may_change(m, &segs, &vias) {
                continue;
            }
            let (w, locked) = (m.c.segs[segs[0]].width, segs.iter().any(|s| m.c.segs[*s].locked) || vias.iter().any(|v| m.c.vias[*v].locked));
            if !self.clear_poly(&[p, q], a.layer, w / 2.0, &m.c.net, self.rules.clearance_mm) {
                continue;
            }
            let mut skip: BTreeSet<usize> = segs.iter().copied().collect();
            skip.extend(m.c.segs.iter().enumerate().filter(|(_, s)| s.layer != self.st.layers[a.layer]).map(|(k, _)| k));
            if !clear_of_self(&m.c, self.st, self.b, &[p, q], a.layer, w / 2.0, (p, q), &skip) {
                continue;
            }
            let save = m.c.clone();
            let layer = self.st.layers[a.layer].clone();
            Self::replace_segs(m, &segs, &vias, &[p, q], &layer, w, locked);
            match m.length() {
                Some(l1) if lo <= l1 && l1 <= hi => return Some((l1, if ra == rc { "shortcut within a run".into() } else { "shortcut across a layer excursion, two vias removed".into() })),
                _ => m.c = save,
            }
        }
        None
    }

    /// Takes up one stretch of the path and routes it again on the grid; kept when the length lands in [lo, hi].
    fn reroute(&mut self, m: &mut Member, lo: f64, hi: f64, layers: &[usize]) -> Option<(f64, String)> {
        let l0 = m.length()?;
        let runs = m.runs();
        if runs.iter().any(|r| !r.regular()) || layers.is_empty() {
            return None;
        }
        // every vertex of the path in order, with its position along it
        let mut verts: Vec<(usize, usize)> = vec![];
        let mut pos: Vec<f64> = vec![];
        for (ri, r) in runs.iter().enumerate() {
            for vi in 0..r.pts.len() {
                let x = match verts.last() {
                    None => 0.0,
                    Some(&(pr, pv)) if pr == ri => pos.last().unwrap() + dist(runs[ri].pts[vi], runs[pr].pts[pv]),
                    Some(&(pr, _)) => pos.last().unwrap() + self.st.gap(runs[pr].layer, r.layer),
                };
                verts.push((ri, vi));
                pos.push(x);
            }
        }
        let pt = |k: usize| runs[verts[k].0].pts[verts[k].1];
        let mut cands: Vec<(f64, usize, usize)> = vec![];
        for a in 0..verts.len() {
            for c in a + 2..verts.len() {
                let pot = (pos[c] - pos[a]) - dist(pt(a), pt(c));
                if pot >= l0 - hi + 0.05 {
                    cands.push((pot, a, c));
                }
            }
        }
        cands.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        let w = m.c.segs.first().map(|s| s.width).unwrap_or(0.1);
        let (vsize, vdrill) = m.c.vias.first().map(|v| (v.size, v.drill)).unwrap_or((self.rules.via_mm, self.rules.drill_mm));
        let via_at = |c: &Copper, q: P| c.vias.iter().position(|v| dist((v.x, v.y), q) <= 0.05);
        for (_, a, c) in cands.into_iter().take(REROUTE_TRIES) {
            let ((ra, ia), (rc, ic)) = (verts[a], verts[c]);
            let (p, q) = (pt(a), pt(c));
            let mut segs: Vec<usize> = vec![];
            let mut vias: Vec<usize> = vec![];
            let mut inner: Vec<(P, usize)> = vec![];
            if ra == rc {
                segs.extend(runs[ra].segs[ia..ic].iter().map(|s| s.unwrap()));
                inner.extend((ia + 1..ic).map(|v| (runs[ra].pts[v], runs[ra].layer)));
            } else {
                segs.extend(runs[ra].segs[ia..].iter().map(|s| s.unwrap()));
                inner.extend((ia + 1..runs[ra].pts.len()).map(|v| (runs[ra].pts[v], runs[ra].layer)));
                for r in &runs[ra + 1..rc] {
                    segs.extend(r.segs.iter().map(|s| s.unwrap()));
                    inner.extend(r.pts.iter().map(|q| (*q, r.layer)));
                }
                segs.extend(runs[rc].segs[..ic].iter().map(|s| s.unwrap()));
                inner.extend((0..ic).map(|v| (runs[rc].pts[v], runs[rc].layer)));
                let mut bad = false;
                for r in &runs[ra..rc] {
                    if let Some(v) = via_at(&m.c, *r.pts.last().unwrap()) {
                        if m.via_in_pad(&m.c.vias[v]) {
                            bad = true;
                        }
                        vias.push(v);
                    }
                }
                if bad {
                    continue;
                }
            }
            // a via at an inner vertex is one of the stretch's own; anything else there must be plain
            let own_via = |q: P| vias.iter().any(|v| dist((m.c.vias[*v].x, m.c.vias[*v].y), q) <= 0.05);
            if !inner.iter().all(|(q, l)| own_via(*q) || m.plain(*q, *l)) || !self.may_change(m, &segs, &vias) {
                continue;
            }
            let locked = segs.iter().any(|s| m.c.segs[*s].locked) || vias.iter().any(|v| m.c.vias[*v].locked);
            let save = m.c.clone();
            Self::replace_segs(m, &segs, &vias, &[], "", w, locked);
            let keep_p = via_at(&m.c, p).is_some();
            let keep_q = via_at(&m.c, q).is_some();
            let Some(route) = self.grid_route(m, p, q, if keep_p { layers.to_vec() } else { layers.iter().copied().filter(|l| *l == runs[ra].layer).collect() }, if keep_q { layers.to_vec() } else { layers.iter().copied().filter(|l| *l == runs[rc].layer).collect() }, layers, w, (vsize, vdrill)) else {
                m.c = save;
                continue;
            };
            // the route's copper, with a via at each change of layer; each run and via is checked against the
            // group's clearance off the grid too, since the grid rounds (review 30, 3)
            let mut clear = true;
            for (k, (li, pts)) in route.iter().enumerate() {
                let mut pts = pts.clone();
                if k == 0 {
                    pts[0] = p;
                }
                if k == route.len() - 1 {
                    *pts.last_mut().unwrap() = q;
                }
                let name = self.st.layers[layers[*li]].clone();
                clear &= self.clear_poly(&pts, layers[*li], w / 2.0, &m.c.net, self.rules.clearance_mm);
                for s in pts.windows(2) {
                    if dist(s[0], s[1]) > 1e-6 {
                        m.c.segs.push(Seg { a: s[0], b: s[1], layer: name.clone(), width: w, arc: None, track: None, locked });
                    }
                }
                if k + 1 < route.len() {
                    let at = *pts.last().unwrap();
                    if via_at(&m.c, at).is_none() {
                        clear &= (0..self.st.layers.len()).all(|l| self.world.clear(at, at, vsize / 2.0, l, &[&m.c.net], self.rules.clearance_mm, self.rules.edge_mm, None));
                        m.c.vias.push(ViaC { x: at.0, y: at.1, size: vsize, drill: vdrill, lo: 0, hi: self.st.layers.len() - 1, via: None, locked });
                    }
                }
            }
            if !clear {
                m.c = save;
                continue;
            }
            match m.length() {
                Some(l1) if lo <= l1 && l1 <= hi => return Some((l1, format!("local reroute of a {:.2} mm stretch", pos[c] - pos[a]))),
                _ => m.c = save,
            }
        }
        None
    }

    fn grid_route(&self, m: &Member, p: P, q: P, lp: Vec<usize>, lq: Vec<usize>, layers: &[usize], w: f64, (vsize, vdrill): (f64, f64)) -> Option<Route> {
        if lp.is_empty() || lq.is_empty() {
            return None;
        }
        let g = Grid::new(p.0.min(q.0) - 3.0, p.1.min(q.1) - 3.0, p.0.max(q.0) + 3.0, p.1.max(q.1) + 3.0);
        let n = g.nx * g.ny;
        if n > 4_000_000 {
            return None;
        }
        let hw = w / 2.0;
        // the group's clearance, as the other steps keep (review 30, 3), plus the grid's rounding
        let clr = self.rules.clearance_mm + GRID_MARGIN;
        let mut trk = vec![vec![false; n]; layers.len()];
        let mut via = vec![false; n];
        let bb = (g.x0, g.y0, g.x0 + g.nx as f64 * GRID, g.y0 + g.ny as f64 * GRID);
        let vr = vsize / 2.0;
        for (l, (obs, grid)) in self.world.layers.iter().enumerate() {
            let tl = layers.iter().position(|x| *x == l);
            let mut seen = BTreeSet::new();
            for c in cells(bb) {
                for &k in grid.get(&c).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if !seen.insert(k) {
                        continue;
                    }
                    let o = &obs[k];
                    if o.net == m.c.net {
                        continue;
                    }
                    if let Some(t) = tl {
                        g.mark(&mut trk[t], &o.shape, clr + hw);
                    }
                    g.mark(&mut via, &o.shape, clr + vr);
                }
            }
        }
        // the member's own copper left in place: kept clear of, away from the two ends
        let near_end = |x: P| dist(x, p) <= 0.3 || dist(x, q) <= 0.3;
        for s in &m.c.segs {
            if let (Some(l), false) = (self.st.index(&s.layer), near_end(s.a) || near_end(s.b)) {
                if let Some(t) = layers.iter().position(|x| *x == l) {
                    g.mark(&mut trk[t], &Shape::Seg(s.a, s.b, s.width / 2.0), SELF_CLEAR + hw);
                }
                g.mark(&mut via, &Shape::Seg(s.a, s.b, s.width / 2.0), SELF_CLEAR + vr);
            }
        }
        // vias apart by the hole-to-hole rule, every net's (the member's own too)
        for (c, r, _) in &self.world.holes {
            g.mark(&mut via, &Shape::Circle(*c, *r), self.rules.hole_to_hole_mm + vdrill / 2.0);
        }
        for v in &m.c.vias {
            g.mark(&mut via, &Shape::Circle((v.x, v.y), v.drill / 2.0), self.rules.hole_to_hole_mm + vdrill / 2.0);
        }
        // the board edge
        for j in 0..g.ny {
            for i in 0..g.nx {
                let x = g.xy(i, j);
                let de = self.world.edge.iter().map(|(a, c)| point_seg_dist(x, *a, *c)).fold(f64::INFINITY, f64::min);
                if de < self.rules.edge_mm + hw {
                    for t in trk.iter_mut() {
                        t[j * g.nx + i] = true;
                    }
                }
                if de < self.rules.edge_mm + vr {
                    via[j * g.nx + i] = true;
                }
            }
        }
        for (ls, poly) in &self.world.keepouts {
            for j in 0..g.ny {
                for i in 0..g.nx {
                    let x = g.xy(i, j);
                    if point_in_poly(x, poly) {
                        for (t, l) in layers.iter().enumerate() {
                            if ls.contains(l) {
                                trk[t][j * g.nx + i] = true;
                            }
                        }
                        via[j * g.nx + i] = true;
                    }
                }
            }
        }
        let (ip, iq) = (g.ij(p), g.ij(q));
        for t in trk.iter_mut() {
            t[ip.1 * g.nx + ip.0] = false;
            t[iq.1 * g.nx + iq.0] = false;
        }
        let tl = |ls: &[usize]| ls.iter().filter_map(|l| layers.iter().position(|x| x == l)).collect::<Vec<_>>();
        let src: Vec<(usize, (usize, usize))> = tl(&lp).into_iter().map(|l| (l, ip)).collect();
        let dst: Vec<(usize, (usize, usize))> = tl(&lq).into_iter().map(|l| (l, iq)).collect();
        if src.is_empty() || dst.is_empty() {
            return None;
        }
        let r = Router { g, trk, via, layers, st: self.st };
        let path = r.search(&src, &dst)?;
        Some(r.smooth(&path))
    }

    /// Adds up to `need` mm to one straight segment with bumps; returns the gain.
    fn lengthen_single(&mut self, m: &mut Member, seg: usize, need: (f64, f64, f64), hmax: f64) -> f64 {
        let s = m.c.segs[seg].clone();
        let Some(layer) = self.st.index(&s.layer) else { return 0.0 };
        let (p0, p1) = (s.a, s.b);
        let l = dist(p0, p1);
        let (w, ch) = (s.width, s.width);
        let (a, gb) = (4.0 * w, 2.0 * w);
        let (opts, pitch) = options(l - 0.5, need.0, need.1, need.2, a, gb, ch, 2.0 * ch + 0.05, hmax);
        let skip: BTreeSet<usize> = [seg].into();
        for (k, h) in opts {
            let t0 = (l - (k as f64 * pitch - gb)) / 2.0;
            for side in [1.0, -1.0] {
                let pts = bump_poly(p0, p1, t0, k, h, a, gb, side, ch);
                if self.clear_poly(&pts, layer, w / 2.0, &m.c.net, self.rules.clearance_mm) && clear_of_self(&m.c, self.st, self.b, &pts, layer, w / 2.0, (p0, p1), &skip) {
                    let gain = polylen(&pts) - l;
                    Self::replace_segs(m, &[seg], &[], &pts, &s.layer, w, s.locked);
                    return gain;
                }
            }
        }
        0.0
    }

    /// Coupled bumps on a segment of `m` and the partner's parallel segment; returns the gain (both gain it).
    fn lengthen_pair(&mut self, m: &mut Member, pm: &mut Member, seg: usize, need: (f64, f64, f64), hmax: f64) -> f64 {
        let s = m.c.segs[seg].clone();
        let Some(layer) = self.st.index(&s.layer) else { return 0.0 };
        let (p0, p1) = (s.a, s.b);
        let l = dist(p0, p1);
        if l < 1e-6 {
            return 0.0;
        }
        let (ux, uy) = ((p1.0 - p0.0) / l, (p1.1 - p0.1) / l);
        // the partner's parallel segment beside it, 0.1 to 0.4 mm away, sharing over 1 mm
        let mut best: Option<(usize, f64, f64, f64, bool)> = None;
        for (k, t) in pm.c.segs.iter().enumerate() {
            // a locked partner track is changed only with --unlock, as the member's own are (review 30, 2)
            if t.layer != s.layer || t.arc.is_some() || (t.locked && !self.unlock) {
                continue;
            }
            let l2 = dist(t.a, t.b);
            if l2 < 1.0 || ((((t.b.0 - t.a.0) * ux + (t.b.1 - t.a.1) * uy) / l2).abs() - 1.0).abs() > 1e-4 {
                continue;
            }
            let off = (t.a.0 - p0.0) * -uy + (t.a.1 - p0.1) * ux;
            if !(0.1..=0.4).contains(&off.abs()) {
                continue;
            }
            let ta = (t.a.0 - p0.0) * ux + (t.a.1 - p0.1) * uy;
            let tb = (t.b.0 - p0.0) * ux + (t.b.1 - p0.1) * uy;
            let (lo, hi) = (ta.min(tb).max(0.0), ta.max(tb).min(l));
            if hi - lo > 1.0 && best.as_ref().is_none_or(|b| hi - lo > b.3 - b.2) {
                best = Some((k, off, lo, hi, ta < tb));
            }
        }
        let Some((k2, sp, lo, hi, same)) = best else { return 0.0 };
        let t2 = pm.c.segs[k2].clone();
        let (q0, q1) = if same { (t2.a, t2.b) } else { (t2.b, t2.a) };
        let l2 = dist(q0, q1);
        let gap = sp.abs() - (s.width + t2.width) / 2.0;
        let ch = 0.6 * sp.abs() + 0.05;
        let (a, gb) = (2.0 * sp.abs() + 0.4 + 2.0 * ch, 2.0 * sp.abs() + 0.2 + 2.0 * ch);
        let (opts, pitch) = options(hi - lo - 0.5, need.0, need.1, need.2, a, gb, ch, sp.abs() + 2.0 * ch + 0.1, hmax);
        let (sa, sb): (BTreeSet<usize>, BTreeSet<usize>) = ([seg].into(), [k2].into());
        for (k, h) in opts {
            let t0 = lo + ((hi - lo) - (k as f64 * pitch - gb)) / 2.0;
            for side in [1.0, -1.0] {
                let pa = bump_poly(p0, p1, t0, k, h, a, gb, side, ch);
                let mid = offset_poly(&pa, sp);
                // the offset must not fold back on itself
                if pa.windows(2).zip(mid.windows(2)).any(|(x, y)| (x[1].0 - x[0].0) * (y[1].0 - y[0].0) + (x[1].1 - x[0].1) * (y[1].1 - y[0].1) <= 0.0) {
                    continue;
                }
                let mut pb = vec![q0];
                pb.extend_from_slice(&mid[1..mid.len() - 1]);
                pb.push(q1);
                let (ga, gbn) = (polylen(&pa) - l, polylen(&pb) - l2);
                if (ga - gbn).abs() > 0.005 {
                    continue;
                }
                // both lines against every other net; each against its own copper and its partner's, but for the two
                // segments they replace (the pair's own spacing holds between the new lines by construction)
                let ok_a = pa.windows(2).all(|x| self.world.clear(x[0], x[1], s.width / 2.0, layer, &[&m.c.net, &pm.c.net], self.rules.clearance_mm, self.rules.edge_mm, None));
                let ok_b = pb.windows(2).all(|x| self.world.clear(x[0], x[1], t2.width / 2.0, layer, &[&m.c.net, &pm.c.net], self.rules.clearance_mm, self.rules.edge_mm, None));
                let apart = |pts: &[P], hw: f64, other: &Copper, gone: usize| pts.windows(2).all(|x| other.segs.iter().enumerate().filter(|(k, o)| *k != gone && o.layer == s.layer).all(|(_, o)| seg_seg(x[0], x[1], o.a, o.b) - hw - o.width / 2.0 >= gap - 0.001));
                if ok_a && ok_b && apart(&pa, s.width / 2.0, &pm.c, k2) && apart(&pb, t2.width / 2.0, &m.c, seg) && clear_of_self(&m.c, self.st, self.b, &pa, layer, s.width / 2.0, (p0, p1), &sa) && clear_of_self(&pm.c, self.st, self.b, &pb, layer, t2.width / 2.0, (q0, q1), &sb) {
                    Self::replace_segs(m, &[seg], &[], &pa, &s.layer, s.width, s.locked);
                    Self::replace_segs(pm, &[k2], &[], &pb, &t2.layer, t2.width, t2.locked);
                    return ga;
                }
            }
        }
        0.0
    }

    /// The path's whole straight segments, longest first.
    fn straight(&self, m: &Member) -> Vec<usize> {
        let mut v: Vec<usize> = m.runs().iter().flat_map(|r| r.segs.iter().flatten().copied().collect::<Vec<_>>()).filter(|s| self.unlock || !m.c.segs[*s].locked).collect();
        v.sort_by(|a, c| dist(m.c.segs[*c].a, m.c.segs[*c].b).total_cmp(&dist(m.c.segs[*a].a, m.c.segs[*a].b)).then(a.cmp(c)));
        v
    }
}

/// Runs the tuner over the project's groups and returns the operations and what was done. Writes nothing.
pub fn plan(b: &Board, board_path: &std::path::Path, groups: &[&Group], o: &Opts) -> anyhow::Result<(Vec<MemberResult>, Vec<String>, Vec<crate::edit::Op>, Rules)> {
    let st = length::stack(b);
    let base = board_rules(board_path);
    let mut t = Tuner { b, st: &st, world: World::build(b, &st), rules: base.clone(), unlock: o.unlock, tuned: BTreeMap::new() };
    let mut results = vec![];
    let mut skipped = vec![];
    // first every member that is too long, then every one that is too short (am3356-sbc's order)
    for phase in [true, false] {
        for g in groups {
            t.rules = base.clone();
            if let Some(c) = g.tune.as_ref().and_then(|x| x.clearance_mm) {
                t.rules.clearance_mm = c;
            }
            let margin = g.tune.as_ref().and_then(|x| x.margin_mm).unwrap_or(0.08);
            let hmax = g.tune.as_ref().and_then(|x| x.max_bump_mm).unwrap_or(1.2);
            let rep = length::judge(b, &st, g);
            let Some((wlo, whi)) = length::window(g, rep.reference_mm) else {
                if phase {
                    skipped.push(format!("{}: no reference and no min_mm or max_mm, so no window to tune into", g.name));
                }
                continue;
            };
            let (lo, hi) = (wlo + margin, whi - margin);
            if lo > hi {
                if phase {
                    skipped.push(format!("{}: the window is narrower than twice the margin", g.name));
                }
                continue;
            }
            let centre = rep.reference_mm.unwrap_or(if wlo.is_finite() && whi.is_finite() { (wlo + whi) / 2.0 } else if whi.is_finite() { hi } else { lo });
            // a window open on one side has no middle: aim `margin` inside its narrowed edge, so the result is not on
            // the edge itself (review 30, 5: a min_mm-only group landed on 31.08 against a bottom of 31.08)
            let aim_long = if !hi.is_finite() { lo } else if lo.is_finite() { (centre.max(lo) + hi) / 2.0 } else { ((centre + hi) / 2.0).min(hi - margin) };
            let aim_short = if !lo.is_finite() { hi } else if hi.is_finite() { (centre.min(hi) + lo) / 2.0 } else { ((centre + lo) / 2.0).max(lo + margin) };
            let tune_layers: Vec<usize> = match g.tune.as_ref().and_then(|x| x.layers.clone()) {
                Some(ls) => ls.iter().filter_map(|l| st.index(l)).collect(),
                None => {
                    let used: BTreeSet<usize> = length::members(b, g).iter().flat_map(|n| b.tracks.iter().filter(move |t| &t.net == n).filter_map(|t| st.index(&t.layer))).collect();
                    used.into_iter().collect()
                }
            };
            let fixed: BTreeSet<&str> = g.reference.iter().map(|r| r.as_str()).chain(g.pairs.iter().filter(|p| g.reference.as_ref().is_some_and(|r| p.contains(r))).flat_map(|p| p.iter().map(|x| x.as_str()))).collect();
            let mut paired: BTreeSet<String> = BTreeSet::new();
            for mname in length::members(b, g) {
                if fixed.contains(mname.as_str()) || paired.contains(&mname) || (!o.nets.is_empty() && !o.nets.contains(&mname)) {
                    continue;
                }
                let Ok(hs) = length::hops(g, &mname) else { continue };
                if hs.len() != 1 {
                    if phase {
                        skipped.push(format!("{} {mname}: a path through parts is measured, not tuned", g.name));
                    }
                    continue;
                }
                let mut m = t.member(&hs[0]);
                let Some(l0) = m.length() else { continue };
                let partner = g.pairs.iter().find(|p| p.contains(&mname)).map(|p| if p[0] == mname { p[1].clone() } else { p[0].clone() });
                let mut r = MemberResult { group: g.name.clone(), member: mname.clone(), before_mm: Some(length::r3(l0)), after_mm: None, window_mm: (length::r3(lo), length::r3(hi)), clearance_mm: t.rules.clearance_mm, done: vec![], ok: false };
                if phase && l0 > hi {
                    if partner.is_some() {
                        r.done.push("a pair member: only lengthened, with its partner".into());
                    } else {
                        let got = t.shrink(&mut m, l0 - aim_long);
                        if got > 0.0 {
                            r.done.push(format!("lowered serpentines by {got:.3} mm"));
                        }
                        if m.length().is_some_and(|x| x > hi) {
                            match t.shortcut(&mut m, lo, hi, aim_long) {
                                Some((_, what)) => r.done.push(what),
                                None => {
                                    if let Some((_, what)) = t.reroute(&mut m, lo, hi, &tune_layers) {
                                        r.done.push(what);
                                    }
                                }
                            }
                        }
                    }
                } else if !phase && l0 < lo {
                    let mut got = 0.0;
                    // (least to reach the window, the aim, most before leaving it), less what is already added
                    let need = |got: f64| ((lo - l0 - got).max(0.0), aim_short - l0 - got, hi - l0 - got);
                    match &partner {
                        Some(pn) => {
                            // Both lines gain the same, so the gain must land each of them in the window (review 30,
                            // 1: N, already near the top, was pushed 1.34 mm over it while P was brought in).
                            let hop = length::Hop { net: pn.clone(), ..hs[0].clone() };
                            let mut pm = t.member(&hop);
                            let (save_m, save_p) = (m.c.clone(), pm.c.clone());
                            let p0 = pm.length();
                            let pair_need = |got: f64| {
                                let pl = p0.unwrap_or(l0);
                                let (least, most) = ((lo - l0 - got).max(lo - pl - got).max(0.0), (hi - l0 - got).min(hi - pl - got));
                                (least, (aim_short - l0 - got).clamp(least, most.max(least)), most)
                            };
                            let fits = |x: Option<f64>| x.is_some_and(|x| lo - 1e-9 <= x && x <= hi + 1e-9);
                            if p0.is_some() && pair_need(0.0).0 <= pair_need(0.0).2 {
                                loop {
                                    if fits(m.length()) && fits(pm.length()) {
                                        break;
                                    }
                                    let mut gained = 0.0;
                                    for seg in t.straight(&m) {
                                        let g1 = t.lengthen_pair(&mut m, &mut pm, seg, pair_need(got), hmax);
                                        if g1 > 0.0 {
                                            gained = g1;
                                            break;
                                        }
                                    }
                                    if gained <= 0.0 {
                                        break;
                                    }
                                    got += gained;
                                }
                            }
                            let p1 = pm.length();
                            if got > 0.0 && fits(m.length()) && fits(p1) {
                                t.keep(&pm);
                                paired.insert(pn.clone());
                                r.done.push(format!("coupled serpentines with {pn}, +{got:.3} mm each"));
                                // the partner's own result, measured after the change
                                let pr = MemberResult { group: g.name.clone(), member: pn.clone(), before_mm: p0.map(length::r3), after_mm: p1.map(length::r3), window_mm: (length::r3(lo), length::r3(hi)), clearance_mm: t.rules.clearance_mm, done: vec![format!("coupled serpentines with {mname}, +{got:.3} mm each")], ok: true };
                                match results.iter_mut().find(|x: &&mut MemberResult| x.group == g.name && &x.member == pn) {
                                    Some(x) => {
                                        x.after_mm = pr.after_mm;
                                        x.ok = true;
                                        x.done.extend(pr.done);
                                    }
                                    None => results.push(pr),
                                }
                            } else {
                                if got > 0.0 {
                                    r.done.push(format!("coupled serpentines with {pn} found no gain that lands both in the window; left as it was"));
                                } else if p0.is_none() {
                                    r.done.push(format!("{pn} has no length, so no coupled gain was tried"));
                                } else if pair_need(0.0).0 > pair_need(0.0).2 {
                                    r.done.push(format!("no gain lands both it and {pn} in the window"));
                                } else {
                                    // the gain is held to what lands both, and no coupled serpentine gives it (review 31, 3)
                                    let (least, _, most) = pair_need(0.0);
                                    r.done.push(format!("a coupled gain of {least:.2} to {most:.2} mm lands both it and {pn}; none fits"));
                                }
                                m.c = save_m;
                                pm.c = save_p;
                            }
                        }
                        None => {
                            // segments are taken longest first; each replacement shifts the list, so it is read again
                            loop {
                                if m.length().is_some_and(|x| x >= lo) {
                                    break;
                                }
                                let mut gained = 0.0;
                                for seg in t.straight(&m) {
                                    let g1 = t.lengthen_single(&mut m, seg, need(got), hmax);
                                    if g1 > 0.0 {
                                        gained = g1;
                                        break;
                                    }
                                }
                                if gained <= 0.0 {
                                    break;
                                }
                                got += gained;
                            }
                            if got > 0.0 {
                                r.done.push(format!("serpentines, +{got:.3} mm"));
                            }
                        }
                    }
                } else {
                    continue;
                }
                let l1 = m.length();
                r.after_mm = l1.map(length::r3);
                r.ok = l1.is_some_and(|x| lo - 1e-9 <= x && x <= hi + 1e-9);
                t.keep(&m);
                results.push(r);
            }
        }
    }
    let ops = ops_of(b, &st, &t.tuned);
    Ok((results, skipped, ops, base))
}

/// The edit operations that turn the board's copper of each tuned net into its tuned copper.
fn ops_of(b: &Board, st: &Stack, tuned: &BTreeMap<String, Copper>) -> Vec<crate::edit::Op> {
    use crate::edit::{Op, What};
    let mut ops = vec![];
    for (net, c) in tuned {
        let orig = Copper::of(b, st, net);
        let kept: BTreeSet<usize> = c.segs.iter().filter_map(|s| s.track).collect();
        for s in orig.segs.iter().filter(|s| s.arc.is_none()) {
            let k = s.track.unwrap();
            if !kept.contains(&k) {
                let t = &b.tracks[k];
                ops.push(match &t.uuid {
                    Some(u) => Op::Delete { what: What::Track, net: net.clone(), uuid: Some(u.clone()), at: None, layer: None, start: None, end: None, unlock: t.locked, all: false },
                    None => Op::Delete { what: What::Track, net: net.clone(), uuid: None, at: None, layer: Some(t.layer.clone()), start: Some([t.x0, t.y0]), end: Some([t.x1, t.y1]), unlock: t.locked, all: false },
                });
            }
        }
        let kept_v: BTreeSet<usize> = c.vias.iter().filter_map(|v| v.via).collect();
        for v in orig.vias.iter() {
            let k = v.via.unwrap();
            if !kept_v.contains(&k) {
                let vv = &b.vias[k];
                ops.push(match &vv.uuid {
                    Some(u) => Op::Delete { what: What::Via, net: net.clone(), uuid: Some(u.clone()), at: None, layer: None, start: None, end: None, unlock: vv.locked, all: false },
                    None => Op::Delete { what: What::Via, net: net.clone(), uuid: None, at: Some([vv.x, vv.y]), layer: None, start: None, end: None, unlock: vv.locked, all: false },
                });
            }
        }
        for s in c.segs.iter().filter(|s| s.track.is_none()) {
            ops.push(Op::AddTrack { net: net.clone(), layer: s.layer.clone(), width: s.width, points: vec![[s.a.0, s.a.1], [s.b.0, s.b.1]], free_start: false, free_end: false, locked: s.locked });
        }
        for v in c.vias.iter().filter(|v| v.via.is_none()) {
            ops.push(Op::AddVia { net: net.clone(), at: [v.x, v.y], size: v.size, drill: v.drill, free: false, locked: v.locked });
        }
    }
    ops
}

/// `pcb tune`: plans, applies the operations with pcb edit's checks, and writes through the gate (or, with
/// `ops_out`, writes the operations and stops).
pub fn run(l: &crate::project::Loaded, groups: &[&Group], o: &Opts, ops_out: Option<&str>, out: &str, work: &std::path::Path) -> anyhow::Result<Report> {
    let board_path = l.board_path();
    crate::gate::check_work(work)?;
    if ops_out.is_none() {
        crate::gate::check_out(out)?;
    }
    crate::gate::make_work(work)?;
    let b = Board::load(&board_path.to_string_lossy())?;
    let (members, skipped, ops, rules) = plan(&b, &board_path, groups, o)?;
    let outside: Vec<String> = members.iter().filter(|m| !m.ok).map(|m| format!("{} {}", m.group, m.member)).collect();
    let mut rep = Report { rules, members, outside, skipped, ops: ops.clone(), edit: vec![], fixed: vec![], regressions: vec![], allowed: vec![], drc_total_before: 0, drc_total_after: 0, written: None };
    if ops.is_empty() {
        return Ok(rep);
    }
    // pcb edit's checks: targets, locks, every new end joined
    let (candidate, lines) = crate::edit::apply(&b, &ops)?;
    rep.edit = lines;
    if let Some(f) = ops_out {
        std::fs::write(f, serde_json::to_string_pretty(&serde_json::json!({ "ops": ops }))?).map_err(|e| refused("usage", format!("--ops-out {f}: {e}")))?;
        rep.written = Some(f.to_string());
        return Ok(rep);
    }
    let gate = crate::gate::Gate::begin(work, &board_path.to_string_lossy())?;
    // a member left outside its window rejects the result, so the board is untouched (review 30, 6)
    let g = gate.finish_judged(&candidate, out, !b.zones.is_empty(), &l.project.drc_allow, !rep.outside.is_empty())?;
    rep.fixed = g.fixed;
    rep.regressions = g.regressions;
    rep.allowed = g.allowed;
    rep.drc_total_before = g.total_before;
    rep.drc_total_after = g.total_after;
    rep.written = Some(g.written);
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bump_is_found_and_lowered_inside_itself() {
        // a straight line with one 1 mm bump of width 1 mm
        let pts = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (3.0, 1.0), (3.0, 0.0), (5.0, 0.0)];
        let b = bumps(&pts);
        assert_eq!(b.len(), 1);
        // from the run's first vertex: the segment before the bump is in line with the chord
        assert_eq!((b[0].0, b[0].1), (0, 4));
        assert!((b[0].2 - 2.0).abs() < 1e-9);
        assert_eq!(scaled(&pts, 0, 4, 0.5), vec![(0.0, 0.0), (2.0, 0.0), (2.0, 0.5), (3.0, 0.5), (3.0, 0.0)]);
        // lowered flat, it is one straight track
        assert_eq!(scaled(&pts, 0, 4, 0.0), vec![(0.0, 0.0), (3.0, 0.0)]);
        // a zigzag across the line is not a bump
        assert!(bumps(&[(0.0, 0.0), (1.0, 0.0), (1.5, 0.5), (2.0, -0.5), (2.5, 0.0), (4.0, 0.0)]).is_empty());
    }

    #[test]
    fn bumps_add_what_they_are_asked() {
        let (opts, pitch) = options(5.0, 0.5, 1.0, 1.5, 0.4, 0.2, 0.1, 0.25, 1.2);
        let (k, h) = opts[0];
        let t0 = (5.5 - (k as f64 * pitch - 0.2)) / 2.0;
        let pts = bump_poly((0.0, 0.0), (5.5, 0.0), t0, k, h, 0.4, 0.2, 1.0, 0.1);
        assert!((polylen(&pts) - 5.5 - 1.0).abs() < 1e-5, "{k} {h} {}", polylen(&pts));
        // every corner is 45 degrees
        for w in pts.windows(3) {
            let (u, v) = ((w[1].0 - w[0].0, w[1].1 - w[0].1), (w[2].0 - w[1].0, w[2].1 - w[1].1));
            let c = (u.0 * v.0 + u.1 * v.1) / (u.0.hypot(u.1) * v.0.hypot(v.1));
            assert!(c > 0.7, "{w:?}");
        }
    }

    // the partner of a coupled pair, drawn as the miter offset, gains the same length and keeps the spacing
    #[test]
    fn a_coupled_bump_gains_the_same_on_both_lines() {
        let sp = 0.2;
        let ch = 0.6 * sp + 0.05;
        let a = 2.0 * sp + 0.4 + 2.0 * ch;
        let pa = bump_poly((0.0, 0.0), (10.0, 0.0), 2.0, 2, 0.8, a, 2.0 * sp + 0.2 + 2.0 * ch, 1.0, ch);
        let pb = offset_poly(&pa, sp);
        assert!((polylen(&pa) - polylen(&pb)).abs() < 1e-5, "{} {}", polylen(&pa), polylen(&pb));
        for w in pb.windows(2) {
            let mid = ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0);
            let d = pa.windows(2).map(|x| point_seg_dist(mid, x[0], x[1])).fold(f64::INFINITY, f64::min);
            assert!((d - sp).abs() < 1e-4, "{d}");
        }
        // with a chamfer under 0.586 of the spacing the inner line folds
        let bad = bump_poly((0.0, 0.0), (10.0, 0.0), 2.0, 1, 0.8, a, 0.6, 1.0, 0.5 * sp);
        let off = offset_poly(&bad, sp);
        assert!(bad.windows(2).zip(off.windows(2)).any(|(x, y)| (x[1].0 - x[0].0) * (y[1].0 - y[0].0) + (x[1].1 - x[0].1) * (y[1].1 - y[0].1) <= 0.0));
    }

    #[test]
    fn distances_to_shapes() {
        let r = Shape::Rect((0.0, 0.0), 0.0, 1.0, 0.5);
        assert!((r.to_seg((2.0, -3.0), (2.0, 3.0)) - 1.0).abs() < 1e-9);
        assert_eq!(r.to_seg((-3.0, 0.0), (3.0, 0.0)), 0.0);
        let turned = Shape::Rect((0.0, 0.0), 90.0, 1.0, 0.5);
        assert!((turned.to_seg((2.0, -3.0), (2.0, 3.0)) - 1.5).abs() < 1e-9);
        let o = Shape::Seg((-1.0, 0.0), (1.0, 0.0), 0.25);
        assert!((o.to_point((0.0, 1.0)) - 0.75).abs() < 1e-9);
        assert_eq!(seg_seg((0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)), 0.0);
    }
}
