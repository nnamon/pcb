//! `pcb tidy`: straighten non-octilinear (off-45°) tracks into clean 0° / 45° / 90° routing.
//!
//! Autorouters with any-angle pull-tight passes and line-of-sight repair scripts can leave long
//! arbitrary-angle diagonal slashes across a board (for example 1,188 mm of unlocked off-45°
//! tracks on `am3356-sbc` 0.2.0). `pcb tidy` walks unlocked non-critical degree-2 track chains
//! containing off-45° segments and replaces them deterministically using:
//!
//! 1. Exact minimal-length 2-segment and symmetric 3-segment 45° doglegs (0° / 45° / 90°).
//! 2. Local single-layer octilinear A* detours with bend minimization when obstacles block direct
//!    doglegs.
//! 3. Per-segment dogleg and octilinear A* fallbacks when a long multi-segment chain cannot be
//!    replaced whole.
//! 4. Multi-pass peeling (up to 6 passes) so parallel diagonal bundles peel cleanly from the outside
//!    in into parallel 45° buses, plus monotonic staircase collapse (`>= 4` segments, preserving
//!    non-monotonic length-matching serpentines).
//!
//! Every replacement is checked against exact floating-point clearances (`Scene::track_hits`),
//! outline containment, same-net self-clearance and net connectivity (`Scene::islands`), emitted
//! as minimal byte-preserving `pcb edit` operations, verified by `edit::apply`, and written
//! through the KiCad DRC gate.

use crate::board::Board;
use crate::contract::refused;
use crate::edit::{self, Op};
use crate::gate::Gate;
use crate::length::{self, dist, r3, JOIN_MM, P};
use crate::project::DrcAllow;
use crate::route::{in_pad, point_in_poly, point_seg_dist};
use crate::shove::{effective_rules, poly_dist, resolve_layers, seg_bb, simplify_poly, MTrack, Scene};
use crate::tune::{round6, seg_seg, Rules};
use anyhow::Result;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::path::Path;

const MAX_PASSES: usize = 6;
const ASTAR_BASE_PITCH: f64 = 0.05;
const ASTAR_MAX_CELLS: usize = 500_000;
const ASTAR_MAX_EXP: usize = 160_000;
const BEND_PENALTY: f32 = 0.25;
const CORRIDOR_BIAS: f32 = 0.03;

pub struct TidyOpts<'a> {
    pub nets: &'a [String],
    pub layers: &'a [String],
    pub min_length_mm: f64,
    pub angle_tol_deg: f64,
    pub clearance_mm: Option<f64>,
    pub unlock: bool,
    pub reroute: bool,
    pub dry_run: bool,
    pub teardrops: bool,
    pub teardrop_max_width_mm: f64,
    pub critical_nets: &'a BTreeSet<String>,
    pub drc_allow: &'a [DrcAllow],
}

#[derive(Serialize, Clone, Debug)]
pub struct TidyNetStat {
    pub net: String,
    pub before_off_45: usize,
    pub after_off_45: usize,
    pub before_mm: f64,
    pub after_mm: f64,
    pub chains_tidied: usize,
    pub chains_skipped: usize,
    pub methods: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct TidyReport {
    pub rules: Rules,
    pub layers: Vec<String>,
    pub min_length_mm: f64,
    pub angle_tol_deg: f64,
    pub before_off_45_segments: usize,
    pub after_off_45_segments: usize,
    pub before_off_45_mm: f64,
    pub after_off_45_mm: f64,
    pub locked_or_critical_skipped: usize,
    pub chains_tidied: usize,
    pub chains_skipped: usize,
    pub passes: usize,
    pub nets: Vec<TidyNetStat>,
    pub ops: Vec<Op>,
    pub edit: Vec<String>,
    pub fixed: Vec<String>,
    pub regressions: Vec<String>,
    pub allowed: Vec<String>,
    pub drc_total_before: usize,
    pub drc_total_after: usize,
    pub written: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub teardrops_added: Option<usize>,
}

/// True if segment `a -> b` lies within `angle_tol_deg` of 0°, 45° or 90° (or is degenerate).
pub(crate) fn is_octilinear(a: P, b: P, angle_tol_deg: f64) -> bool {
    let dx = (b.0 - a.0).abs();
    let dy = (b.1 - a.1).abs();
    if dx.hypot(dy) <= 1e-6 {
        return true;
    }
    let ang = dy.atan2(dx).to_degrees();
    ang <= angle_tol_deg || (90.0 - ang) <= angle_tol_deg || (ang - 45.0).abs() <= angle_tol_deg
}

fn is_off_45(a: P, b: P, min_length_mm: f64, angle_tol_deg: f64) -> bool {
    let len = dist(a, b);
    len >= min_length_mm && !is_octilinear(a, b, angle_tol_deg)
}

#[derive(Clone)]
struct PlainChain {
    net: String,
    layer: usize,
    width: f64,
    locked: bool,
    tids: Vec<usize>,
    pts: Vec<P>,
    off45_mm: f64,
    has_off45: bool,
}

/// Orthogonal projection parameter `u` of `p` onto segment `a -> b` (`0..=1` inside the segment).
fn proj_param(p: P, a: P, b: P) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let l2 = dx * dx + dy * dy;
    if l2 <= 1e-12 {
        return 0.0;
    }
    ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2
}

/// True if segments `(a, b)` and `(c, d)` strictly cross in their interiors.
fn segs_cross_interior(a: P, b: P, c: P, d: P) -> bool {
    let cross = |o: P, p: P, q: P| (p.0 - o.0) * (q.1 - o.1) - (p.1 - o.1) * (q.0 - o.0);
    let c1 = cross(a, b, c);
    let c2 = cross(a, b, d);
    let c3 = cross(c, d, a);
    let c4 = cross(c, d, b);
    ((c1 > 1e-9 && c2 < -1e-9) || (c1 < -1e-9 && c2 > 1e-9))
        && ((c3 > 1e-9 && c4 < -1e-9) || (c3 < -1e-9 && c4 > 1e-9))
}

/// Minimal octilinear (0° / 45° / 90°) path length between `a` and `b`.
fn octilinear_min_len(a: P, b: P) -> f64 {
    let ax = (b.0 - a.0).abs();
    let ay = (b.1 - a.1).abs();
    ax.max(ay) + (std::f64::consts::SQRT_2 - 1.0) * ax.min(ay)
}

/// True if an already-octilinear polyline (`>= 4` segments) is a grid staircase rather than a
/// length-matching serpentine: either strictly monotonic in X and Y, or within 5 % and 0.35 mm
/// of the minimal octilinear length (so tiny 0.05 mm obstacle jogs collapse while any trombone or
/// serpentine bump is preserved).
fn is_collapsible_staircase(pts: &[P]) -> bool {
    if pts.len() < 5 {
        return false;
    }
    let a = pts[0];
    let b = *pts.last().unwrap();
    let dx_tot = b.0 - a.0;
    let dy_tot = b.1 - a.1;
    let mono = dx_tot.abs() > 0.05
        && dy_tot.abs() > 0.05
        && pts.windows(2).all(|w| {
            let sx = w[1].0 - w[0].0;
            let sy = w[1].1 - w[0].1;
            sx * dx_tot >= -1e-5 && sy * dy_tot >= -1e-5
        });
    if mono {
        return true;
    }
    let plen = poly_length(pts);
    let omin = octilinear_min_len(a, b);
    omin > 0.5 && plen <= omin * 1.05 && (plen - omin) <= 0.35
}

/// True if any same-net pad, via, arc or other track touches the interior of track `tid`.
fn has_interior_tap(sc: &Scene, tid: usize) -> bool {
    let t = &sc.tracks[tid];
    let hw = t.width / 2.0;
    let ends_near = |p: P, tol: f64| dist(p, t.a) <= tol || dist(p, t.b) <= tol;
    for p in &sc.pads {
        if !p.is_npth && p.net == t.net && p.layers.contains(&t.layer) && p.shape.to_seg(t.a, t.b) <= hw + 1e-4 {
            let at_end = p.shape.to_point(t.a) <= hw + JOIN_MM || p.shape.to_point(t.b) <= hw + JOIN_MM;
            if !at_end {
                return true;
            }
        }
    }
    for v in &sc.vias {
        if v.alive && v.net == t.net && v.lo <= t.layer && t.layer <= v.hi {
            let vp = (v.x, v.y);
            let lim = v.size / 2.0 + hw + 1e-4;
            if point_seg_dist(vp, t.a, t.b) <= lim && !ends_near(vp, v.size / 2.0 + JOIN_MM) {
                return true;
            }
        }
    }
    for arc in &sc.arcs {
        if arc.net == t.net && arc.layer == t.layer {
            let lim = arc.width / 2.0 + hw + 1e-4;
            if seg_seg(t.a, t.b, arc.a, arc.b) <= lim
                && point_seg_dist(t.a, arc.a, arc.b) > lim + JOIN_MM
                && point_seg_dist(t.b, arc.a, arc.b) > lim + JOIN_MM
            {
                return true;
            }
        }
    }
    for (oid, o) in sc.tracks.iter().enumerate() {
        if oid == tid || !o.alive || o.net != t.net || o.layer != t.layer {
            continue;
        }
        // An adjacent segment sharing an endpoint with `t` is part of the same vertex/chain, not an
        // interior T-tap (even if it is shorter than `t.width`).
        let shares_end = dist(o.a, t.a) <= JOIN_MM
            || dist(o.b, t.a) <= JOIN_MM
            || dist(o.a, t.b) <= JOIN_MM
            || dist(o.b, t.b) <= JOIN_MM;
        if shares_end {
            continue;
        }
        let lim = (t.width + o.width) / 2.0 + 1e-4;
        if segs_cross_interior(t.a, t.b, o.a, o.b) {
            return true;
        }
        for ep in [o.a, o.b] {
            if !ends_near(ep, JOIN_MM) && point_seg_dist(ep, t.a, t.b) <= lim {
                let u = proj_param(ep, t.a, t.b);
                if u > 0.0 && u < 1.0 {
                    return true;
                }
            }
        }
        if seg_seg(t.a, t.b, o.a, o.b) <= lim && !ends_near(o.a, lim) && !ends_near(o.b, lim) {
            return true;
        }
    }
    false
}

/// True if point `p` on `(net, layer)` is a stop vertex (pad, via, arc, junction, or width/lock boundary).
fn is_stop_vertex(sc: &Scene, net: &str, layer: usize, width: f64, locked: bool, unlock: bool, p: P) -> bool {
    let hw = width / 2.0;
    if sc.pads.iter().any(|fp| !fp.is_npth && fp.net == net && fp.layers.contains(&layer) && fp.shape.to_point(p) <= hw + JOIN_MM) {
        return true;
    }
    if sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= layer && layer <= v.hi && dist((v.x, v.y), p) <= v.size / 2.0 + JOIN_MM) {
        return true;
    }
    if sc.arcs.iter().any(|a| a.net == net && a.layer == layer && point_seg_dist(p, a.a, a.b) <= a.width / 2.0 + hw + JOIN_MM) {
        return true;
    }
    let mut matching = 0usize;
    for (oid, o) in sc.tracks.iter().enumerate() {
        if !o.alive || o.net != net || o.layer != layer {
            continue;
        }
        let at_a = dist(o.a, p) <= JOIN_MM;
        let at_b = dist(o.b, p) <= JOIN_MM;
        if at_a || at_b {
            if !sc.is_track_movable(oid, unlock) || (o.width - width).abs() > 1e-6 || o.locked != locked || has_interior_tap(sc, oid) {
                return true;
            }
            matching += 1;
        } else {
            let u = proj_param(p, o.a, o.b);
            if u > 0.0 && u < 1.0 && point_seg_dist(p, o.a, o.b) <= (o.width + width) / 2.0 + 1e-4 {
                return true;
            }
        }
    }
    matching != 2
}

/// Collect all maximal movable degree-2 chains on `allowed_layers` and `allowed_nets` that contain
/// at least one off-45° segment (`len >= min_length_mm`).
fn extract_off45_chains(
    sc: &Scene,
    allowed_layers: &BTreeSet<usize>,
    allowed_nets: Option<&BTreeSet<String>>,
    min_length_mm: f64,
    angle_tol_deg: f64,
    unlock: bool,
) -> Vec<PlainChain> {
    let mut eligible: Vec<bool> = vec![false; sc.tracks.len()];
    for (tid, t) in sc.tracks.iter().enumerate() {
        if !t.alive || t.net.is_empty() || !allowed_layers.contains(&t.layer) || !sc.is_track_movable(tid, unlock) {
            continue;
        }
        if let Some(ns) = allowed_nets
            && !ns.contains(&t.net)
        {
            continue;
        }
        if !has_interior_tap(sc, tid) {
            eligible[tid] = true;
        }
    }

    let mut visited = vec![false; sc.tracks.len()];
    let mut chains = vec![];

    for seed in 0..sc.tracks.len() {
        if !eligible[seed] || visited[seed] {
            continue;
        }
        let st = &sc.tracks[seed];
        let net = st.net.clone();
        let layer = st.layer;
        let width = st.width;
        let locked = st.locked;

        visited[seed] = true;
        let mut tids = vec![seed];
        let mut pts = vec![st.a, st.b];

        // Extend forward from the tail while at plain degree-2 vertices.
        loop {
            let tail = *pts.last().unwrap();
            if is_stop_vertex(sc, &net, layer, width, locked, unlock, tail) {
                break;
            }
            let next = sc.tracks.iter().enumerate().find(|&(oid, o)| {
                eligible[oid]
                    && !visited[oid]
                    && o.net == net
                    && o.layer == layer
                    && (o.width - width).abs() <= 1e-6
                    && o.locked == locked
                    && (dist(o.a, tail) <= JOIN_MM || dist(o.b, tail) <= JOIN_MM)
            });
            let Some((nid, nt)) = next else {
                break;
            };
            visited[nid] = true;
            tids.push(nid);
            let far = if dist(nt.a, tail) <= JOIN_MM { nt.b } else { nt.a };
            pts.push(far);
        }

        // Extend backward from the head while at plain degree-2 vertices.
        loop {
            let head = pts[0];
            if is_stop_vertex(sc, &net, layer, width, locked, unlock, head) {
                break;
            }
            let prev = sc.tracks.iter().enumerate().find(|&(oid, o)| {
                eligible[oid]
                    && !visited[oid]
                    && o.net == net
                    && o.layer == layer
                    && (o.width - width).abs() <= 1e-6
                    && o.locked == locked
                    && (dist(o.a, head) <= JOIN_MM || dist(o.b, head) <= JOIN_MM)
            });
            let Some((pid, pt_seg)) = prev else {
                break;
            };
            visited[pid] = true;
            tids.insert(0, pid);
            let far = if dist(pt_seg.a, head) <= JOIN_MM { pt_seg.b } else { pt_seg.a };
            pts.insert(0, far);
        }

        let off45_mm: f64 = tids
            .iter()
            .map(|&id| {
                let seg = &sc.tracks[id];
                if is_off_45(seg.a, seg.b, min_length_mm, angle_tol_deg) {
                    dist(seg.a, seg.b)
                } else {
                    0.0
                }
            })
            .sum();
        let has_off45 = off45_mm > 0.0;
        // Include chains with off-45° segments plus collapsible grid staircases (>= 4 segments,
        // preserving length-matching serpentines) so staircases collapse and free corridors.
        if !has_off45 && !is_collapsible_staircase(&pts) {
            continue;
        }

        chains.push(PlainChain { net, layer, width, locked, tids, pts, off45_mm, has_off45 });
    }

    // Longest off-45° chains first, then longest monotonic staircases.
    chains.sort_by(|a, b| {
        b.off45_mm
            .total_cmp(&a.off45_mm)
            .then_with(|| b.tids.len().cmp(&a.tids.len()))
            .then_with(|| a.net.cmp(&b.net))
            .then_with(|| a.layer.cmp(&b.layer))
            .then_with(|| a.pts[0].0.total_cmp(&b.pts[0].0))
            .then_with(|| a.pts[0].1.total_cmp(&b.pts[0].1))
    });
    chains
}

/// Generate exact 0° / 45° / 90° 2-segment and symmetric 3-segment dogleg polylines from `a` to `b`.
fn analytic_doglegs(a: P, b: P) -> Vec<Vec<P>> {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let ax = dx.abs();
    let ay = dy.abs();
    if ax.hypot(ay) <= 1e-6 {
        return vec![];
    }
    if ax <= 1e-5 || ay <= 1e-5 || (ax - ay).abs() <= 1e-5 {
        return vec![vec![a, b]];
    }
    let sx = dx.signum();
    let sy = dy.signum();
    let d = ax.min(ay);
    let diag = (sx * d, sy * d);
    let straight = (dx - diag.0, dy - diag.1);

    let mut out: Vec<Vec<P>> = vec![
        // 1. Diagonal first, then straight.
        vec![a, round6((a.0 + diag.0, a.1 + diag.1)), b],
        // 2. Straight first, then diagonal.
        vec![a, round6((a.0 + straight.0, a.1 + straight.1)), b],
    ];
    // 3. Split straight around diagonal across fine fractions to slip past isolated obstacles.
    for &t in &[0.5, 0.25, 0.75, 0.125, 0.375, 0.625, 0.875] {
        let p1 = round6((a.0 + straight.0 * t, a.1 + straight.1 * t));
        let p2 = round6((p1.0 + diag.0, p1.1 + diag.1));
        out.push(vec![a, p1, p2, b]);
    }
    // 4. Split diagonal around straight across fine fractions.
    for &t in &[0.5, 0.25, 0.75, 0.125, 0.375, 0.625, 0.875] {
        let p1 = round6((a.0 + diag.0 * t, a.1 + diag.1 * t));
        let p2 = round6((p1.0 + straight.0, p1.1 + straight.1));
        out.push(vec![a, p1, p2, b]);
    }
    out.into_iter().map(|p| simplify_poly(&p)).filter(|p| p.len() >= 2).collect()
}

fn poly_length(pts: &[P]) -> f64 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn point_to_polyline_dist(p: P, poly: &[P]) -> f64 {
    poly.windows(2).map(|w| point_seg_dist(p, w[0], w[1])).fold(f64::INFINITY, f64::min)
}

/// Check exact clearance, outline containment, same-net non-overlap and all-octilinear constraint.
#[allow(clippy::too_many_arguments)]
fn candidate_clean(
    sc: &Scene,
    net: &str,
    layer: usize,
    width: f64,
    pts: &[P],
    ignore_tids: &[usize],
    clr: f64,
    self_clr: f64,
    edge: f64,
    min_length_mm: f64,
    angle_tol_deg: f64,
) -> bool {
    if pts.len() < 2 {
        return false;
    }
    let hw = width / 2.0;
    let a0 = pts[0];
    let b0 = *pts.last().unwrap();
    let ign: BTreeSet<usize> = ignore_tids.iter().copied().collect();

    let segs: Vec<(P, P)> = pts.windows(2).filter(|w| dist(w[0], w[1]) > 1e-6).map(|w| (w[0], w[1])).collect();
    if segs.is_empty() {
        return false;
    }

    // Reject 180-degree reversals between consecutive segments and self-overlaps between non-adjacent segments.
    for k in 0..segs.len() {
        let (p0, p1) = segs[k];
        if k + 1 < segs.len() {
            let (q0, q1) = segs[k + 1];
            let d1 = (p1.0 - p0.0, p1.1 - p0.1);
            let d2 = (q1.0 - q0.0, q1.1 - q0.1);
            let l1 = d1.0.hypot(d1.1);
            let l2 = d2.0.hypot(d2.1);
            if l1 > 1e-9 && l2 > 1e-9 && (d1.0 * d2.0 + d1.1 * d2.1) < -0.95 * l1 * l2 {
                return false;
            }
        }
        for &(q0, q1) in segs.iter().skip(k + 2) {
            if seg_seg(p0, p1, q0, q1) < hw * 2.0 + self_clr {
                return false;
            }
        }
    }

    let hclr_eff = if sc.hole_clearance_mm > 0.0 { sc.hole_clearance_mm + 0.002 } else { 0.0 };

    for &(p0, p1) in &segs {
        if is_off_45(p0, p1, min_length_mm, angle_tol_deg) {
            return false;
        }
        if let Some(ring) = &sc.outline_ring {
            let mid = ((p0.0 + p1.0) / 2.0, (p0.1 + p1.1) / 2.0);
            if !point_in_poly(p0, ring) || !point_in_poly(p1, ring) || !point_in_poly(mid, ring) {
                return false;
            }
        } else {
            for pt in [p0, p1] {
                if pt.0 < sc.bbox.0 - JOIN_MM || pt.0 > sc.bbox.2 + JOIN_MM || pt.1 < sc.bbox.1 - JOIN_MM || pt.1 > sc.bbox.3 + JOIN_MM {
                    return false;
                }
            }
        }
        if !sc.track_hits(p0, p1, hw, layer, &[net], clr, edge, ignore_tids).is_empty() {
            return false;
        }
        // Keep a 2 µm rounding buffer above `min_hole_clearance` against pad drills and other-net via drills.
        if hclr_eff > clr {
            for (hp, hrad, hnet) in &sc.pad_holes {
                if !hnet.is_empty() && hnet == net {
                    continue;
                }
                if point_seg_dist(*hp, p0, p1) - hw - hrad < hclr_eff - 1e-9 {
                    return false;
                }
            }
            for v in &sc.vias {
                if !v.alive || v.net == net || !(v.lo <= layer && layer <= v.hi) {
                    continue;
                }
                if point_seg_dist((v.x, v.y), p0, p1) - hw - v.drill / 2.0 < hclr_eff - 1e-9 {
                    return false;
                }
            }
        }
        // Prevent self-shorting, 180-degree foldbacks over adjacent tracks, or overlapping unrelated same-net segments.
        for (oid, o) in sc.tracks.iter().enumerate() {
            if !o.alive || o.net != net || o.layer != layer || ign.contains(&oid) {
                continue;
            }
            let adj_a = dist(o.a, a0) <= JOIN_MM || dist(o.b, a0) <= JOIN_MM || point_seg_dist(a0, o.a, o.b) <= (o.width + width) / 2.0 + JOIN_MM;
            let adj_b = dist(o.a, b0) <= JOIN_MM || dist(o.b, b0) <= JOIN_MM || point_seg_dist(b0, o.a, o.b) <= (o.width + width) / 2.0 + JOIN_MM;
            let near_a = dist(p0, a0) <= 1e-5 || dist(p1, a0) <= 1e-5;
            let near_b = dist(p0, b0) <= 1e-5 || dist(p1, b0) <= 1e-5;
            if (adj_a && near_a) || (adj_b && near_b) {
                let shared = if adj_a && near_a { a0 } else { b0 };
                let w_far = if dist(p0, shared) <= 1e-5 { p1 } else { p0 };
                let o_far = if dist(o.a, shared) <= dist(o.b, shared) { o.b } else { o.a };
                let dw = (w_far.0 - shared.0, w_far.1 - shared.1);
                let do_ = (o_far.0 - shared.0, o_far.1 - shared.1);
                let lw = dw.0.hypot(dw.1);
                let lo = do_.0.hypot(do_.1);
                if lw > 1e-6 && lo > 1e-6 && (dw.0 * do_.0 + dw.1 * do_.1) > 0.75 * lw * lo {
                    return false;
                }
                continue;
            }
            if seg_seg(p0, p1, o.a, o.b) < hw + o.width / 2.0 + self_clr {
                return false;
            }
        }
    }
    true
}

#[derive(Copy, Clone)]
struct AStarNode {
    f: f32,
    g: f32,
    idx: u32,
    dir: u8,
}

impl PartialEq for AStarNode {
    fn eq(&self, other: &Self) -> bool {
        self.f.to_bits() == other.f.to_bits() && self.idx == other.idx
    }
}
impl Eq for AStarNode {}
impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.total_cmp(&self.f).then_with(|| self.idx.cmp(&other.idx))
    }
}
impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Local single-layer octilinear A* detour from `a` to `b` on `layer` around obstacles, anchored
/// on `a` so every move is strictly 0°, 45° or 90°. Tries a conservative grid inflation
/// (`pitch * 0.50`) first so segment midpoints stay guaranteed clear of curved obstacles, falling
/// back to tighter inflation (`pitch * 0.20`) for narrow pinches.
#[allow(clippy::too_many_arguments)]
fn octilinear_astar(
    sc: &Scene,
    net: &str,
    layer: usize,
    width: f64,
    a: P,
    b: P,
    orig_poly: &[P],
    ignore_tids: &[usize],
    clr: f64,
    self_clr: f64,
    edge: f64,
    min_length_mm: f64,
    angle_tol_deg: f64,
) -> Option<Vec<P>> {
    for &snap_frac in &[0.50_f64, 0.20_f64] {
        if let Some(poly) = octilinear_astar_once(
            sc,
            net,
            layer,
            width,
            a,
            b,
            orig_poly,
            ignore_tids,
            clr,
            self_clr,
            edge,
            min_length_mm,
            angle_tol_deg,
            snap_frac,
        ) {
            return Some(poly);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn octilinear_astar_once(
    sc: &Scene,
    net: &str,
    layer: usize,
    width: f64,
    a: P,
    b: P,
    orig_poly: &[P],
    ignore_tids: &[usize],
    clr: f64,
    self_clr: f64,
    edge: f64,
    min_length_mm: f64,
    angle_tol_deg: f64,
    snap_frac: f64,
) -> Option<Vec<P>> {
    let orig_len = poly_length(orig_poly).max(dist(a, b));
    let pad = (orig_len * 0.25).clamp(2.5, 8.0);
    let mut min_x = a.0.min(b.0);
    let mut min_y = a.1.min(b.1);
    let mut max_x = a.0.max(b.0);
    let mut max_y = a.1.max(b.1);
    for &p in orig_poly {
        min_x = min_x.min(p.0);
        min_y = min_y.min(p.1);
        max_x = max_x.max(p.0);
        max_y = max_y.max(p.1);
    }
    let bx0 = (min_x - pad).max(sc.bbox.0 - 0.2);
    let by0 = (min_y - pad).max(sc.bbox.1 - 0.2);
    let bx1 = (max_x + pad).min(sc.bbox.2 + 0.2);
    let by1 = (max_y + pad).min(sc.bbox.3 + 0.2);

    let mut pitch = ASTAR_BASE_PITCH;
    let mut ix_a = ((a.0 - bx0) / pitch).ceil().max(1.0) as usize;
    let mut iy_a = ((a.1 - by0) / pitch).ceil().max(1.0) as usize;
    let mut x0 = a.0 - ix_a as f64 * pitch;
    let mut y0 = a.1 - iy_a as f64 * pitch;
    let mut nx = ((bx1 - x0) / pitch).ceil().max(2.0) as usize + 1;
    let mut ny = ((by1 - y0) / pitch).ceil().max(2.0) as usize + 1;
    while nx * ny > ASTAR_MAX_CELLS {
        pitch *= 1.25;
        ix_a = ((a.0 - bx0) / pitch).ceil().max(1.0) as usize;
        iy_a = ((a.1 - by0) / pitch).ceil().max(1.0) as usize;
        x0 = a.0 - ix_a as f64 * pitch;
        y0 = a.1 - iy_a as f64 * pitch;
        nx = ((bx1 - x0) / pitch).ceil().max(2.0) as usize + 1;
        ny = ((by1 - y0) / pitch).ceil().max(2.0) as usize + 1;
    }

    let gi = ((b.0 - x0) / pitch).round().clamp(0.0, (nx - 1) as f64) as usize;
    let gj = ((b.1 - y0) / pitch).round().clamp(0.0, (ny - 1) as f64) as usize;
    if ix_a >= nx || iy_a >= ny {
        return None;
    }

    let ncell = nx * ny;
    let mut blocked = vec![false; ncell];
    let hw = width / 2.0;
    let snap_eps = pitch * snap_frac;
    let trk_r = hw + clr + snap_eps;
    let ign: BTreeSet<usize> = ignore_tids.iter().copied().collect();

    let span = |lo: f64, hi: f64, origin: f64, lim: usize| -> (usize, usize) {
        let s = ((lo - origin) / pitch).floor().max(0.0) as usize;
        let e = ((hi - origin) / pitch).ceil().max(0.0) as usize;
        (s.min(lim - 1), e.min(lim - 1))
    };

    // Paint pads of other nets (and NPTH pads) on `layer`.
    for pad in &sc.pads {
        if !pad.is_npth && pad.net == net {
            continue;
        }
        if !pad.is_npth && !pad.layers.contains(&layer) {
            continue;
        }
        let bb = pad.bbox;
        if bb.2 + trk_r < x0 || bb.0 - trk_r > bx1 || bb.3 + trk_r < y0 || bb.1 - trk_r > by1 {
            continue;
        }
        let (sx0, sx1) = span(bb.0 - trk_r, bb.2 + trk_r, x0, nx);
        let (sy0, sy1) = span(bb.1 - trk_r, bb.3 + trk_r, y0, ny);
        for j in sy0..=sy1 {
            let py = y0 + j as f64 * pitch;
            let row = j * nx;
            for i in sx0..=sx1 {
                let px = x0 + i as f64 * pitch;
                if pad.shape.to_point((px, py)) < trk_r {
                    blocked[row + i] = true;
                }
            }
        }
    }
    // Paint pad drill holes (especially NPTH mounting holes) at `clr.max(sc.hole_clearance_mm + 0.002)`.
    let hclr_eff = if sc.hole_clearance_mm > 0.0 { sc.hole_clearance_mm + 0.002 } else { 0.0 };
    if hclr_eff > clr {
        for (hp, hrad, hnet) in &sc.pad_holes {
            if !hnet.is_empty() && hnet == net {
                continue;
            }
            let r = hrad + hw + hclr_eff + snap_eps;
            if hp.0 + r < x0 || hp.0 - r > bx1 || hp.1 + r < y0 || hp.1 - r > by1 {
                continue;
            }
            let r2 = r * r;
            let (sx0, sx1) = span(hp.0 - r, hp.0 + r, x0, nx);
            let (sy0, sy1) = span(hp.1 - r, hp.1 + r, y0, ny);
            for j in sy0..=sy1 {
                let dy = y0 + j as f64 * pitch - hp.1;
                let row = j * nx;
                for i in sx0..=sx1 {
                    let dx = x0 + i as f64 * pitch - hp.0;
                    if dx * dx + dy * dy < r2 {
                        blocked[row + i] = true;
                    }
                }
            }
        }
    }
    // Paint vias of other nets covering `layer` (copper clearance and hole clearance).
    for v in &sc.vias {
        if !v.alive || v.net == net || !(v.lo <= layer && layer <= v.hi) {
            continue;
        }
        let r = (v.size / 2.0 + trk_r).max(v.drill / 2.0 + hw + hclr_eff + snap_eps);
        if v.x + r < x0 || v.x - r > bx1 || v.y + r < y0 || v.y - r > by1 {
            continue;
        }
        let r2 = r * r;
        let (sx0, sx1) = span(v.x - r, v.x + r, x0, nx);
        let (sy0, sy1) = span(v.y - r, v.y + r, y0, ny);
        for j in sy0..=sy1 {
            let dy = y0 + j as f64 * pitch - v.y;
            let row = j * nx;
            for i in sx0..=sx1 {
                let dx = x0 + i as f64 * pitch - v.x;
                if dx * dx + dy * dy < r2 {
                    blocked[row + i] = true;
                }
            }
        }
    }
    // Paint arcs of other nets on `layer`.
    for arc in &sc.arcs {
        if arc.net == net || arc.layer != layer {
            continue;
        }
        let r = arc.width / 2.0 + trk_r;
        let bb = seg_bb(arc.a, arc.b, r);
        if bb.2 < x0 || bb.0 > bx1 || bb.3 < y0 || bb.1 > by1 {
            continue;
        }
        let (sx0, sx1) = span(bb.0, bb.2, x0, nx);
        let (sy0, sy1) = span(bb.1, bb.3, y0, ny);
        for j in sy0..=sy1 {
            let py = y0 + j as f64 * pitch;
            let row = j * nx;
            for i in sx0..=sx1 {
                let px = x0 + i as f64 * pitch;
                if point_seg_dist((px, py), arc.a, arc.b) < r {
                    blocked[row + i] = true;
                }
            }
        }
    }
    // Paint tracks on `layer` (other nets at `clr`, unrelated same-net segments at `self_clr`).
    for (oid, o) in sc.tracks.iter().enumerate() {
        if !o.alive || o.layer != layer || ign.contains(&oid) {
            continue;
        }
        let is_own = o.net == net;
        let r = if is_own { o.width / 2.0 + hw + self_clr } else { o.width / 2.0 + trk_r };
        let bb = seg_bb(o.a, o.b, r);
        if bb.2 < x0 || bb.0 > bx1 || bb.3 < y0 || bb.1 > by1 {
            continue;
        }
        let (sx0, sx1) = span(bb.0, bb.2, x0, nx);
        let (sy0, sy1) = span(bb.1, bb.3, y0, ny);
        for j in sy0..=sy1 {
            let py = y0 + j as f64 * pitch;
            let row = j * nx;
            for i in sx0..=sx1 {
                let px = x0 + i as f64 * pitch;
                if is_own && (dist((px, py), a) <= r + 0.15 || dist((px, py), b) <= r + 0.15) {
                    continue;
                }
                if point_seg_dist((px, py), o.a, o.b) < r {
                    blocked[row + i] = true;
                }
            }
        }
    }
    // Paint track keep-out rule areas on `layer`.
    for (ls, poly, kbb) in &sc.track_keepouts {
        if !ls.contains(&layer) {
            continue;
        }
        let r = hw + snap_eps;
        if kbb.2 + r < x0 || kbb.0 - r > bx1 || kbb.3 + r < y0 || kbb.1 - r > by1 {
            continue;
        }
        let (sx0, sx1) = span(kbb.0 - r, kbb.2 + r, x0, nx);
        let (sy0, sy1) = span(kbb.1 - r, kbb.3 + r, y0, ny);
        for j in sy0..=sy1 {
            let py = y0 + j as f64 * pitch;
            let row = j * nx;
            for i in sx0..=sx1 {
                let px = x0 + i as f64 * pitch;
                if poly_dist((px, py), poly) < r {
                    blocked[row + i] = true;
                }
            }
        }
    }
    // Paint board edge clearance.
    let edge_r = edge + hw + snap_eps;
    for &(e0, e1) in &sc.edge {
        let bb = seg_bb(e0, e1, edge_r);
        if bb.2 < x0 || bb.0 > bx1 || bb.3 < y0 || bb.1 > by1 {
            continue;
        }
        let (sx0, sx1) = span(bb.0, bb.2, x0, nx);
        let (sy0, sy1) = span(bb.1, bb.3, y0, ny);
        for j in sy0..=sy1 {
            let py = y0 + j as f64 * pitch;
            let row = j * nx;
            for i in sx0..=sx1 {
                let px = x0 + i as f64 * pitch;
                if point_seg_dist((px, py), e0, e1) < edge_r {
                    blocked[row + i] = true;
                }
            }
        }
    }

    let start_idx = iy_a * nx + ix_a;
    let goal_idx = gj * nx + gi;
    blocked[start_idx] = false;
    blocked[goal_idx] = false;

    const DIRS: [(isize, isize, f32); 8] = [
        (1, 0, 1.0),
        (-1, 0, 1.0),
        (0, 1, 1.0),
        (0, -1, 1.0),
        (1, 1, std::f32::consts::SQRT_2),
        (1, -1, std::f32::consts::SQRT_2),
        (-1, 1, std::f32::consts::SQRT_2),
        (-1, -1, std::f32::consts::SQRT_2),
    ];

    let pitch_f = pitch as f32;
    let heur = |i: usize, j: usize| -> f32 {
        let dx = i.abs_diff(gi) as f32;
        let dy = j.abs_diff(gj) as f32;
        (dx.max(dy) + 0.414_213_56 * dx.min(dy)) * pitch_f
    };

    let mut gscore = vec![f32::INFINITY; ncell];
    let mut prev = vec![u32::MAX; ncell];
    let mut heap = BinaryHeap::new();
    gscore[start_idx] = 0.0;
    heap.push(AStarNode { f: 1.25 * heur(ix_a, iy_a), g: 0.0, idx: start_idx as u32, dir: 255 });

    let mut reached = false;
    let mut exp = 0usize;
    while let Some(AStarNode { g, idx, dir, .. }) = heap.pop() {
        let u = idx as usize;
        if g > gscore[u] + 1e-6 {
            continue;
        }
        if u == goal_idx {
            reached = true;
            break;
        }
        exp += 1;
        if exp > ASTAR_MAX_EXP {
            break;
        }
        let i = u % nx;
        let j = u / nx;
        for (d_idx, &(di, dj, mul)) in DIRS.iter().enumerate() {
            let ni = i as isize + di;
            let nj = j as isize + dj;
            if ni < 0 || nj < 0 || ni as usize >= nx || nj as usize >= ny {
                continue;
            }
            let (ni, nj) = (ni as usize, nj as usize);
            let v = nj * nx + ni;
            if blocked[v] {
                continue;
            }
            if di != 0 && dj != 0 && blocked[j * nx + ni] && blocked[nj * nx + i] {
                continue;
            }
            let px = x0 + ni as f64 * pitch;
            let py = y0 + nj as f64 * pitch;
            let turn = if dir != 255 && dir != d_idx as u8 { BEND_PENALTY } else { 0.0 };
            let bias = CORRIDOR_BIAS * point_to_polyline_dist((px, py), orig_poly) as f32 * pitch_f;
            let ng = g + pitch_f * mul + turn + bias;
            if ng < gscore[v] {
                gscore[v] = ng;
                prev[v] = u as u32;
                heap.push(AStarNode { f: ng + 1.25 * heur(ni, nj), g: ng, idx: v as u32, dir: d_idx as u8 });
            }
        }
    }

    if !reached {
        return None;
    }

    let mut raw: Vec<(usize, usize)> = vec![];
    let mut cur = goal_idx;
    loop {
        raw.push((cur % nx, cur / nx));
        let p = prev[cur];
        if p == u32::MAX {
            break;
        }
        cur = p as usize;
    }
    raw.reverse();

    // Pure collinear compression keeps every grid segment strictly 0°, 45° or 90°.
    let mut keep = vec![raw[0]];
    for k in 1..raw.len() {
        if k + 1 < raw.len() {
            let d1 = (raw[k].0 as isize - raw[k - 1].0 as isize, raw[k].1 as isize - raw[k - 1].1 as isize);
            let d2 = (raw[k + 1].0 as isize - raw[k].0 as isize, raw[k + 1].1 as isize - raw[k].1 as isize);
            if d1 == d2 {
                continue;
            }
        }
        keep.push(raw[k]);
    }

    let mut coords: Vec<P> = keep.into_iter().map(|(i, j)| round6((x0 + i as f64 * pitch, y0 + j as f64 * pitch))).collect();
    if coords.is_empty() {
        return None;
    }
    coords[0] = round6(a);
    let b_exact = round6(b);
    let last_pt = *coords.last().unwrap();

    // Close the final sub-pitch gap `(last_pt -> b_exact)` with an exact 2-segment 45° micro-dogleg
    // so even the arrival into an off-grid pad or via stays octilinear.
    let mut variants: Vec<Vec<P>> = vec![];
    if dist(last_pt, b_exact) <= 1e-6 {
        variants.push(simplify_poly(&coords));
    } else {
        for tail in analytic_doglegs(last_pt, b_exact).into_iter().take(2) {
            let mut c = coords.clone();
            c.extend(tail.into_iter().skip(1));
            variants.push(simplify_poly(&c));
        }
        if dist(last_pt, b_exact) < min_length_mm {
            let mut c = coords;
            c.push(b_exact);
            variants.push(simplify_poly(&c));
        }
    }

    let max_len = orig_len * 2.5 + 3.0;
    let mut best: Option<(f64, Vec<P>)> = None;
    for cand in variants {
        let clen = poly_length(&cand);
        if clen > max_len {
            continue;
        }
        if candidate_clean(sc, net, layer, width, &cand, ignore_tids, clr, self_clr, edge, min_length_mm, angle_tol_deg)
            && best.as_ref().is_none_or(|x| clen < x.0)
        {
            best = Some((clen, cand));
        }
    }
    best.map(|x| x.1)
}

/// Replace `tids` in `sc` with `poly` and verify `sc.islands(net)` does not increase; rollback otherwise.
fn try_commit_poly(sc: &mut Scene, net: &str, layer: usize, width: f64, locked: bool, tids: &[usize], poly: &[P], before_isl: usize) -> bool {
    let snap = sc.snapshot();
    for &id in tids {
        sc.tracks[id].alive = false;
    }
    let mut added = 0usize;
    for w in poly.windows(2) {
        if dist(w[0], w[1]) <= 1e-6 {
            continue;
        }
        sc.tracks.push(MTrack {
            net: net.to_string(),
            layer,
            a: w[0],
            b: w[1],
            width,
            locked,
            critical: false,
            uuid: None,
            orig_idx: None,
            cum_shift: 0.0,
            alive: true,
        });
        added += 1;
    }
    if added > 0 && sc.islands(net).len() <= before_isl {
        true
    } else {
        sc.restore(snap);
        false
    }
}

/// True if point `p` touches existing copper of `net` on `layer` outside `ignore_tids`, matching
/// `edit::apply`'s `on_net_copper` join check so every emitted `AddTrack` is cleanly joined.
fn endpoint_on_copper(sc: &Scene, net: &str, layer: usize, p: P, ignore_tids: &[usize]) -> bool {
    if sc.pads.iter().any(|fp| !fp.is_npth && fp.net == net && fp.layers.contains(&layer) && in_pad(&sc.b.footprints[fp.fp].pads[fp.pad], p)) {
        return true;
    }
    if sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= layer && layer <= v.hi && dist((v.x, v.y), p) <= v.size / 2.0 + JOIN_MM) {
        return true;
    }
    if sc.arcs.iter().any(|a| a.net == net && a.layer == layer && point_seg_dist(p, a.a, a.b) <= a.width / 2.0 + JOIN_MM) {
        return true;
    }
    let lname = &sc.st.layers[layer];
    if sc.b.zones.iter().any(|z| {
        !z.forbids_tracks
            && z.net == net
            && (z.filled.iter().any(|(l, poly)| l == lname && point_in_poly(p, poly))
                || (z.filled.is_empty()
                    && z.layers.iter().any(|l| l == lname || l == "*.Cu")
                    && point_in_poly(p, &z.outline)
                    && !z.holes.iter().any(|h| point_in_poly(p, h))))
    }) {
        return true;
    }
    let ign: BTreeSet<usize> = ignore_tids.iter().copied().collect();
    sc.tracks
        .iter()
        .enumerate()
        .any(|(oid, o)| o.alive && o.net == net && o.layer == layer && !ign.contains(&oid) && point_seg_dist(p, o.a, o.b) <= o.width / 2.0 + JOIN_MM)
}

/// True if the copper component of `net` containing `seed_tid` reaches at least one fixed anchor
/// (pad, via, arc or zone), so `edit::apply` will not reject a floating track-only loop.
fn chain_reaches_fixed_anchor(sc: &Scene, net: &str, seed_tid: usize) -> bool {
    let mut visited: BTreeSet<usize> = BTreeSet::new();
    let mut stack = vec![seed_tid];
    visited.insert(seed_tid);
    while let Some(tid) = stack.pop() {
        let t = &sc.tracks[tid];
        let hw = t.width / 2.0;
        if sc.pads.iter().any(|fp| !fp.is_npth && fp.net == net && fp.layers.contains(&t.layer) && fp.shape.to_seg(t.a, t.b) <= hw + JOIN_MM)
            || sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= t.layer && t.layer <= v.hi && point_seg_dist((v.x, v.y), t.a, t.b) <= v.size / 2.0 + hw + JOIN_MM)
            || sc.arcs.iter().any(|a| a.net == net && a.layer == t.layer && seg_seg(t.a, t.b, a.a, a.b) <= a.width / 2.0 + hw + JOIN_MM)
        {
            return true;
        }
        let lname = &sc.st.layers[t.layer];
        if sc.b.zones.iter().any(|z| {
            !z.forbids_tracks
                && z.net == net
                && (z.filled.iter().any(|(l, poly)| l == lname && (point_in_poly(t.a, poly) || point_in_poly(t.b, poly)))
                    || (z.filled.is_empty()
                        && z.layers.iter().any(|l| l == lname || l == "*.Cu")
                        && ((point_in_poly(t.a, &z.outline) && !z.holes.iter().any(|h| point_in_poly(t.a, h)))
                            || (point_in_poly(t.b, &z.outline) && !z.holes.iter().any(|h| point_in_poly(t.b, h))))))
        }) {
            return true;
        }
        for (oid, o) in sc.tracks.iter().enumerate() {
            if !o.alive || o.net != net || o.layer != t.layer || visited.contains(&oid) {
                continue;
            }
            if seg_seg(t.a, t.b, o.a, o.b) <= (t.width + o.width) / 2.0 + JOIN_MM {
                visited.insert(oid);
                stack.push(oid);
            }
        }
    }
    false
}

/// Attempt to straighten one chain (`a = pts[0]` to `b = pts[last]`) via doglegs, then optional A*,
/// then per-segment dogleg/A* fallback. Returns `Some(method)` if anything changed.
#[allow(clippy::too_many_arguments)]
fn tidy_chain(
    sc: &mut Scene,
    chain: &PlainChain,
    clr: f64,
    self_clr: f64,
    edge: f64,
    min_length_mm: f64,
    angle_tol_deg: f64,
    reroute: bool,
) -> Option<&'static str> {
    // Re-check all chain tracks are still alive (an earlier chain on the same net cannot overlap,
    // because chains are vertex-disjoint, but guard defensively).
    if !chain.tids.iter().all(|&id| sc.tracks[id].alive) {
        return None;
    }
    let before_isl = sc.islands(&chain.net).len();
    let a = chain.pts[0];
    let b = *chain.pts.last().unwrap();
    if !endpoint_on_copper(sc, &chain.net, chain.layer, a, &chain.tids)
        || !endpoint_on_copper(sc, &chain.net, chain.layer, b, &chain.tids)
        || !chain_reaches_fixed_anchor(sc, &chain.net, chain.tids[0])
    {
        return None;
    }

    // 1. Whole-chain analytic 45° doglegs (2-segment and symmetric 3-segment).
    let orig_len = poly_length(&chain.pts);
    let mut best_dogleg: Option<(f64, Vec<P>)> = None;
    for cand in analytic_doglegs(a, b) {
        if !chain.has_off45 && (cand.len().saturating_sub(1) >= chain.tids.len() || poly_length(&cand) > orig_len + 0.5) {
            continue;
        }
        if !candidate_clean(sc, &chain.net, chain.layer, chain.width, &cand, &chain.tids, clr, self_clr, edge, min_length_mm, angle_tol_deg) {
            continue;
        }
        let avg_dev = if cand.len() > 2 {
            cand[1..cand.len() - 1]
                .iter()
                .map(|&p| point_to_polyline_dist(p, &chain.pts))
                .sum::<f64>()
                / (cand.len() - 2) as f64
        } else {
            0.0
        };
        let score = poly_length(&cand) + (cand.len().saturating_sub(2) as f64) * 0.15 + 0.05 * avg_dev;
        if best_dogleg.as_ref().is_none_or(|x| score < x.0) {
            best_dogleg = Some((score, cand));
        }
    }
    if let Some((_, poly)) = best_dogleg
        && try_commit_poly(sc, &chain.net, chain.layer, chain.width, chain.locked, &chain.tids, &poly, before_isl)
    {
        return Some(if chain.has_off45 { "dogleg" } else { "simplify" });
    }

    // Already-octilinear staircases only use fast analytic dogleg collapse, never A*.
    if !chain.has_off45 {
        return None;
    }

    // 2. Local single-layer octilinear A* detour for the whole chain.
    if reroute
        && let Some(poly) = octilinear_astar(
            sc,
            &chain.net,
            chain.layer,
            chain.width,
            a,
            b,
            &chain.pts,
            &chain.tids,
            clr,
            self_clr,
            edge,
            min_length_mm,
            angle_tol_deg,
        )
        && try_commit_poly(sc, &chain.net, chain.layer, chain.width, chain.locked, &chain.tids, &poly, before_isl)
    {
        return Some("astar");
    }

    // 3. Per-segment fallback when a multi-segment chain could not be replaced as a whole.
    if chain.tids.len() > 1 {
        let mut any_seg = false;
        let mut used_astar = false;
        for &tid in &chain.tids {
            let t = sc.tracks[tid].clone();
            if !t.alive || !is_off_45(t.a, t.b, min_length_mm, angle_tol_deg) {
                continue;
            }
            let seg_poly = [t.a, t.b];
            let mut best_seg: Option<(f64, Vec<P>)> = None;
            for cand in analytic_doglegs(t.a, t.b) {
                if candidate_clean(sc, &chain.net, chain.layer, chain.width, &cand, &[tid], clr, self_clr, edge, min_length_mm, angle_tol_deg) {
                    let score = poly_length(&cand) + (cand.len().saturating_sub(2) as f64) * 0.15;
                    if best_seg.as_ref().is_none_or(|x| score < x.0) {
                        best_seg = Some((score, cand));
                    }
                }
            }
            if let Some((_, poly)) = best_seg {
                if try_commit_poly(sc, &chain.net, chain.layer, chain.width, chain.locked, &[tid], &poly, before_isl) {
                    any_seg = true;
                }
            } else if reroute
                && let Some(poly) = octilinear_astar(
                    sc,
                    &chain.net,
                    chain.layer,
                    chain.width,
                    t.a,
                    t.b,
                    &seg_poly,
                    &[tid],
                    clr,
                    self_clr,
                    edge,
                    min_length_mm,
                    angle_tol_deg,
                )
                && try_commit_poly(sc, &chain.net, chain.layer, chain.width, chain.locked, &[tid], &poly, before_isl)
            {
                any_seg = true;
                used_astar = true;
            }
        }
        if any_seg {
            return Some(if used_astar { "astar" } else { "dogleg" });
        }
    }

    None
}

fn count_off45(
    sc: &Scene,
    allowed_layers: &BTreeSet<usize>,
    allowed_nets: Option<&BTreeSet<String>>,
    min_length_mm: f64,
    angle_tol_deg: f64,
    unlock: bool,
) -> (usize, f64, usize, BTreeMap<String, (usize, f64)>) {
    let mut count = 0usize;
    let mut total_mm = 0.0f64;
    let mut skipped_prot = 0usize;
    let mut by_net: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    for (tid, t) in sc.tracks.iter().enumerate() {
        if !t.alive || t.net.is_empty() || !allowed_layers.contains(&t.layer) {
            continue;
        }
        if let Some(ns) = allowed_nets
            && !ns.contains(&t.net)
        {
            continue;
        }
        if !is_off_45(t.a, t.b, min_length_mm, angle_tol_deg) {
            continue;
        }
        let len = dist(t.a, t.b);
        if !sc.is_track_movable(tid, unlock) {
            skipped_prot += 1;
            continue;
        }
        count += 1;
        total_mm += len;
        let e = by_net.entry(t.net.clone()).or_insert((0, 0.0));
        e.0 += 1;
        e.1 += len;
    }
    (count, total_mm, skipped_prot, by_net)
}

pub fn run(board_path: &str, opts: &TidyOpts<'_>, ops_out: Option<&str>, out_path: &str, work: &Path) -> Result<TidyReport> {
    if !(opts.min_length_mm >= 0.0 && opts.min_length_mm.is_finite()) {
        return Err(refused("usage", "--min-length must be finite and 0 or more"));
    }
    if !(opts.angle_tol_deg > 0.0 && opts.angle_tol_deg < 22.5 && opts.angle_tol_deg.is_finite()) {
        return Err(refused("usage", "--angle-tol must be finite and between 0 and 22.5 degrees"));
    }
    if let Some(c) = opts.clearance_mm
        && !(c >= 0.0 && c.is_finite())
    {
        return Err(refused("usage", "--clearance must be finite and 0 or more"));
    }

    let bp = Path::new(board_path);
    if !bp.exists() {
        return Err(refused("usage", format!("{board_path}: no such board")));
    }
    if !opts.dry_run && ops_out.is_none() {
        crate::gate::check_work(work)?;
        crate::gate::check_out(out_path)?;
    }
    let b = Board::load(board_path)?;
    let st = length::stack(&b);
    let layers = resolve_layers(&st, opts.layers)?;
    let layer_set: BTreeSet<usize> = layers.iter().copied().collect();
    let mut rules = effective_rules(bp, opts.clearance_mm, None, None);

    // Validate explicit --net names and refuse critical nets explicitly requested.
    let board_nets: BTreeSet<String> = b.nets.iter().cloned().collect();
    let allowed_nets: Option<BTreeSet<String>> = if opts.nets.is_empty() {
        None
    } else {
        for n in opts.nets {
            if !board_nets.contains(n) {
                return Err(refused("unknown-net", format!("net {n:?} is not on the board")));
            }
            if opts.critical_nets.contains(n) {
                return Err(refused("critical-net", format!("net {n} is class = \"critical\" in pcb.toml and will not be modified")));
            }
        }
        Some(opts.nets.iter().cloned().collect())
    };

    let mut sc = Scene::build(&b, &st, opts.critical_nets);
    sc.attach_dru_courtyards(bp);

    let (before_segs, before_mm, locked_or_critical_skipped, before_by_net) =
        count_off45(&sc, &layer_set, allowed_nets.as_ref(), opts.min_length_mm, opts.angle_tol_deg, opts.unlock);

    // Use explicit `--clearance` if given; otherwise board clearance + 2 µm rounding buffer so tight
    // BGA escapes and bus pinches stay routable while every segment remains strictly KiCad-DRC-clean.
    let clr = opts.clearance_mm.unwrap_or(rules.board_clearance_mm + 0.002);
    rules.clearance_mm = clr;
    let self_clr = (0.08f64).min(rules.board_clearance_mm * 0.85);
    let edge = rules.edge_mm;

    let mut total_tidied = 0usize;
    let mut per_net_tidied: BTreeMap<String, usize> = BTreeMap::new();
    let mut per_net_methods: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut passes_run = 0usize;
    let mut last_skipped = 0usize;
    let mut last_skipped_by_net: BTreeMap<String, usize> = BTreeMap::new();

    for pass in 0..MAX_PASSES {
        let chains = extract_off45_chains(&sc, &layer_set, allowed_nets.as_ref(), opts.min_length_mm, opts.angle_tol_deg, opts.unlock);
        if chains.is_empty() {
            last_skipped = 0;
            last_skipped_by_net.clear();
            break;
        }
        passes_run = pass + 1;
        let mut pass_tidied = 0usize;
        let mut pass_skipped = 0usize;
        let mut pass_skipped_net: BTreeMap<String, usize> = BTreeMap::new();
        for ch in &chains {
            if let Some(method) = tidy_chain(&mut sc, ch, clr, self_clr, edge, opts.min_length_mm, opts.angle_tol_deg, opts.reroute) {
                pass_tidied += 1;
                total_tidied += 1;
                *per_net_tidied.entry(ch.net.clone()).or_insert(0) += 1;
                per_net_methods.entry(ch.net.clone()).or_default().insert(method.to_string());
            } else if ch.has_off45 {
                pass_skipped += 1;
                *pass_skipped_net.entry(ch.net.clone()).or_insert(0) += 1;
            }
        }
        last_skipped = pass_skipped;
        last_skipped_by_net = pass_skipped_net;
        if pass_tidied == 0 {
            break;
        }
    }

    let (after_segs, after_mm, _, after_by_net) =
        count_off45(&sc, &layer_set, allowed_nets.as_ref(), opts.min_length_mm, opts.angle_tol_deg, opts.unlock);

    let mut all_stat_nets: BTreeSet<String> = before_by_net.keys().cloned().collect();
    all_stat_nets.extend(after_by_net.keys().cloned());
    all_stat_nets.extend(per_net_tidied.keys().cloned());
    let mut nets_report: Vec<TidyNetStat> = all_stat_nets
        .into_iter()
        .map(|net| {
            let (b_cnt, b_mm) = before_by_net.get(&net).copied().unwrap_or((0, 0.0));
            let (a_cnt, a_mm) = after_by_net.get(&net).copied().unwrap_or((0, 0.0));
            let methods = per_net_methods
                .get(&net)
                .map(|m| m.iter().cloned().collect())
                .unwrap_or_default();
            TidyNetStat {
                chains_tidied: per_net_tidied.get(&net).copied().unwrap_or(0),
                chains_skipped: last_skipped_by_net.get(&net).copied().unwrap_or(0),
                net,
                before_off_45: b_cnt,
                after_off_45: a_cnt,
                before_mm: r3(b_mm),
                after_mm: r3(a_mm),
                methods,
            }
        })
        .collect();
    nets_report.sort_by(|a, b| b.before_mm.total_cmp(&a.before_mm).then_with(|| a.net.cmp(&b.net)));

    let ops = sc.emit_ops();
    let layer_names: Vec<String> = layers.iter().map(|&l| st.layers[l].clone()).collect();

    if ops.is_empty() && !opts.teardrops {
        if let Some(op_file) = ops_out {
            if let Some(parent) = Path::new(op_file).parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(op_file, "{\n  \"ops\": []\n}\n").map_err(|e| refused("usage", format!("--ops-out {op_file}: {e}")))?;
        }
        return Ok(TidyReport {
            rules,
            layers: layer_names,
            min_length_mm: opts.min_length_mm,
            angle_tol_deg: opts.angle_tol_deg,
            before_off_45_segments: before_segs,
            after_off_45_segments: after_segs,
            before_off_45_mm: r3(before_mm),
            after_off_45_mm: r3(after_mm),
            locked_or_critical_skipped,
            chains_tidied: total_tidied,
            chains_skipped: last_skipped,
            passes: passes_run,
            nets: nets_report,
            ops: vec![],
            edit: vec![],
            fixed: vec![],
            regressions: vec![],
            allowed: vec![],
            drc_total_before: 0,
            drc_total_after: 0,
            written: ops_out.map(|s| s.to_string()),
            teardrops_added: None,
        });
    }

    let (mut edited_text, edit_done) = if ops.is_empty() { (b.src.clone(), vec![]) } else { edit::apply(&b, &ops)? };
    let teardrops_added = if opts.teardrops {
        let (with_td, added) = apply_teardrops(&edited_text, opts.teardrop_max_width_mm)?;
        edited_text = with_td;
        Some(added)
    } else {
        None
    };

    if opts.dry_run || (ops.is_empty() && teardrops_added == Some(0)) {
        return Ok(TidyReport {
            rules,
            layers: layer_names,
            min_length_mm: opts.min_length_mm,
            angle_tol_deg: opts.angle_tol_deg,
            before_off_45_segments: before_segs,
            after_off_45_segments: after_segs,
            before_off_45_mm: r3(before_mm),
            after_off_45_mm: r3(after_mm),
            locked_or_critical_skipped,
            chains_tidied: total_tidied,
            chains_skipped: last_skipped,
            passes: passes_run,
            nets: nets_report,
            ops,
            edit: edit_done,
            fixed: vec![],
            regressions: vec![],
            allowed: vec![],
            drc_total_before: 0,
            drc_total_after: 0,
            written: None,
            teardrops_added,
        });
    }

    if let Some(op_file) = ops_out {
        if let Some(parent) = Path::new(op_file).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(op_file, serde_json::to_string_pretty(&serde_json::json!({ "ops": ops }))? + "\n")
            .map_err(|e| refused("usage", format!("--ops-out {op_file}: {e}")))?;
        return Ok(TidyReport {
            rules,
            layers: layer_names,
            min_length_mm: opts.min_length_mm,
            angle_tol_deg: opts.angle_tol_deg,
            before_off_45_segments: before_segs,
            after_off_45_segments: after_segs,
            before_off_45_mm: r3(before_mm),
            after_off_45_mm: r3(after_mm),
            locked_or_critical_skipped,
            chains_tidied: total_tidied,
            chains_skipped: last_skipped,
            passes: passes_run,
            nets: nets_report,
            ops,
            edit: edit_done,
            fixed: vec![],
            regressions: vec![],
            allowed: vec![],
            drc_total_before: 0,
            drc_total_after: 0,
            written: Some(op_file.to_string()),
            teardrops_added,
        });
    }

    crate::gate::make_work(work)?;
    let gate = Gate::begin(work, board_path)?;
    let g = gate.finish_judged(&edited_text, out_path, !b.zones.is_empty(), opts.drc_allow, false)?;

    Ok(TidyReport {
        rules,
        layers: layer_names,
        min_length_mm: opts.min_length_mm,
        angle_tol_deg: opts.angle_tol_deg,
        before_off_45_segments: before_segs,
        after_off_45_segments: after_segs,
        before_off_45_mm: r3(before_mm),
        after_off_45_mm: r3(after_mm),
        locked_or_critical_skipped,
        chains_tidied: total_tidied,
        chains_skipped: last_skipped,
        passes: passes_run,
        nets: nets_report,
        ops,
        edit: edit_done,
        fixed: g.fixed,
        regressions: g.regressions,
        allowed: g.allowed,
        drc_total_before: g.total_before,
        drc_total_after: g.total_after,
        written: Some(g.written),
        teardrops_added,
    })
}

const TEARDROP_SEXPR: &str = " (teardrops (best_length_ratio 0.5) (max_length 1.0) (best_width_ratio 1.0) (max_width 2.0) (curved_edges no) (filter_ratio 0.9) (enabled yes) (allow_two_segments yes) (prefer_zone_connections yes))";

/// Add KiCad 10 teardrop parameters to copper pads and vias that connect to tracks `<= max_width_mm`.
pub fn apply_teardrops(src: &str, max_width_mm: f64) -> Result<(String, usize)> {
    let b = Board::from_str(src.to_string())?;
    let fine_tracks: Vec<&crate::board::Track> = b.tracks.iter().filter(|t| !t.net.is_empty() && t.width <= max_width_mm + 1e-6).collect();
    if fine_tracks.is_empty() {
        return Ok((src.to_string(), 0));
    }
    let mut insertions: Vec<usize> = vec![];

    // Vias connected to a fine track
    for v_node in b.root.find_all("via") {
        if v_node.find("teardrops").is_some() {
            continue;
        }
        let Some(at) = v_node.find("at").and_then(|a| Some((a.num(1)?, a.num(2)?))) else { continue };
        let size = v_node.find("size").and_then(|s| s.num(1)).unwrap_or(0.6);
        let net = v_node.find("net").and_then(|n| n.arg(1)).unwrap_or("");
        let hit = fine_tracks.iter().any(|t| {
            t.net == net
                && (dist((t.x0, t.y0), at) <= size / 2.0 + 0.02 || dist((t.x1, t.y1), at) <= size / 2.0 + 0.02)
        });
        if hit {
            insertions.push(v_node.span.1 - 1);
        }
    }

    // Pads connected to a fine track
    for fp in &b.footprints {
        let fp_node = crate::sexpr::parse(&src[fp.span.0..fp.span.1])?;
        let pad_nodes: Vec<&crate::sexpr::Node> = fp_node.find_all("pad").collect();
        for (pad, p_node) in fp.pads.iter().zip(pad_nodes) {
            if p_node.find("teardrops").is_some() || pad.net.is_empty() || pad.kind == "np_thru_hole" {
                continue;
            }
            let hit = fine_tracks.iter().any(|t| {
                t.net == pad.net
                    && crate::route::pad_on_layer(pad, &t.layer)
                    && (in_pad(pad, (t.x0, t.y0)) || in_pad(pad, (t.x1, t.y1)))
            });
            if hit {
                insertions.push(fp.span.0 + p_node.span.1 - 1);
            }
        }
    }

    insertions.sort_unstable();
    insertions.dedup();
    let count = insertions.len();
    let mut out = src.to_string();
    for pos in insertions.into_iter().rev() {
        out.insert_str(pos, TEARDROP_SEXPR);
    }
    Ok((out, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;
    use crate::length;

    fn test_board(extra: &str) -> Board {
        let s = format!(
            r#"(kicad_pcb (version 20260206) (generator "test")
  (layers
    (0 "F.Cu" signal)
    (2 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (setup (pcbplotparams))
  (net 0 "")
  (net 1 "A")
  (net 2 "B")
  (net 3 "C")
  (net 4 "K")
  (gr_rect (start 0 0) (end 32 22) (layer "Edge.Cuts") (stroke (width 0.1)))
{extra}
)"#
        );
        Board::from_str(s).expect("parse board")
    }

    fn pad_fp(refdes: &str, x: f64, y: f64, net: &str, layer: &str) -> String {
        format!(
            r#"  (footprint "t:p" (layer "{layer}") (at {x} {y})
    (property "Reference" "{refdes}" (at 0 0))
    (pad "1" smd rect (at 0 0) (size 0.6 0.6) (layers "{layer}") (net "{net}"))
  )"#
        )
    }

    fn seg(net: &str, layer: &str, x0: f64, y0: f64, x1: f64, y1: f64, w: f64, locked: bool, uuid: &str) -> String {
        let lk = if locked { " (locked yes)" } else { "" };
        format!(r#"  (segment (start {x0} {y0}) (end {x1} {y1}) (width {w}){lk} (layer "{layer}") (net "{net}") (uuid "{uuid}"))"#)
    }

    fn run_scene_tidy(b: &Board, crit: &BTreeSet<String>, unlock: bool, reroute: bool) -> (usize, usize, Vec<Op>) {
        let st = length::stack(b);
        let mut sc = Scene::build(b, &st, crit);
        let lset: BTreeSet<usize> = [0, 1].into_iter().collect();
        let (before, _, _, _) = count_off45(&sc, &lset, None, 0.25, 1.0, unlock);
        for _ in 0..MAX_PASSES {
            let chains = extract_off45_chains(&sc, &lset, None, 0.25, 1.0, unlock);
            let mut moved = 0usize;
            for ch in &chains {
                if tidy_chain(&mut sc, ch, 0.16, 0.08, 0.3, 0.25, 1.0, reroute).is_some() {
                    moved += 1;
                }
            }
            if moved == 0 {
                break;
            }
        }
        let (after, _, _, _) = count_off45(&sc, &lset, None, 0.25, 1.0, unlock);
        let ops = sc.emit_ops();
        if !ops.is_empty() {
            assert!(crate::edit::apply(b, &ops).is_ok(), "ops must pass edit::apply");
        }
        (before, after, ops)
    }

    #[test]
    fn dogleg_straightens_single_off45_segment_and_parallel_bundle() {
        // Two parallel ~22-degree slashes running side by side; multi-pass peeling must straighten both.
        let extra = [
            pad_fp("A1", 4.0, 8.0, "A", "F.Cu"),
            pad_fp("A2", 24.0, 16.0, "A", "F.Cu"),
            pad_fp("B1", 4.0, 9.0, "B", "F.Cu"),
            pad_fp("B2", 24.0, 17.0, "B", "F.Cu"),
            seg("A", "F.Cu", 4.0, 8.0, 24.0, 16.0, 0.2, false, "u-a1"),
            seg("B", "F.Cu", 4.0, 9.0, 24.0, 17.0, 0.2, false, "u-b1"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let crit = BTreeSet::new();
        let (before, after, ops1) = run_scene_tidy(&b, &crit, false, true);
        let (_, _, ops2) = run_scene_tidy(&b, &crit, false, true);
        assert_eq!(before, 2);
        assert_eq!(after, 0, "both parallel diagonal tracks must become strictly octilinear");
        assert!(!ops1.is_empty());
        assert_eq!(serde_json::to_string(&ops1).unwrap(), serde_json::to_string(&ops2).unwrap());
    }

    #[test]
    fn astar_detours_around_obstacles_blocking_simple_doglegs() {
        // Diagonal A from (4, 6) to (24, 14): both 2-segment dogleg bends (12, 14) and (16, 6) and
        // the middle chamfer are blocked by pads of K, forcing octilinear A* detour.
        let extra = [
            pad_fp("A1", 4.0, 6.0, "A", "F.Cu"),
            pad_fp("A2", 24.0, 14.0, "A", "F.Cu"),
            pad_fp("K1", 12.0, 14.0, "K", "F.Cu"),
            pad_fp("K2", 16.0, 6.0, "K", "F.Cu"),
            pad_fp("K3", 10.0, 6.0, "K", "F.Cu"),
            pad_fp("K4", 18.0, 14.0, "K", "F.Cu"),
            pad_fp("K5", 7.0, 9.0, "K", "F.Cu"),
            pad_fp("K6", 21.0, 11.0, "K", "F.Cu"),
            seg("A", "F.Cu", 4.0, 6.0, 24.0, 14.0, 0.2, false, "u-a1"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let crit = BTreeSet::new();
        let (before, after, ops) = run_scene_tidy(&b, &crit, false, true);
        assert_eq!(before, 1);
        assert_eq!(after, 0, "octilinear A* must find clean 0/45/90 detour");
        assert!(!ops.is_empty());
    }

    #[test]
    fn respects_locked_critical_and_mid_segment_t_junctions() {
        let extra = [
            pad_fp("A1", 4.0, 8.0, "A", "F.Cu"),
            pad_fp("A2", 24.0, 12.0, "A", "F.Cu"),
            pad_fp("B1", 4.0, 16.0, "B", "F.Cu"),
            pad_fp("B2", 24.0, 20.0, "B", "F.Cu"),
            pad_fp("C1", 4.0, 3.0, "C", "F.Cu"),
            pad_fp("C2", 24.0, 6.0, "C", "F.Cu"),
            pad_fp("C3", 14.0, 1.5, "C", "F.Cu"),
            // Locked A, critical B, and T-tapped C (all non-overlapping).
            seg("A", "F.Cu", 4.0, 8.0, 24.0, 12.0, 0.2, true, "u-al"),
            seg("B", "F.Cu", 4.0, 16.0, 24.0, 20.0, 0.2, false, "u-bc"),
            seg("C", "F.Cu", 4.0, 3.0, 24.0, 6.0, 0.2, false, "u-ct"),
            seg("C", "F.Cu", 14.0, 4.5, 14.0, 1.5, 0.2, false, "u-cb"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let crit: BTreeSet<String> = ["B".to_string()].into_iter().collect();

        // Without --unlock: A is locked, B is critical, C has a mid-segment T-tap -> 0 ops.
        let (_, _, ops_locked) = run_scene_tidy(&b, &crit, false, true);
        assert!(ops_locked.is_empty(), "locked, critical, and T-tapped segments must stay untouched");

        // With --unlock: A is straightened (and its replacement preserves locked=true); B stays untouched.
        let (_, _, ops_unlock) = run_scene_tidy(&b, &crit, true, true);
        assert!(!ops_unlock.is_empty());
        assert!(ops_unlock.iter().any(|op| matches!(op, Op::AddTrack { net, locked: true, .. } if net == "A")));
        assert!(!ops_unlock.iter().any(|op| matches!(op, Op::Delete { net, .. } if net == "B")));
    }

    #[test]
    fn preserves_length_matching_serpentines_and_near_bend_t_taps() {
        // Net A: unlocked 6-segment non-monotonic length-matching trombone (must NOT be flattened).
        // Net B: 2-segment off-45 chain with a near-bend T-tap 0.22 mm from the corner vertex (must NOT detach).
        let extra = [
            pad_fp("A1", 4.0, 6.0, "A", "F.Cu"),
            pad_fp("A2", 16.0, 6.0, "A", "F.Cu"),
            seg("A", "F.Cu", 4.0, 6.0, 7.0, 6.0, 0.2, false, "u-s1"),
            seg("A", "F.Cu", 7.0, 6.0, 7.0, 9.0, 0.2, false, "u-s2"),
            seg("A", "F.Cu", 7.0, 9.0, 10.0, 9.0, 0.2, false, "u-s3"),
            seg("A", "F.Cu", 10.0, 9.0, 10.0, 6.0, 0.2, false, "u-s4"),
            seg("A", "F.Cu", 10.0, 6.0, 16.0, 6.0, 0.2, false, "u-s5"),
            pad_fp("B1", 4.0, 15.0, "B", "F.Cu"),
            pad_fp("B2", 24.0, 17.0, "B", "F.Cu"),
            pad_fp("B3", 14.22, 20.0, "B", "F.Cu"),
            seg("B", "F.Cu", 4.0, 15.0, 14.0, 16.0, 0.4, false, "u-b1"),
            seg("B", "F.Cu", 14.0, 16.0, 24.0, 17.0, 0.4, false, "u-b2"),
            seg("B", "F.Cu", 14.22, 16.022, 14.22, 20.0, 0.4, false, "u-btap"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let crit = BTreeSet::new();
        let (_, _, ops) = run_scene_tidy(&b, &crit, false, true);
        assert!(!ops.iter().any(|op| matches!(op, Op::Delete { net, .. } if net == "A")), "serpentine A must be preserved");
        assert!(!ops.iter().any(|op| matches!(op, Op::Delete { uuid: Some(u), .. } if u == "u-b2")), "T-tapped segment u-b2 must not be detached");
    }

    #[test]
    fn teardrops_attach_to_fine_trace_pads_and_vias_idempotently() {
        let extra = [
            pad_fp("A1", 4.0, 6.0, "A", "F.Cu"),
            r#"  (via (at 14 6) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A"))"#.to_string(),
            seg("A", "F.Cu", 4.0, 6.0, 14.0, 6.0, 0.15, false, "u-td1"),
        ]
        .join("\n");
        let b = test_board(&extra);
        let (out1, n1) = apply_teardrops(&b.src, 0.25).unwrap();
        assert_eq!(n1, 2, "expected pad A1.1 and via to receive teardrops");
        assert!(out1.contains("(teardrops "));
        // Re-running must be idempotent
        let (_, n2) = apply_teardrops(&out1, 0.25).unwrap();
        assert_eq!(n2, 0);
    }
}
