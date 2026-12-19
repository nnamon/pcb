//! `pcb bottleneck` and `pcb shove`: cut-capacity diagnosis and transactional push-and-shove routing (0.16.0).
//!
//! `pcb bottleneck` is read-only. For each open net (or the named nets) it finds the connected copper islands,
//! searches for a path between the closest pair of islands with weighted penalties on unlocked movable copper and
//! hard penalties on fixed copper, and measures the corridor capacity perpendicular to each unlocked track blocker.
//! Each open net receives a verdict (`clear`, `shoveable`, `rip_or_layer`, `blocked_locked`, or `saturated`), a
//! padded region for `pcb render --region`, and suggested waypoints.
//!
//! `pcb shove` routes open nets (`--net`, `--all`), drags a single track or via (`--drag-track`, `--drag-via` with
//! `--to`), or spreads tracks to open a slot (`--open-gap`). Colliding unlocked non-critical tracks are shifted in a
//! domino cascade (local 45-degree bows or mitered/jogged chain shifts), colliding unlocked vias are shifted radially
//! with their attached tracks reconnected, and perpendicular crossings fall back to a local walkaround or layer hop.
//! Every change is checked against all board clearances, emitted as `pcb edit` operations (leaving untouched copper
//! byte-identical), validated by `edit::apply`, and gated by KiCad DRC.

use crate::board::Board;
use crate::contract::refused;
use crate::edit::{Op, What};
use crate::length::{self, dist, r3, Stack, JOIN_MM, P};
use crate::route::{in_pad, pad_on_layer, point_in_poly, point_seg_dist};
use crate::tune::{board_rules, pad_shape, round6, seg_seg, Rules, Shape};
use anyhow::Result;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::path::Path;

/// Extra clearance margin (mm) added when pushing copper so floating-point rounding never lands inside DRC.
const SHOVE_EPS: f64 = 0.008;
/// Maximum domino cascade recursion depth in local Pass 2 geometric shoving.
const MAX_DEPTH: usize = 6;
/// Maximum neighbor nets displaced by local Pass 2 geometric shoving (larger multi-net tangles are
/// handled cleanly by Pass 3 PathFinder up to the full `max_shoved_nets`).
const PASS2_MAX_NETS: usize = 6;
/// Maximum ray distance (mm) cast perpendicular to a track blocker during corridor capacity analysis.
const CORRIDOR_RAY_MM: f64 = 4.0;
/// Minimum self-clearance (mm) kept between a track and unrelated copper of its own net.
const SELF_CLEAR_DEFAULT: f64 = 0.12;

// --- public options and reports

pub struct BottleneckOpts<'a> {
    pub nets: &'a [String],
    pub layers: &'a [String],
    pub width_mm: Option<f64>,
    pub clearance_mm: Option<f64>,
    pub via_mm: Option<f64>,
    pub drill_mm: Option<f64>,
    pub max_shove_mm: f64,
    pub critical_nets: &'a BTreeSet<String>,
    pub net_widths: &'a BTreeMap<String, f64>,
    pub unlock: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Waypoint {
    pub x: f64,
    pub y: f64,
    pub layer: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Blocker {
    pub kind: String,
    pub net: String,
    pub layer: String,
    pub locked: bool,
    pub critical: bool,
    pub at: [f64; 2],
    pub uuid: Option<String>,
    pub width_mm: Option<f64>,
    pub corridor_mm: Option<f64>,
    pub spare_mm: Option<f64>,
    pub needed_mm: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetBottleneck {
    pub net: String,
    pub status: String,
    pub verdict: String,
    pub islands: usize,
    pub width_mm: f64,
    pub gap_mm: f64,
    pub region: Option<[f64; 4]>,
    pub corridor_mm: Option<f64>,
    pub used_mm: Option<f64>,
    pub spare_mm: Option<f64>,
    pub needed_mm: Option<f64>,
    pub blockers: Vec<Blocker>,
    pub suggested_waypoints: Vec<Waypoint>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BottleneckReport {
    pub rules: Rules,
    pub layers: Vec<String>,
    pub open_nets: usize,
    pub summary: BTreeMap<String, usize>,
    pub nets: Vec<NetBottleneck>,
}

#[derive(Debug, Clone)]
pub enum ShoveMode {
    Route { nets: Vec<String>, all: bool, waypoints: Vec<Waypoint> },
    DragTrack { target: String, to: P },
    DragVia { target: String, to: P },
    OpenGap { at: P, layer: String, gap_mm: f64, axis: String },
}

pub struct ShoveOpts<'a> {
    pub mode: ShoveMode,
    pub layers: &'a [String],
    pub width_mm: Option<f64>,
    pub min_width_mm: Option<f64>,
    pub clearance_mm: Option<f64>,
    pub via_mm: Option<f64>,
    pub drill_mm: Option<f64>,
    pub max_shove_mm: f64,
    pub max_shoved_nets: usize,
    pub unlock: bool,
    pub dry_run: bool,
    pub critical_nets: &'a BTreeSet<String>,
    pub net_widths: &'a BTreeMap<String, f64>,
    pub drc_allow: &'a [crate::project::DrcAllow],
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutedNet {
    pub net: String,
    pub connected: bool,
    pub before_islands: usize,
    pub after_islands: usize,
    pub segments_added: usize,
    pub vias_added: usize,
    pub shoved_nets: Vec<String>,
    pub blocked_at: Option<[f64; 2]>,
    pub blockers: Vec<Blocker>,
    pub done: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pad_escape_impossible: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShovedNet {
    pub net: String,
    pub tracks_moved: usize,
    pub vias_moved: usize,
    pub max_displacement_mm: f64,
    pub method: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShoveReport {
    pub mode: String,
    pub rules: Rules,
    pub routed: Vec<RoutedNet>,
    pub shoved_nets: Vec<ShovedNet>,
    pub blocked: Vec<String>,
    pub ops: Vec<Op>,
    pub edit: Vec<String>,
    pub fixed: Vec<String>,
    pub regressions: Vec<String>,
    pub allowed: Vec<String>,
    pub drc_total_before: usize,
    pub drc_total_after: usize,
    pub written: Option<String>,
}

// --- mutable geometric scene

#[derive(Debug, Clone)]
pub(crate) struct MTrack {
    pub(crate) net: String,
    pub(crate) layer: usize,
    pub(crate) a: P,
    pub(crate) b: P,
    pub(crate) width: f64,
    pub(crate) locked: bool,
    pub(crate) critical: bool,
    pub(crate) uuid: Option<String>,
    pub(crate) orig_idx: Option<usize>,
    /// Cumulative displacement (mm) from the track's original position across multi-step shoves.
    pub(crate) cum_shift: f64,
    pub(crate) alive: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MVia {
    pub(crate) net: String,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) orig_x: f64,
    pub(crate) orig_y: f64,
    pub(crate) size: f64,
    pub(crate) drill: f64,
    pub(crate) lo: usize,
    pub(crate) hi: usize,
    pub(crate) locked: bool,
    pub(crate) critical: bool,
    pub(crate) in_pad: bool,
    pub(crate) uuid: Option<String>,
    pub(crate) orig_idx: Option<usize>,
    pub(crate) alive: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct FixedPad {
    pub(crate) net: String,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) fp: usize,
    pub(crate) pad: usize,
    pub(crate) layers: Vec<usize>,
    pub(crate) shape: Shape,
    pub(crate) bbox: (f64, f64, f64, f64),
    pub(crate) is_npth: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct FixedArc {
    pub(crate) net: String,
    pub(crate) layer: usize,
    pub(crate) a: P,
    pub(crate) b: P,
    pub(crate) width: f64,
    pub(crate) locked: bool,
    pub(crate) critical: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SceneSnap {
    pub(crate) tracks: Vec<MTrack>,
    pub(crate) vias: Vec<MVia>,
}

#[derive(Debug, Clone)]
pub(crate) enum Hit {
    Track(usize),
    Via(usize),
    Pad { net: String, at: P, layer: usize },
    Hole { net: String, at: P },
    Arc { net: String, at: P, layer: usize, locked: bool, critical: bool },
    Keepout { at: P, layer: usize },
    Edge { at: P },
}

#[derive(Debug, Clone)]
pub(crate) struct Anchor {
    pub(crate) p: P,
    pub(crate) layers: Vec<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct Island {
    pub(crate) anchors: Vec<Anchor>,
}

pub(crate) struct Scene<'a> {
    pub(crate) b: &'a Board,
    pub(crate) st: &'a Stack,
    pub(crate) tracks: Vec<MTrack>,
    pub(crate) vias: Vec<MVia>,
    pub(crate) pads: Vec<FixedPad>,
    /// (centre, hole radius, net) for fixed drilled pads only; alive vias are checked dynamically.
    pub(crate) pad_holes: Vec<(P, f64, String)>,
    pub(crate) arcs: Vec<FixedArc>,
    pub(crate) track_keepouts: Vec<(Vec<usize>, Vec<P>, (f64, f64, f64, f64))>,
    pub(crate) via_keepouts: Vec<(Vec<usize>, Vec<P>, (f64, f64, f64, f64))>,
    pub(crate) edge: Vec<(P, P)>,
    pub(crate) outline_ring: Option<Vec<P>>,
    pub(crate) bbox: (f64, f64, f64, f64),
    /// Conditional `.kicad_dru` courtyard waivers: `(courtyard_bboxes, require_both, relaxed_hole_to_hole_mm)`.
    pub(crate) courtyard_h2h: Vec<(Vec<(f64, f64, f64, f64)>, bool, f64)>,
    /// Board `min_hole_clearance` (mm) from companion `.kicad_pro` (copper-to-hole clearance for NPTH/drills).
    pub(crate) hole_clearance_mm: f64,
}

fn poly_bbox(poly: &[P]) -> (f64, f64, f64, f64) {
    poly.iter().fold((f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY), |a, p| (a.0.min(p.0), a.1.min(p.1), a.2.max(p.0), a.3.max(p.1)))
}

pub(crate) fn bb_overlap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    a.0 <= b.2 && a.2 >= b.0 && a.1 <= b.3 && a.3 >= b.1
}

pub(crate) fn seg_bb(a: P, b: P, r: f64) -> (f64, f64, f64, f64) {
    (a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r)
}

/// Chain outer Edge.Cuts segments into a closed polygon ring when possible (for non-rectangular board checks).
fn build_outline_ring(edge: &[(P, P)]) -> Option<Vec<P>> {
    if edge.len() < 3 {
        return None;
    }
    let mut used = vec![false; edge.len()];
    let mut best: Option<Vec<P>> = None;
    let mut best_area = 0.0f64;
    for start in 0..edge.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut ring = vec![edge[start].0, edge[start].1];
        loop {
            let cur = *ring.last().unwrap();
            let next = (0..edge.len()).find(|&k| !used[k] && (dist(edge[k].0, cur) <= 0.02 || dist(edge[k].1, cur) <= 0.02));
            let Some(k) = next else { break };
            used[k] = true;
            let p = if dist(edge[k].0, cur) <= 0.02 { edge[k].1 } else { edge[k].0 };
            ring.push(p);
        }
        if ring.len() >= 4 && dist(*ring.last().unwrap(), ring[0]) <= 0.02 {
            ring.pop();
            let area: f64 = (0..ring.len())
                .map(|i| {
                    let j = (i + 1) % ring.len();
                    ring[i].0 * ring[j].1 - ring[j].0 * ring[i].1
                })
                .sum::<f64>()
                .abs()
                * 0.5;
            if area > best_area {
                best_area = area;
                best = Some(ring);
            }
        }
    }
    best
}

pub(crate) fn poly_dist(p: P, poly: &[P]) -> f64 {
    if point_in_poly(p, poly) {
        return 0.0;
    }
    (0..poly.len()).map(|i| point_seg_dist(p, poly[i], poly[(i + 1) % poly.len()])).fold(f64::INFINITY, f64::min)
}

impl<'a> Scene<'a> {
    pub(crate) fn build(b: &'a Board, st: &'a Stack, critical: &BTreeSet<String>) -> Scene<'a> {
        let mut pads = vec![];
        let mut pad_holes = vec![];
        for (fi, f) in b.footprints.iter().enumerate() {
            for (pi, p) in f.pads.iter().enumerate() {
                let is_npth = p.kind == "np_thru_hole";
                // Oval/slotted drills are modelled as capsules along their major axis so tracks and vias keep
                // accurate clearance around slots without bloating the narrow axis.
                let slot_geom = p.drill.and_then(|d| {
                    if (d.0 - d.1).abs() > 1e-4 && d.0 > 0.0 && d.1 > 0.0 {
                        let r = d.0.min(d.1) / 2.0;
                        let half = (d.0.max(d.1) - d.0.min(d.1)) / 2.0;
                        let (lx, ly) = if d.0 >= d.1 { (half, 0.0) } else { (0.0, half) };
                        let (dx, dy) = crate::board::rotate(lx, ly, p.rot);
                        Some(((p.x - dx, p.y - dy), (p.x + dx, p.y + dy), r))
                    } else {
                        None
                    }
                });
                let sh = if is_npth {
                    if let Some((a, c, r)) = slot_geom {
                        Shape::Seg(a, c, r)
                    } else {
                        Shape::Circle((p.x, p.y), p.drill.map(|d| d.0.max(d.1)).unwrap_or(p.w) / 2.0)
                    }
                } else {
                    pad_shape(p)
                };
                let layers: Vec<usize> = st
                    .layers
                    .iter()
                    .enumerate()
                    .filter(|(_, name)| is_npth || pad_on_layer(p, name))
                    .map(|(l, _)| l)
                    .collect();
                let bbox = sh.bbox();
                pads.push(FixedPad { net: p.net.clone(), x: p.x, y: p.y, fp: fi, pad: pi, layers, shape: sh, bbox, is_npth });
                if let Some((a, c, r)) = slot_geom {
                    let span = dist(a, c);
                    let steps = ((span / (r * 0.5).max(0.05)).ceil() as usize).max(2);
                    for s in 0..=steps {
                        let t = s as f64 / steps as f64;
                        pad_holes.push(((a.0 + (c.0 - a.0) * t, a.1 + (c.1 - a.1) * t), r, p.net.clone()));
                    }
                } else if let Some(d) = p.drill {
                    pad_holes.push(((p.x, p.y), d.0.max(d.1) / 2.0, p.net.clone()));
                }
            }
        }
        let mut tracks = vec![];
        for (idx, t) in b.tracks.iter().enumerate() {
            if let Some(l) = st.index(&t.layer) {
                tracks.push(MTrack {
                    net: t.net.clone(),
                    layer: l,
                    a: (t.x0, t.y0),
                    b: (t.x1, t.y1),
                    width: t.width,
                    locked: t.locked,
                    critical: critical.contains(&t.net),
                    uuid: t.uuid.clone(),
                    orig_idx: Some(idx),
                    cum_shift: 0.0,
                    alive: true,
                });
            }
        }
        let mut vias = vec![];
        for (idx, v) in b.vias.iter().enumerate() {
            let ends: Vec<usize> = v.layers.iter().filter_map(|l| st.index(l)).collect();
            let lo = ends.iter().copied().min().unwrap_or(0);
            let hi = ends.iter().copied().max().unwrap_or(st.layers.len().saturating_sub(1));
            let in_pad_flag = b.footprints.iter().flat_map(|f| f.pads.iter()).any(|p| {
                p.net == v.net
                    && (p.kind == "smd" || p.kind == "connect")
                    && (lo..=hi).any(|l| pad_on_layer(p, &st.layers[l]))
                    && in_pad(p, (v.x, v.y))
            });
            vias.push(MVia {
                net: v.net.clone(),
                x: v.x,
                y: v.y,
                orig_x: v.x,
                orig_y: v.y,
                size: v.size,
                drill: v.drill,
                lo,
                hi,
                locked: v.locked,
                critical: critical.contains(&v.net),
                in_pad: in_pad_flag,
                uuid: v.uuid.clone(),
                orig_idx: Some(idx),
                alive: true,
            });
        }
        let mut arcs = vec![];
        for a in &b.arcs {
            if let Some(l) = st.index(&a.layer) {
                for w in a.pts.windows(2) {
                    arcs.push(FixedArc {
                        net: a.net.clone(),
                        layer: l,
                        a: w[0],
                        b: w[1],
                        width: a.width,
                        locked: a.locked,
                        critical: critical.contains(&a.net),
                    });
                }
            }
        }
        let mut track_keepouts = vec![];
        let mut via_keepouts = vec![];
        for z in b.zones.iter().filter(|z| z.outline.len() >= 3) {
            let ls: Vec<usize> = (0..st.layers.len()).filter(|&k| z.layers.iter().any(|l| l == &st.layers[k] || l == "*.Cu")).collect();
            let bb = poly_bbox(&z.outline);
            if z.forbids_tracks {
                track_keepouts.push((ls.clone(), z.outline.clone(), bb));
            }
            if z.forbids_vias {
                via_keepouts.push((ls, z.outline.clone(), bb));
            }
        }
        let edge: Vec<(P, P)> = b.outline.iter().map(|s| ((s.x0, s.y0), (s.x1, s.y1))).collect();
        let outline_ring = build_outline_ring(&edge);
        let bbox = b.bbox();
        Scene { b, st, tracks, vias, pads, pad_holes, arcs, track_keepouts, via_keepouts, edge, outline_ring, bbox, courtyard_h2h: vec![], hole_clearance_mm: 0.0 }
    }

    pub(crate) fn attach_dru_courtyards(&mut self, board_path: &Path) {
        if let Ok(pro) = std::fs::read_to_string(board_path.with_extension("kicad_pro"))
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&pro)
            && let Some(hc) = v.pointer("/board/design_settings/rules/min_hole_clearance").and_then(|x| x.as_f64())
            && hc.is_finite()
            && hc > 0.0
        {
            self.hole_clearance_mm = hc;
        }
        if let Ok(dru) = std::fs::read_to_string(board_path.with_extension("kicad_dru")) {
            self.attach_dru_courtyards_str(&dru);
        }
    }

    fn attach_dru_courtyards_str(&mut self, dru: &str) {
        let waivers = parse_dru_courtyard_waivers(dru);
        if waivers.is_empty() {
            return;
        }
        for (refs, require_both, mm) in waivers {
            let mut boxes = vec![];
            for f in &self.b.footprints {
                if !refs.iter().any(|r| r == &f.reference) {
                    continue;
                }
                if let Some(bb) = f.courtyard {
                    boxes.push(bb);
                } else if !f.pads.is_empty() {
                    let mut bb = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                    for p in &f.pads {
                        let pb = pad_shape(p).bbox();
                        bb = (bb.0.min(pb.0), bb.1.min(pb.1), bb.2.max(pb.2), bb.3.max(pb.3));
                    }
                    boxes.push(bb);
                }
            }
            if !boxes.is_empty() {
                self.courtyard_h2h.push((boxes, require_both, mm));
            }
        }
    }

    #[inline]
    fn circle_intersects_bb(p: P, r: f64, bb: (f64, f64, f64, f64)) -> bool {
        let cx = p.0.clamp(bb.0, bb.2);
        let cy = p.1.clamp(bb.1, bb.3);
        let dx = p.0 - cx;
        let dy = p.1 - cy;
        dx * dx + dy * dy <= r * r + 1e-12
    }

    pub(crate) fn hole_to_hole_at(&self, p: P, r: f64, base_h2h: f64) -> f64 {
        let mut h = base_h2h;
        for (boxes, _require_both, mm) in &self.courtyard_h2h {
            if boxes.iter().any(|&bb| Self::circle_intersects_bb(p, r, bb)) {
                h = h.min(*mm);
            }
        }
        h
    }

    pub(crate) fn hole_to_hole_pair(&self, p: P, rp: f64, q: P, rq: f64, base_h2h: f64) -> f64 {
        let mut h = base_h2h;
        for (boxes, require_both, mm) in &self.courtyard_h2h {
            let hp = boxes.iter().any(|&bb| Self::circle_intersects_bb(p, rp, bb));
            let hq = boxes.iter().any(|&bb| Self::circle_intersects_bb(q, rq, bb));
            if (*require_both && hp && hq) || (!*require_both && (hp || hq)) {
                h = h.min(*mm);
            }
        }
        h
    }

    pub(crate) fn snapshot(&self) -> SceneSnap {
        SceneSnap { tracks: self.tracks.clone(), vias: self.vias.clone() }
    }

    pub(crate) fn restore(&mut self, snap: SceneSnap) {
        self.tracks = snap.tracks;
        self.vias = snap.vias;
    }

    pub(crate) fn is_track_movable(&self, id: usize, unlock: bool) -> bool {
        let t = &self.tracks[id];
        t.alive && !t.critical && (!t.locked || unlock)
    }

    pub(crate) fn is_via_movable(&self, id: usize, unlock: bool) -> bool {
        let v = &self.vias[id];
        v.alive && !v.critical && !v.in_pad && (!v.locked || unlock)
    }

    /// Default track width for routing `net`: project width, else existing track width on `net`, else 0.15 mm
    /// clamped to the net's narrowest pad (at least 0.10 mm).
    pub(crate) fn default_width(&self, net: &str, net_widths: &BTreeMap<String, f64>, override_w: Option<f64>) -> f64 {
        if let Some(w) = override_w {
            return w;
        }
        if let Some(&w) = net_widths.get(net)
            && w > 0.0
        {
            return w;
        }
        let mut counts: BTreeMap<i64, (usize, f64)> = BTreeMap::new();
        for t in self.tracks.iter().filter(|t| t.alive && t.net == net) {
            let k = (t.width * 1000.0).round() as i64;
            let e = counts.entry(k).or_insert((0, t.width));
            e.0 += 1;
        }
        if let Some((_, w)) = counts.into_values().max_by_key(|x| x.0) {
            return w;
        }
        let mut min_pad = 0.25f64;
        for p in self.pads.iter().filter(|p| p.net == net && !p.is_npth) {
            let bp = &self.b.footprints[p.fp].pads[p.pad];
            min_pad = min_pad.min(bp.w.min(bp.h));
        }
        0.15f64.min(min_pad).max(0.10)
    }

    /// Connected copper islands of `net` across pads, alive tracks, alive vias, arcs, and zones.
    pub(crate) fn islands(&self, net: &str) -> Vec<Island> {
        let pad_ids: Vec<usize> = self.pads.iter().enumerate().filter(|(_, p)| p.net == net && !p.is_npth).map(|(i, _)| i).collect();
        let trk_ids: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| t.alive && t.net == net).map(|(i, _)| i).collect();
        let via_ids: Vec<usize> = self.vias.iter().enumerate().filter(|(_, v)| v.alive && v.net == net).map(|(i, _)| i).collect();
        let arc_ids: Vec<usize> = self.arcs.iter().enumerate().filter(|(_, a)| a.net == net).map(|(i, _)| i).collect();
        // Zones of this net: filled polygons, or outline if never filled.
        let mut zone_polys: Vec<(Vec<usize>, &Vec<P>, &[Vec<P>])> = vec![];
        for z in self.b.zones.iter().filter(|z| z.net == net && !z.forbids_tracks) {
            if !z.filled.is_empty() {
                for (l, poly) in &z.filled {
                    if let Some(li) = self.st.index(l) {
                        zone_polys.push((vec![li], poly, &[]));
                    }
                }
            } else if z.outline.len() >= 3 {
                let ls: Vec<usize> = (0..self.st.layers.len()).filter(|&k| z.layers.iter().any(|l| l == &self.st.layers[k] || l == "*.Cu")).collect();
                if !ls.is_empty() {
                    zone_polys.push((ls, &z.outline, &z.holes));
                }
            }
        }
        let np = pad_ids.len();
        let nt = trk_ids.len();
        let nv = via_ids.len();
        let na = arc_ids.len();
        let nz = zone_polys.len();
        let total = np + nt + nv + na + nz;
        if total == 0 {
            return vec![];
        }
        let mut parent: Vec<usize> = (0..total).collect();
        fn find(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        fn unite(p: &mut [usize], a: usize, b: usize) {
            let (ra, rb) = (find(p, a), find(p, b));
            if ra != rb {
                p[ra] = rb;
            }
        }
        let in_zone = |pt: P, layer: usize, zi: usize| -> bool {
            let (ls, poly, holes) = &zone_polys[zi];
            ls.contains(&layer) && point_in_poly(pt, poly) && !holes.iter().any(|h| point_in_poly(pt, h))
        };
        // Track-pad, track-track, track-via, track-zone
        for (ti_i, &ti) in trk_ids.iter().enumerate() {
            let t = &self.tracks[ti];
            let node_t = np + ti_i;
            for (pi_i, &pi) in pad_ids.iter().enumerate() {
                let fp = &self.pads[pi];
                if fp.layers.contains(&t.layer) {
                    let bp = &self.b.footprints[fp.fp].pads[fp.pad];
                    if in_pad(bp, t.a) || in_pad(bp, t.b) || fp.shape.to_seg(t.a, t.b) <= t.width / 2.0 + 1e-4 {
                        unite(&mut parent, node_t, pi_i);
                    }
                }
            }
            for (tj_i, &tj) in trk_ids.iter().enumerate().skip(ti_i + 1) {
                let o = &self.tracks[tj];
                if o.layer == t.layer && seg_seg(t.a, t.b, o.a, o.b) <= (t.width + o.width) / 2.0 + 1e-4 {
                    unite(&mut parent, node_t, np + tj_i);
                }
            }
            for (vi_i, &vi) in via_ids.iter().enumerate() {
                let v = &self.vias[vi];
                if v.lo <= t.layer && t.layer <= v.hi && point_seg_dist((v.x, v.y), t.a, t.b) <= v.size / 2.0 + t.width / 2.0 + 1e-4 {
                    unite(&mut parent, node_t, np + nt + vi_i);
                }
            }
            for zi in 0..nz {
                if in_zone(t.a, t.layer, zi) || in_zone(t.b, t.layer, zi) {
                    unite(&mut parent, node_t, np + nt + nv + na + zi);
                }
            }
        }
        // Via-pad, via-via, via-zone
        for (vi_i, &vi) in via_ids.iter().enumerate() {
            let v = &self.vias[vi];
            let node_v = np + nt + vi_i;
            for (pi_i, &pi) in pad_ids.iter().enumerate() {
                let fp = &self.pads[pi];
                if fp.layers.iter().any(|&l| v.lo <= l && l <= v.hi) {
                    let bp = &self.b.footprints[fp.fp].pads[fp.pad];
                    if in_pad(bp, (v.x, v.y)) || fp.shape.to_point((v.x, v.y)) <= v.size / 2.0 + 1e-4 {
                        unite(&mut parent, node_v, pi_i);
                    }
                }
            }
            for (vj_i, &vj) in via_ids.iter().enumerate().skip(vi_i + 1) {
                let o = &self.vias[vj];
                if v.lo <= o.hi && o.lo <= v.hi && dist((v.x, v.y), (o.x, o.y)) <= (v.size + o.size) / 2.0 + 1e-4 {
                    unite(&mut parent, node_v, np + nt + vj_i);
                }
            }
            for zi in 0..nz {
                if (v.lo..=v.hi).any(|l| in_zone((v.x, v.y), l, zi)) {
                    unite(&mut parent, node_v, np + nt + nv + na + zi);
                }
            }
        }
        // Pad-zone (including thermal spoke probes) and pad-pad overlap
        for (pi_i, &pi) in pad_ids.iter().enumerate() {
            let fp = &self.pads[pi];
            let bp = &self.b.footprints[fp.fp].pads[fp.pad];
            let probes = [(0.0, 0.0), (bp.w / 2.0, 0.0), (-bp.w / 2.0, 0.0), (0.0, bp.h / 2.0), (0.0, -bp.h / 2.0)];
            for zi in 0..nz {
                if fp.layers.iter().any(|&l| {
                    probes.iter().any(|d| {
                        let (dx, dy) = crate::board::rotate(d.0, d.1, bp.rot);
                        in_zone((bp.x + dx, bp.y + dy), l, zi)
                    })
                }) {
                    unite(&mut parent, pi_i, np + nt + nv + na + zi);
                }
            }
            for (pj_i, &pj) in pad_ids.iter().enumerate().skip(pi_i + 1) {
                let op = &self.pads[pj];
                if fp.layers.iter().any(|l| op.layers.contains(l)) && bb_overlap(fp.bbox, op.bbox) && fp.shape.to_point((op.x, op.y)) <= 1e-4 {
                    unite(&mut parent, pi_i, pj_i);
                }
            }
        }
        // Arc connections
        for (ai_i, &ai) in arc_ids.iter().enumerate() {
            let a = &self.arcs[ai];
            let node_a = np + nt + nv + ai_i;
            for (pi_i, &pi) in pad_ids.iter().enumerate() {
                let fp = &self.pads[pi];
                if fp.layers.contains(&a.layer) && fp.shape.to_seg(a.a, a.b) <= a.width / 2.0 + 1e-4 {
                    unite(&mut parent, node_a, pi_i);
                }
            }
            for (ti_i, &ti) in trk_ids.iter().enumerate() {
                let t = &self.tracks[ti];
                if t.layer == a.layer && seg_seg(a.a, a.b, t.a, t.b) <= (a.width + t.width) / 2.0 + 1e-4 {
                    unite(&mut parent, node_a, np + ti_i);
                }
            }
            for (vi_i, &vi) in via_ids.iter().enumerate() {
                let v = &self.vias[vi];
                if v.lo <= a.layer && a.layer <= v.hi && point_seg_dist((v.x, v.y), a.a, a.b) <= v.size / 2.0 + a.width / 2.0 + 1e-4 {
                    unite(&mut parent, node_a, np + nt + vi_i);
                }
            }
            for (aj_i, &aj) in arc_ids.iter().enumerate().skip(ai_i + 1) {
                let o = &self.arcs[aj];
                if o.layer == a.layer && seg_seg(a.a, a.b, o.a, o.b) <= (a.width + o.width) / 2.0 + 1e-4 {
                    unite(&mut parent, node_a, np + nt + nv + aj_i);
                }
            }
            for zi in 0..nz {
                if in_zone(a.a, a.layer, zi) || in_zone(a.b, a.layer, zi) {
                    unite(&mut parent, node_a, np + nt + nv + na + zi);
                }
            }
        }
        // Only keep components that contain at least one pad (or if the net has no pads, skip).
        let mut comp_has_pad: BTreeSet<usize> = BTreeSet::new();
        for pi_i in 0..np {
            comp_has_pad.insert(find(&mut parent, pi_i));
        }
        let mut by_root: BTreeMap<usize, Vec<Anchor>> = BTreeMap::new();
        for &r in &comp_has_pad {
            by_root.insert(r, vec![]);
        }
        for (pi_i, &pi) in pad_ids.iter().enumerate() {
            let r = find(&mut parent, pi_i);
            let fp = &self.pads[pi];
            if let Some(v) = by_root.get_mut(&r) {
                v.push(Anchor { p: (fp.x, fp.y), layers: fp.layers.clone() });
            }
        }
        for (vi_i, &vi) in via_ids.iter().enumerate() {
            let r = find(&mut parent, np + nt + vi_i);
            let via = &self.vias[vi];
            if let Some(v) = by_root.get_mut(&r) {
                v.push(Anchor { p: (via.x, via.y), layers: (via.lo..=via.hi).collect() });
            }
        }
        for (ti_i, &ti) in trk_ids.iter().enumerate() {
            let r = find(&mut parent, np + ti_i);
            let t = &self.tracks[ti];
            if let Some(v) = by_root.get_mut(&r) {
                for pt in [t.a, t.b] {
                    if !v.iter().any(|a| dist(a.p, pt) <= 0.02 && a.layers.contains(&t.layer)) {
                        v.push(Anchor { p: pt, layers: vec![t.layer] });
                    }
                }
            }
        }
        by_root.into_values().map(|anchors| Island { anchors }).collect()
    }

    /// Closest pair of islands `(i, j, anchor_i, anchor_j, gap_mm)`.
    pub(crate) fn closest_island_pair(islands: &[Island]) -> Option<(usize, usize, P, P, f64)> {
        let mut best: Option<(usize, usize, P, P, f64)> = None;
        for i in 0..islands.len() {
            for j in (i + 1)..islands.len() {
                for a in &islands[i].anchors {
                    for b in &islands[j].anchors {
                        let d = dist(a.p, b.p);
                        if best.as_ref().is_none_or(|x| d < x.4) {
                            best = Some((i, j, a.p, b.p, d));
                        }
                    }
                }
            }
        }
        best
    }

    /// All collisions of a track segment `(a, b)` of half-width `hw` on `layer` against everything not in `skip_nets`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn track_hits(&self, a: P, b: P, hw: f64, layer: usize, skip_nets: &[&str], clr: f64, edge_clr: f64, ignore_tracks: &[usize]) -> Vec<Hit> {
        let mut hits = vec![];
        let reach = hw + clr;
        let qbb = seg_bb(a, b, reach);
        for &(ep0, ep1) in &self.edge {
            if seg_seg(a, b, ep0, ep1) - hw < edge_clr - 1e-9 {
                let m = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                hits.push(Hit::Edge { at: m });
                break;
            }
        }
        for (ls, poly, kbb) in &self.track_keepouts {
            if ls.contains(&layer) && bb_overlap(qbb, *kbb) && (point_in_poly(a, poly) || point_in_poly(b, poly) || (0..poly.len()).any(|i| seg_seg(a, b, poly[i], poly[(i + 1) % poly.len()]) < hw - 1e-9)) {
                hits.push(Hit::Keepout { at: ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), layer });
            }
        }
        for p in &self.pads {
            if !p.layers.contains(&layer) || (!p.is_npth && skip_nets.contains(&p.net.as_str())) {
                continue;
            }
            if bb_overlap(qbb, p.bbox) && p.shape.to_seg(a, b) - hw < clr - 1e-9 {
                hits.push(Hit::Pad { net: p.net.clone(), at: (p.x, p.y), layer });
            }
        }
        if self.hole_clearance_mm > clr {
            let hclr = self.hole_clearance_mm;
            let hqbb = seg_bb(a, b, hw + hclr);
            for (hp, hrad, hnet) in &self.pad_holes {
                if !hnet.is_empty() && skip_nets.contains(&hnet.as_str()) {
                    continue;
                }
                let hbb = (hp.0 - hrad, hp.1 - hrad, hp.0 + hrad, hp.1 + hrad);
                if bb_overlap(hqbb, hbb) && point_seg_dist(*hp, a, b) - hw - hrad < hclr - 1e-9 {
                    hits.push(Hit::Hole { net: hnet.clone(), at: *hp });
                }
            }
        }
        for arc in &self.arcs {
            if arc.layer != layer || skip_nets.contains(&arc.net.as_str()) {
                continue;
            }
            if seg_seg(a, b, arc.a, arc.b) - hw - arc.width / 2.0 < clr - 1e-9 {
                hits.push(Hit::Arc { net: arc.net.clone(), at: ((arc.a.0 + arc.b.0) / 2.0, (arc.a.1 + arc.b.1) / 2.0), layer, locked: arc.locked, critical: arc.critical });
            }
        }
        for (id, t) in self.tracks.iter().enumerate() {
            if !t.alive || t.layer != layer || skip_nets.contains(&t.net.as_str()) || ignore_tracks.contains(&id) {
                continue;
            }
            let tbb = seg_bb(t.a, t.b, t.width / 2.0);
            if bb_overlap(qbb, tbb) && seg_seg(a, b, t.a, t.b) - hw - t.width / 2.0 < clr - 1e-9 {
                hits.push(Hit::Track(id));
            }
        }
        for (id, v) in self.vias.iter().enumerate() {
            if !v.alive || !(v.lo <= layer && layer <= v.hi) || skip_nets.contains(&v.net.as_str()) {
                continue;
            }
            let r_eff = (v.size / 2.0 + clr).max(v.drill / 2.0 + self.hole_clearance_mm);
            let r_box = r_eff - clr;
            let vbb = (v.x - r_box, v.y - r_box, v.x + r_box, v.y + r_box);
            if bb_overlap(qbb, vbb) && point_seg_dist((v.x, v.y), a, b) - hw < r_eff - 1e-9 {
                hits.push(Hit::Via(id));
            }
        }
        hits
    }

    /// All collisions of a via at `p` spanning `lo..=hi` against copper of other nets, holes (all nets), keepouts, and edge.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn via_hits(&self, p: P, size: f64, drill: f64, lo: usize, hi: usize, skip_nets: &[&str], clr: f64, edge_clr: f64, h2h: f64, ignore_via: Option<usize>) -> Vec<Hit> {
        let mut hits = vec![];
        let vr = size / 2.0;
        let hr = drill / 2.0;
        let hclr = self.hole_clearance_mm;
        for &(ep0, ep1) in &self.edge {
            if point_seg_dist(p, ep0, ep1) - vr < edge_clr - 1e-9 {
                hits.push(Hit::Edge { at: p });
                break;
            }
        }
        for (ls, poly, kbb) in &self.via_keepouts {
            let pbb = (p.0 - vr, p.1 - vr, p.0 + vr, p.1 + vr);
            if (lo..=hi).any(|l| ls.contains(&l)) && bb_overlap(pbb, *kbb) && (point_in_poly(p, poly) || (0..poly.len()).any(|i| point_seg_dist(p, poly[i], poly[(i + 1) % poly.len()]) < vr - 1e-9)) {
                hits.push(Hit::Keepout { at: p, layer: lo });
            }
        }
        // Hole-to-hole against all drilled pads (honouring any conditional .kicad_dru courtyard waiver)
        // plus copper-to-hole clearance against other-net and NPTH drill holes.
        for &(hp, hrad, ref hnet) in &self.pad_holes {
            let eff_h2h = self.hole_to_hole_pair(p, vr, hp, hrad, h2h);
            let h2h_clash = dist(p, hp) - hr - hrad < eff_h2h - 1e-9;
            let hole_cu_clash = (hnet.is_empty() || !skip_nets.contains(&hnet.as_str())) && dist(p, hp) - vr - hrad < hclr - 1e-9;
            if h2h_clash || hole_cu_clash {
                hits.push(Hit::Hole { net: hnet.clone(), at: hp });
            }
        }
        // Copper clearance on each layer in lo..=hi (and prevent placing a new via inside a same-net SMD pad).
        let mut seen_tracks = BTreeSet::new();
        let mut seen_vias = BTreeSet::new();
        let reach = (vr + clr).max(hr + hclr);
        let qbb = (p.0 - reach, p.1 - reach, p.0 + reach, p.1 + reach);
        for pad in &self.pads {
            if !pad.is_npth && skip_nets.contains(&pad.net.as_str()) {
                let bp = &self.b.footprints[pad.fp].pads[pad.pad];
                if bp.kind == "smd" && pad.layers.iter().any(|&l| lo <= l && l <= hi) && in_pad(bp, p) {
                    hits.push(Hit::Pad { net: pad.net.clone(), at: (pad.x, pad.y), layer: lo });
                }
                continue;
            }
            if pad.layers.iter().any(|&l| lo <= l && l <= hi) && bb_overlap(qbb, pad.bbox) && pad.shape.to_point(p) < reach - 1e-9 {
                hits.push(Hit::Pad { net: pad.net.clone(), at: (pad.x, pad.y), layer: lo });
            }
        }
        for arc in &self.arcs {
            if !(lo <= arc.layer && arc.layer <= hi) || skip_nets.contains(&arc.net.as_str()) {
                continue;
            }
            if point_seg_dist(p, arc.a, arc.b) - arc.width / 2.0 < reach - 1e-9 {
                hits.push(Hit::Arc { net: arc.net.clone(), at: ((arc.a.0 + arc.b.0) / 2.0, (arc.a.1 + arc.b.1) / 2.0), layer: arc.layer, locked: arc.locked, critical: arc.critical });
            }
        }
        for (id, t) in self.tracks.iter().enumerate() {
            if !t.alive || !(lo <= t.layer && t.layer <= hi) || skip_nets.contains(&t.net.as_str()) {
                continue;
            }
            let tbb = seg_bb(t.a, t.b, t.width / 2.0);
            if bb_overlap(qbb, tbb) && point_seg_dist(p, t.a, t.b) - t.width / 2.0 < reach - 1e-9 && seen_tracks.insert(id) {
                hits.push(Hit::Track(id));
            }
        }
        for (id, v) in self.vias.iter().enumerate() {
            if !v.alive || Some(id) == ignore_via {
                continue;
            }
            let eff_h2h = self.hole_to_hole_pair(p, vr, (v.x, v.y), v.size / 2.0, h2h);
            let d = dist(p, (v.x, v.y));
            let hole_clash = d - hr - v.drill / 2.0 < eff_h2h - 1e-9;
            let cu_clash = !skip_nets.contains(&v.net.as_str())
                && v.lo <= hi
                && lo <= v.hi
                && (d - vr - v.size / 2.0 < clr - 1e-9
                    || d - vr - v.drill / 2.0 < hclr - 1e-9
                    || d - hr - v.size / 2.0 < hclr - 1e-9);
            if (hole_clash || cu_clash) && seen_vias.insert(id) {
                if hole_clash && skip_nets.contains(&v.net.as_str()) {
                    hits.push(Hit::Hole { net: v.net.clone(), at: (v.x, v.y) });
                } else {
                    hits.push(Hit::Via(id));
                }
            }
        }
        hits
    }

    /// Check that a track segment of `net` keeps `self_clr` from unrelated own-net copper (away from its ends).
    pub(crate) fn self_clear_track(&self, net: &str, a: P, b: P, hw: f64, layer: usize, join_pts: &[P], ignore_tracks: &[usize], self_clr: f64) -> bool {
        let near_join = |q: P| join_pts.iter().any(|&j| dist(q, j) <= 0.08 + hw);
        for (id, t) in self.tracks.iter().enumerate() {
            if !t.alive || t.net != net || t.layer != layer || ignore_tracks.contains(&id) {
                continue;
            }
            if near_join(t.a) || near_join(t.b) || point_seg_dist(a, t.a, t.b) <= t.width / 2.0 + hw + 0.02 || point_seg_dist(b, t.a, t.b) <= t.width / 2.0 + hw + 0.02 {
                continue;
            }
            if seg_seg(a, b, t.a, t.b) - hw - t.width / 2.0 < self_clr - 1e-9 {
                return false;
            }
        }
        true
    }

    pub(crate) fn hit_to_blocker(&self, h: &Hit) -> Blocker {
        match h {
            Hit::Track(id) => {
                let t = &self.tracks[*id];
                Blocker {
                    kind: "track".into(),
                    net: t.net.clone(),
                    layer: self.st.layers[t.layer].clone(),
                    locked: t.locked,
                    critical: t.critical,
                    at: [r3((t.a.0 + t.b.0) / 2.0), r3((t.a.1 + t.b.1) / 2.0)],
                    uuid: t.uuid.clone(),
                    width_mm: Some(r3(t.width)),
                    corridor_mm: None,
                    spare_mm: None,
                    needed_mm: None,
                }
            }
            Hit::Via(id) => {
                let v = &self.vias[*id];
                Blocker {
                    kind: "via".into(),
                    net: v.net.clone(),
                    layer: self.st.layers[v.lo].clone(),
                    locked: v.locked || v.in_pad,
                    critical: v.critical,
                    at: [r3(v.x), r3(v.y)],
                    uuid: v.uuid.clone(),
                    width_mm: Some(r3(v.size)),
                    corridor_mm: None,
                    spare_mm: None,
                    needed_mm: None,
                }
            }
            Hit::Pad { net, at, layer } => Blocker {
                kind: "pad".into(),
                net: net.clone(),
                layer: self.st.layers[*layer].clone(),
                locked: true,
                critical: false,
                at: [r3(at.0), r3(at.1)],
                uuid: None,
                width_mm: None,
                corridor_mm: None,
                spare_mm: None,
                needed_mm: None,
            },
            Hit::Hole { net, at } => Blocker {
                kind: "hole".into(),
                net: net.clone(),
                layer: "*.Cu".into(),
                locked: true,
                critical: false,
                at: [r3(at.0), r3(at.1)],
                uuid: None,
                width_mm: None,
                corridor_mm: None,
                spare_mm: None,
                needed_mm: None,
            },
            Hit::Arc { net, at, layer, locked, critical } => Blocker {
                kind: "arc".into(),
                net: net.clone(),
                layer: self.st.layers[*layer].clone(),
                locked: *locked,
                critical: *critical,
                at: [r3(at.0), r3(at.1)],
                uuid: None,
                width_mm: None,
                corridor_mm: None,
                spare_mm: None,
                needed_mm: None,
            },
            Hit::Keepout { at, layer } => Blocker {
                kind: "keepout".into(),
                net: String::new(),
                layer: self.st.layers[*layer].clone(),
                locked: true,
                critical: false,
                at: [r3(at.0), r3(at.1)],
                uuid: None,
                width_mm: None,
                corridor_mm: None,
                spare_mm: None,
                needed_mm: None,
            },
            Hit::Edge { at } => Blocker {
                kind: "edge".into(),
                net: String::new(),
                layer: "Edge.Cuts".into(),
                locked: true,
                critical: false,
                at: [r3(at.0), r3(at.1)],
                uuid: None,
                width_mm: None,
                corridor_mm: None,
                spare_mm: None,
                needed_mm: None,
            },
        }
    }

    /// True when any same-net pad, via, arc, or other track touches the interior of track `tid` (away from its ends).
    fn segment_has_interior_junction(&self, tid: usize) -> bool {
        let t = &self.tracks[tid];
        let at_end = |q: P| dist(q, t.a) <= JOIN_MM || dist(q, t.b) <= JOIN_MM;
        for (oid, o) in self.tracks.iter().enumerate() {
            if !o.alive || oid == tid || o.net != t.net || o.layer != t.layer {
                continue;
            }
            for q in [o.a, o.b] {
                if !at_end(q) && point_seg_dist(q, t.a, t.b) <= (t.width + o.width) / 2.0 + JOIN_MM {
                    return true;
                }
            }
            // Crossing same-net track in the interior
            if !at_end(o.a) && !at_end(o.b) && seg_seg(t.a, t.b, o.a, o.b) <= (t.width + o.width) / 2.0 + JOIN_MM {
                return true;
            }
        }
        for v in self.vias.iter().filter(|v| v.alive && v.net == t.net && v.lo <= t.layer && t.layer <= v.hi) {
            let vp = (v.x, v.y);
            if !at_end(vp) && point_seg_dist(vp, t.a, t.b) <= v.size / 2.0 + t.width / 2.0 + JOIN_MM {
                return true;
            }
        }
        for fp in self.pads.iter().filter(|p| !p.is_npth && p.net == t.net && p.layers.contains(&t.layer)) {
            let bp = &self.b.footprints[fp.fp].pads[fp.pad];
            if !in_pad(bp, t.a) && !in_pad(bp, t.b) && fp.shape.to_seg(t.a, t.b) <= t.width / 2.0 + JOIN_MM {
                return true;
            }
        }
        for arc in self.arcs.iter().filter(|a| a.net == t.net && a.layer == t.layer) {
            if seg_seg(t.a, t.b, arc.a, arc.b) <= (t.width + arc.width) / 2.0 + JOIN_MM && !at_end(arc.a) && !at_end(arc.b) {
                return true;
            }
        }
        false
    }

    /// Measure the corridor width perpendicular to track `track_id` at point `at` (projected onto the track).
    /// Returns `(corridor_mm, used_mm, spare_mm, needed_mm)` where fixed walls are pads, holes, keepouts, edges,
    /// arcs, and locked/critical copper.
    fn measure_corridor(&self, track_id: usize, at: P, target_width: f64, clr: f64, edge_clr: f64, unlock: bool) -> (f64, f64, f64, f64) {
        let t = &self.tracks[track_id];
        let len = dist(t.a, t.b);
        if len < 1e-6 {
            let need = target_width + clr;
            return (0.0, t.width + 2.0 * clr, 0.0, need);
        }
        let u = ((t.b.0 - t.a.0) / len, (t.b.1 - t.a.1) / len);
        let n = (-u.1, u.0);
        // Project `at` onto track `t`
        let proj_t = (((at.0 - t.a.0) * u.0 + (at.1 - t.a.1) * u.1) / len).clamp(0.0, 1.0);
        let q = (t.a.0 + u.0 * proj_t * len, t.a.1 + u.1 * proj_t * len);
        let layer = t.layer;

        // Cast rays in +n and -n to find the nearest fixed barrier edge on each side.
        // Returns `(distance, hit_edge)` so board-edge sides already inset by `edge_clr` do not double-charge `clr`.
        let cast = |sign: f64| -> (f64, bool) {
            let step = 0.02;
            let mut d = step;
            while d <= CORRIDOR_RAY_MM {
                let pt = (q.0 + n.0 * sign * d, q.1 + n.1 * sign * d);
                if self.edge.iter().any(|&(e0, e1)| point_seg_dist(pt, e0, e1) < edge_clr) {
                    return ((d - step).max(0.0), true);
                }
                if self.track_keepouts.iter().any(|(ls, poly, _)| ls.contains(&layer) && point_in_poly(pt, poly)) {
                    return ((d - step).max(0.0), true);
                }
                for pad in &self.pads {
                    if !pad.is_npth && pad.net == t.net {
                        continue;
                    }
                    if pad.layers.contains(&layer) && pad.shape.to_point(pt) <= 0.0 {
                        return ((d - step).max(0.0), false);
                    }
                }
                for arc in &self.arcs {
                    if arc.layer == layer && point_seg_dist(pt, arc.a, arc.b) <= arc.width / 2.0 {
                        return ((d - step).max(0.0), false);
                    }
                }
                for (tid, ot) in self.tracks.iter().enumerate() {
                    if !ot.alive || ot.layer != layer || tid == track_id {
                        continue;
                    }
                    if !self.is_track_movable(tid, unlock) && point_seg_dist(pt, ot.a, ot.b) <= ot.width / 2.0 {
                        return ((d - step).max(0.0), false);
                    }
                }
                for (vid, ov) in self.vias.iter().enumerate() {
                    if !ov.alive || !(ov.lo <= layer && layer <= ov.hi) {
                        continue;
                    }
                    if !self.is_via_movable(vid, unlock) && dist(pt, (ov.x, ov.y)) <= ov.size / 2.0 {
                        return ((d - step).max(0.0), false);
                    }
                }
                d += step;
            }
            (CORRIDOR_RAY_MM, true)
        };

        let (d_pos, edge_pos) = cast(1.0);
        let (d_neg, edge_neg) = cast(-1.0);
        let p_neg = (q.0 - n.0 * d_neg, q.1 - n.1 * d_neg);
        let p_pos = (q.0 + n.0 * d_pos, q.1 + n.1 * d_pos);
        let corridor = d_pos + d_neg;

        // Collect all alive movable track segments on `layer` intersecting `[p_neg, p_pos]` that are parallel (within 45 deg).
        let mut track_widths: Vec<f64> = vec![t.width];
        for (tid, ot) in self.tracks.iter().enumerate() {
            if !ot.alive || ot.layer != layer || tid == track_id || !self.is_track_movable(tid, unlock) {
                continue;
            }
            let olen = dist(ot.a, ot.b);
            if olen < 1e-6 {
                continue;
            }
            let ou = ((ot.b.0 - ot.a.0) / olen, (ot.b.1 - ot.a.1) / olen);
            if (u.0 * ou.0 + u.1 * ou.1).abs() < 0.707 {
                continue;
            }
            if seg_seg(p_neg, p_pos, ot.a, ot.b) <= ot.width / 2.0 + 0.01 {
                track_widths.push(ot.width);
            }
        }
        let k = track_widths.len();
        let wall_clrs = usize::from(!edge_pos) + usize::from(!edge_neg);
        let used = track_widths.iter().sum::<f64>() + (k.saturating_sub(1) + wall_clrs) as f64 * clr;
        let spare = corridor - used;
        let needed = target_width + clr;
        (r3(corridor), r3(used), r3(spare), r3(needed))
    }
}

// --- multi-layer grid A* (clean and weighted-barrier)

const CELL_FREE: u8 = 0;
const CELL_MOVABLE: u8 = 1;
const CELL_LOCKED: u8 = 2;
const CELL_FIXED: u8 = 3;

struct PathGrid {
    x0: f64,
    y0: f64,
    pitch: f64,
    nx: usize,
    ny: usize,
    layers: Vec<usize>,
    /// Per local layer index: flattened `ny * nx` cell classification (`CELL_FREE` / `CELL_MOVABLE` / `CELL_FIXED`).
    trk: Vec<Vec<u8>>,
    /// Flattened `ny * nx` via legality (`CELL_FREE` / `CELL_MOVABLE` / `CELL_FIXED`).
    via: Vec<u8>,
}

impl PathGrid {
    fn xy(&self, i: usize, j: usize) -> P {
        (self.x0 + i as f64 * self.pitch, self.y0 + j as f64 * self.pitch)
    }

    fn ij(&self, p: P) -> (usize, usize) {
        let i = ((p.0 - self.x0) / self.pitch).round().clamp(0.0, (self.nx - 1) as f64) as usize;
        let j = ((p.1 - self.y0) / self.pitch).round().clamp(0.0, (self.ny - 1) as f64) as usize;
        (i, j)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        sc: &Scene,
        layers: &[usize],
        skip_nets: &[&str],
        hw: f64,
        rules: &Rules,
        bbox: (f64, f64, f64, f64),
        base_pitch: f64,
        unlock: bool,
        protected_nets: &BTreeSet<String>,
    ) -> PathGrid {
        let mut pitch = base_pitch;
        let w = (bbox.2 - bbox.0).max(0.2);
        let h = (bbox.3 - bbox.1).max(0.2);
        // Keep per-layer cell count bounded (~160k cells) so even board-wide queries finish quickly.
        while ((w / pitch).ceil() as usize + 1) * ((h / pitch).ceil() as usize + 1) > 160_000 {
            pitch *= 1.5;
        }
        let nx = (w / pitch).ceil() as usize + 1;
        let ny = (h / pitch).ceil() as usize + 1;
        let ncell = nx * ny;
        let mut trk = vec![vec![CELL_FREE; ncell]; layers.len()];
        let mut via = vec![CELL_FREE; ncell];

        let grid_margin = (pitch * 0.25).min(0.012);
        let vr = rules.via_mm / 2.0;
        let hr = rules.drill_mm / 2.0;
        let trk_r = hw + rules.clearance_mm + grid_margin;
        let via_r = vr + rules.clearance_mm + grid_margin;
        let x0 = bbox.0;
        let y0 = bbox.1;
        let span = |lo: f64, hi: f64, origin: f64, max: usize| -> (usize, usize) {
            let a = ((lo - origin) / pitch).floor().max(0.0) as usize;
            let b = ((hi - origin) / pitch).ceil().max(0.0) as usize;
            (a.min(max), b.min(max))
        };
        let layer_pos = |l: usize| layers.iter().position(|&x| x == l);
        // Through-vias always span every copper layer on the board, even when routing on an inner subset.
        let via_lo = 0;
        let via_hi = sc.st.layers.len().saturating_sub(1);

        let mark = |buf: &mut [u8], idx: usize, val: u8| {
            if val > buf[idx] {
                buf[idx] = val;
            }
        };

        // Paint fixed pads (and mark same-net SMD pads in grid.via so A* avoids via-in-pad).
        for pad in &sc.pads {
            if !pad.is_npth && skip_nets.contains(&pad.net.as_str()) {
                let bp = &sc.b.footprints[pad.fp].pads[pad.pad];
                if bp.kind == "smd" {
                    let bb = pad.bbox;
                    let (ix0, ix1) = span(bb.0 - vr, bb.2 + vr, x0, nx - 1);
                    let (iy0, iy1) = span(bb.1 - vr, bb.3 + vr, y0, ny - 1);
                    for j in iy0..=iy1 {
                        let py = y0 + j as f64 * pitch;
                        for i in ix0..=ix1 {
                            let px = x0 + i as f64 * pitch;
                            if in_pad(bp, (px, py)) {
                                mark(&mut via, j * nx + i, CELL_FIXED);
                            }
                        }
                    }
                }
                continue;
            }
            let bb = pad.bbox;
            let (ix0, ix1) = span(bb.0 - via_r, bb.2 + via_r, x0, nx - 1);
            let (iy0, iy1) = span(bb.1 - via_r, bb.3 + via_r, y0, ny - 1);
            let pad_on_via = pad.layers.iter().any(|&l| via_lo <= l && l <= via_hi);
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    let d = pad.shape.to_point((px, py));
                    if d < trk_r {
                        for &pl in &pad.layers {
                            if let Some(li) = layer_pos(pl) {
                                mark(&mut trk[li], j * nx + i, CELL_FIXED);
                            }
                        }
                    }
                    if pad_on_via && d < via_r {
                        mark(&mut via, j * nx + i, CELL_FIXED);
                    }
                }
            }
        }
        // Paint fixed pad drill holes (hole_to_hole for all nets, plus min_hole_clearance for other-net / NPTH holes).
        let hclr = sc.hole_clearance_mm;
        for (hp, hrad, hnet) in &sc.pad_holes {
            let eff_h2h = sc.hole_to_hole_at(*hp, *hrad, rules.hole_to_hole_mm);
            let other_hole = hnet.is_empty() || !skip_nets.contains(&hnet.as_str());
            let r_v = (hrad + hr + eff_h2h).max(if other_hole { hrad + vr + hclr } else { 0.0 }) + grid_margin;
            let r_t = if other_hole && hclr > rules.clearance_mm { hrad + hw + hclr + grid_margin } else { 0.0 };
            let r = r_v.max(r_t);
            let (ix0, ix1) = span(hp.0 - r, hp.0 + r, x0, nx - 1);
            let (iy0, iy1) = span(hp.1 - r, hp.1 + r, y0, ny - 1);
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    let d = dist((px, py), *hp);
                    if d < r_v {
                        mark(&mut via, j * nx + i, CELL_FIXED);
                    }
                    if r_t > 0.0 && d < r_t {
                        for layer_buf in &mut trk {
                            mark(layer_buf, j * nx + i, CELL_FIXED);
                        }
                    }
                }
            }
        }
        // Paint fixed arcs
        for arc in &sc.arcs {
            if skip_nets.contains(&arc.net.as_str()) {
                continue;
            }
            let r_t = arc.width / 2.0 + trk_r;
            let r_v = arc.width / 2.0 + via_r;
            let r = r_t.max(r_v);
            let bb = seg_bb(arc.a, arc.b, r);
            let (ix0, ix1) = span(bb.0, bb.2, x0, nx - 1);
            let (iy0, iy1) = span(bb.1, bb.3, y0, ny - 1);
            let li_opt = layer_pos(arc.layer);
            let on_via = via_lo <= arc.layer && arc.layer <= via_hi;
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    let d = point_seg_dist((px, py), arc.a, arc.b);
                    if let Some(li) = li_opt
                        && d < r_t
                    {
                        mark(&mut trk[li], j * nx + i, CELL_FIXED);
                    }
                    if on_via && d < r_v {
                        mark(&mut via, j * nx + i, CELL_FIXED);
                    }
                }
            }
        }
        // Paint tracks (movable vs locked/critical)
        for (tid, t) in sc.tracks.iter().enumerate() {
            if !t.alive || skip_nets.contains(&t.net.as_str()) {
                continue;
            }
            let val = if sc.is_track_movable(tid, unlock) && !protected_nets.contains(&t.net) { CELL_MOVABLE } else { CELL_LOCKED };
            let r_t = t.width / 2.0 + trk_r;
            let r_v = t.width / 2.0 + via_r;
            let r = r_t.max(r_v);
            let bb = seg_bb(t.a, t.b, r);
            let (ix0, ix1) = span(bb.0, bb.2, x0, nx - 1);
            let (iy0, iy1) = span(bb.1, bb.3, y0, ny - 1);
            let li_opt = layer_pos(t.layer);
            let on_via = via_lo <= t.layer && t.layer <= via_hi;
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    let d = point_seg_dist((px, py), t.a, t.b);
                    if let Some(li) = li_opt
                        && d < r_t
                    {
                        mark(&mut trk[li], j * nx + i, val);
                    }
                    if on_via && d < r_v {
                        mark(&mut via, j * nx + i, val);
                    }
                }
            }
        }
        // Paint vias (movable vs locked/critical vs fixed in-pad)
        for (vid, v) in sc.vias.iter().enumerate() {
            if !v.alive {
                continue;
            }
            let same_net = skip_nets.contains(&v.net.as_str());
            let movable = !same_net && sc.is_via_movable(vid, unlock) && !protected_nets.contains(&v.net);
            let val = if movable {
                CELL_MOVABLE
            } else if !same_net && !v.in_pad {
                CELL_LOCKED
            } else {
                CELL_FIXED
            };
            let eff_h2h = sc.hole_to_hole_at((v.x, v.y), v.size / 2.0, rules.hole_to_hole_mm);
            let local_h2h_r = hr + eff_h2h + grid_margin;
            let r_t = (v.size / 2.0 + trk_r).max(v.drill / 2.0 + hw + hclr + grid_margin);
            let r_v = (v.size / 2.0 + via_r)
                .max(v.drill / 2.0 + local_h2h_r)
                .max(v.drill / 2.0 + vr + hclr + grid_margin)
                .max(v.size / 2.0 + hr + hclr + grid_margin);
            let r = if same_net { v.drill / 2.0 + local_h2h_r } else { r_t.max(r_v) };
            let (ix0, ix1) = span(v.x - r, v.x + r, x0, nx - 1);
            let (iy0, iy1) = span(v.y - r, v.y + r, y0, ny - 1);
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    let d = dist((px, py), (v.x, v.y));
                    if !same_net && d < r_t {
                        for l in v.lo..=v.hi {
                            if let Some(li) = layer_pos(l) {
                                mark(&mut trk[li], j * nx + i, val);
                            }
                        }
                    }
                    let via_thresh = if same_net { v.drill / 2.0 + local_h2h_r } else { r_v };
                    if d < via_thresh {
                        let v_val = if same_net { CELL_FIXED } else { val };
                        mark(&mut via, j * nx + i, v_val);
                    }
                }
            }
        }
        // Paint board edge clearance
        let edge_r_t = rules.edge_mm + hw + grid_margin;
        let edge_r_v = rules.edge_mm + vr + grid_margin;
        let edge_r = edge_r_t.max(edge_r_v);
        for &(e0, e1) in &sc.edge {
            let bb = seg_bb(e0, e1, edge_r);
            let (ix0, ix1) = span(bb.0, bb.2, x0, nx - 1);
            let (iy0, iy1) = span(bb.1, bb.3, y0, ny - 1);
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    let d = point_seg_dist((px, py), e0, e1);
                    if d < edge_r_t {
                        for tl in &mut trk {
                            mark(tl, j * nx + i, CELL_FIXED);
                        }
                    }
                    if d < edge_r_v {
                        mark(&mut via, j * nx + i, CELL_FIXED);
                    }
                }
            }
        }
        // Paint track keepouts (inflated by trk_r) and via keepouts (inflated by via_r).
        for (ls, poly, kbb) in &sc.track_keepouts {
            let (ix0, ix1) = span(kbb.0 - trk_r, kbb.2 + trk_r, x0, nx - 1);
            let (iy0, iy1) = span(kbb.1 - trk_r, kbb.3 + trk_r, y0, ny - 1);
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    if poly_dist((px, py), poly) < hw + grid_margin {
                        for &kl in ls {
                            if let Some(li) = layer_pos(kl) {
                                mark(&mut trk[li], j * nx + i, CELL_FIXED);
                            }
                        }
                    }
                }
            }
        }
        for (ls, poly, kbb) in &sc.via_keepouts {
            if !(via_lo..=via_hi).any(|l| ls.contains(&l)) {
                continue;
            }
            let (ix0, ix1) = span(kbb.0 - via_r, kbb.2 + via_r, x0, nx - 1);
            let (iy0, iy1) = span(kbb.1 - via_r, kbb.3 + via_r, y0, ny - 1);
            for j in iy0..=iy1 {
                let py = y0 + j as f64 * pitch;
                for i in ix0..=ix1 {
                    let px = x0 + i as f64 * pitch;
                    if poly_dist((px, py), poly) < vr + grid_margin {
                        mark(&mut via, j * nx + i, CELL_FIXED);
                    }
                }
            }
        }
        PathGrid { x0, y0, pitch, nx, ny, layers: layers.to_vec(), trk, via }
    }

    /// Run multi-layer A* between `starts` and `goals` (local layer index, grid `(i, j)`).
    /// When `allow_movable` is false, only `CELL_FREE` cells are traversed.
    /// When `allow_fixed` is true, even `CELL_FIXED` cells are traversed with huge penalty (for diagnostics).
    fn search(&self, starts: &[(usize, (usize, usize))], goals: &[(usize, (usize, usize))], allow_movable: bool, allow_fixed: bool) -> Option<Vec<(usize, (usize, usize))>> {
        if starts.is_empty() || goals.is_empty() {
            return None;
        }
        let nl = self.layers.len();
        let ncell = self.nx * self.ny;
        let total = nl * ncell;
        let idx = |l: usize, i: usize, j: usize| (l * self.ny + j) * self.nx + i;
        let mut gscore = vec![f64::INFINITY; total];
        let mut prev = vec![usize::MAX; total];
        let mut goal_mask = vec![false; total];
        let mut goal_pts: Vec<P> = vec![];
        for &(l, (i, j)) in goals {
            goal_mask[idx(l, i, j)] = true;
            goal_pts.push(self.xy(i, j));
        }
        let heur = |i: usize, j: usize| -> f64 {
            let p = self.xy(i, j);
            goal_pts.iter().map(|&gp| dist(p, gp)).fold(f64::INFINITY, f64::min)
        };

        #[derive(Copy, Clone)]
        struct State {
            f: f64,
            g: f64,
            node: usize,
        }
        impl PartialEq for State {
            fn eq(&self, other: &Self) -> bool {
                self.f.to_bits() == other.f.to_bits() && self.node == other.node
            }
        }
        impl Eq for State {}
        impl Ord for State {
            fn cmp(&self, other: &Self) -> Ordering {
                other.f.total_cmp(&self.f).then_with(|| self.node.cmp(&other.node))
            }
        }
        impl PartialOrd for State {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let mut heap = BinaryHeap::new();
        for &(l, (i, j)) in starts {
            let s = idx(l, i, j);
            gscore[s] = 0.0;
            heap.push(State { f: heur(i, j), g: 0.0, node: s });
        }

        const MOVABLE_PENALTY: f64 = 18.0;
        const LOCKED_PENALTY: f64 = 2_000.0;
        const FIXED_PENALTY: f64 = 100_000.0;
        const VIA_COST: f64 = 2.0;
        const DIRS: [(isize, isize, f64); 8] = [
            (1, 0, 1.0),
            (-1, 0, 1.0),
            (0, 1, 1.0),
            (0, -1, 1.0),
            (1, 1, std::f64::consts::SQRT_2),
            (1, -1, std::f64::consts::SQRT_2),
            (-1, 1, std::f64::consts::SQRT_2),
            (-1, -1, std::f64::consts::SQRT_2),
        ];

        let mut reached = None;
        let mut expansions = 0usize;
        const MAX_EXPANSIONS: usize = 120_000;
        while let Some(State { g, node, .. }) = heap.pop() {
            if g > gscore[node] + 1e-12 {
                continue;
            }
            if goal_mask[node] {
                reached = Some(node);
                break;
            }
            expansions += 1;
            if expansions > MAX_EXPANSIONS {
                break;
            }
            let l = node / ncell;
            let rem = node % ncell;
            let j = rem / self.nx;
            let i = rem % self.nx;
            let cur_cell = self.trk[l][rem];

            // 8 planar neighbors
            for (di, dj, mul) in DIRS {
                let (ni, nj) = (i as isize + di, j as isize + dj);
                if ni < 0 || nj < 0 || ni as usize >= self.nx || nj as usize >= self.ny {
                    continue;
                }
                let (ni, nj) = (ni as usize, nj as usize);
                let nrem = nj * self.nx + ni;
                let nnode = l * ncell + nrem;
                let c = if goal_mask[nnode] { CELL_FREE } else { self.trk[l][nrem] };
                let pen = match c {
                    CELL_FREE => 0.0,
                    CELL_MOVABLE if allow_movable => {
                        // Entering a movable blocker costs more than continuing through it so A* minimizes crossings.
                        if cur_cell == CELL_MOVABLE { MOVABLE_PENALTY * 0.25 } else { MOVABLE_PENALTY }
                    }
                    CELL_LOCKED if allow_fixed => LOCKED_PENALTY,
                    CELL_FIXED if allow_fixed => FIXED_PENALTY,
                    _ => continue,
                };
                let ng = g + self.pitch * mul + pen;
                if ng < gscore[nnode] {
                    gscore[nnode] = ng;
                    prev[nnode] = node;
                    heap.push(State { f: ng + heur(ni, nj), g: ng, node: nnode });
                }
            }

            // Layer transitions via a through-via
            if nl > 1 {
                let vc = self.via[rem];
                let vpen = match vc {
                    CELL_FREE => Some(VIA_COST),
                    CELL_MOVABLE if allow_movable => Some(VIA_COST + MOVABLE_PENALTY * 2.0),
                    CELL_LOCKED if allow_fixed => Some(VIA_COST + LOCKED_PENALTY),
                    CELL_FIXED if allow_fixed => Some(VIA_COST + FIXED_PENALTY),
                    _ => None,
                };
                if let Some(vp) = vpen {
                    for nl_i in 0..nl {
                        if nl_i == l {
                            continue;
                        }
                        let nnode = nl_i * ncell + rem;
                        let tc = if goal_mask[nnode] { CELL_FREE } else { self.trk[nl_i][rem] };
                        let tpen = match tc {
                            CELL_FREE => 0.0,
                            CELL_MOVABLE if allow_movable => MOVABLE_PENALTY * 0.5,
                            CELL_LOCKED if allow_fixed => LOCKED_PENALTY,
                            CELL_FIXED if allow_fixed => FIXED_PENALTY,
                            _ => continue,
                        };
                        let ng = g + vp + tpen;
                        if ng < gscore[nnode] {
                            gscore[nnode] = ng;
                            prev[nnode] = node;
                            heap.push(State { f: ng + heur(i, j), g: ng, node: nnode });
                        }
                    }
                }
            }
        }

        let mut cur = reached?;
        let mut rev = vec![];
        while cur != usize::MAX {
            let l = cur / ncell;
            let rem = cur % ncell;
            rev.push((l, (rem % self.nx, rem / self.nx)));
            cur = prev[cur];
        }
        rev.reverse();
        Some(rev)
    }

    /// Line-of-sight check between two grid cells on local layer `l`, allowing cells up to `max_cell`.
    fn los(&self, l: usize, a: (usize, usize), b: (usize, usize), max_cell: u8) -> bool {
        let (x0, y0) = (a.0 as f64, a.1 as f64);
        let (x1, y1) = (b.0 as f64, b.1 as f64);
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).max(1) * 2;
        for s in 1..steps {
            let t = s as f64 / steps as f64;
            let i = (x0 + (x1 - x0) * t).round() as usize;
            let j = (y0 + (y1 - y0) * t).round() as usize;
            if self.trk[l][j * self.nx + i] > max_cell {
                return false;
            }
        }
        true
    }

    /// Smooth a raw grid path into per-layer polylines (board layer index, points), keeping exact start and end points.
    fn smooth_to_runs(&self, raw: &[(usize, (usize, usize))], exact_start: P, exact_end: P, max_cell: u8) -> Vec<(usize, Vec<P>)> {
        let mut runs: Vec<(usize, Vec<(usize, usize)>)> = vec![];
        for &(l, ij) in raw {
            match runs.last_mut() {
                Some(r) if r.0 == l => r.1.push(ij),
                _ => runs.push((l, vec![ij])),
            }
        }
        let nruns = runs.len();
        let mut out = vec![];
        for (ri, (l, pts)) in runs.into_iter().enumerate() {
            let mut keep = vec![pts[0]];
            let mut i = 0;
            while i + 1 < pts.len() {
                let mut j = pts.len() - 1;
                while j > i + 1 && !self.los(l, pts[i], pts[j], max_cell) {
                    j -= 1;
                }
                keep.push(pts[j]);
                i = j;
            }
            let mut coords: Vec<P> = keep.into_iter().map(|q| round6(self.xy(q.0, q.1))).collect();
            if ri == 0 && !coords.is_empty() {
                let es = round6(exact_start);
                if nruns > 1 && coords.len() == 1 {
                    // Keep the shared via point intact and connect exact_start to it on the first layer.
                    if dist(es, coords[0]) > 1e-6 {
                        coords.insert(0, es);
                    }
                } else {
                    coords[0] = es;
                }
            }
            if ri + 1 == nruns && !coords.is_empty() {
                let ee = round6(exact_end);
                if nruns > 1 && coords.len() == 1 {
                    // Keep the shared via point intact and connect it to exact_end on the last layer.
                    if dist(coords[0], ee) > 1e-6 {
                        coords.push(ee);
                    }
                } else {
                    *coords.last_mut().unwrap() = ee;
                }
            }
            coords = simplify_poly(&coords);
            out.push((self.layers[l], coords));
        }
        out
    }
}

pub(crate) fn simplify_poly(pts: &[P]) -> Vec<P> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut v = vec![pts[0]];
    for (k, &p) in pts.iter().enumerate().skip(1) {
        if dist(*v.last().unwrap(), p) > JOIN_MM || k + 1 == pts.len() {
            if k + 1 == pts.len() && v.len() > 1 && dist(*v.last().unwrap(), p) <= JOIN_MM {
                v.pop();
            }
            v.push(p);
        }
    }
    let mut out = vec![v[0]];
    for k in 1..v.len() {
        if k + 1 < v.len() && point_seg_dist(v[k], *out.last().unwrap(), v[k + 1]) < 1e-4 {
            continue;
        }
        out.push(v[k]);
    }
    out
}

/// Resolve CLI layer names against board copper layers.
pub(crate) fn resolve_layers(st: &Stack, requested: &[String]) -> Result<Vec<usize>> {
    if requested.is_empty() {
        return Ok((0..st.layers.len()).collect());
    }
    let mut out = vec![];
    for name in requested {
        let Some(idx) = st.index(name) else {
            return Err(refused("bad-layer", format!("{name} is not a copper layer of this board")));
        };
        if !out.contains(&idx) {
            out.push(idx);
        }
    }
    Ok(out)
}

/// Parse a length token with KiCad units (`mm`, `mil`, `in`, `um` / `µm`, or bare mm) into millimetres.
fn parse_dru_len(tok: &str) -> Option<f64> {
    let s = tok.trim();
    let (num, scale) = if let Some(v) = s.strip_suffix("mm") {
        (v, 1.0)
    } else if let Some(v) = s.strip_suffix("mil") {
        (v, 0.0254)
    } else if let Some(v) = s.strip_suffix("in") {
        (v, 25.4)
    } else if let Some(v) = s.strip_suffix("um").or_else(|| s.strip_suffix("µm")) {
        (v, 0.001)
    } else {
        (s, 1.0)
    };
    let v: f64 = num.trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v * scale)
}

/// Parse the strictest unconditional `(constraint hole_to_hole (min ...))` minimum from a `.kicad_dru` file.
/// Rules carrying a `(condition ...)` are skipped here; positive courtyard waivers are parsed separately.
fn parse_dru_hole_to_hole(dru: &str) -> Option<f64> {
    let root = parse_dru_root(dru)?;
    let mut max_mm: Option<f64> = None;
    for rule in root.find_all("rule") {
        if rule.find("condition").is_some() {
            continue;
        }
        for con in rule.find_all("constraint") {
            if con.arg(1) != Some("hole_to_hole") {
                continue;
            }
            if let Some(mn) = con.find("min")
                && let Some(tok) = mn.arg(1)
                && let Some(mm) = parse_dru_len(tok)
            {
                max_mm = Some(max_mm.map_or(mm, |cur| cur.max(mm)));
            }
        }
    }
    max_mm
}

/// Strip `#` line comments outside double quotes from `.kicad_dru` and parse as an s-expression root.
fn parse_dru_root(dru: &str) -> Option<crate::sexpr::Node> {
    let mut cleaned = String::with_capacity(dru.len() + 2);
    cleaned.push('(');
    for line in dru.lines() {
        let mut in_str = false;
        let mut esc = false;
        for ch in line.chars() {
            if in_str {
                cleaned.push(ch);
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
            } else if ch == '#' {
                break;
            } else {
                if ch == '"' {
                    in_str = true;
                }
                cleaned.push(ch);
            }
        }
        cleaned.push('\n');
    }
    cleaned.push(')');
    crate::sexpr::parse(&cleaned).ok()
}

/// Extract pure positive courtyard-conditional `(constraint hole_to_hole (min ...))` waivers from
/// `.kicad_dru` (returning `(refs, require_both, min_mm)`). Conditions with negation (`!`) or
/// unrecognized predicates are rejected so waivers are never over-applied.
fn parse_dru_courtyard_waivers(dru: &str) -> Vec<(Vec<String>, bool, f64)> {
    let Some(root) = parse_dru_root(dru) else {
        return vec![];
    };
    let mut out = vec![];
    for rule in root.find_all("rule") {
        let Some(cond_node) = rule.find("condition") else {
            continue;
        };
        let Some(cond) = cond_node.arg(1) else {
            continue;
        };
        let trimmed = cond.trim();
        // Reject any negation anywhere in the condition.
        if trimmed.contains('!') {
            continue;
        }
        let has_and = trimmed.contains("&&");
        let has_or = trimmed.contains("||");
        // Reject mixed && / || expressions where precedence cannot be reduced to a single flag.
        if has_and && has_or {
            continue;
        }
        let mut refs: Vec<String> = vec![];
        let mut residual = String::new();
        let mut rest = trimmed;
        while !rest.is_empty() {
            let next_a = rest.find("A.intersectsCourtyard(");
            let next_b = rest.find("B.intersectsCourtyard(");
            let next = match (next_a, next_b) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let Some(pos) = next else {
                residual.push_str(rest);
                break;
            };
            residual.push_str(&rest[..pos]);
            let after_call = &rest[pos + "A.intersectsCourtyard(".len()..];
            let Some(end) = after_call.find(')') else {
                residual.push_str(&rest[pos..]);
                break;
            };
            let inner = after_call[..end].trim().trim_matches(|c| c == '\'' || c == '"');
            if !inner.is_empty() && !refs.iter().any(|r| r == inner) {
                refs.push(inner.to_string());
            }
            rest = &after_call[end + 1..];
        }
        if refs.is_empty() {
            continue;
        }
        // Reject if any unrecognized predicate remains once operators, parentheses and spaces are stripped.
        let leftover = residual.replace("&&", "").replace("||", "");
        if leftover.chars().any(|c| !c.is_whitespace() && c != '(' && c != ')') {
            continue;
        }
        let require_both = has_and && !has_or;
        for con in rule.find_all("constraint") {
            if con.arg(1) != Some("hole_to_hole") {
                continue;
            }
            if let Some(mn) = con.find("min")
                && let Some(tok) = mn.arg(1)
                && let Some(mm) = parse_dru_len(tok)
            {
                out.push((refs.clone(), require_both, mm));
            }
        }
    }
    out
}

fn validate_numeric_opts(width_mm: Option<f64>, clearance_mm: Option<f64>, via_mm: Option<f64>, drill_mm: Option<f64>, max_shove_mm: f64, rules: &Rules) -> Result<()> {
    if let Some(w) = width_mm
        && !(w > 0.0 && w.is_finite())
    {
        return Err(refused("usage", "--width must be finite and above 0"));
    }
    if let Some(c) = clearance_mm
        && !(c >= 0.0 && c.is_finite())
    {
        return Err(refused("usage", "--clearance must be finite and 0 or more"));
    }
    if let Some(v) = via_mm
        && !(v > 0.0 && v.is_finite())
    {
        return Err(refused("usage", "--via must be finite and above 0"));
    }
    if let Some(d) = drill_mm
        && !(d > 0.0 && d.is_finite())
    {
        return Err(refused("usage", "--drill must be finite and above 0"));
    }
    if !(rules.drill_mm > 0.0 && rules.via_mm > rules.drill_mm && rules.via_mm.is_finite() && rules.drill_mm.is_finite()) {
        return Err(refused("usage", format!("via diameter ({} mm) must exceed via drill ({} mm)", r3(rules.via_mm), r3(rules.drill_mm))));
    }
    if !(max_shove_mm >= 0.0 && max_shove_mm.is_finite()) {
        return Err(refused("usage", "--max-shove-mm must be finite and 0 or more"));
    }
    Ok(())
}

pub(crate) fn effective_rules(board_path: &Path, clearance_mm: Option<f64>, via_mm: Option<f64>, drill_mm: Option<f64>) -> Rules {
    let mut r = board_rules(board_path);
    // Honour stricter hole_to_hole minimums from a companion .kicad_dru (e.g. a 0.50 mm board rule
    // paired with a 0.25 mm BGA courtyard waiver in .kicad_pro).
    if let Ok(dru) = std::fs::read_to_string(board_path.with_extension("kicad_dru"))
        && let Some(h2h) = parse_dru_hole_to_hole(&dru)
        && h2h > r.hole_to_hole_mm
    {
        r.hole_to_hole_mm = h2h;
    }
    if let Some(c) = clearance_mm {
        r.clearance_mm = c;
    }
    if let Some(v) = via_mm {
        r.via_mm = v;
    }
    if let Some(d) = drill_mm {
        r.drill_mm = d;
    }
    r
}

fn padded_box(a: P, b: P, pad: f64, board_bb: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    (
        (a.0.min(b.0) - pad).max(board_bb.0 - 0.5),
        (a.1.min(b.1) - pad).max(board_bb.1 - 0.5),
        (a.0.max(b.0) + pad).min(board_bb.2 + 0.5),
        (a.1.max(b.1) + pad).min(board_bb.3 + 0.5),
    )
}

/// Find a path between two islands on `sc`. Returns `(runs, exact_start, exact_end)` where each run is `(layer_idx, pts)`.
#[allow(clippy::too_many_arguments)]
fn find_island_path(
    sc: &Scene,
    net: &str,
    a: &Island,
    b: &Island,
    layers: &[usize],
    width: f64,
    rules: &Rules,
    unlock: bool,
    protected: &BTreeSet<String>,
    allow_movable: bool,
    allow_fixed: bool,
    base_pitch: f64,
) -> Option<Vec<(usize, Vec<P>)>> {
    // Pick closest anchor pair (on allowed layers) for bounding box focus.
    let mut best_pair: Option<(P, P, f64)> = None;
    for aa in &a.anchors {
        for ba in &b.anchors {
            let d = dist(aa.p, ba.p);
            if best_pair.as_ref().is_none_or(|x| d < x.2) {
                best_pair = Some((aa.p, ba.p, d));
            }
        }
    }
    let (pa, pb, gap) = best_pair?;
    let pad = (gap * 0.45).clamp(4.0, 14.0);
    let bb = padded_box(pa, pb, pad, sc.bbox);
    let grid = PathGrid::build(sc, layers, &[net], width / 2.0, rules, bb, base_pitch, unlock, protected);

    let to_nodes = |isl: &Island| -> Vec<(usize, (usize, usize), P)> {
        let mut nodes = vec![];
        for an in &isl.anchors {
            if an.p.0 < bb.0 || an.p.0 > bb.2 || an.p.1 < bb.1 || an.p.1 > bb.3 {
                continue;
            }
            let ij = grid.ij(an.p);
            for &l in &an.layers {
                if let Some(li) = layers.iter().position(|&x| x == l) {
                    nodes.push((li, ij, an.p));
                }
            }
        }
        nodes
    };
    let s_nodes = to_nodes(a);
    let g_nodes = to_nodes(b);
    if s_nodes.is_empty() || g_nodes.is_empty() {
        return None;
    }
    let starts: Vec<(usize, (usize, usize))> = s_nodes.iter().map(|&(l, ij, _)| (l, ij)).collect();
    let goals: Vec<(usize, (usize, usize))> = g_nodes.iter().map(|&(l, ij, _)| (l, ij)).collect();
    let raw = grid.search(&starts, &goals, allow_movable, allow_fixed)?;
    let first = raw[0];
    let last = *raw.last().unwrap();
    let exact_start = s_nodes.iter().find(|&&(l, ij, _)| l == first.0 && ij == first.1).map(|x| x.2).unwrap_or(pa);
    let exact_end = g_nodes.iter().find(|&&(l, ij, _)| l == last.0 && ij == last.1).map(|x| x.2).unwrap_or(pb);
    let raw_max = raw.iter().map(|&(l, (i, j))| grid.trk[l][j * grid.nx + i]).max().unwrap_or(CELL_FREE);
    let max_cell = if allow_fixed {
        raw_max
    } else if allow_movable {
        raw_max.min(CELL_MOVABLE)
    } else {
        CELL_FREE
    };
    Some(grid.smooth_to_runs(&raw, exact_start, exact_end, max_cell))
}

// --- bottleneck diagnostic (`pcb bottleneck`)

pub fn bottleneck(board_path: &str, opts: &BottleneckOpts) -> Result<BottleneckReport> {
    if !Path::new(board_path).exists() {
        return Err(refused("usage", format!("{board_path}: no such board")));
    }
    let b = Board::load(board_path)?;
    let rules = effective_rules(Path::new(board_path), opts.clearance_mm, opts.via_mm, opts.drill_mm);
    validate_numeric_opts(opts.width_mm, opts.clearance_mm, opts.via_mm, opts.drill_mm, opts.max_shove_mm, &rules)?;
    bottleneck_board(&b, Some(Path::new(board_path)), rules, opts)
}

fn bottleneck_board(b: &Board, board_path: Option<&Path>, rules: Rules, opts: &BottleneckOpts) -> Result<BottleneckReport> {
    let st = length::stack(b);
    let layers = resolve_layers(&st, opts.layers)?;
    let mut sc = Scene::build(b, &st, opts.critical_nets);
    if let Some(p) = board_path {
        sc.attach_dru_courtyards(p);
    }

    for net in opts.nets {
        if !b.nets.contains(net) {
            return Err(refused("unknown-net", format!("no net {net} on this board")));
        }
    }

    let candidate_nets: Vec<String> = if opts.nets.is_empty() {
        b.nets.iter().filter(|n| !n.is_empty()).cloned().collect()
    } else {
        opts.nets.to_vec()
    };

    let empty_prot = BTreeSet::new();
    let mut results = vec![];
    let mut summary: BTreeMap<String, usize> = BTreeMap::new();

    for net in candidate_nets {
        let islands = sc.islands(&net);
        let width = sc.default_width(&net, opts.net_widths, opts.width_mm);
        if islands.len() <= 1 {
            if !opts.nets.is_empty() {
                *summary.entry("connected".into()).or_default() += 1;
                results.push(NetBottleneck {
                    net,
                    status: "connected".into(),
                    verdict: "connected".into(),
                    islands: islands.len(),
                    width_mm: r3(width),
                    gap_mm: 0.0,
                    region: None,
                    corridor_mm: None,
                    used_mm: None,
                    spare_mm: None,
                    needed_mm: None,
                    blockers: vec![],
                    suggested_waypoints: vec![],
                });
            }
            continue;
        }
        let Some((ia, ib, pa, pb, gap)) = Scene::closest_island_pair(&islands) else {
            continue;
        };
        // First try clean zero-blocker path, then weighted barrier path (allowing fixed only as fallback).
        let runs = find_island_path(&sc, &net, &islands[ia], &islands[ib], &layers, width, &rules, opts.unlock, &empty_prot, false, false, 0.05)
            .or_else(|| find_island_path(&sc, &net, &islands[ia], &islands[ib], &layers, width, &rules, opts.unlock, &empty_prot, true, false, 0.05))
            .or_else(|| find_island_path(&sc, &net, &islands[ia], &islands[ib], &layers, width, &rules, opts.unlock, &empty_prot, true, true, 0.05));

        let mut blockers: Vec<Blocker> = vec![];
        let mut seen_trk = BTreeSet::new();
        let mut seen_via = BTreeSet::new();
        let mut seen_fixed: BTreeSet<(String, String, i64, i64)> = BTreeSet::new();
        let mut any_locked_or_crit = false;
        let mut any_hard_fixed = false;
        let mut worst_corridor: Option<(f64, f64, f64, f64)> = None;
        let mut any_tight_cut = false;
        let mut any_unshoveable_via = false;
        let mut waypoints: Vec<Waypoint> = vec![];
        let mut reg = (pa.0.min(pb.0), pa.1.min(pb.1), pa.0.max(pb.0), pa.1.max(pb.1));

        if let Some(ref runs) = runs {
            for (ri, (l, pts)) in runs.iter().enumerate() {
                for &p in pts {
                    reg = (reg.0.min(p.0), reg.1.min(p.1), reg.2.max(p.0), reg.3.max(p.1));
                    waypoints.push(Waypoint { x: r3(p.0), y: r3(p.1), layer: st.layers[*l].clone() });
                }
                for w in pts.windows(2) {
                    let hits = sc.track_hits(w[0], w[1], width / 2.0, *l, &[&net], rules.clearance_mm, rules.edge_mm, &[]);
                    let mid = ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0);
                    for h in hits {
                        match &h {
                            Hit::Track(tid) => {
                                let first_seen = seen_trk.insert(*tid);
                                if !sc.is_track_movable(*tid, opts.unlock) {
                                    any_locked_or_crit = true;
                                    if first_seen {
                                        blockers.push(sc.hit_to_blocker(&h));
                                    }
                                } else {
                                    // Measure along colliding points of segment w (start, mid, end) and keep the narrowest cut.
                                    let t_blk = &sc.tracks[*tid];
                                    let thresh = width / 2.0 + t_blk.width / 2.0 + rules.clearance_mm;
                                    let mut samples: Vec<P> = [w[0], mid, w[1]]
                                        .into_iter()
                                        .filter(|&sp| point_seg_dist(sp, t_blk.a, t_blk.b) < thresh)
                                        .collect();
                                    if samples.is_empty() {
                                        samples.push(mid);
                                    }
                                    let mut best_cut: Option<(f64, f64, f64, f64)> = None;
                                    for sp in samples {
                                        let c = sc.measure_corridor(*tid, sp, width, rules.clearance_mm, rules.edge_mm, opts.unlock);
                                        if best_cut.as_ref().is_none_or(|x| c.2 < x.2) {
                                            best_cut = Some(c);
                                        }
                                    }
                                    let (cor, used, spare, need) = best_cut.unwrap();
                                    if spare < need - 1e-6 {
                                        any_tight_cut = true;
                                    }
                                    // On a single layer, a perpendicular anchored crossing cannot be cleared by lateral shove.
                                    if layers.len() == 1 {
                                        let seg_l = dist(w[0], w[1]);
                                        let t_blk = &sc.tracks[*tid];
                                        let trk_l = dist(t_blk.a, t_blk.b);
                                        if seg_l > 1e-6 && trk_l > 1e-6 {
                                            let up = ((w[1].0 - w[0].0) / seg_l, (w[1].1 - w[0].1) / seg_l);
                                            let ut = ((t_blk.b.0 - t_blk.a.0) / trk_l, (t_blk.b.1 - t_blk.a.1) / trk_l);
                                            if (up.0 * ut.0 + up.1 * ut.1).abs() < 0.707 {
                                                any_tight_cut = true;
                                            }
                                        }
                                    }
                                    if worst_corridor.as_ref().is_none_or(|x| spare < x.2) {
                                        worst_corridor = Some((cor, used, spare, need));
                                    }
                                    if first_seen {
                                        let mut blk = sc.hit_to_blocker(&h);
                                        blk.corridor_mm = Some(cor);
                                        blk.spare_mm = Some(spare);
                                        blk.needed_mm = Some(need);
                                        blockers.push(blk);
                                    } else if let Some(existing) = blockers.iter_mut().find(|b| b.kind == "track" && b.uuid == sc.tracks[*tid].uuid && b.net == sc.tracks[*tid].net)
                                        && existing.spare_mm.is_none_or(|s| spare < s)
                                    {
                                        existing.corridor_mm = Some(cor);
                                        existing.spare_mm = Some(spare);
                                        existing.needed_mm = Some(need);
                                    }
                                }
                            }
                            Hit::Via(vid) => {
                                if !seen_via.insert(*vid) {
                                    continue;
                                }
                                let blk = sc.hit_to_blocker(&h);
                                if !sc.is_via_movable(*vid, opts.unlock) {
                                    if sc.vias[*vid].in_pad {
                                        any_hard_fixed = true;
                                    } else {
                                        any_locked_or_crit = true;
                                    }
                                } else if !via_has_escape(&sc, *vid, w[0], w[1], width / 2.0, &rules, opts.max_shove_mm, opts.unlock) {
                                    any_unshoveable_via = true;
                                }
                                blockers.push(blk);
                            }
                            _ => {
                                let blk = sc.hit_to_blocker(&h);
                                let key = (blk.kind.clone(), blk.net.clone(), (blk.at[0] * 100.0) as i64, (blk.at[1] * 100.0) as i64);
                                if seen_fixed.insert(key) {
                                    if blk.kind == "arc" && (blk.locked || blk.critical) {
                                        any_locked_or_crit = true;
                                    } else {
                                        any_hard_fixed = true;
                                    }
                                    blockers.push(blk);
                                }
                            }
                        }
                    }
                }
                // Check via at layer transition
                if ri + 1 < runs.len()
                    && let Some(&vp) = pts.last()
                {
                    let (lo, hi) = (0, st.layers.len().saturating_sub(1));
                    for h in sc.via_hits(vp, rules.via_mm, rules.drill_mm, lo, hi, &[&net], rules.clearance_mm, rules.edge_mm, rules.hole_to_hole_mm, None) {
                        match &h {
                            Hit::Track(tid) if seen_trk.insert(*tid) => {
                                let mut blk = sc.hit_to_blocker(&h);
                                if !sc.is_track_movable(*tid, opts.unlock) {
                                    any_locked_or_crit = true;
                                } else {
                                    let (cor, used, spare, need) = sc.measure_corridor(*tid, vp, rules.via_mm, rules.clearance_mm, rules.edge_mm, opts.unlock);
                                    blk.corridor_mm = Some(cor);
                                    blk.spare_mm = Some(spare);
                                    blk.needed_mm = Some(need);
                                    if spare < need - 1e-6 {
                                        any_tight_cut = true;
                                    }
                                    if worst_corridor.as_ref().is_none_or(|x| spare < x.2) {
                                        worst_corridor = Some((cor, used, spare, need));
                                    }
                                }
                                blockers.push(blk);
                            }
                            Hit::Via(vid) if seen_via.insert(*vid) => {
                                let blk = sc.hit_to_blocker(&h);
                                if !sc.is_via_movable(*vid, opts.unlock) {
                                    if sc.vias[*vid].in_pad {
                                        any_hard_fixed = true;
                                    } else {
                                        any_locked_or_crit = true;
                                    }
                                } else if !via_has_escape(&sc, *vid, vp, vp, rules.via_mm / 2.0, &rules, opts.max_shove_mm, opts.unlock) {
                                    any_unshoveable_via = true;
                                }
                                blockers.push(blk);
                            }
                            Hit::Track(_) | Hit::Via(_) => {}
                            _ => {
                                let blk = sc.hit_to_blocker(&h);
                                let key = (blk.kind.clone(), blk.net.clone(), (blk.at[0] * 100.0) as i64, (blk.at[1] * 100.0) as i64);
                                if seen_fixed.insert(key) {
                                    if blk.kind == "arc" && (blk.locked || blk.critical) {
                                        any_locked_or_crit = true;
                                    } else {
                                        any_hard_fixed = true;
                                    }
                                    blockers.push(blk);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            any_hard_fixed = true;
        }

        let verdict = if blockers.is_empty() && runs.is_some() {
            "clear"
        } else if any_hard_fixed {
            "saturated"
        } else if any_locked_or_crit {
            "blocked_locked"
        } else if any_tight_cut || any_unshoveable_via {
            "rip_or_layer"
        } else {
            "shoveable"
        };
        *summary.entry(verdict.into()).or_default() += 1;

        let region = [r3((reg.0 - 2.0).max(sc.bbox.0)), r3((reg.1 - 2.0).max(sc.bbox.1)), r3((reg.2 + 2.0).min(sc.bbox.2)), r3((reg.3 + 2.0).min(sc.bbox.3))];
        results.push(NetBottleneck {
            net,
            status: "open".into(),
            verdict: verdict.into(),
            islands: islands.len(),
            width_mm: r3(width),
            gap_mm: r3(gap),
            region: Some(region),
            corridor_mm: worst_corridor.map(|x| x.0),
            used_mm: worst_corridor.map(|x| x.1),
            spare_mm: worst_corridor.map(|x| x.2),
            needed_mm: worst_corridor.map(|x| x.3),
            blockers,
            suggested_waypoints: waypoints,
        });
    }

    // Sort: clear -> shoveable -> rip_or_layer -> blocked_locked -> saturated -> connected, then by gap_mm.
    let rank = |v: &str| match v {
        "clear" => 0,
        "shoveable" => 1,
        "rip_or_layer" => 2,
        "blocked_locked" => 3,
        "saturated" => 4,
        _ => 5,
    };
    results.sort_by(|a, b| rank(&a.verdict).cmp(&rank(&b.verdict)).then_with(|| a.gap_mm.total_cmp(&b.gap_mm)).then_with(|| a.net.cmp(&b.net)));
    let open_nets = results.iter().filter(|r| r.status == "open").count();

    Ok(BottleneckReport {
        rules,
        layers: layers.iter().map(|&l| st.layers[l].clone()).collect(),
        open_nets,
        summary,
        nets: results,
    })
}

/// Quick check whether an unlocked via has a legal shifted position within `max_shove_mm` away from segment `(a, b)`,
/// and whether its attached copper can move with it.
#[allow(clippy::too_many_arguments)]
fn via_has_escape(sc: &Scene, vid: usize, a: P, b: P, hw: f64, rules: &Rules, max_shove_mm: f64, unlock: bool) -> bool {
    let v = &sc.vias[vid];
    let tol = v.size / 2.0 + JOIN_MM;
    // Attached tracks must be movable, and no track may pass straight through or sit wholly inside the via pad.
    for (tid, t) in sc.tracks.iter().enumerate() {
        if !t.alive || t.net != v.net || !(v.lo <= t.layer && t.layer <= v.hi) {
            continue;
        }
        let da = dist(t.a, (v.x, v.y));
        let db = dist(t.b, (v.x, v.y));
        if da <= tol && db <= tol {
            return false;
        }
        if da > tol && db > tol && point_seg_dist((v.x, v.y), t.a, t.b) <= tol + t.width / 2.0 {
            return false;
        }
        if (da <= tol || db <= tol) && !sc.is_track_movable(tid, unlock) {
            return false;
        }
    }
    if sc.arcs.iter().any(|arc| arc.net == v.net && v.lo <= arc.layer && arc.layer <= v.hi && point_seg_dist((v.x, v.y), arc.a, arc.b) <= tol + arc.width / 2.0) {
        return false;
    }
    let mut r = 0.1;
    while r <= max_shove_mm + 1e-6 {
        for k in 0..16 {
            let ang = k as f64 * std::f64::consts::TAU / 16.0;
            let cand = round6((v.x + r * ang.cos(), v.y + r * ang.sin()));
            if point_seg_dist(cand, a, b) - hw - v.size / 2.0 < rules.clearance_mm {
                continue;
            }
            if sc.via_hits(cand, v.size, v.drill, v.lo, v.hi, &[&v.net], rules.clearance_mm, rules.edge_mm, rules.hole_to_hole_mm, Some(vid)).is_empty() {
                return true;
            }
        }
        r += 0.15;
    }
    false
}

// --- push-and-shove engine (`pcb shove`)

#[derive(Debug, Clone)]
enum Aggressor {
    Seg { a: P, b: P, hw: f64 },
    Circle { c: P, r: f64 },
}

impl Aggressor {
    fn dist_to_seg(&self, p0: P, p1: P) -> f64 {
        match *self {
            Aggressor::Seg { a, b, hw } => seg_seg(a, b, p0, p1) - hw,
            Aggressor::Circle { c, r } => point_seg_dist(c, p0, p1) - r,
        }
    }

    fn center(&self) -> P {
        match *self {
            Aggressor::Seg { a, b, .. } => ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
            Aggressor::Circle { c, .. } => c,
        }
    }

    fn half_extent(&self) -> f64 {
        match *self {
            Aggressor::Seg { hw, .. } => hw.max(0.0),
            Aggressor::Circle { r, .. } => r.max(0.0),
        }
    }

    /// Projection range `[t_lo, t_hi]` along unit direction `u` from `origin` of the aggressor points.
    fn proj_range(&self, origin: P, u: P) -> (f64, f64) {
        match *self {
            Aggressor::Seg { a, b, hw } => {
                let ta = (a.0 - origin.0) * u.0 + (a.1 - origin.1) * u.1;
                let tb = (b.0 - origin.0) * u.0 + (b.1 - origin.1) * u.1;
                let pad = hw.max(0.0);
                (ta.min(tb) - pad, ta.max(tb) + pad)
            }
            Aggressor::Circle { c, r } => {
                let tc = (c.0 - origin.0) * u.0 + (c.1 - origin.1) * u.1;
                let pad = r.max(0.0);
                (tc - pad, tc + pad)
            }
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct ShoveStats {
    by_net: BTreeMap<String, ShoveNetStat>,
}

#[derive(Default, Clone)]
struct ShoveNetStat {
    tracks_moved: usize,
    vias_moved: usize,
    max_disp: f64,
    methods: BTreeSet<String>,
}

impl ShoveStats {
    pub(crate) fn record_track(&mut self, net: &str, disp: f64, method: &str) {
        let e = self.by_net.entry(net.to_string()).or_default();
        e.tracks_moved += 1;
        e.max_disp = e.max_disp.max(disp);
        e.methods.insert(method.to_string());
    }

    pub(crate) fn record_via(&mut self, net: &str, disp: f64) {
        self.record_via_with_method(net, disp, "via-shove");
    }

    pub(crate) fn record_via_with_method(&mut self, net: &str, disp: f64, method: &str) {
        let e = self.by_net.entry(net.to_string()).or_default();
        e.vias_moved += 1;
        e.max_disp = e.max_disp.max(disp);
        e.methods.insert(method.to_string());
    }

    pub(crate) fn to_report(&self) -> Vec<ShovedNet> {
        self.by_net
            .iter()
            .map(|(net, s)| ShovedNet {
                net: net.clone(),
                tracks_moved: s.tracks_moved,
                vias_moved: s.vias_moved,
                max_displacement_mm: r3(s.max_disp),
                method: s.methods.iter().cloned().collect::<Vec<_>>().join("+"),
            })
            .collect()
    }
}

pub(crate) struct Shover<'a> {
    pub(crate) sc: Scene<'a>,
    pub(crate) rules: Rules,
    pub(crate) layers: Vec<usize>,
    pub(crate) max_shove_mm: f64,
    pub(crate) max_shoved_nets: usize,
    pub(crate) unlock: bool,
    pub(crate) min_width_mm: Option<f64>,
    pub(crate) stats: ShoveStats,
}

impl<'a> Shover<'a> {
    pub(crate) fn self_clr(&self) -> f64 {
        SELF_CLEAR_DEFAULT.min(self.rules.board_clearance_mm * 0.85)
    }

    /// Count how many alive tracks of `net` on `layer` have an endpoint near `p`, plus pads, vias, arcs, or mid-segment junctions there.
    fn endpoint_degree(&self, net: &str, p: P, layer: usize, ignore_track: Option<usize>) -> (Vec<usize>, bool) {
        let mut adj_tracks = vec![];
        let mut mid_touch = false;
        for (id, t) in self.sc.tracks.iter().enumerate() {
            if !t.alive || Some(id) == ignore_track || t.net != net || t.layer != layer {
                continue;
            }
            if dist(t.a, p) <= JOIN_MM || dist(t.b, p) <= JOIN_MM {
                adj_tracks.push(id);
            } else if point_seg_dist(p, t.a, t.b) <= t.width / 2.0 + JOIN_MM {
                mid_touch = true;
            }
        }
        let anchored = mid_touch
            || self.sc.pads.iter().any(|fp| fp.net == net && fp.layers.contains(&layer) && in_pad(&self.sc.b.footprints[fp.fp].pads[fp.pad], p))
            || self.sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= layer && layer <= v.hi && dist((v.x, v.y), p) <= v.size / 2.0 + JOIN_MM)
            || self.sc.arcs.iter().any(|arc| arc.net == net && arc.layer == layer && point_seg_dist(p, arc.a, arc.b) <= arc.width / 2.0 + JOIN_MM);
        (adj_tracks, anchored)
    }

    /// Line-line intersection of `(p1 -> p2)` and `(p3 -> p4)`.
    fn line_intersect(p1: P, p2: P, p3: P, p4: P) -> Option<P> {
        let (dx1, dy1) = (p2.0 - p1.0, p2.1 - p1.1);
        let (dx2, dy2) = (p4.0 - p3.0, p4.1 - p3.1);
        let den = dx1 * dy2 - dy1 * dx2;
        if den.abs() < 1e-9 {
            return None;
        }
        let t = ((p3.0 - p1.0) * dy2 - (p3.1 - p1.1) * dx2) / den;
        Some(round6((p1.0 + t * dx1, p1.1 + t * dy1)))
    }

    /// Try to shift a movable track `tid` away from `aggr` (or by an explicit signed shift `forced_shift`),
    /// cascading recursively into any colliding unlocked neighbor tracks/vias.
    #[allow(clippy::too_many_arguments)]
    fn shove_track(
        &mut self,
        tid: usize,
        aggr: &Aggressor,
        forced_shift: Option<(P, f64)>,
        protected: &BTreeSet<String>,
        shoved_so_far: &mut BTreeSet<String>,
        depth: usize,
        allow_walkaround: bool,
    ) -> bool {
        if depth > MAX_DEPTH || !self.sc.is_track_movable(tid, self.unlock) || self.sc.segment_has_interior_junction(tid) {
            return false;
        }
        let t = self.sc.tracks[tid].clone();
        if protected.contains(&t.net) {
            return false;
        }
        if !shoved_so_far.contains(&t.net) && shoved_so_far.len() >= self.max_shoved_nets {
            return false;
        }
        let before_islands = self.sc.islands(&t.net).len();
        let len = dist(t.a, t.b);
        if len < 1e-5 {
            return false;
        }
        let u = ((t.b.0 - t.a.0) / len, (t.b.1 - t.a.1) / len);
        let n = (-u.1, u.0);

        // Determine candidate push directions (+1 or -1 along `n`) and required displacement `delta`.
        let directions: Vec<(f64, f64)> = if let Some((dir_vec, delta)) = forced_shift {
            let dot = dir_vec.0 * n.0 + dir_vec.1 * n.1;
            let sign = if dot >= 0.0 { 1.0 } else { -1.0 };
            vec![(sign, delta)]
        } else {
            // Compute preferred side away from aggressor center.
            let c = aggr.center();
            let mid = ((t.a.0 + t.b.0) / 2.0, (t.a.1 + t.b.1) / 2.0);
            let side = (mid.0 - c.0) * n.0 + (mid.1 - c.1) * n.1;
            let first = if side >= 0.0 { 1.0 } else { -1.0 };
            let mut out = vec![];
            for sign in [first, -first] {
                // Find smallest shift along `sign * n` that makes `t` clear `aggr` by `clearance + SHOVE_EPS`.
                if let Some(d) = self.required_shift_for_track(&t, (n.0 * sign, n.1 * sign), aggr) {
                    out.push((sign, d));
                }
            }
            out
        };

        let mut next_prot = protected.clone();
        next_prot.insert(t.net.clone());

        for (sign, delta) in directions {
            let shift_limit = if forced_shift.is_some() { delta.max(self.max_shove_mm) } else { self.max_shove_mm };
            let total_disp = if forced_shift.is_some() { delta } else { t.cum_shift + delta };
            if total_disp > shift_limit + 1e-6 {
                continue;
            }
            let nv = (n.0 * sign, n.1 * sign);
            let dv = (nv.0 * delta, nv.1 * delta);

            // Build candidate replacements for `t` (plus optional adjacent mitered segment updates):
            // 1. Local 45-degree bow (keeps both endpoints fixed; preferred when track is long and not forced whole-drag).
            // 2. Whole-segment shift with mitered endpoints (when adjacent tracks are plain degree-2) or 45-degree/orthogonal jogs.
            let mut candidates: Vec<(Vec<P>, Vec<(usize, P, P)>, &'static str)> = vec![];

            if forced_shift.is_none() {
                let (t_lo, t_hi) = aggr.proj_range(t.a, u);
                let pad_along = self.rules.clearance_mm + t.width / 2.0 + aggr.half_extent() + 0.08;
                let s_lo = (t_lo - pad_along).max(0.0);
                let s_hi = (t_hi + pad_along).min(len);
                let ch = delta;
                if s_lo >= ch + 0.02 && len - s_hi >= ch + 0.02 && s_hi > s_lo {
                    let pt = |s: f64, off: f64| round6((t.a.0 + u.0 * s + nv.0 * off, t.a.1 + u.1 * s + nv.1 * off));
                    let bow = simplify_poly(&[t.a, pt(s_lo - ch, 0.0), pt(s_lo, delta), pt(s_hi, delta), pt(s_hi + ch, 0.0), t.b]);
                    candidates.push((bow, vec![], "track-bow"));
                }
            }

            // Whole-segment shifted line with mitered adjacent segments or clean jogs at ends
            {
                let sa = round6((t.a.0 + dv.0, t.a.1 + dv.1));
                let sb = round6((t.b.0 + dv.0, t.b.1 + dv.1));
                let mut adj_updates: Vec<(usize, P, P)> = vec![];
                let mut poly = vec![];

                // Start endpoint A
                let (adj_a, anc_a) = self.endpoint_degree(&t.net, t.a, t.layer, Some(tid));
                let mut mitered_a = None;
                if !anc_a && adj_a.len() == 1 && self.sc.is_track_movable(adj_a[0], self.unlock) && !self.sc.segment_has_interior_junction(adj_a[0]) {
                    let at = &self.sc.tracks[adj_a[0]];
                    let other = if dist(at.a, t.a) <= JOIN_MM { at.b } else { at.a };
                    if let Some(ix) = Self::line_intersect(other, t.a, sa, sb)
                        && dist(ix, t.a) <= delta * 3.0 + 0.2
                        && dist(ix, other) > 0.02
                        && (ix.0 - other.0) * (t.a.0 - other.0) + (ix.1 - other.1) * (t.a.1 - other.1) > 0.0
                    {
                        mitered_a = Some((adj_a[0], other, ix));
                    }
                }
                if let Some((aid, other, ix)) = mitered_a {
                    adj_updates.push((aid, other, ix));
                    poly.push(ix);
                } else {
                    poly.push(t.a);
                    poly.push(sa);
                }

                // End endpoint B
                let (adj_b, anc_b) = self.endpoint_degree(&t.net, t.b, t.layer, Some(tid));
                let mut mitered_b = None;
                if !anc_b
                    && adj_b.len() == 1
                    && self.sc.is_track_movable(adj_b[0], self.unlock)
                    && !self.sc.segment_has_interior_junction(adj_b[0])
                    && !adj_updates.iter().any(|x| x.0 == adj_b[0])
                {
                    let bt = &self.sc.tracks[adj_b[0]];
                    let other = if dist(bt.a, t.b) <= JOIN_MM { bt.b } else { bt.a };
                    if let Some(ix) = Self::line_intersect(other, t.b, sa, sb)
                        && dist(ix, t.b) <= delta * 3.0 + 0.2
                        && dist(ix, other) > 0.02
                        && (ix.0 - other.0) * (t.b.0 - other.0) + (ix.1 - other.1) * (t.b.1 - other.1) > 0.0
                    {
                        mitered_b = Some((adj_b[0], other, ix));
                    }
                }
                if let Some((bid, other, ix)) = mitered_b {
                    adj_updates.push((bid, other, ix));
                    poly.push(ix);
                } else {
                    poly.push(sb);
                    poly.push(t.b);
                }
                let poly = simplify_poly(&poly);
                if poly.len() >= 2 {
                    candidates.push((poly, adj_updates, "track-shove"));
                }
            }

            // Also try a 45-degree end chamfer inside `t` when `len > 2 * delta + 0.05`, plus a pad-inset bow
            // so tracks whose ends sit on tight pads clear the pad fanout before shifting in the channel.
            if len > 2.0 * delta + 0.05 {
                let pt = |s: f64, off: f64| round6((t.a.0 + u.0 * s + nv.0 * off, t.a.1 + u.1 * s + nv.1 * off));
                let chamf = simplify_poly(&[t.a, pt(delta, delta), pt(len - delta, delta), t.b]);
                if chamf.len() >= 2 {
                    candidates.push((chamf, vec![], "track-shove"));
                }
                for inset in [0.6, 1.2, 2.0] {
                    if len > 2.0 * (inset + delta) + 0.1 {
                        let bow = simplify_poly(&[
                            t.a,
                            pt(inset, 0.0),
                            pt(inset + delta, delta),
                            pt(len - inset - delta, delta),
                            pt(len - inset, 0.0),
                            t.b,
                        ]);
                        if bow.len() >= 2 {
                            candidates.push((bow, vec![], "track-bow"));
                        }
                    }
                }
            }

            for (poly, adj_updates, method) in candidates {
                // Verify the replacement actually clears `aggr` (unless forced_shift is explicit drag).
                if forced_shift.is_none() && poly.windows(2).any(|w| aggr.dist_to_seg(w[0], w[1]) - t.width / 2.0 < self.rules.clearance_mm - 1e-6) {
                    continue;
                }
                let snap = self.sc.snapshot();
                let stats_snap = self.stats.clone();
                let shoved_snap = shoved_so_far.clone();

                // Apply candidate replacement to scene.
                self.sc.tracks[tid].alive = false;
                let mut new_ids = vec![];
                for &(aid, p0, p1) in &adj_updates {
                    let old = self.sc.tracks[aid].clone();
                    self.sc.tracks[aid].alive = false;
                    let nid = self.sc.tracks.len();
                    self.sc.tracks.push(MTrack {
                        net: old.net,
                        layer: old.layer,
                        a: p0,
                        b: p1,
                        width: old.width,
                        locked: old.locked,
                        critical: old.critical,
                        uuid: None,
                        orig_idx: None,
                        cum_shift: old.cum_shift,
                        alive: true,
                    });
                    new_ids.push(nid);
                }
                for w in poly.windows(2) {
                    if dist(w[0], w[1]) > 1e-6 {
                        let nid = self.sc.tracks.len();
                        self.sc.tracks.push(MTrack {
                            net: t.net.clone(),
                            layer: t.layer,
                            a: w[0],
                            b: w[1],
                            width: t.width,
                            locked: t.locked,
                            critical: t.critical,
                            uuid: None,
                            orig_idx: None,
                            cum_shift: total_disp,
                            alive: true,
                        });
                        new_ids.push(nid);
                    }
                }
                shoved_so_far.insert(t.net.clone());

                // Check collisions of every newly added segment and cascade-shove unlocked neighbors.
                let mut ok = true;
                for &nid in &new_ids {
                    if !self.sc.tracks[nid].alive {
                        continue;
                    }
                    let nt = self.sc.tracks[nid].clone();
                    // Check own-net self-clearance
                    let join_pts = [t.a, t.b, nt.a, nt.b];
                    if !self.sc.self_clear_track(&nt.net, nt.a, nt.b, nt.width / 2.0, nt.layer, &join_pts, &new_ids, self.self_clr()) {
                        ok = false;
                        break;
                    }
                    let sub_aggr = Aggressor::Seg { a: nt.a, b: nt.b, hw: nt.width / 2.0 };
                    let mut hits = self.sc.track_hits(nt.a, nt.b, nt.width / 2.0, nt.layer, &[&nt.net], self.rules.clearance_mm, self.rules.edge_mm, &new_ids);
                    // Push vias first, then longer track segments first so mitering a trunk updates attached stubs cleanly.
                    hits.sort_by(|a, b| {
                        let key = |h: &Hit| match *h {
                            Hit::Via(_) => (0u8, f64::INFINITY),
                            Hit::Track(id) => (1u8, dist(self.sc.tracks[id].a, self.sc.tracks[id].b)),
                            _ => (2u8, 0.0),
                        };
                        let (ka, kb) = (key(a), key(b));
                        ka.0.cmp(&kb.0).then_with(|| kb.1.total_cmp(&ka.1))
                    });
                    for h in hits {
                        match h {
                            Hit::Track(oid) => {
                                if !self.sc.tracks[oid].alive {
                                    continue;
                                }
                                let ot = &self.sc.tracks[oid];
                                if seg_seg(nt.a, nt.b, ot.a, ot.b) - nt.width / 2.0 - ot.width / 2.0 >= self.rules.clearance_mm - 1e-6 {
                                    continue;
                                }
                                if !self.shove_track(oid, &sub_aggr, None, &next_prot, shoved_so_far, depth + 1, false) {
                                    ok = false;
                                    break;
                                }
                            }
                            Hit::Via(vid) => {
                                if !self.sc.vias[vid].alive {
                                    continue;
                                }
                                if !self.shove_via(vid, &sub_aggr, None, &next_prot, shoved_so_far, depth + 1) {
                                    ok = false;
                                    break;
                                }
                            }
                            _ => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if !ok {
                        break;
                    }
                }

                // Final re-check: zero remaining collisions on every segment we just added, and net connectivity preserved.
                if ok {
                    for &nid in &new_ids {
                        if !self.sc.tracks[nid].alive {
                            continue;
                        }
                        let nt = &self.sc.tracks[nid];
                        if !self.sc.track_hits(nt.a, nt.b, nt.width / 2.0, nt.layer, &[&nt.net], self.rules.clearance_mm, self.rules.edge_mm, &new_ids).is_empty() {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && self.sc.islands(&t.net).len() > before_islands {
                    ok = false;
                }

                if ok {
                    self.stats.record_track(&t.net, total_disp, method);
                    return true;
                }
                self.sc.restore(snap);
                self.stats = stats_snap;
                *shoved_so_far = shoved_snap;
            }
        }

        // Parallel shove did not clear (e.g., perpendicular crossing): try local walkaround / layer-hop fallback.
        if allow_walkaround && forced_shift.is_none() {
            return self.walkaround_track(tid, protected, shoved_so_far);
        }
        false
    }

    /// Smallest displacement along unit normal `nv` so `t + d * nv` clears `aggr` by `clearance + SHOVE_EPS`.
    fn required_shift_for_track(&self, t: &MTrack, nv: P, aggr: &Aggressor) -> Option<f64> {
        let need = self.rules.clearance_mm + t.width / 2.0 + SHOVE_EPS;
        let test = |d: f64| {
            let a = (t.a.0 + nv.0 * d, t.a.1 + nv.1 * d);
            let b = (t.b.0 + nv.0 * d, t.b.1 + nv.1 * d);
            aggr.dist_to_seg(a, b) >= need
        };
        if test(0.0) {
            return Some(0.0);
        }
        // Coarse scan up to `max_shove_mm` to find first clearing bracket (handles perpendicular vs parallel cleanly).
        let mut hi = 0.05;
        while hi <= self.max_shove_mm + 1e-6 {
            if test(hi) {
                let mut lo = (hi - 0.05).max(0.0);
                for _ in 0..16 {
                    let mid = (lo + hi) / 2.0;
                    if test(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return Some((hi * 1000.0).ceil() / 1000.0);
            }
            hi += 0.05;
        }
        None
    }

    /// Shift a movable via `vid` away from `aggr` (or to an explicit `forced_to` point), reconnecting all attached tracks
    /// and cascading into any colliding unlocked neighbor tracks.
    fn shove_via(
        &mut self,
        vid: usize,
        aggr: &Aggressor,
        forced_to: Option<P>,
        protected: &BTreeSet<String>,
        shoved_so_far: &mut BTreeSet<String>,
        depth: usize,
    ) -> bool {
        if depth > MAX_DEPTH || !self.sc.is_via_movable(vid, self.unlock) {
            return false;
        }
        let v = self.sc.vias[vid].clone();
        if protected.contains(&v.net) {
            return false;
        }
        if !shoved_so_far.contains(&v.net) && shoved_so_far.len() >= self.max_shoved_nets {
            return false;
        }

        let before_islands = self.sc.islands(&v.net).len();
        let tol = v.size / 2.0 + JOIN_MM;
        // Find all alive tracks attached to this via; refuse moving if any track passes straight through,
        // sits wholly inside the via pad, has an interior junction, or if an arc attaches to the via.
        let mut attached: Vec<(usize, P)> = vec![];
        for (id, t) in self.sc.tracks.iter().enumerate() {
            if !t.alive || t.net != v.net || !(v.lo <= t.layer && t.layer <= v.hi) {
                continue;
            }
            let da = dist(t.a, (v.x, v.y));
            let db = dist(t.b, (v.x, v.y));
            if da <= tol && db <= tol {
                return false;
            }
            if da > tol && db > tol {
                if point_seg_dist((v.x, v.y), t.a, t.b) <= tol + t.width / 2.0 {
                    return false;
                }
                continue;
            }
            if !self.sc.is_track_movable(id, self.unlock) || self.sc.segment_has_interior_junction(id) {
                return false;
            }
            attached.push((id, if da <= tol { t.b } else { t.a }));
        }
        if self.sc.arcs.iter().any(|arc| arc.net == v.net && v.lo <= arc.layer && arc.layer <= v.hi && point_seg_dist((v.x, v.y), arc.a, arc.b) <= tol + arc.width / 2.0) {
            return false;
        }

        let mut candidates: Vec<(P, f64)> = vec![];
        if let Some(to) = forced_to {
            candidates.push((round6(to), dist((v.orig_x, v.orig_y), to)));
        } else {
            let c = aggr.center();
            let base_ang = (v.y - c.1).atan2(v.x - c.0);
            let mut r = 0.1;
            while r <= self.max_shove_mm + 1e-6 {
                // Sample angles biased toward away from aggressor.
                for step in 0..16 {
                    let sign = if step % 2 == 0 { 1.0 } else { -1.0 };
                    let k = (step + 1) / 2;
                    let ang = base_ang + sign * (k as f64) * std::f64::consts::PI / 8.0;
                    let cand = round6((v.x + r * ang.cos(), v.y + r * ang.sin()));
                    let total_disp = dist((v.orig_x, v.orig_y), cand);
                    if total_disp > self.max_shove_mm + 1e-6 {
                        continue;
                    }
                    if aggr.dist_to_seg(cand, cand) - v.size / 2.0 < self.rules.clearance_mm + SHOVE_EPS {
                        continue;
                    }
                    candidates.push((cand, total_disp));
                }
                r += 0.1;
            }
        }

        let mut next_prot = protected.clone();
        next_prot.insert(v.net.clone());

        for (cand, disp) in candidates {
            // Keep candidate inside board bbox and closed outline ring when present.
            if cand.0 < self.sc.bbox.0 + self.rules.edge_mm || cand.0 > self.sc.bbox.2 - self.rules.edge_mm || cand.1 < self.sc.bbox.1 + self.rules.edge_mm || cand.1 > self.sc.bbox.3 - self.rules.edge_mm {
                continue;
            }
            if let Some(ref ring) = self.sc.outline_ring
                && !point_in_poly(cand, ring)
            {
                continue;
            }
            let snap = self.sc.snapshot();
            let stats_snap = self.stats.clone();
            let shoved_snap = shoved_so_far.clone();

            self.sc.vias[vid].x = cand.0;
            self.sc.vias[vid].y = cand.1;
            shoved_so_far.insert(v.net.clone());

            // Check collisions of the moved via itself (cascade-shove unlocked tracks/vias if needed).
            let via_aggr = Aggressor::Circle { c: cand, r: v.size / 2.0 };
            let hits = self.sc.via_hits(cand, v.size, v.drill, v.lo, v.hi, &[&v.net], self.rules.clearance_mm, self.rules.edge_mm, self.rules.hole_to_hole_mm, Some(vid));
            let mut ok = true;
            for h in hits {
                match h {
                    Hit::Track(oid) => {
                        if !self.sc.tracks[oid].alive {
                            continue;
                        }
                        if !self.shove_track(oid, &via_aggr, None, &next_prot, shoved_so_far, depth + 1, false) {
                            ok = false;
                            break;
                        }
                    }
                    Hit::Via(ovid) => {
                        if !self.sc.vias[ovid].alive {
                            continue;
                        }
                        if !self.shove_via(ovid, &via_aggr, None, &next_prot, shoved_so_far, depth + 1) {
                            ok = false;
                            break;
                        }
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && !self.sc.via_hits(cand, v.size, v.drill, v.lo, v.hi, &[&v.net], self.rules.clearance_mm, self.rules.edge_mm, self.rules.hole_to_hole_mm, Some(vid)).is_empty() {
                ok = false;
            }

            // Reconnect every attached track to `cand` (straight segment, or 45-degree dogleg elbow).
            let mut new_tids = vec![];
            if ok {
                for &(tid, other_end) in &attached {
                    let old_t = self.sc.tracks[tid].clone();
                    self.sc.tracks[tid].alive = false;
                    let dx = cand.0 - other_end.0;
                    let dy = cand.1 - other_end.1;
                    let (ax, ay) = (dx.abs(), dy.abs());
                    let diag = ax.min(ay);
                    let mut tries: Vec<Vec<P>> = vec![vec![other_end, cand]];
                    if diag > 0.02 && (ax - ay).abs() > 0.02 {
                        let e1 = round6((other_end.0 + dx.signum() * diag, other_end.1 + dy.signum() * diag));
                        let e2 = round6((cand.0 - dx.signum() * diag, cand.1 - dy.signum() * diag));
                        tries.push(vec![other_end, e1, cand]);
                        tries.push(vec![other_end, e2, cand]);
                    }
                    let mut reconnected = false;
                    for poly in tries {
                        let sub_snap = self.sc.snapshot();
                        let sub_stats = self.stats.clone();
                        let sub_shoved = shoved_so_far.clone();
                        let mut seg_ids = vec![];
                        for w in poly.windows(2) {
                            if dist(w[0], w[1]) > 1e-6 {
                                let nid = self.sc.tracks.len();
                                self.sc.tracks.push(MTrack {
                                    net: old_t.net.clone(),
                                    layer: old_t.layer,
                                    a: w[0],
                                    b: w[1],
                                    width: old_t.width,
                                    locked: old_t.locked,
                                    critical: old_t.critical,
                                    uuid: None,
                                    orig_idx: None,
                                    cum_shift: old_t.cum_shift,
                                    alive: true,
                                });
                                seg_ids.push(nid);
                            }
                        }
                        let mut seg_ok = true;
                        for &nid in &seg_ids {
                            let nt = self.sc.tracks[nid].clone();
                            if !self.sc.self_clear_track(&nt.net, nt.a, nt.b, nt.width / 2.0, nt.layer, &[other_end, cand], &seg_ids, self.self_clr()) {
                                seg_ok = false;
                                break;
                            }
                            let s_aggr = Aggressor::Seg { a: nt.a, b: nt.b, hw: nt.width / 2.0 };
                            let sh = self.sc.track_hits(nt.a, nt.b, nt.width / 2.0, nt.layer, &[&nt.net], self.rules.clearance_mm, self.rules.edge_mm, &seg_ids);
                            for h in sh {
                                match h {
                                    Hit::Track(oid) => {
                                        if !self.shove_track(oid, &s_aggr, None, &next_prot, shoved_so_far, depth + 1, false) {
                                            seg_ok = false;
                                            break;
                                        }
                                    }
                                    _ => {
                                        seg_ok = false;
                                        break;
                                    }
                                }
                            }
                            if !seg_ok || !self.sc.track_hits(nt.a, nt.b, nt.width / 2.0, nt.layer, &[&nt.net], self.rules.clearance_mm, self.rules.edge_mm, &seg_ids).is_empty() {
                                seg_ok = false;
                                break;
                            }
                        }
                        if seg_ok {
                            new_tids.extend(seg_ids);
                            reconnected = true;
                            break;
                        }
                        self.sc.restore(sub_snap);
                        self.stats = sub_stats;
                        *shoved_so_far = sub_shoved;
                    }
                    if !reconnected {
                        ok = false;
                        break;
                    }
                }
            }

            if ok {
                // Re-verify all newly reconnected tracks after all attachments finished.
                for &nid in &new_tids {
                    if !self.sc.tracks[nid].alive {
                        continue;
                    }
                    let nt = &self.sc.tracks[nid];
                    if !self.sc.track_hits(nt.a, nt.b, nt.width / 2.0, nt.layer, &[&nt.net], self.rules.clearance_mm, self.rules.edge_mm, &new_tids).is_empty() {
                        ok = false;
                        break;
                    }
                }
            }

            if ok && self.sc.islands(&v.net).len() > before_islands {
                ok = false;
            }

            if ok {
                self.stats.record_via(&v.net, disp);
                return true;
            }
            self.sc.restore(snap);
            self.stats = stats_snap;
            *shoved_so_far = shoved_snap;
        }
        false
    }

    /// Local crossing walkaround fallback: lifts a short window around `tid` (same-layer hug first, then layer hop)
    /// and routes cleanly around all protected copper on a 0.04 mm grid.
    fn walkaround_track(&mut self, tid: usize, protected: &BTreeSet<String>, shoved_so_far: &mut BTreeSet<String>) -> bool {
        if !self.sc.is_track_movable(tid, self.unlock) || self.sc.segment_has_interior_junction(tid) {
            return false;
        }
        let t = self.sc.tracks[tid].clone();
        if protected.contains(&t.net) {
            return false;
        }
        if !shoved_so_far.contains(&t.net) && shoved_so_far.len() >= self.max_shoved_nets {
            return false;
        }
        let before_islands = self.sc.islands(&t.net).len();

        // Expand up to 3 adjacent plain movable tracks on each side so short BGA breakout jogs have
        // clean uncolliding anchor endpoints outside the obstacle zone.
        let mut window_ids = vec![tid];
        let mut end_a = t.a;
        let mut end_b = t.b;
        for _ in 0..3 {
            let (adj_a, anc_a) = self.endpoint_degree(&t.net, end_a, t.layer, None);
            let other_a: Vec<usize> = adj_a
                .into_iter()
                .filter(|id| !window_ids.contains(id) && self.sc.is_track_movable(*id, self.unlock) && !self.sc.segment_has_interior_junction(*id))
                .collect();
            if !anc_a && other_a.len() == 1 && dist(end_a, end_b) < 3.0 {
                let id = other_a[0];
                let ot = &self.sc.tracks[id];
                let end_collides = !self.sc.track_hits(end_a, end_a, t.width / 2.0, t.layer, &[&t.net], self.rules.clearance_mm, self.rules.edge_mm, &window_ids).is_empty();
                if end_collides || dist(end_a, end_b) < 1.2 {
                    end_a = if dist(ot.a, end_a) <= JOIN_MM { ot.b } else { ot.a };
                    window_ids.push(id);
                }
            }
            let (adj_b, anc_b) = self.endpoint_degree(&t.net, end_b, t.layer, None);
            let other_b: Vec<usize> = adj_b
                .into_iter()
                .filter(|id| !window_ids.contains(id) && self.sc.is_track_movable(*id, self.unlock) && !self.sc.segment_has_interior_junction(*id))
                .collect();
            if !anc_b && other_b.len() == 1 && dist(end_a, end_b) < 3.0 {
                let id = other_b[0];
                let ot = &self.sc.tracks[id];
                let end_collides = !self.sc.track_hits(end_b, end_b, t.width / 2.0, t.layer, &[&t.net], self.rules.clearance_mm, self.rules.edge_mm, &window_ids).is_empty();
                if end_collides || dist(end_a, end_b) < 1.2 {
                    end_b = if dist(ot.a, end_b) <= JOIN_MM { ot.b } else { ot.a };
                    window_ids.push(id);
                }
            }
        }

        let snap = self.sc.snapshot();
        for &id in &window_ids {
            self.sc.tracks[id].alive = false;
        }
        let bb = padded_box(end_a, end_b, 1.5, self.sc.bbox);
        let empty_prot = BTreeSet::new();

        // Try same-layer walkaround first, then multi-layer hop over/under the crossing.
        let layer_sets: Vec<Vec<usize>> = if self.layers.len() > 1 { vec![vec![t.layer], self.layers.clone()] } else { vec![vec![t.layer]] };

        for ls in layer_sets {
            if !ls.contains(&t.layer) {
                continue;
            }
            let grid = PathGrid::build(&self.sc, &ls, &[&t.net], t.width / 2.0, &self.rules, bb, 0.04, false, &empty_prot);
            let li = ls.iter().position(|&x| x == t.layer).unwrap();
            let s_ij = grid.ij(end_a);
            let g_ij = grid.ij(end_b);
            if let Some(raw) = grid.search(&[(li, s_ij)], &[(li, g_ij)], false, false) {
                let runs = grid.smooth_to_runs(&raw, end_a, end_b, CELL_FREE);
                if self.insert_verified_runs(&t.net, &runs, t.width, t.locked, t.critical) && self.sc.islands(&t.net).len() <= before_islands {
                    shoved_so_far.insert(t.net.clone());
                    let method = if runs.len() > 1 { "layer-hop" } else { "walkaround" };
                    let max_dev = runs.iter().flat_map(|(_, pts)| pts.iter()).map(|&p| point_seg_dist(p, end_a, end_b)).fold(0.0f64, f64::max);
                    self.stats.record_track(&t.net, max_dev, method);
                    return true;
                }
            }
            self.sc.restore(snap.clone());
            for &id in &window_ids {
                self.sc.tracks[id].alive = false;
            }
        }
        self.sc.restore(snap);
        false
    }

    /// Insert runs `(layer, pts)` (with vias at layer transitions) only if every segment and via has zero collisions.
    fn insert_verified_runs(&mut self, net: &str, runs: &[(usize, Vec<P>)], width: f64, locked: bool, critical: bool) -> bool {
        let snap = self.sc.snapshot();
        let lo = 0;
        let hi = self.sc.st.layers.len().saturating_sub(1);
        let mut new_tids = vec![];
        for (ri, (l, pts)) in runs.iter().enumerate() {
            for w in pts.windows(2) {
                if dist(w[0], w[1]) <= 1e-6 {
                    continue;
                }
                if !self.sc.track_hits(w[0], w[1], width / 2.0, *l, &[net], self.rules.clearance_mm, self.rules.edge_mm, &new_tids).is_empty() {
                    self.sc.restore(snap);
                    return false;
                }
                let nid = self.sc.tracks.len();
                self.sc.tracks.push(MTrack {
                    net: net.to_string(),
                    layer: *l,
                    a: w[0],
                    b: w[1],
                    width,
                    locked,
                    critical,
                    uuid: None,
                    orig_idx: None,
                    cum_shift: 0.0,
                    alive: true,
                });
                new_tids.push(nid);
            }
            if ri + 1 < runs.len()
                && let Some(&vp) = pts.last()
            {
                if !self.sc.via_hits(vp, self.rules.via_mm, self.rules.drill_mm, lo, hi, &[net], self.rules.clearance_mm, self.rules.edge_mm, self.rules.hole_to_hole_mm, None).is_empty() {
                    self.sc.restore(snap);
                    return false;
                }
                self.sc.vias.push(MVia {
                    net: net.to_string(),
                    x: vp.0,
                    y: vp.1,
                    orig_x: vp.0,
                    orig_y: vp.1,
                    size: self.rules.via_mm,
                    drill: self.rules.drill_mm,
                    lo,
                    hi,
                    locked,
                    critical,
                    in_pad: false,
                    uuid: None,
                    orig_idx: None,
                    alive: true,
                });
            }
        }
        true
    }

    /// Commit a planned path `(runs)` for `net`, pushing aside colliding unlocked tracks & vias cleanly.
    /// Returns `Ok((segs_added, vias_added, shoved_net_names))` or `Err((blocked_at, blockers))`.
    fn commit_route_with_shove(&mut self, net: &str, runs: &[(usize, Vec<P>)], width: f64) -> std::result::Result<(usize, usize, Vec<String>), (Option<[f64; 2]>, Vec<Blocker>)> {
        let snap = self.sc.snapshot();
        let stats_snap = self.stats.clone();
        let lo = 0;
        let hi = self.sc.st.layers.len().saturating_sub(1);

        let mut new_tids = vec![];
        let mut new_vids = vec![];
        for (ri, (l, pts)) in runs.iter().enumerate() {
            for w in pts.windows(2) {
                if dist(w[0], w[1]) <= 1e-6 {
                    continue;
                }
                let nid = self.sc.tracks.len();
                self.sc.tracks.push(MTrack {
                    net: net.to_string(),
                    layer: *l,
                    a: w[0],
                    b: w[1],
                    width,
                    locked: false,
                    critical: false,
                    uuid: None,
                    orig_idx: None,
                    cum_shift: 0.0,
                    alive: true,
                });
                new_tids.push(nid);
            }
            if ri + 1 < runs.len()
                && let Some(&vp) = pts.last()
            {
                let vid = self.sc.vias.len();
                self.sc.vias.push(MVia {
                    net: net.to_string(),
                    x: vp.0,
                    y: vp.1,
                    orig_x: vp.0,
                    orig_y: vp.1,
                    size: self.rules.via_mm,
                    drill: self.rules.drill_mm,
                    lo,
                    hi,
                    locked: false,
                    critical: false,
                    in_pad: false,
                    uuid: None,
                    orig_idx: None,
                    alive: true,
                });
                new_vids.push(vid);
            }
        }

        let mut protected = BTreeSet::new();
        protected.insert(net.to_string());
        let mut shoved_nets = BTreeSet::new();

        // Resolve collisions of added vias first.
        for &vid in &new_vids {
            let v = self.sc.vias[vid].clone();
            let v_aggr = Aggressor::Circle { c: (v.x, v.y), r: v.size / 2.0 };
            let hits = self.sc.via_hits((v.x, v.y), v.size, v.drill, v.lo, v.hi, &[net], self.rules.clearance_mm, self.rules.edge_mm, self.rules.hole_to_hole_mm, Some(vid));
            for h in hits {
                let ok = match &h {
                    Hit::Track(oid) => self.shove_track(*oid, &v_aggr, None, &protected, &mut shoved_nets, 0, true),
                    Hit::Via(ovid) => self.shove_via(*ovid, &v_aggr, None, &protected, &mut shoved_nets, 0),
                    _ => false,
                };
                if !ok {
                    let blk = self.sc.hit_to_blocker(&h);
                    self.sc.restore(snap);
                    self.stats = stats_snap;
                    return Err((Some([r3(v.x), r3(v.y)]), vec![blk]));
                }
            }
        }

        // Resolve collisions of added tracks: push colliding vias BEFORE tracks (moving a via moves its
        // attached track endpoints, often clearing the track collision automatically).
        for &tid in &new_tids {
            let t = self.sc.tracks[tid].clone();
            let t_aggr = Aggressor::Seg { a: t.a, b: t.b, hw: t.width / 2.0 };
            let hits = self.sc.track_hits(t.a, t.b, t.width / 2.0, t.layer, &[net], self.rules.clearance_mm, self.rules.edge_mm, &new_tids);
            // 1. Vias first
            for h in hits.iter().filter(|h| matches!(h, Hit::Via(_))) {
                if let Hit::Via(ovid) = *h {
                    if !self.sc.vias[ovid].alive {
                        continue;
                    }
                    let v = &self.sc.vias[ovid];
                    if point_seg_dist((v.x, v.y), t.a, t.b) - t.width / 2.0 - v.size / 2.0 >= self.rules.clearance_mm - 1e-6 {
                        continue;
                    }
                    if !self.shove_via(ovid, &t_aggr, None, &protected, &mut shoved_nets, 0) {
                        let blk = self.sc.hit_to_blocker(h);
                        let mid = [r3((t.a.0 + t.b.0) / 2.0), r3((t.a.1 + t.b.1) / 2.0)];
                        self.sc.restore(snap);
                        self.stats = stats_snap;
                        return Err((Some(mid), vec![blk]));
                    }
                }
            }
            // 2. Remaining tracks and fixed hits (re-queried after via shoves), longest tracks first so mitering
            // a trunk updates its attached end stubs cleanly before those stubs are checked.
            let mut hits_after = self.sc.track_hits(t.a, t.b, t.width / 2.0, t.layer, &[net], self.rules.clearance_mm, self.rules.edge_mm, &new_tids);
            hits_after.sort_by(|a, b| {
                let key = |h: &Hit| match *h {
                    Hit::Via(_) => (0u8, f64::INFINITY),
                    Hit::Track(id) => (1u8, dist(self.sc.tracks[id].a, self.sc.tracks[id].b)),
                    _ => (2u8, 0.0),
                };
                let (ka, kb) = (key(a), key(b));
                ka.0.cmp(&kb.0).then_with(|| kb.1.total_cmp(&ka.1))
            });
            for h in hits_after {
                let ok = match &h {
                    Hit::Track(oid) => {
                        if !self.sc.tracks[*oid].alive {
                            true
                        } else {
                            let ot = &self.sc.tracks[*oid];
                            if seg_seg(t.a, t.b, ot.a, ot.b) - t.width / 2.0 - ot.width / 2.0 >= self.rules.clearance_mm - 1e-6 {
                                true
                            } else {
                                self.shove_track(*oid, &t_aggr, None, &protected, &mut shoved_nets, 0, true)
                            }
                        }
                    }
                    Hit::Via(ovid) => self.shove_via(*ovid, &t_aggr, None, &protected, &mut shoved_nets, 0),
                    _ => false,
                };
                if !ok {
                    let blk = self.sc.hit_to_blocker(&h);
                    let mid = [r3((t.a.0 + t.b.0) / 2.0), r3((t.a.1 + t.b.1) / 2.0)];
                    self.sc.restore(snap);
                    self.stats = stats_snap;
                    return Err((Some(mid), vec![blk]));
                }
            }
        }

        // Final verification: zero remaining collisions on every new track and via.
        for &vid in &new_vids {
            let v = &self.sc.vias[vid];
            let rem = self.sc.via_hits((v.x, v.y), v.size, v.drill, v.lo, v.hi, &[net], self.rules.clearance_mm, self.rules.edge_mm, self.rules.hole_to_hole_mm, Some(vid));
            if !rem.is_empty() {
                let blks: Vec<Blocker> = rem.iter().map(|h| self.sc.hit_to_blocker(h)).collect();
                let at = [r3(v.x), r3(v.y)];
                self.sc.restore(snap);
                self.stats = stats_snap;
                return Err((Some(at), blks));
            }
        }
        for &tid in &new_tids {
            let t = &self.sc.tracks[tid];
            let rem = self.sc.track_hits(t.a, t.b, t.width / 2.0, t.layer, &[net], self.rules.clearance_mm, self.rules.edge_mm, &new_tids);
            if !rem.is_empty() {
                let blks: Vec<Blocker> = rem.iter().map(|h| self.sc.hit_to_blocker(h)).collect();
                let mid = [r3((t.a.0 + t.b.0) / 2.0), r3((t.a.1 + t.b.1) / 2.0)];
                self.sc.restore(snap);
                self.stats = stats_snap;
                return Err((Some(mid), blks));
            }
        }

        Ok((new_tids.len(), new_vids.len(), shoved_nets.into_iter().collect()))
    }

    /// Route one open net completely (joining all its islands) using clean A* then push-and-shove.
    fn route_net(&mut self, net: &str, width: f64, waypoints: &[Waypoint]) -> RoutedNet {
        let before_islands = self.sc.islands(net).len();
        if before_islands <= 1 {
            return RoutedNet {
                net: net.to_string(),
                connected: true,
                before_islands,
                after_islands: before_islands,
                segments_added: 0,
                vias_added: 0,
                shoved_nets: vec![],
                blocked_at: None,
                blockers: vec![],
                done: vec!["already connected".into()],
                pad_escape_impossible: false,
            };
        }

        let mut total_segs = 0;
        let mut total_vias = 0;
        let mut shoved_all: BTreeSet<String> = BTreeSet::new();
        let mut done = vec![];
        let mut blocked_at = None;
        let mut blockers = vec![];
        let empty_prot = BTreeSet::new();

        // If explicit waypoints were provided, bind first_wp to its closest island anchor (preferring matching layer)
        // and last_wp to its closest anchor in a different island, so waypoint order is honoured either way round.
        if !waypoints.is_empty() {
            let islands = self.sc.islands(net);
            if islands.len() >= 2 {
                let first_wp = (waypoints[0].x, waypoints[0].y);
                let first_l = self.sc.st.index(&waypoints[0].layer).unwrap_or(self.layers[0]);
                let last_wp = (waypoints.last().unwrap().x, waypoints.last().unwrap().y);
                let last_l = self.sc.st.index(&waypoints.last().unwrap().layer).unwrap_or(self.layers[0]);

                let pick_anchor = |skip_isl: Option<usize>, q: P, want_l: usize| -> Option<(usize, P, usize)> {
                    let mut best: Option<(bool, f64, usize, P, usize)> = None;
                    for (ii, isl) in islands.iter().enumerate() {
                        if Some(ii) == skip_isl {
                            continue;
                        }
                        for an in &isl.anchors {
                            let d = dist(an.p, q);
                            let same_l = an.layers.contains(&want_l);
                            let al = if same_l { want_l } else { *an.layers.first().unwrap_or(&want_l) };
                            let better = match best {
                                None => true,
                                Some((bs, bd, _, _, _)) => (same_l && !bs) || (same_l == bs && d < bd),
                            };
                            if better {
                                best = Some((same_l, d, ii, an.p, al));
                            }
                        }
                    }
                    best.map(|(_, _, ii, p, l)| (ii, p, l))
                };

                if let Some((ia, start_p, start_l)) = pick_anchor(None, first_wp, first_l)
                    && let Some((_, end_p, end_l)) = pick_anchor(Some(ia), last_wp, last_l)
                {
                    let mut runs: Vec<(usize, Vec<P>)> = vec![];
                    if start_l != first_l {
                        runs.push((start_l, vec![start_p]));
                    }
                    for (wi, wp) in waypoints.iter().enumerate() {
                        let l = self.sc.st.index(&wp.layer).unwrap_or(self.layers[0]);
                        match runs.last_mut() {
                            Some(r) if r.0 == l => r.1.push((wp.x, wp.y)),
                            Some(r) => {
                                let prev_end = *r.1.last().unwrap();
                                if dist(prev_end, (wp.x, wp.y)) > JOIN_MM {
                                    runs.push((l, vec![prev_end, (wp.x, wp.y)]));
                                } else {
                                    runs.push((l, vec![(wp.x, wp.y)]));
                                }
                            }
                            None => {
                                let mut pts = vec![];
                                if dist(start_p, (wp.x, wp.y)) > JOIN_MM {
                                    pts.push(start_p);
                                }
                                pts.push((wp.x, wp.y));
                                runs.push((l, pts));
                            }
                        }
                        if wi + 1 == waypoints.len() {
                            if end_l != l {
                                let prev_end = *runs.last().unwrap().1.last().unwrap();
                                if dist(prev_end, end_p) > JOIN_MM {
                                    runs.push((end_l, vec![prev_end, end_p]));
                                } else {
                                    runs.push((end_l, vec![end_p]));
                                }
                            } else if let Some(r) = runs.last_mut()
                                && dist(*r.1.last().unwrap(), end_p) > JOIN_MM
                            {
                                r.1.push(end_p);
                            }
                        }
                    }
                    match self.commit_route_with_shove(net, &runs, width) {
                        Ok((ns, nv, sh)) => {
                            total_segs += ns;
                            total_vias += nv;
                            shoved_all.extend(sh.iter().cloned());
                            done.push(format!("routed along {} waypoint(s) (shoved {})", waypoints.len(), sh.len()));
                        }
                        Err((at, blks)) => {
                            blocked_at = at;
                            blockers = blks;
                        }
                    }
                }
            }
        } else {
            // Iteratively join closest unconnected islands until 1 island remains (or blocked).
            let max_spans = before_islands.saturating_sub(1);
            for _ in 0..max_spans {
                let islands = self.sc.islands(net);
                if islands.len() <= 1 {
                    break;
                }
                let Some((ia, ib, _, _, _)) = Scene::closest_island_pair(&islands) else {
                    break;
                };
                // Pass 1: clean zero-shove A* (0.05 mm then 0.025 mm).
                let clean = find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, width, &self.rules, self.unlock, &empty_prot, false, false, 0.05)
                    .or_else(|| find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, width, &self.rules, self.unlock, &empty_prot, false, false, 0.025));
                if let Some(runs) = clean
                    && let Ok((ns, nv, sh)) = self.commit_route_with_shove(net, &runs, width)
                {
                    total_segs += ns;
                    total_vias += nv;
                    shoved_all.extend(sh);
                    done.push(format!("routed clear span ({ns} seg, {nv} via)"));
                    continue;
                }
                // Pass 2: weighted barrier A* + push-and-shove (0.05 mm then 0.025 mm).
                let mut span_ok = false;
                let mut last_err = (None, vec![]);
                for pitch in [0.05, 0.025] {
                    if let Some(runs) = find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, width, &self.rules, self.unlock, &empty_prot, true, false, pitch) {
                        match self.commit_route_with_shove(net, &runs, width) {
                            Ok((ns, nv, sh)) => {
                                total_segs += ns;
                                total_vias += nv;
                                shoved_all.extend(sh.iter().cloned());
                                done.push(format!("routed with shove ({ns} seg, {nv} via, shoved {})", sh.len()));
                                span_ok = true;
                                break;
                            }
                            Err(e) => last_err = e,
                        }
                    }
                }
                // Optional pad neck-down fallback when `--min-width` is narrower than nominal width.
                if !span_ok
                    && let Some(mw) = self.min_width_mm
                {
                    let neck_w = mw.max(0.09);
                    if neck_w < width - 1e-4 {
                        let neck_clean = find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, neck_w, &self.rules, self.unlock, &empty_prot, false, false, 0.05)
                            .or_else(|| find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, neck_w, &self.rules, self.unlock, &empty_prot, false, false, 0.025));
                        if let Some(runs) = neck_clean
                            && let Ok((ns, nv, sh)) = self.commit_route_with_shove(net, &runs, neck_w)
                        {
                            total_segs += ns;
                            total_vias += nv;
                            shoved_all.extend(sh);
                            done.push(format!("routed with neck-down ({neck_w:.3} mm, {ns} seg, {nv} via)"));
                            span_ok = true;
                        }
                        if !span_ok {
                            for pitch in [0.05, 0.025] {
                                if let Some(runs) = find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, neck_w, &self.rules, self.unlock, &empty_prot, true, false, pitch)
                                    && let Ok((ns, nv, sh)) = self.commit_route_with_shove(net, &runs, neck_w)
                                {
                                    total_segs += ns;
                                    total_vias += nv;
                                    shoved_all.extend(sh.iter().cloned());
                                    done.push(format!("routed with neck-down + shove ({neck_w:.3} mm, {ns} seg, {nv} via, shoved {})", sh.len()));
                                    span_ok = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                if !span_ok {
                    // If fixed barriers prevented A* from finding any movable-only path, run a diagnostic pass
                    // across fixed barriers so blocked_at and blockers name what stopped the route.
                    if last_err.1.is_empty()
                        && let Some(diag_runs) = find_island_path(&self.sc, net, &islands[ia], &islands[ib], &self.layers, width, &self.rules, self.unlock, &empty_prot, true, true, 0.05)
                    {
                        let mut diag_blks = vec![];
                        let mut diag_at = None;
                        for (l, pts) in &diag_runs {
                            for w in pts.windows(2) {
                                let hs = self.sc.track_hits(w[0], w[1], width / 2.0, *l, &[net], self.rules.clearance_mm, self.rules.edge_mm, &[]);
                                if !hs.is_empty() {
                                    if diag_at.is_none() {
                                        diag_at = Some([r3((w[0].0 + w[1].0) / 2.0), r3((w[0].1 + w[1].1) / 2.0)]);
                                    }
                                    for h in hs {
                                        diag_blks.push(self.sc.hit_to_blocker(&h));
                                    }
                                }
                            }
                        }
                        if !diag_blks.is_empty() {
                            last_err = (diag_at, diag_blks);
                        }
                    }
                    blocked_at = last_err.0;
                    blockers = last_err.1;
                    break;
                }
            }
        }

        let after_islands_vec = self.sc.islands(net);
        let after_islands = after_islands_vec.len();
        let pad_escape_impossible = if after_islands > 1 {
            let dirs: [P; 8] = [(0.2, 0.0), (-0.2, 0.0), (0.0, 0.2), (0.0, -0.2), (0.15, 0.15), (0.15, -0.15), (-0.15, 0.15), (-0.15, -0.15)];
            after_islands_vec.iter().any(|isl| {
                !isl.anchors.is_empty()
                    && isl.anchors.iter().all(|an| {
                        an.layers.iter().filter(|l| self.layers.contains(l)).all(|&l| {
                            dirs.iter().all(|&(dx, dy)| {
                                !self.sc.track_hits(an.p, (an.p.0 + dx, an.p.1 + dy), width / 2.0, l, &[net], self.rules.clearance_mm, self.rules.edge_mm, &[]).is_empty()
                            })
                        })
                    })
            })
        } else {
            false
        };
        RoutedNet {
            net: net.to_string(),
            connected: after_islands <= 1,
            before_islands,
            after_islands,
            segments_added: total_segs,
            vias_added: total_vias,
            shoved_nets: shoved_all.into_iter().collect(),
            blocked_at,
            blockers,
            done,
            pad_escape_impossible,
        }
    }

    /// Drag a specific track so its line passes through `to`, shoving colliding unlocked neighbors.
    fn drag_track(&mut self, target: &str, to: P) -> Result<bool> {
        let tid = self.find_target_track(target)?;
        let t = self.sc.tracks[tid].clone();
        if t.critical {
            return Err(refused("critical-net", format!("{} is class critical in pcb.toml; pcb shove will not move it", t.net)));
        }
        if t.locked && !self.unlock {
            return Err(refused("edit-locked", format!("the track of {} is locked; pass --unlock to move it", t.net)));
        }
        let len = dist(t.a, t.b);
        if len < 1e-6 {
            return Err(refused("edit-op", "target track has zero length"));
        }
        let u = ((t.b.0 - t.a.0) / len, (t.b.1 - t.a.1) / len);
        let n = (-u.1, u.0);
        let signed = (to.0 - t.a.0) * n.0 + (to.1 - t.a.1) * n.1;
        if signed.abs() < 1e-4 {
            return Ok(true);
        }
        let dir = if signed >= 0.0 { n } else { (-n.0, -n.1) };
        let aggr = Aggressor::Circle { c: to, r: 0.0 };
        let prot = BTreeSet::new();
        let mut shoved = BTreeSet::new();
        Ok(self.shove_track(tid, &aggr, Some((dir, signed.abs())), &prot, &mut shoved, 0, false))
    }

    /// Drag a specific via to `to`, reconnecting attached tracks and shoving colliding unlocked neighbors.
    fn drag_via(&mut self, target: &str, to: P) -> Result<bool> {
        let vid = self.find_target_via(target)?;
        let v = self.sc.vias[vid].clone();
        if v.critical {
            return Err(refused("critical-net", format!("{} is class critical in pcb.toml; pcb shove will not move it", v.net)));
        }
        if v.in_pad {
            return Err(refused("refused", format!("the via of {} at ({}, {}) sits inside an SMD pad and cannot be dragged", v.net, r3(v.x), r3(v.y))));
        }
        if v.locked && !self.unlock {
            return Err(refused("edit-locked", format!("the via of {} is locked; pass --unlock to move it", v.net)));
        }
        let aggr = Aggressor::Circle { c: to, r: 0.0 };
        let prot = BTreeSet::new();
        let mut shoved = BTreeSet::new();
        Ok(self.shove_via(vid, &aggr, Some(to), &prot, &mut shoved, 0))
    }

    /// Open a clear copper-to-copper slot of width `gap_mm` centered at `at` on `layer`.
    fn open_gap(&mut self, at: P, layer_name: &str, gap_mm: f64, axis: &str) -> Result<bool> {
        let Some(layer) = self.sc.st.index(layer_name) else {
            return Err(refused("bad-layer", format!("{layer_name} is not a copper layer of this board")));
        };
        if !(gap_mm > 0.0 && gap_mm.is_finite()) {
            return Err(refused("usage", "--gap must be positive"));
        }
        // Choose spread normal `n`: tracks are pushed along ±n away from `at`.
        let n: P = match axis {
            "x" => (1.0, 0.0),
            "y" => (0.0, 1.0),
            "auto" => {
                // Align normal perpendicular to the nearest movable track within 3 mm of `at`.
                let nearest = self
                    .sc
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(id, t)| t.alive && t.layer == layer && self.sc.is_track_movable(*id, self.unlock))
                    .min_by(|(_, a), (_, b)| point_seg_dist(at, a.a, a.b).total_cmp(&point_seg_dist(at, b.a, b.b)));
                match nearest {
                    Some((_, t)) => {
                        let l = dist(t.a, t.b).max(1e-6);
                        (-(t.b.1 - t.a.1) / l, (t.b.0 - t.a.0) / l)
                    }
                    None => (0.0, 1.0),
                }
            }
            _ => return Err(refused("usage", format!("--axis must be x, y or auto, not {axis}"))),
        };
        // Virtual spreader segment along the slot direction `u = (-n.y, n.x)` of half-length 0.4 mm,
        // so tracks keep at least `gap_mm / 2` clear from the slot centerline.
        let u = (-n.1, n.0);
        let slot_a = (at.0 - u.0 * 0.4, at.1 - u.1 * 0.4);
        let slot_b = (at.0 + u.0 * 0.4, at.1 + u.1 * 0.4);
        // `track_hits` checks `dist - hw - track_hw < clr`; we want `dist - track_hw >= gap_mm / 2`,
        // so set effective `hw = half_gap - rules.clearance_mm` (clamped to 0 inside half_extent/proj_range).
        let half_gap = gap_mm / 2.0;
        let virtual_hw = half_gap - self.rules.clearance_mm;
        let aggr = Aggressor::Seg { a: slot_a, b: slot_b, hw: virtual_hw };

        let snap = self.sc.snapshot();
        let stats_snap = self.stats.clone();
        let mut shoved = BTreeSet::new();
        let prot = BTreeSet::new();

        // Collect all tracks and vias intruding into the clear slot.
        let intruding_tracks: Vec<usize> = self
            .sc
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.alive && t.layer == layer && seg_seg(slot_a, slot_b, t.a, t.b) - t.width / 2.0 < half_gap - 1e-6)
            .map(|(id, _)| id)
            .collect();
        let intruding_vias: Vec<usize> = self
            .sc
            .vias
            .iter()
            .enumerate()
            .filter(|(_, v)| v.alive && v.lo <= layer && layer <= v.hi && point_seg_dist((v.x, v.y), slot_a, slot_b) - v.size / 2.0 < half_gap - 1e-6)
            .map(|(id, _)| id)
            .collect();

        // Check no fixed pad, arc, keepout, or board edge sits inside the requested gap.
        let fixed_in_slot = self.sc.pads.iter().any(|p| p.layers.contains(&layer) && p.shape.to_seg(slot_a, slot_b) < half_gap - 1e-6)
            || self.sc.arcs.iter().any(|a| a.layer == layer && seg_seg(slot_a, slot_b, a.a, a.b) - a.width / 2.0 < half_gap - 1e-6)
            || self.sc.track_keepouts.iter().any(|(ls, poly, _)| {
                ls.contains(&layer)
                    && (point_in_poly(slot_a, poly)
                        || point_in_poly(slot_b, poly)
                        || (0..poly.len()).any(|i| seg_seg(slot_a, slot_b, poly[i], poly[(i + 1) % poly.len()]) < half_gap - 1e-6))
            })
            || self.sc.edge.iter().any(|&(e0, e1)| seg_seg(slot_a, slot_b, e0, e1) < half_gap + self.rules.edge_mm - 1e-6);
        if fixed_in_slot {
            return Ok(false);
        }

        for tid in intruding_tracks {
            if !self.sc.tracks[tid].alive {
                continue;
            }
            // Re-check if already pushed clear by an earlier cascade.
            let t = &self.sc.tracks[tid];
            if seg_seg(slot_a, slot_b, t.a, t.b) - t.width / 2.0 >= half_gap - 1e-6 {
                continue;
            }
            if !self.shove_track(tid, &aggr, None, &prot, &mut shoved, 0, false) {
                self.sc.restore(snap);
                self.stats = stats_snap;
                return Ok(false);
            }
        }
        for vid in intruding_vias {
            if !self.sc.vias[vid].alive {
                continue;
            }
            let v = &self.sc.vias[vid];
            if point_seg_dist((v.x, v.y), slot_a, slot_b) - v.size / 2.0 >= half_gap - 1e-6 {
                continue;
            }
            if !self.shove_via(vid, &aggr, None, &prot, &mut shoved, 0) {
                self.sc.restore(snap);
                self.stats = stats_snap;
                return Ok(false);
            }
        }
        // Final verification: clear slot achieved.
        let still_intruding = self
            .sc
            .tracks
            .iter()
            .any(|t| t.alive && t.layer == layer && seg_seg(slot_a, slot_b, t.a, t.b) - t.width / 2.0 < half_gap - 1e-4)
            || self
                .sc
                .vias
                .iter()
                .any(|v| v.alive && v.lo <= layer && layer <= v.hi && point_seg_dist((v.x, v.y), slot_a, slot_b) - v.size / 2.0 < half_gap - 1e-4);
        if still_intruding {
            self.sc.restore(snap);
            self.stats = stats_snap;
            return Ok(false);
        }
        Ok(true)
    }

    fn find_target_track(&self, target: &str) -> Result<usize> {
        let parts: Vec<&str> = target.split(',').map(|s| s.trim()).collect();
        if parts.len() == 6 {
            let (net, layer_name) = (parts[0], parts[1]);
            let coords: Result<Vec<f64>, _> = parts[2..6].iter().map(|s| s.parse::<f64>()).collect();
            let cs = coords.map_err(|_| refused("usage", format!("--drag-track {target}: expected uuid or net,layer,x0,y0,x1,y1")))?;
            let Some(li) = self.sc.st.index(layer_name) else {
                return Err(refused("bad-layer", format!("{layer_name} is not a copper layer of this board")));
            };
            let (p0, p1) = ((cs[0], cs[1]), (cs[2], cs[3]));
            let hits: Vec<usize> = self
                .sc
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.alive && t.net == net && t.layer == li && ((dist(t.a, p0) <= JOIN_MM && dist(t.b, p1) <= JOIN_MM) || (dist(t.a, p1) <= JOIN_MM && dist(t.b, p0) <= JOIN_MM)))
                .map(|(i, _)| i)
                .collect();
            return match hits.len() {
                1 => Ok(hits[0]),
                0 => Err(refused("edit-no-target", format!("no track of {net} on {layer_name} from ({}, {}) to ({}, {})", r3(p0.0), r3(p0.1), r3(p1.0), r3(p1.1)))),
                k => Err(refused("edit-no-target", format!("{k} tracks match {target}; name one by uuid"))),
            };
        }
        let hits: Vec<usize> = self.sc.tracks.iter().enumerate().filter(|(_, t)| t.alive && t.uuid.as_deref() == Some(target)).map(|(i, _)| i).collect();
        match hits.len() {
            1 => Ok(hits[0]),
            0 => Err(refused("edit-no-target", format!("no track with uuid {target}"))),
            k => Err(refused("edit-no-target", format!("{k} tracks share uuid {target}"))),
        }
    }

    fn find_target_via(&self, target: &str) -> Result<usize> {
        let parts: Vec<&str> = target.split(',').map(|s| s.trim()).collect();
        if parts.len() == 3 {
            let net = parts[0];
            let x: f64 = parts[1].parse().map_err(|_| refused("usage", format!("--drag-via {target}: expected uuid or net,x,y")))?;
            let y: f64 = parts[2].parse().map_err(|_| refused("usage", format!("--drag-via {target}: expected uuid or net,x,y")))?;
            let hits: Vec<usize> = self.sc.vias.iter().enumerate().filter(|(_, v)| v.alive && v.net == net && dist((v.x, v.y), (x, y)) <= JOIN_MM).map(|(i, _)| i).collect();
            return match hits.len() {
                1 => Ok(hits[0]),
                0 => Err(refused("edit-no-target", format!("no via of {net} at ({}, {})", r3(x), r3(y)))),
                k => Err(refused("edit-no-target", format!("{k} vias of {net} at ({}, {}); name one by uuid", r3(x), r3(y)))),
            };
        }
        let hits: Vec<usize> = self.sc.vias.iter().enumerate().filter(|(_, v)| v.alive && v.uuid.as_deref() == Some(target)).map(|(i, _)| i).collect();
        match hits.len() {
            1 => Ok(hits[0]),
            0 => Err(refused("edit-no-target", format!("no via with uuid {target}"))),
            k => Err(refused("edit-no-target", format!("{k} vias share uuid {target}"))),
        }
    }

    /// Emit minimal byte-preserving `pcb edit` operations for all changes made in `self.sc`.
    pub(crate) fn emit_ops(&self) -> Vec<Op> {
        self.sc.emit_ops()
    }
}

impl<'a> Scene<'a> {
    /// Emit minimal byte-preserving `pcb edit` operations for all changes made in `self`.
    pub(crate) fn emit_ops(&self) -> Vec<Op> {
        let mut ops = vec![];
        // 1. Delete removed original tracks.
        for t in self.tracks.iter().filter(|t| t.orig_idx.is_some() && !t.alive) {
            let orig = &self.b.tracks[t.orig_idx.unwrap()];
            ops.push(match &orig.uuid {
                Some(u) => Op::Delete {
                    what: What::Track,
                    net: orig.net.clone(),
                    uuid: Some(u.clone()),
                    at: None,
                    layer: None,
                    start: None,
                    end: None,
                    unlock: orig.locked,
                    all: false,
                },
                None => Op::Delete {
                    what: What::Track,
                    net: orig.net.clone(),
                    uuid: None,
                    at: None,
                    layer: Some(orig.layer.clone()),
                    start: Some([orig.x0, orig.y0]),
                    end: Some([orig.x1, orig.y1]),
                    unlock: orig.locked,
                    all: false,
                },
            });
        }
        // 2. Delete removed original vias, or emit MoveVia for moved original vias.
        for v in self.vias.iter().filter(|v| v.orig_idx.is_some()) {
            let orig = &self.b.vias[v.orig_idx.unwrap()];
            if !v.alive {
                ops.push(match &orig.uuid {
                    Some(u) => Op::Delete {
                        what: What::Via,
                        net: orig.net.clone(),
                        uuid: Some(u.clone()),
                        at: None,
                        layer: None,
                        start: None,
                        end: None,
                        unlock: orig.locked,
                        all: false,
                    },
                    None => Op::Delete {
                        what: What::Via,
                        net: orig.net.clone(),
                        uuid: None,
                        at: Some([orig.x, orig.y]),
                        layer: None,
                        start: None,
                        end: None,
                        unlock: orig.locked,
                        all: false,
                    },
                });
            } else if dist((v.x, v.y), (v.orig_x, v.orig_y)) > 1e-6 {
                // Prefer MoveVia if unique at orig position (Chebyshev L_inf matching edit::apply::near); otherwise Delete + AddVia.
                let dup = self
                    .b
                    .vias
                    .iter()
                    .filter(|ov| (ov.x - orig.x).abs() <= JOIN_MM && (ov.y - orig.y).abs() <= JOIN_MM)
                    .count()
                    > 1;
                if !dup {
                    ops.push(Op::MoveVia {
                        net: orig.net.clone(),
                        at: [orig.x, orig.y],
                        to: [v.x, v.y],
                        unlock: orig.locked,
                    });
                } else {
                    ops.push(Op::Delete {
                        what: What::Via,
                        net: orig.net.clone(),
                        uuid: orig.uuid.clone(),
                        at: orig.uuid.is_none().then_some([orig.x, orig.y]),
                        layer: None,
                        start: None,
                        end: None,
                        unlock: orig.locked,
                        all: false,
                    });
                    ops.push(Op::AddVia {
                        net: orig.net.clone(),
                        at: [v.x, v.y],
                        size: v.size,
                        drill: v.drill,
                        free: false,
                        locked: orig.locked,
                    });
                }
            }
        }
        // 3. Add newly created vias.
        for v in self.vias.iter().filter(|v| v.orig_idx.is_none() && v.alive) {
            ops.push(Op::AddVia {
                net: v.net.clone(),
                at: [v.x, v.y],
                size: v.size,
                drill: v.drill,
                free: false,
                locked: v.locked,
            });
        }
        // 4. Coalesce newly created tracks into polylines per (net, layer, width, locked).
        let added: Vec<&MTrack> = self.tracks.iter().filter(|t| t.orig_idx.is_none() && t.alive).collect();
        let mut used = vec![false; added.len()];
        for i in 0..added.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let first = added[i];
            let mut pts = vec![first.a, first.b];
            // Extend forward and backward while matching contiguous added segments exist.
            loop {
                let mut grew = false;
                for j in 0..added.len() {
                    if used[j] {
                        continue;
                    }
                    let o = added[j];
                    if o.net != first.net || o.layer != first.layer || (o.width - first.width).abs() > 1e-6 || o.locked != first.locked {
                        continue;
                    }
                    let tail = *pts.last().unwrap();
                    let head = pts[0];
                    if dist(o.a, tail) <= 1e-5 {
                        pts.push(o.b);
                        used[j] = true;
                        grew = true;
                    } else if dist(o.b, tail) <= 1e-5 {
                        pts.push(o.a);
                        used[j] = true;
                        grew = true;
                    } else if dist(o.b, head) <= 1e-5 {
                        pts.insert(0, o.a);
                        used[j] = true;
                        grew = true;
                    } else if dist(o.a, head) <= 1e-5 {
                        pts.insert(0, o.b);
                        used[j] = true;
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
            let pts_arr: Vec<[f64; 2]> = pts.into_iter().map(|p| [p.0, p.1]).collect();
            ops.push(Op::AddTrack {
                net: first.net.clone(),
                layer: self.st.layers[first.layer].clone(),
                width: first.width,
                points: pts_arr,
                free_start: false,
                free_end: false,
                locked: first.locked,
            });
        }
        ops
    }
}

/// Parse `--waypoints "x,y,layer;x,y,layer;..."`.
pub fn parse_waypoints(s: &str) -> Result<Vec<Waypoint>> {
    let mut out = vec![];
    for part in s.split(';').map(|x| x.trim()).filter(|x| !x.is_empty()) {
        let f: Vec<&str> = part.split(',').map(|x| x.trim()).collect();
        if f.len() != 3 {
            return Err(refused("usage", format!("waypoint {part:?}: expected x,y,layer")));
        }
        let x: f64 = f[0].parse().map_err(|_| refused("usage", format!("waypoint {part:?}: bad x")))?;
        let y: f64 = f[1].parse().map_err(|_| refused("usage", format!("waypoint {part:?}: bad y")))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(refused("usage", format!("waypoint {part:?}: coordinates must be finite")));
        }
        out.push(Waypoint { x, y, layer: f[2].to_string() });
    }
    if out.is_empty() {
        return Err(refused("usage", "--waypoints needs at least one x,y,layer point"));
    }
    Ok(out)
}

/// Parse `"x,y"`.
pub fn parse_xy(s: &str, flag: &str) -> Result<P> {
    let f: Vec<&str> = s.split(',').map(|x| x.trim()).collect();
    if f.len() != 2 {
        return Err(refused("usage", format!("{flag} {s:?}: expected x,y")));
    }
    let x: f64 = f[0].parse().map_err(|_| refused("usage", format!("{flag} {s:?}: bad x")))?;
    let y: f64 = f[1].parse().map_err(|_| refused("usage", format!("{flag} {s:?}: bad y")))?;
    if !x.is_finite() || !y.is_finite() {
        return Err(refused("usage", format!("{flag} {s:?}: coordinates must be finite")));
    }
    Ok((x, y))
}

/// Run `pcb shove`: plans, validates through `edit::apply`, and writes through `Gate` (unless `--dry-run` or `--ops-out`).
pub fn run(board_path: &str, opts: &ShoveOpts, ops_out: Option<&str>, out: &str, work: &Path) -> Result<ShoveReport> {
    if !Path::new(board_path).exists() {
        return Err(refused("usage", format!("{board_path}: no such board")));
    }
    if !opts.dry_run && ops_out.is_none() {
        crate::gate::check_work(work)?;
        crate::gate::check_out(out)?;
        crate::gate::make_work(work)?;
    }
    let b = Board::load(board_path)?;
    let st = length::stack(&b);
    let layers = resolve_layers(&st, opts.layers)?;
    let rules = effective_rules(Path::new(board_path), opts.clearance_mm, opts.via_mm, opts.drill_mm);
    validate_numeric_opts(opts.width_mm, opts.clearance_mm, opts.via_mm, opts.drill_mm, opts.max_shove_mm, &rules)?;

    if let Some(mw) = opts.min_width_mm
        && (!mw.is_finite() || mw <= 0.0)
    {
        return Err(refused("usage", "--min-width must be a positive number"));
    }

    let mut sc = Scene::build(&b, &st, opts.critical_nets);
    sc.attach_dru_courtyards(Path::new(board_path));
    let mut shover = Shover {
        sc,
        rules: rules.clone(),
        layers,
        max_shove_mm: opts.max_shove_mm,
        max_shoved_nets: opts.max_shoved_nets,
        unlock: opts.unlock,
        min_width_mm: opts.min_width_mm,
        stats: ShoveStats::default(),
    };

    let mode_name;
    let mut routed = vec![];
    let mut blocked = vec![];

    match &opts.mode {
        ShoveMode::Route { nets, all, waypoints } => {
            mode_name = "route".to_string();
            for n in nets {
                if !b.nets.contains(n) {
                    return Err(refused("unknown-net", format!("no net {n} on this board")));
                }
                if opts.critical_nets.contains(n) {
                    return Err(refused("critical-net", format!("{n} is class critical in pcb.toml; lay it with pcb edit")));
                }
            }
            for wp in waypoints {
                if st.index(&wp.layer).is_none() {
                    return Err(refused("bad-layer", format!("waypoint layer {} is not a copper layer of this board", wp.layer)));
                }
            }
            let target_nets: Vec<String> = if *all {
                let zone_nets: BTreeSet<&str> = b.zones.iter().filter(|z| !z.forbids_tracks && !z.net.is_empty()).map(|z| z.net.as_str()).collect();
                let bn = bottleneck_board(
                    &b,
                    Some(Path::new(board_path)),
                    rules.clone(),
                    &BottleneckOpts {
                        nets: &[],
                        layers: opts.layers,
                        width_mm: opts.width_mm,
                        clearance_mm: opts.clearance_mm,
                        via_mm: opts.via_mm,
                        drill_mm: opts.drill_mm,
                        max_shove_mm: opts.max_shove_mm,
                        critical_nets: opts.critical_nets,
                        net_widths: opts.net_widths,
                        unlock: opts.unlock,
                    },
                )?;
                bn.nets
                    .into_iter()
                    .filter(|n| n.status == "open" && !opts.critical_nets.contains(&n.net) && !zone_nets.contains(n.net.as_str()))
                    .map(|n| n.net)
                    .collect()
            } else {
                nets.clone()
            };
            // Cap automatic Pass 2 local domino cascades at PASS2_MAX_NETS when Pass 3 is available
            // so dense multi-net tangles hand off promptly to PathFinder, while keeping the full
            // `--max-shoved-nets` budget for `--waypoints`, interactive modes, and Pass 3 itself.
            let full_max_nets = shover.max_shoved_nets;
            if waypoints.is_empty() {
                shover.max_shoved_nets = full_max_nets.min(PASS2_MAX_NETS);
            }
            for net in target_nets {
                let w = shover.sc.default_width(&net, opts.net_widths, opts.width_mm);
                let res = shover.route_net(&net, w, waypoints);
                if !res.connected {
                    blocked.push(net.clone());
                }
                routed.push(res);
            }
            shover.max_shoved_nets = full_max_nets;
            // Pass 3: deterministic PathFinder negotiated-congestion rip-up-and-reroute for any remaining blocked nets.
            if !blocked.is_empty() && waypoints.is_empty() {
                crate::pathfinder::negotiate_blocked(&mut shover, &mut routed, &mut blocked, opts.net_widths, opts.width_mm);
            }
        }
        ShoveMode::DragTrack { target, to } => {
            mode_name = "drag-track".to_string();
            if !shover.drag_track(target, *to)? {
                blocked.push(format!("drag-track {target}"));
            }
        }
        ShoveMode::DragVia { target, to } => {
            mode_name = "drag-via".to_string();
            if !shover.drag_via(target, *to)? {
                blocked.push(format!("drag-via {target}"));
            }
        }
        ShoveMode::OpenGap { at, layer, gap_mm, axis } => {
            mode_name = "open-gap".to_string();
            if !shover.open_gap(*at, layer, *gap_mm, axis)? {
                blocked.push(format!("open-gap at ({}, {}) on {layer}", r3(at.0), r3(at.1)));
            }
        }
    }

    let ops = shover.emit_ops();
    let shoved_nets = shover.stats.to_report();
    let mut rep = ShoveReport {
        mode: mode_name,
        rules,
        routed,
        shoved_nets,
        blocked,
        ops: ops.clone(),
        edit: vec![],
        fixed: vec![],
        regressions: vec![],
        allowed: vec![],
        drc_total_before: 0,
        drc_total_after: 0,
        written: None,
    };

    if ops.is_empty() {
        return Ok(rep);
    }

    // Validate through pcb edit's exact target/lock/join checks.
    let (candidate, lines) = crate::edit::apply(&b, &ops)?;
    rep.edit = lines;

    if let Some(f) = ops_out {
        std::fs::write(f, serde_json::to_string_pretty(&serde_json::json!({ "ops": ops }))?).map_err(|e| refused("usage", format!("--ops-out {f}: {e}")))?;
        rep.written = Some(f.to_string());
        return Ok(rep);
    }
    if opts.dry_run {
        return Ok(rep);
    }

    let gate = crate::gate::Gate::begin(work, board_path)?;
    let g = gate.finish_judged(&candidate, out, !b.zones.is_empty(), opts.drc_allow, false)?;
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

    fn test_board(extra: &str) -> Board {
        let src = format!(
            r#"(kicad_pcb
  (version 20260206)
  (generator "pcb-test")
  (layers
    (0 "F.Cu" signal)
    (2 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (net 0 "")
  (net 1 "A")
  (net 2 "B")
  (net 3 "C")
  (net 4 "D")
  (gr_rect (start 0 0) (end 30 20) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
{extra}
)"#
        );
        Board::from_str(src).unwrap()
    }

    fn pad_fp_sz(rf: &str, x: f64, y: f64, net: &str, layer: &str, sz: f64) -> String {
        format!(
            r#"  (footprint "Test:Pad" (layer "{layer}") (at {x} {y})
    (property "Reference" "{rf}" (at 0 0 0) (layer "F.SilkS"))
    (pad "1" smd rect (at 0 0) (size {sz} {sz}) (layers "{layer}") (net "{net}"))
  )"#
        )
    }

    fn pad_fp(rf: &str, x: f64, y: f64, net: &str, layer: &str) -> String {
        pad_fp_sz(rf, x, y, net, layer, 0.8)
    }

    fn seg(net: &str, layer: &str, x0: f64, y0: f64, x1: f64, y1: f64, w: f64, locked: bool, uuid: &str) -> String {
        let lk = if locked { " (locked yes)" } else { "" };
        format!(r#"  (segment (start {x0} {y0}) (end {x1} {y1}) (width {w}){lk} (layer "{layer}") (net "{net}") (uuid "{uuid}"))"#)
    }

    fn via_s(net: &str, x: f64, y: f64, size: f64, drill: f64, locked: bool, uuid: &str) -> String {
        let lk = if locked { " (locked yes)" } else { "" };
        format!(r#"  (via (at {x} {y}) (size {size}) (drill {drill}){lk} (layers "F.Cu" "B.Cu") (net "{net}") (uuid "{uuid}"))"#)
    }

    fn default_rules() -> Rules {
        Rules { board_clearance_mm: 0.2, clearance_mm: 0.21, edge_mm: 0.3, hole_to_hole_mm: 0.5, via_mm: 0.6, drill_mm: 0.3 }
    }

    #[test]
    fn domino_three_parallel_tracks_shove() {
        // Three parallel horizontal tracks B, C, D at y = 9.0, 9.45, 9.90 fanned out from non-overlapping pads.
        let extra = [
            pad_fp_sz("B1", 4.0, 7.5, "B", "F.Cu", 0.5),
            pad_fp_sz("B2", 26.0, 7.5, "B", "F.Cu", 0.5),
            pad_fp_sz("C1", 4.0, 9.45, "C", "F.Cu", 0.5),
            pad_fp_sz("C2", 26.0, 9.45, "C", "F.Cu", 0.5),
            pad_fp_sz("D1", 4.0, 11.5, "D", "F.Cu", 0.5),
            pad_fp_sz("D2", 26.0, 11.5, "D", "F.Cu", 0.5),
            seg("B", "F.Cu", 4.0, 7.5, 6.0, 9.0, 0.2, false, "u-bl"),
            seg("B", "F.Cu", 6.0, 9.0, 24.0, 9.0, 0.2, false, "u-b"),
            seg("B", "F.Cu", 24.0, 9.0, 26.0, 7.5, 0.2, false, "u-br"),
            seg("C", "F.Cu", 4.0, 9.45, 26.0, 9.45, 0.2, false, "u-c"),
            seg("D", "F.Cu", 4.0, 11.5, 6.0, 9.9, 0.2, false, "u-dl"),
            seg("D", "F.Cu", 6.0, 9.9, 24.0, 9.9, 0.2, false, "u-d"),
            seg("D", "F.Cu", 24.0, 9.9, 26.0, 11.5, 0.2, false, "u-dr"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        // Drag track B down by +0.65 mm; must cascade into C and D.
        assert!(sh.drag_track("u-b", (15.0, 9.65)).unwrap());
        let stats = sh.stats.to_report();
        assert!(stats.iter().any(|s| s.net == "B"));
        assert!(stats.iter().any(|s| s.net == "C"));
        assert!(stats.iter().any(|s| s.net == "D"));
        // Verify ops apply cleanly through pcb edit.
        let ops = sh.emit_ops();
        assert!(!ops.is_empty());
        assert!(crate::edit::apply(&b, &ops).is_ok());
    }

    #[test]
    fn via_shove_reconnects_tracks_and_respects_hole_clearance() {
        let extra = [
            pad_fp("P1", 4.0, 10.0, "A", "F.Cu"),
            pad_fp("P2", 20.0, 10.0, "A", "F.Cu"),
            pad_fp("B1", 12.0, 4.0, "B", "F.Cu"),
            pad_fp("B2", 12.0, 16.0, "B", "B.Cu"),
            seg("B", "F.Cu", 12.0, 4.0, 12.0, 10.0, 0.2, false, "u-bf"),
            seg("B", "B.Cu", 12.0, 10.0, 12.0, 16.0, 0.2, false, "u-bb"),
            via_s("B", 12.0, 10.0, 0.6, 0.3, false, "u-vb"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        // Route A straight along y = 10 through the via of B at (12, 10).
        let res = sh.route_net("A", 0.2, &[Waypoint { x: 4.0, y: 10.0, layer: "F.Cu".into() }, Waypoint { x: 20.0, y: 10.0, layer: "F.Cu".into() }]);
        assert!(res.connected, "expected A connected: {res:?}");
        assert!(res.shoved_nets.contains(&"B".to_string()));
        assert_eq!(sh.sc.islands("B").len(), 1, "B must stay connected after via shove");
        let ops = sh.emit_ops();
        assert!(crate::edit::apply(&b, &ops).is_ok());
    }

    #[test]
    fn open_gap_spreads_tracks() {
        let extra = [
            pad_fp_sz("B1", 4.0, 8.5, "B", "F.Cu", 0.5),
            pad_fp_sz("B2", 26.0, 8.5, "B", "F.Cu", 0.5),
            pad_fp_sz("C1", 4.0, 11.5, "C", "F.Cu", 0.5),
            pad_fp_sz("C2", 26.0, 11.5, "C", "F.Cu", 0.5),
            seg("B", "F.Cu", 4.0, 8.5, 6.0, 9.75, 0.2, false, "u-bl"),
            seg("B", "F.Cu", 6.0, 9.75, 24.0, 9.75, 0.2, false, "u-b"),
            seg("B", "F.Cu", 24.0, 9.75, 26.0, 8.5, 0.2, false, "u-br"),
            seg("C", "F.Cu", 4.0, 11.5, 6.0, 10.25, 0.2, false, "u-cl"),
            seg("C", "F.Cu", 6.0, 10.25, 24.0, 10.25, 0.2, false, "u-c"),
            seg("C", "F.Cu", 24.0, 10.25, 26.0, 11.5, 0.2, false, "u-cr"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        assert!(sh.open_gap((15.0, 10.0), "F.Cu", 0.8, "y").unwrap());
        // Verify clear opening >= 0.8 mm at (15, 10)
        for t in sh.sc.tracks.iter().filter(|t| t.alive && t.layer == 0) {
            assert!(point_seg_dist((15.0, 10.0), t.a, t.b) - t.width / 2.0 >= 0.39);
        }
        let ops = sh.emit_ops();
        assert!(crate::edit::apply(&b, &ops).is_ok());
    }

    #[test]
    fn locked_and_critical_tracks_protected() {
        let extra = [
            pad_fp("B1", 4.0, 10.0, "B", "F.Cu"),
            pad_fp("B2", 26.0, 10.0, "B", "F.Cu"),
            seg("B", "F.Cu", 4.0, 10.0, 26.0, 10.0, 0.2, true, "u-b"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        let err = sh.drag_track("u-b", (15.0, 11.0)).unwrap_err();
        assert_eq!(err.downcast_ref::<crate::contract::CodedError>().unwrap().code, "edit-locked");

        let crit_b: BTreeSet<String> = ["B".to_string()].into();
        let mut sh2 = Shover { sc: Scene::build(&b, &st, &crit_b), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: true, min_width_mm: None, stats: ShoveStats::default() };
        let err2 = sh2.drag_track("u-b", (15.0, 11.0)).unwrap_err();
        assert_eq!(err2.downcast_ref::<crate::contract::CodedError>().unwrap().code, "critical-net");
    }

    #[test]
    fn perpendicular_crossing_walkaround_hops_layer() {
        // Net A routes horizontally on F.Cu across vertical track B on F.Cu; B can hop onto B.Cu via 2 vias.
        let extra = [
            pad_fp("A1", 4.0, 10.0, "A", "F.Cu"),
            pad_fp("A2", 26.0, 10.0, "A", "F.Cu"),
            pad_fp("B1", 15.0, 4.0, "B", "F.Cu"),
            pad_fp("B2", 15.0, 16.0, "B", "F.Cu"),
            seg("B", "F.Cu", 15.0, 4.0, 15.0, 16.0, 0.2, false, "u-b"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0, 1], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        let res = sh.route_net("A", 0.2, &[Waypoint { x: 4.0, y: 10.0, layer: "F.Cu".into() }, Waypoint { x: 26.0, y: 10.0, layer: "F.Cu".into() }]);
        assert!(res.connected, "expected A connected via B layer-hop: {res:?}");
        assert_eq!(sh.sc.islands("A").len(), 1);
        assert_eq!(sh.sc.islands("B").len(), 1);
        let ops = sh.emit_ops();
        assert!(crate::edit::apply(&b, &ops).is_ok());
    }

    #[test]
    fn dru_parser_handles_multiline_units_and_names() {
        let dru = r#"
(version 1)
# comment with hole_to_hole (min 9.9mm)
(rule "bga_hole_to_hole"
  (constraint clearance (min 0.8mm)))
(rule "fab_holes"
  (constraint hole_to_hole
    (min 20mil)))
"#;
        // 20 mil = 0.508 mm; ignores comment (9.9 mm) and rule name clearance (0.8 mm).
        let got = parse_dru_hole_to_hole(dru).unwrap();
        assert!((got - 0.508).abs() < 1e-6, "got {got}");
    }

    #[test]
    fn mid_segment_t_junction_is_not_detached() {
        let extra = [
            pad_fp("B1", 4.0, 10.0, "B", "F.Cu"),
            pad_fp("B2", 26.0, 10.0, "B", "F.Cu"),
            pad_fp("B3", 15.0, 16.0, "B", "F.Cu"),
            seg("B", "F.Cu", 4.0, 10.0, 26.0, 10.0, 0.2, false, "u-btrunk"),
            seg("B", "F.Cu", 15.0, 10.0, 15.0, 16.0, 0.2, false, "u-bbranch"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        assert!(!sh.drag_track("u-btrunk", (15.0, 11.0)).unwrap(), "trunk with interior T-branch must not detach");
        assert_eq!(sh.sc.islands("B").len(), 1);
    }

    #[test]
    fn reversed_waypoints_do_not_double_back() {
        let extra = [
            pad_fp("A1", 4.0, 10.0, "A", "F.Cu"),
            pad_fp("A2", 26.0, 10.0, "A", "F.Cu"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sh = Shover { sc: Scene::build(&b, &st, &crit), rules: default_rules(), layers: vec![0], max_shove_mm: 2.0, max_shoved_nets: 6, unlock: false, min_width_mm: None, stats: ShoveStats::default() };
        let res = sh.route_net("A", 0.2, &[Waypoint { x: 26.0, y: 10.0, layer: "F.Cu".into() }, Waypoint { x: 4.0, y: 10.0, layer: "F.Cu".into() }]);
        assert!(res.connected);
        assert_eq!(res.segments_added, 1, "reversed waypoints must produce 1 direct segment, not triple back");
        assert!(crate::edit::apply(&b, &sh.emit_ops()).is_ok());
    }

    #[test]
    fn numeric_validation_rejects_bad_inputs() {
        assert!(parse_xy("NaN,10", "--to").is_err());
        assert!(parse_xy("inf,10", "--to").is_err());
        assert!(parse_waypoints("1,NaN,F.Cu").is_err());
        let r = default_rules();
        assert!(validate_numeric_opts(Some(0.0), None, None, None, 2.0, &r).is_err());
        assert!(validate_numeric_opts(None, Some(-0.1), None, None, 2.0, &r).is_err());
        assert!(validate_numeric_opts(None, None, None, None, -1.0, &r).is_err());
        let bad_via = Rules { via_mm: 0.2, drill_mm: 0.3, ..r };
        assert!(validate_numeric_opts(None, None, Some(0.2), Some(0.3), 2.0, &bad_via).is_err());
    }

    #[test]
    fn courtyard_dru_waiver_relaxes_hole_to_hole_inside_footprint() {
        let extra = r#"  (footprint "t:bga" (layer "F.Cu") (at 10 10)
    (property "Reference" "U1" (at 0 0))
    (fp_rect (start -2 -2) (end 2 2) (layer "F.CrtYd"))
    (pad "1" smd circle (at 0 0) (size 0.4 0.4) (layers "F.Cu") (net "A"))
  )
  (footprint "t:bga" (layer "F.Cu") (at 22 10)
    (property "Reference" "U2" (at 0 0))
    (fp_rect (start -2 -2) (end 2 2) (layer "F.CrtYd"))
    (pad "1" smd circle (at 0 0) (size 0.4 0.4) (layers "F.Cu") (net "A"))
  )"#;
        let b = test_board(extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let mut sc = Scene::build(&b, &st, &crit);
        let dru = r#"(version 1)
(rule "hole_to_hole_guideline"
  (constraint hole_to_hole (min 0.50mm)))
(rule "hv_only"
  (condition "A.NetClass == 'HV'")
  (constraint hole_to_hole (min 1.50mm)))
(rule "negated_skip"
  (condition "(!A.intersectsCourtyard('U1') && !B.intersectsCourtyard('U1'))")
  (constraint hole_to_hole (min 0.15mm)))
(rule "extra_pred_skip"
  (condition "A.intersectsCourtyard('U1') && A.NetClass == 'BGA'")
  (constraint hole_to_hole (min 0.10mm)))
(rule "hole_to_hole_bga_waiver"
  (condition "A.intersectsCourtyard('U1') || B.intersectsCourtyard('U1')")
  (constraint hole_to_hole (min 0.25mm)))
(rule "both_inside_u2"
  (condition "A.intersectsCourtyard('U2') && B.intersectsCourtyard('U2')")
  (constraint hole_to_hole (min 0.30mm)))
"#;
        // Unconditional minimum ignores conditional rules (1.50 mm HV rule must not leak globally).
        assert_eq!(parse_dru_hole_to_hole(dru), Some(0.50));
        sc.attach_dru_courtyards_str(dru);
        // Inside U1 (8..12, 8..12) gets 0.25 mm via || waiver; 0.14 mm outside U1 with 0.10 mm via radius stays 0.50 mm.
        assert!((sc.hole_to_hole_at((10.0, 10.0), 0.10, 0.50) - 0.25).abs() < 1e-9);
        assert!((sc.hole_to_hole_at((12.14, 10.0), 0.10, 0.50) - 0.50).abs() < 1e-9);
        assert!((sc.hole_to_hole_pair((10.0, 10.0), 0.10, (14.0, 10.0), 0.10, 0.50) - 0.25).abs() < 1e-9);
        // U2 uses &&: both holes inside U2 (20..24) get 0.30 mm, one inside and one outside stays 0.50 mm.
        assert!((sc.hole_to_hole_pair((21.0, 10.0), 0.10, (23.0, 10.0), 0.10, 0.50) - 0.30).abs() < 1e-9);
        assert!((sc.hole_to_hole_pair((21.0, 10.0), 0.10, (26.0, 10.0), 0.10, 0.50) - 0.50).abs() < 1e-9);
    }
}
