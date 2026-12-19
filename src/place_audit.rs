//! `pcb place-audit`: pin-centred placement audit, dual-order pre-routing witness, and weighted joint group search (0.19.0).
//!
//! Ported from Backplane's `layout-placement` domain checks into pure Rust over KiCad 10 boards. Runs read-only
//! before routing to catch reversed decoupling caps (`ground_pad_faces_pin`), ground pads with no legal via site,
//! asymmetric two-pin parts (crystals, flying caps), blocked IC signal fan-out fronts, off-axis RF shunts, fragile
//! placements (via a dual-order top-layer MST + edge-escape witness), and competing passive groups around a pin row.

use crate::board::{rotate, Board, Footprint, Pad};
use crate::contract::refused;
use crate::length::{dist, r3, P};
use crate::route::{point_in_poly, point_seg_dist};
use crate::tune::{board_rules, pad_shape, Shape};
use anyhow::Result;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::path::Path;

/// Resolved design rules used by placement audit geometry checks.
#[derive(Debug, Clone, Serialize)]
pub struct AuditRules {
    pub track_mm: f64,
    pub clearance_mm: f64,
    pub via_mm: f64,
    pub edge_mm: f64,
}

/// Options for `pcb place-audit`.
pub struct AuditOpts {
    pub ic: Option<String>,
    pub ground: String,
    pub front_mm: f64,
    pub via_search_mm: f64,
    pub track_mm: Option<f64>,
    pub clearance_mm: Option<f64>,
    pub via_mm: Option<f64>,
    pub edge_mm: Option<f64>,
    pub chain: Vec<String>,
    pub rf_track_mm: Option<f64>,
    pub ties: Vec<String>,
    pub route_check: bool,
    pub escape: Vec<String>,
    pub no_escape: Vec<String>,
    pub group: Vec<String>,
    pub lift: Vec<String>,
    pub radius_mm: f64,
    pub step_mm: f64,
    pub max_orders: usize,
    pub top: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PinSide {
    pub pin: String,
    pub net: String,
    pub side: String,
    pub at: [f64; 2],
}

#[derive(Debug, Clone, Serialize)]
pub struct PinGap {
    pub pin: String,
    pub net: String,
    pub gap_mm: f64,
    pub to_ref: String,
    pub to_pad: String,
    pub ground_pad_faces_pin: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartGap {
    pub reference: String,
    pub pad: String,
    pub net: String,
    pub gap_mm: f64,
    pub to_pin: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroundViaSite {
    pub reference: String,
    pub pad: String,
    pub gap_mm: Option<f64>,
    pub via_at: Option<[f64; 2]>,
    pub reachable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairSymmetry {
    pub reference: String,
    pub pad_a: String,
    pub gap_a_mm: f64,
    pub pad_b: String,
    pub gap_b_mm: f64,
    pub diff_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockedFront {
    pub pin: String,
    pub net: String,
    pub blocked_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChainLink {
    pub from: String,
    pub to: String,
    pub gap_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShuntAudit {
    pub reference: String,
    pub net: String,
    pub gap_mm: f64,
    pub inline: bool,
    pub stub_mm: f64,
    pub tie_spec: Option<String>,
    pub tie_gap_mm: Option<f64>,
    pub tie_stretched: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChainAudit {
    pub rf_track_mm: f64,
    pub links: Vec<ChainLink>,
    pub total_gap_mm: f64,
    pub shunts: Vec<ShuntAudit>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TieAudit {
    pub spec: String,
    pub reference: String,
    pub gap_mm: f64,
    pub courtyard_mm: f64,
    pub stretched: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FailedRouteItem {
    pub name: String,
    pub failed_in: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteWitness {
    pub local_total: usize,
    pub local_both_ok: usize,
    pub local_any_order_ok: bool,
    pub local_passing_order: Option<String>,
    pub failed_local: Vec<FailedRouteItem>,
    pub escapes_total: usize,
    pub escapes_both_ok: usize,
    pub failed_escapes: Vec<FailedRouteItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupPlacement {
    pub reference: String,
    pub kicad_at: [f64; 2],
    pub centred_at: [f64; 2],
    pub rot_deg: f64,
    pub weighted_gap_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupCandidate {
    pub order: Vec<String>,
    pub blocked_fanouts: usize,
    pub worst_weighted_gap_mm: f64,
    pub sum_weighted_gap_mm: f64,
    pub placements: Vec<GroupPlacement>,
    pub toml: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupSearchResult {
    pub current_gaps: BTreeMap<String, f64>,
    pub candidates: Vec<GroupCandidate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IcAudit {
    pub ic: String,
    pub pin_count: usize,
    pub pin_sides: Vec<PinSide>,
    pub pins: Vec<PinGap>,
    pub parts: Vec<PartGap>,
    pub ground_via_sites: Vec<GroundViaSite>,
    pub pairs: Vec<PairSymmetry>,
    pub blocked_fronts: Vec<BlockedFront>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<ChainAudit>,
    pub ties: Vec<TieAudit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_check: Option<RouteWitness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_search: Option<GroupSearchResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditSummary {
    pub ics_audited: usize,
    pub wrong_orientation: usize,
    pub unreachable_gnd_vias: usize,
    pub blocked_fronts: usize,
    pub stretched_ties: usize,
    pub off_path_shunts: usize,
    pub local_route_ok: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditReport {
    pub rules: AuditRules,
    pub ics: Vec<IcAudit>,
    pub summary: AuditSummary,
}

// --- geometry helpers

fn pad_extent(p: &Pad) -> (f64, f64, f64, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (-p.w / 2.0, -p.h / 2.0, p.w / 2.0, p.h / 2.0);
    if let Some((a, b, c, d)) = p.prims {
        (x0, y0, x1, y1) = (x0.min(a), y0.min(b), x1.max(c), y1.max(d));
    }
    (x0, y0, x1, y1)
}

fn pad_corners(p: &Pad) -> [P; 4] {
    let (x0, y0, x1, y1) = pad_extent(p);
    let local = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let mut out = [(0.0, 0.0); 4];
    for (i, &(lx, ly)) in local.iter().enumerate() {
        let (dx, dy) = rotate(lx, ly, p.rot);
        out[i] = (p.x + dx, p.y + dy);
    }
    out
}

/// Edge-to-edge distance between two pads (0.0 if overlapping).
pub(crate) fn pad_pad_dist(a: &Pad, b: &Pad) -> f64 {
    let sa = pad_shape(a);
    let sb = pad_shape(b);
    shape_shape_dist(&sa, &sb, a, b)
}

fn shape_shape_dist(sa: &Shape, sb: &Shape, pa: &Pad, pb: &Pad) -> f64 {
    // Check overlap via corners/centres first
    if sa.to_point((pb.x, pb.y)) <= 0.0 || sb.to_point((pa.x, pa.y)) <= 0.0 {
        return 0.0;
    }
    let ca = pad_corners(pa);
    let cb = pad_corners(pb);
    for &c in &ca {
        if sb.to_point(c) <= 0.0 {
            return 0.0;
        }
    }
    for &c in &cb {
        if sa.to_point(c) <= 0.0 {
            return 0.0;
        }
    }
    let mut best = f64::INFINITY;
    for i in 0..4 {
        let (a0, a1) = (ca[i], ca[(i + 1) % 4]);
        best = best.min(sb.to_seg(a0, a1).max(0.0));
        let (b0, b1) = (cb[i], cb[(i + 1) % 4]);
        best = best.min(sa.to_seg(b0, b1).max(0.0));
    }
    best
}

fn pad_bbox(p: &Pad) -> (f64, f64, f64, f64) {
    let cs = pad_corners(p);
    cs.iter().fold((f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY), |b, q| {
        (b.0.min(q.0), b.1.min(q.1), b.2.max(q.0), b.3.max(q.1))
    })
}

fn fp_courtyard(f: &Footprint) -> (f64, f64, f64, f64) {
    if let Some(c) = f.courtyard {
        return c;
    }
    let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in &f.pads {
        let pb = pad_bbox(p);
        b = (b.0.min(pb.0), b.1.min(pb.1), b.2.max(pb.2), b.3.max(pb.3));
    }
    if b.0.is_finite() {
        b
    } else {
        (f.x - 0.5, f.y - 0.5, f.x + 0.5, f.y + 0.5)
    }
}

fn build_outline_ring(b: &Board) -> Option<Vec<P>> {
    if b.outline.len() < 3 {
        return None;
    }
    let edge: Vec<(P, P)> = b.outline.iter().map(|s| ((s.x0, s.y0), (s.x1, s.y1))).collect();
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

fn dist_to_outline(p: P, b: &Board) -> f64 {
    b.outline.iter().map(|s| point_seg_dist(p, (s.x0, s.y0), (s.x1, s.y1))).fold(f64::INFINITY, f64::min)
}

fn inside_board(p: P, ring: Option<&[P]>, bbox: (f64, f64, f64, f64)) -> bool {
    if let Some(r) = ring {
        point_in_poly(p, r)
    } else {
        p.0 >= bbox.0 && p.0 <= bbox.2 && p.1 >= bbox.1 && p.1 <= bbox.3
    }
}

/// Find the nearest legal through-via site within `search_mm` of a ground pad.
/// Legal means: inside the outline by `edge_mm + via_r`, clear of all other-net pads/tracks/vias
/// by `clearance_mm + via_r`, and off every SMD pad by `via_r` (no via-in-pad).
fn find_ground_via_site(
    b: &Board,
    pad: &Pad,
    rules: &AuditRules,
    search_mm: f64,
    ring: Option<&[P]>,
    bbox: (f64, f64, f64, f64),
) -> Option<(f64, P)> {
    let via_r = rules.via_mm / 2.0;
    let pad_sh = pad_shape(pad);
    let step = 0.05;
    let pb = pad_bbox(pad);
    let reach = search_mm + via_r;
    let (x0, y0, x1, y1) = (pb.0 - reach, pb.1 - reach, pb.2 + reach, pb.3 + reach);

    // Pre-collect nearby obstacles to keep the grid scan fast.
    let mut other_shapes: Vec<Shape> = vec![];
    let mut smd_shapes: Vec<Shape> = vec![];
    let pad_margin = rules.clearance_mm + via_r + 0.05;
    let expand = (x0 - pad_margin, y0 - pad_margin, x1 + pad_margin, y1 + pad_margin);
    for fp in &b.footprints {
        for q in &fp.pads {
            let qb = pad_bbox(q);
            if qb.2 < expand.0 || qb.0 > expand.2 || qb.3 < expand.1 || qb.1 > expand.3 {
                continue;
            }
            let sh = pad_shape(q);
            if q.net != pad.net {
                other_shapes.push(sh.clone());
            }
            if q.kind == "smd" {
                smd_shapes.push(sh);
            }
        }
    }
    for t in &b.tracks {
        if t.net == pad.net {
            continue;
        }
        let r = t.width / 2.0;
        let tb = (t.x0.min(t.x1) - r, t.y0.min(t.y1) - r, t.x0.max(t.x1) + r, t.y0.max(t.y1) + r);
        if tb.2 < expand.0 || tb.0 > expand.2 || tb.3 < expand.1 || tb.1 > expand.3 {
            continue;
        }
        other_shapes.push(Shape::Seg((t.x0, t.y0), (t.x1, t.y1), r));
    }
    for v in &b.vias {
        if v.net == pad.net {
            continue;
        }
        let r = v.size / 2.0;
        if v.x + r < expand.0 || v.x - r > expand.2 || v.y + r < expand.1 || v.y - r > expand.3 {
            continue;
        }
        other_shapes.push(Shape::Circle((v.x, v.y), r));
    }

    let nx = ((x1 - x0) / step).ceil().max(1.0) as i32;
    let ny = ((y1 - y0) / step).ceil().max(1.0) as i32;
    let mut best: Option<(f64, P)> = None;
    for ix in 0..=nx {
        let x = x0 + ix as f64 * step;
        for iy in 0..=ny {
            let y = y0 + iy as f64 * step;
            let pt = (x, y);
            let d_pad = pad_sh.to_point(pt).max(0.0);
            let gap = (d_pad - via_r).max(0.0);
            if gap > search_mm {
                continue;
            }
            if let Some((bg, _)) = best
                && gap >= bg
            {
                continue;
            }
            if !inside_board(pt, ring, bbox) {
                continue;
            }
            if !b.outline.is_empty() && dist_to_outline(pt, b) < rules.edge_mm + via_r - 1e-6 {
                continue;
            }
            if smd_shapes.iter().any(|sh| sh.to_point(pt) < via_r - 1e-6) {
                continue;
            }
            if other_shapes.iter().any(|sh| sh.to_point(pt) < rules.clearance_mm + via_r - 1e-6) {
                continue;
            }
            best = Some((gap, pt));
        }
    }
    best
}

fn pin_side(ic: &Footprint, p: &Pad) -> &'static str {
    let dx = p.x - ic.x;
    let dy = p.y - ic.y;
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 { "right" } else { "left" }
    } else if dy >= 0.0 {
        "bottom"
    } else {
        "top"
    }
}

/// Outward unit vector and start point on the pad edge for fan-out lane checks.
fn pin_outward(ic: &Footprint, p: &Pad) -> (P, P) {
    let dx = p.x - ic.x;
    let dy = p.y - ic.y;
    let (ux, uy) = if dx.abs() >= dy.abs() {
        (if dx >= 0.0 { 1.0 } else { -1.0 }, 0.0)
    } else {
        (0.0, if dy >= 0.0 { 1.0 } else { -1.0 })
    };
    let pb = pad_bbox(p);
    let sx = if ux > 0.0 { pb.2 } else if ux < 0.0 { pb.0 } else { p.x };
    let sy = if uy > 0.0 { pb.3 } else if uy < 0.0 { pb.1 } else { p.y };
    ((sx, sy), (ux, uy))
}

/// Three candidate fan-out corridors (0°, +45°, -45°) from an IC pin, each as (start, end, half_width).
fn pin_fanout_lanes(ic: &Footprint, p: &Pad, front_mm: f64, track_mm: f64, clear_mm: f64) -> [(P, P, f64); 3] {
    let (start, (ux, uy)) = pin_outward(ic, p);
    let hw = (track_mm + 2.0 * clear_mm) / 2.0;
    let angles = [0.0f64, 45.0, -45.0];
    let mut out = [((0.0, 0.0), (0.0, 0.0), hw); 3];
    for (i, &ang) in angles.iter().enumerate() {
        let r = ang.to_radians();
        let vx = ux * r.cos() - uy * r.sin();
        let vy = ux * r.sin() + uy * r.cos();
        out[i] = (start, (start.0 + front_mm * vx, start.1 + front_mm * vy), hw);
    }
    out
}

fn lane_hit_by_pad(lane: (P, P, f64), q: &Pad) -> bool {
    pad_shape(q).to_seg(lane.0, lane.1) < lane.2 - 1e-6
}

// --- RF chain & ties

fn eval_ties(fps: &BTreeMap<String, &Footprint>, ties: &[String]) -> Result<BTreeMap<String, TieAudit>> {
    let mut out = BTreeMap::new();
    for spec in ties {
        let Some((lhs, rhs)) = spec.split_once('=') else {
            return Err(refused("usage", format!("bad --tie {spec:?}: expected PART:NET=IC.PIN")));
        };
        let Some((ref_name, net)) = lhs.split_once(':') else {
            return Err(refused("usage", format!("bad --tie {spec:?}: expected PART:NET=IC.PIN")));
        };
        let Some((ic_ref, pin_num)) = rhs.split_once('.') else {
            return Err(refused("usage", format!("bad --tie {spec:?}: expected PART:NET=IC.PIN")));
        };
        let fp = fps.get(ref_name).ok_or_else(|| refused("unknown-ref", format!("--tie names unknown footprint {ref_name}")))?;
        let ic = fps.get(ic_ref).ok_or_else(|| refused("unknown-ref", format!("--tie names unknown IC {ic_ref}")))?;
        let qpads: Vec<&Pad> = fp.pads.iter().filter(|p| p.net == net).collect();
        let ppads: Vec<&Pad> = ic.pads.iter().filter(|p| p.number == pin_num).collect();
        if qpads.is_empty() || ppads.is_empty() {
            return Err(refused("usage", format!("--tie {spec:?}: matching pad or pin not found")));
        }
        let mut gap = f64::INFINITY;
        for q in &qpads {
            for p in &ppads {
                gap = gap.min(pad_pad_dist(q, p));
            }
        }
        let cy = fp_courtyard(fp);
        let size = (cy.2 - cy.0).max(cy.3 - cy.1);
        out.insert(
            ref_name.to_string(),
            TieAudit {
                spec: spec.clone(),
                reference: ref_name.to_string(),
                gap_mm: r3(gap),
                courtyard_mm: r3(size),
                stretched: gap > size,
            },
        );
    }
    Ok(out)
}

fn eval_chain(
    b: &Board,
    fps: &BTreeMap<String, &Footprint>,
    small: &[&Footprint],
    chain: &[String],
    rf_track: f64,
    gnd: &str,
    ties: &BTreeMap<String, TieAudit>,
) -> Result<ChainAudit> {
    if chain.len() < 3 {
        return Err(refused("usage", "--chain needs at least IC.PIN, one series part, and the port net"));
    }
    let Some((start_ref, start_pin)) = chain[0].split_once('.') else {
        return Err(refused("usage", format!("--chain start {:?} must be REF.PIN", chain[0])));
    };
    let start_fp = fps.get(start_ref).ok_or_else(|| refused("unknown-ref", format!("--chain names unknown footprint {start_ref}")))?;
    let mut prev: Vec<(String, &Pad)> = start_fp
        .pads
        .iter()
        .filter(|p| p.number == start_pin)
        .map(|p| (format!("{start_ref}.{}", p.number), p))
        .collect();
    if prev.is_empty() {
        return Err(refused("usage", format!("--chain pin {} not found on {start_ref}", start_pin)));
    }
    let port_net = &chain[chain.len() - 1];
    let series_refs: Vec<&str> = chain[1..chain.len() - 1].iter().map(|s| s.as_str()).collect();
    let mut links = vec![];
    let mut total = 0.0;
    let mut chain_nodes: BTreeSet<String> = BTreeSet::new();
    for (_, p) in &prev {
        if !p.net.is_empty() {
            chain_nodes.insert(p.net.clone());
        }
    }

    for &ref_name in &series_refs {
        let fp = fps.get(ref_name).ok_or_else(|| refused("unknown-ref", format!("--chain names unknown footprint {ref_name}")))?;
        for p in &fp.pads {
            if !p.net.is_empty() {
                chain_nodes.insert(p.net.clone());
            }
        }
        let prev_nets: BTreeSet<&str> = prev.iter().map(|(_, p)| p.net.as_str()).filter(|n| !n.is_empty()).collect();
        let pin_in: Vec<(String, &Pad)> = fp
            .pads
            .iter()
            .filter(|p| prev_nets.contains(p.net.as_str()))
            .map(|p| (format!("{ref_name}.{}", p.number), p))
            .collect();
        if pin_in.is_empty() {
            return Err(refused("usage", format!("--chain part {ref_name} shares no net with previous link")));
        }
        let mut best = (f64::INFINITY, String::new(), String::new());
        for (na, pa) in &prev {
            for (nb, pb) in &pin_in {
                let d = pad_pad_dist(pa, pb);
                if d < best.0 {
                    best = (d, na.clone(), nb.clone());
                }
            }
        }
        total += best.0;
        links.push(ChainLink { from: best.1, to: best.2, gap_mm: r3(best.0) });
        let in_nums: BTreeSet<&str> = pin_in.iter().map(|(_, p)| p.number.as_str()).collect();
        prev = fp
            .pads
            .iter()
            .filter(|p| !in_nums.contains(p.number.as_str()))
            .map(|p| (format!("{ref_name}.{}", p.number), p))
            .collect();
    }
    chain_nodes.insert(port_net.clone());

    // Port connection (connector pad or copper on port_net outside the series chain).
    let chain_set: BTreeSet<&str> = std::iter::once(start_ref).chain(series_refs.iter().copied()).collect();
    let port_pads: Vec<(String, &Pad)> = b
        .footprints
        .iter()
        .filter(|f| !chain_set.contains(f.reference.as_str()) && f.pads.len() > 4)
        .flat_map(|f| f.pads.iter().filter(|p| &p.net == port_net).map(move |p| (format!("{}.{}", f.reference, p.number), p)))
        .collect();
    if !port_pads.is_empty() && !prev.is_empty() {
        let mut best = (f64::INFINITY, String::new(), String::new());
        for (na, pa) in &prev {
            for (nb, pb) in &port_pads {
                let d = pad_pad_dist(pa, pb);
                if d < best.0 {
                    best = (d, na.clone(), nb.clone());
                }
            }
        }
        total += best.0;
        links.push(ChainLink { from: best.1, to: best.2, gap_mm: r3(best.0) });
    }

    // Collect series pads per chain node to check shunt inline geometry.
    let mut node_pads: BTreeMap<String, Vec<&Pad>> = BTreeMap::new();
    for fp in &b.footprints {
        if chain_set.contains(fp.reference.as_str()) || fp.pads.len() > 4 {
            for p in &fp.pads {
                if chain_nodes.contains(&p.net) {
                    node_pads.entry(p.net.clone()).or_default().push(p);
                }
            }
        }
    }

    let mut shunts = vec![];
    for fp in small {
        if chain_set.contains(fp.reference.as_str()) {
            continue;
        }
        let has_gnd = fp.pads.iter().any(|p| p.net == gnd);
        let sig_pad = fp.pads.iter().find(|p| p.net != gnd && chain_nodes.contains(&p.net));
        if !(has_gnd && sig_pad.is_some()) {
            continue;
        }
        let q = sig_pad.unwrap();
        let ends = node_pads.get(&q.net).cloned().unwrap_or_default();
        let gap = ends.iter().map(|p| pad_pad_dist(q, p)).fold(f64::INFINITY, f64::min);
        let mut inline = false;
        let mut stub = if gap.is_finite() { gap } else { 0.0 };
        if ends.len() >= 2 {
            // Pick the two series pads furthest apart on this node as the through-line endpoints.
            let mut far = (ends[0], ends[1], dist((ends[0].x, ends[0].y), (ends[1].x, ends[1].y)));
            for i in 0..ends.len() {
                for j in (i + 1)..ends.len() {
                    let d = dist((ends[i].x, ends[i].y), (ends[j].x, ends[j].y));
                    if d > far.2 {
                        far = (ends[i], ends[j], d);
                    }
                }
            }
            let c1 = (far.0.x, far.0.y);
            let c2 = (far.1.x, far.1.y);
            let qsh = pad_shape(q);
            let d_to_centerline = qsh.to_seg(c1, c2).max(0.0);
            let d_to_track = (d_to_centerline - rf_track / 2.0).max(0.0);
            inline = d_to_track <= 1e-6;
            stub = d_to_track;
        }
        let tie = ties.get(&fp.reference);
        shunts.push(ShuntAudit {
            reference: fp.reference.clone(),
            net: q.net.clone(),
            gap_mm: r3(if gap.is_finite() { gap } else { 0.0 }),
            inline,
            stub_mm: r3(stub),
            tie_spec: tie.map(|t| t.spec.clone()),
            tie_gap_mm: tie.map(|t| t.gap_mm),
            tie_stretched: tie.map(|t| t.stretched),
        });
    }

    Ok(ChainAudit { rf_track_mm: rf_track, links, total_gap_mm: r3(total), shunts })
}

// --- dual-order pre-routing witness (greedy octilinear grid router on F.Cu / B.Cu)

#[derive(Clone, Eq, PartialEq)]
struct GridState {
    f: i32,
    g: i32,
    idx: usize,
}
impl Ord for GridState {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f).then_with(|| other.g.cmp(&self.g)).then_with(|| self.idx.cmp(&other.idx))
    }
}
impl PartialOrd for GridState {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct WitnessGrid {
    x0: f64,
    y0: f64,
    nx: usize,
    ny: usize,
    step: f64,
    /// Per layer (0 = F.Cu, 1 = B.Cu): net name occupying each routed segment.
    routed: [Vec<(String, P, P)>; 2],
    /// Static pad shapes per layer with their net.
    pads: [Vec<(String, Shape)>; 2],
    rules: AuditRules,
    bbox: (f64, f64, f64, f64),
    ring: Option<Vec<P>>,
}

impl WitnessGrid {
    fn new(b: &Board, rules: &AuditRules, ring: Option<Vec<P>>) -> Self {
        let bbox = b.bbox();
        let step = 0.10; // 0.10 mm witness grid: fast and fine enough for 0.4 mm pitch feasibility checks
        let nx = (((bbox.2 - bbox.0) / step).ceil() as usize + 1).clamp(10, 800);
        let ny = (((bbox.3 - bbox.1) / step).ceil() as usize + 1).clamp(10, 800);
        let mut pads: [Vec<(String, Shape)>; 2] = [vec![], vec![]];
        for fp in &b.footprints {
            for p in &fp.pads {
                let sh = pad_shape(p);
                let top = p.layers.iter().any(|l| l == "F.Cu" || l == "*.Cu" || l == "F&B.Cu");
                let bot = p.layers.iter().any(|l| l == "B.Cu" || l == "*.Cu" || l == "F&B.Cu");
                if top {
                    pads[0].push((p.net.clone(), sh.clone()));
                }
                if bot {
                    pads[1].push((p.net.clone(), sh));
                }
            }
        }
        Self { x0: bbox.0, y0: bbox.1, nx, ny, step, routed: [vec![], vec![]], pads, rules: rules.clone(), bbox, ring }
    }

    fn pt(&self, ix: usize, iy: usize) -> P {
        (self.x0 + ix as f64 * self.step, self.y0 + iy as f64 * self.step)
    }

    fn cell(&self, p: P) -> (usize, usize) {
        let ix = ((p.0 - self.x0) / self.step).round().clamp(0.0, (self.nx - 1) as f64) as usize;
        let iy = ((p.1 - self.y0) / self.step).round().clamp(0.0, (self.ny - 1) as f64) as usize;
        (ix, iy)
    }

    fn blocked_cell(&self, layer: usize, ix: usize, iy: usize, net: &str) -> bool {
        let p = self.pt(ix, iy);
        if !inside_board(p, self.ring.as_deref(), self.bbox) {
            return true;
        }
        let req = self.rules.track_mm / 2.0 + self.rules.clearance_mm - 1e-4;
        for (n, sh) in &self.pads[layer] {
            if n != net && sh.to_point(p) < req {
                return true;
            }
        }
        let seg_req = self.rules.track_mm + self.rules.clearance_mm - 1e-4;
        for (n, a, b) in &self.routed[layer] {
            if n != net && point_seg_dist(p, *a, *b) < seg_req {
                return true;
            }
        }
        false
    }

    fn route(&mut self, net: &str, src: P, dst: Option<P>, allow_via: bool, max_len_mm: f64) -> bool {
        let layers = if allow_via { 2usize } else { 1usize };
        let total = layers * self.nx * self.ny;
        let idx = |l: usize, ix: usize, iy: usize| (l * self.ny + iy) * self.nx + ix;
        let (sx, sy) = self.cell(src);
        let goal_cell = dst.map(|d| self.cell(d));
        let max_g = (max_len_mm / self.step * 10.0) as i32;

        // Precompute blocked grid lazily via cache (0 = unknown, 1 = free, 2 = blocked)
        let mut cell_state = vec![0u8; total];
        let mut dist_g = vec![i32::MAX; total];
        let mut parent = vec![usize::MAX; total];
        let mut heap = BinaryHeap::new();
        let s_idx = idx(0, sx, sy);
        cell_state[s_idx] = 1;
        dist_g[s_idx] = 0;

        let heur = |ix: usize, iy: usize| -> i32 {
            if let Some((gx, gy)) = goal_cell {
                let dx = ix.abs_diff(gx) as i32;
                let dy = iy.abs_diff(gy) as i32;
                let dmin = dx.min(dy);
                let dmax = dx.max(dy);
                dmin * 14 + (dmax - dmin) * 10
            } else {
                let d = ix.min(self.nx - 1 - ix).min(iy).min(self.ny - 1 - iy) as i32;
                d * 10
            }
        };

        heap.push(GridState { f: heur(sx, sy), g: 0, idx: s_idx });
        let dirs: [(isize, isize, i32); 8] = [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10), (1, 1, 14), (1, -1, 14), (-1, 1, 14), (-1, -1, 14)];
        let mut found: Option<usize> = None;
        let mut pops = 0usize;
        let pop_cap = 25_000usize;

        while let Some(cur) = heap.pop() {
            if cur.g > dist_g[cur.idx] || cur.g > max_g {
                continue;
            }
            pops += 1;
            if pops > pop_cap {
                break;
            }
            let l = cur.idx / (self.nx * self.ny);
            let rem = cur.idx % (self.nx * self.ny);
            let iy = rem / self.nx;
            let ix = rem % self.nx;

            let reached = if let Some((gx, gy)) = goal_cell {
                l == 0 && ix.abs_diff(gx) <= 1 && iy.abs_diff(gy) <= 1
            } else {
                let p = self.pt(ix, iy);
                let margin = self.rules.edge_mm + self.rules.track_mm + self.step * 2.0;
                p.0 <= self.bbox.0 + margin || p.0 >= self.bbox.2 - margin || p.1 <= self.bbox.1 + margin || p.1 >= self.bbox.3 - margin
            };
            if reached {
                found = Some(cur.idx);
                break;
            }

            for &(dx, dy, cost) in &dirs {
                let nix = ix as isize + dx;
                let niy = iy as isize + dy;
                if nix < 0 || niy < 0 || nix >= self.nx as isize || niy >= self.ny as isize {
                    continue;
                }
                let (nix, niy) = (nix as usize, niy as usize);
                let nidx = idx(l, nix, niy);
                let ng = cur.g + cost;
                if ng >= dist_g[nidx] || ng > max_g {
                    continue;
                }
                let is_goal = goal_cell.is_some_and(|(gx, gy)| l == 0 && nix.abs_diff(gx) <= 1 && niy.abs_diff(gy) <= 1);
                if !is_goal {
                    if cell_state[nidx] == 0 {
                        cell_state[nidx] = if self.blocked_cell(l, nix, niy, net) { 2 } else { 1 };
                    }
                    if cell_state[nidx] == 2 {
                        continue;
                    }
                }
                dist_g[nidx] = ng;
                parent[nidx] = cur.idx;
                heap.push(GridState { f: ng + heur(nix, niy), g: ng, idx: nidx });
            }

            if allow_via {
                let nl = 1 - l;
                let nidx = idx(nl, ix, iy);
                let ng = cur.g + 60;
                if ng < dist_g[nidx] && ng <= max_g {
                    if cell_state[nidx] == 0 {
                        cell_state[nidx] = if self.blocked_cell(nl, ix, iy, net) { 2 } else { 1 };
                    }
                    if cell_state[nidx] == 1 {
                        dist_g[nidx] = ng;
                        parent[nidx] = cur.idx;
                        heap.push(GridState { f: ng + heur(ix, iy), g: ng, idx: nidx });
                    }
                }
            }
        }

        let Some(mut cur) = found else { return false };
        let mut chain = vec![cur];
        while parent[cur] != usize::MAX {
            cur = parent[cur];
            chain.push(cur);
        }
        chain.reverse();
        for w in chain.windows(2) {
            let l0 = w[0] / (self.nx * self.ny);
            let l1 = w[1] / (self.nx * self.ny);
            if l0 != l1 {
                continue;
            }
            let r0 = w[0] % (self.nx * self.ny);
            let r1 = w[1] % (self.nx * self.ny);
            let p0 = self.pt(r0 % self.nx, r0 / self.nx);
            let p1 = self.pt(r1 % self.nx, r1 / self.nx);
            self.routed[l0].push((net.to_string(), p0, p1));
        }
        true
    }
}

fn run_route_witness(
    b: &Board,
    ic: &Footprint,
    small: &[&Footprint],
    gnd: &str,
    rules: &AuditRules,
    ring: Option<&[P]>,
    extra_escape: &[String],
    no_escape: &[String],
) -> RouteWitness {
    let small_refs: BTreeSet<&str> = small.iter().map(|f| f.reference.as_str()).collect();
    let mut bynet: BTreeMap<String, Vec<(String, P, &Pad)>> = BTreeMap::new();
    for fp in &b.footprints {
        if fp.reference != ic.reference && !small_refs.contains(fp.reference.as_str()) {
            continue;
        }
        for p in &fp.pads {
            if !p.net.is_empty() && p.net != gnd && p.kind == "smd" {
                bynet.entry(p.net.clone()).or_default().push((format!("{}.{}", fp.reference, p.number), (p.x, p.y), p));
            }
        }
    }

    // Build MST edges per local net, sorted shortest first.
    let mut links: Vec<(f64, String, String, P, P)> = vec![];
    let mut local_nets: BTreeSet<String> = BTreeSet::new();
    for (net, ps) in &bynet {
        let touches_small = ps.iter().any(|(name, _, _)| small_refs.contains(name.split('.').next().unwrap_or("")));
        if !touches_small || ps.len() < 2 {
            continue;
        }
        local_nets.insert(net.clone());
        let mut used = vec![0usize];
        let mut rest: Vec<usize> = (1..ps.len()).collect();
        while !rest.is_empty() {
            let mut best = (f64::INFINITY, 0usize, 0usize);
            for &u in &used {
                for (ri, &v) in rest.iter().enumerate() {
                    let d = pad_pad_dist(ps[u].2, ps[v].2);
                    if d < best.0 {
                        best = (d, u, ri);
                    }
                }
            }
            let v = rest.remove(best.2);
            let ref_a = ps[best.1].0.split('.').next().unwrap_or("");
            let ref_b = ps[v].0.split('.').next().unwrap_or("");
            if ref_a != ref_b {
                links.push((best.0, format!("{} -> {} ({net})", ps[best.1].0, ps[v].0), net.clone(), ps[v].1, ps[best.1].1));
            }
            used.push(v);
        }
    }
    links.sort_by(|a, c| a.0.total_cmp(&c.0));

    let extra_set: BTreeSet<&str> = extra_escape.iter().map(|s| s.as_str()).collect();
    let skip_set: BTreeSet<&str> = no_escape.iter().map(|s| s.as_str()).chain(local_nets.iter().map(|s| s.as_str())).chain(std::iter::once(gnd)).collect();
    let mut escapes: Vec<(String, P)> = vec![];
    let mut seen_esc = BTreeSet::new();
    for p in &ic.pads {
        if p.net.is_empty() || seen_esc.contains(&p.net) {
            continue;
        }
        if !skip_set.contains(p.net.as_str()) || extra_set.contains(p.net.as_str()) {
            seen_esc.insert(p.net.clone());
            escapes.push((p.net.clone(), (p.x, p.y)));
        }
    }

    let run_once = |link_order: &[usize], esc_order: &[usize]| -> (BTreeSet<usize>, BTreeSet<String>) {
        let mut w = WitnessGrid::new(b, rules, ring.map(|r| r.to_vec()));
        let mut lf = BTreeSet::new();
        for &i in link_order {
            let (_, _, ref net, src, dst) = links[i];
            if !w.route(net, src, Some(dst), false, 14.0) {
                lf.insert(i);
            }
        }
        let mut ef = BTreeSet::new();
        for &i in esc_order {
            let (ref net, src) = escapes[i];
            if !w.route(net, src, None, true, 30.0) {
                ef.insert(net.clone());
            }
        }
        (lf, ef)
    };

    let fwd_l: Vec<usize> = (0..links.len()).collect();
    let rev_l: Vec<usize> = (0..links.len()).rev().collect();
    let fwd_e: Vec<usize> = (0..escapes.len()).collect();
    let rev_e: Vec<usize> = (0..escapes.len()).rev().collect();

    let (lf1, ef1) = run_once(&fwd_l, &fwd_e);
    let (lf2, ef2) = run_once(&rev_l, &rev_e);

    let mut failed_local = vec![];
    for (i, link) in links.iter().enumerate() {
        let f1 = lf1.contains(&i);
        let f2 = lf2.contains(&i);
        if f1 || f2 {
            failed_local.push(FailedRouteItem {
                name: link.1.clone(),
                failed_in: match (f1, f2) {
                    (true, true) => "both",
                    (true, false) => "shortest-first",
                    _ => "longest-first",
                }
                .to_string(),
            });
        }
    }
    let mut failed_escapes = vec![];
    for (net, _) in &escapes {
        let f1 = ef1.contains(net);
        let f2 = ef2.contains(net);
        if f1 || f2 {
            failed_escapes.push(FailedRouteItem {
                name: net.clone(),
                failed_in: match (f1, f2) {
                    (true, true) => "both",
                    (true, false) => "pin-order",
                    _ => "reverse-order",
                }
                .to_string(),
            });
        }
    }
    let local_any_order_ok = lf1.is_empty() || lf2.is_empty();
    let local_passing_order = if lf1.is_empty() && lf2.is_empty() {
        Some("both".to_string())
    } else if lf1.is_empty() {
        Some("shortest-first".to_string())
    } else if lf2.is_empty() {
        Some("longest-first".to_string())
    } else {
        None
    };

    RouteWitness {
        local_total: links.len(),
        local_both_ok: links.len() - failed_local.len(),
        local_any_order_ok,
        local_passing_order,
        failed_local,
        escapes_total: escapes.len(),
        escapes_both_ok: escapes.len() - failed_escapes.len(),
        failed_escapes,
    }
}

// --- weighted joint group placement search

fn moved_footprint_geometry(fp: &Footprint, nx: f64, ny: f64, nrot: f64) -> (Vec<Pad>, (f64, f64, f64, f64)) {
    let drot = nrot - fp.rot;
    let mut pads = Vec::with_capacity(fp.pads.len());
    for p in &fp.pads {
        let (dx, dy) = rotate(p.x - fp.x, p.y - fp.y, drot);
        let mut q = p.clone();
        q.x = nx + dx;
        q.y = ny + dy;
        q.rot = (p.rot + drot).rem_euclid(360.0);
        pads.push(q);
    }
    let c0 = fp_courtyard(fp);
    let corners = [(c0.0, c0.1), (c0.2, c0.1), (c0.2, c0.3), (c0.0, c0.3)];
    let mut cb = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (cx, cy) in corners {
        let (dx, dy) = rotate(cx - fp.x, cy - fp.y, drot);
        let (ax, ay) = (nx + dx, ny + dy);
        cb = (cb.0.min(ax), cb.1.min(ay), cb.2.max(ax), cb.3.max(ay));
    }
    (pads, cb)
}

fn rects_overlap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    a.0 < b.2 - 1e-6 && a.2 > b.0 + 1e-6 && a.1 < b.3 - 1e-6 && a.3 > b.1 + 1e-6
}

fn rect_in_board(r: (f64, f64, f64, f64), ring: Option<&[P]>, bbox: (f64, f64, f64, f64)) -> bool {
    [(r.0, r.1), (r.2, r.1), (r.2, r.3), (r.0, r.3)].iter().all(|&c| inside_board(c, ring, bbox))
}

fn next_permutation(a: &mut [usize]) -> bool {
    if a.len() < 2 {
        return false;
    }
    let mut i = a.len() - 2;
    while a[i] >= a[i + 1] {
        if i == 0 {
            return false;
        }
        i -= 1;
    }
    let mut j = a.len() - 1;
    while a[j] <= a[i] {
        j -= 1;
    }
    a.swap(i, j);
    a[i + 1..].reverse();
    true
}

fn run_group_search(
    b: &Board,
    ic: &Footprint,
    fps: &BTreeMap<String, &Footprint>,
    opts: &AuditOpts,
    rules: &AuditRules,
    ring: Option<&[P]>,
) -> Result<GroupSearchResult> {
    let mut group: Vec<(String, Vec<(&Pad, f64)>)> = vec![];
    for spec in &opts.group {
        let Some((ref_name, pins_spec)) = spec.split_once(':') else {
            return Err(refused("usage", format!("bad --group {spec:?}: expected REF:PIN[@WEIGHT][+PIN[@WEIGHT]]")));
        };
        if !fps.contains_key(ref_name) {
            return Err(refused("unknown-ref", format!("--group names unknown footprint {ref_name}")));
        }
        let mut pins = vec![];
        for tok in pins_spec.split(['+', ';']) {
            let (pnum, wt) = match tok.split_once('@') {
                Some((n, w)) => (n, w.parse::<f64>().map_err(|_| refused("usage", format!("bad weight in {spec:?}")))?),
                None => (tok, 1.0),
            };
            if !(wt.is_finite() && wt > 0.0) {
                return Err(refused("usage", format!("weight in {spec:?} must be positive")));
            }
            let pad = ic.pads.iter().find(|p| p.number == pnum).ok_or_else(|| refused("usage", format!("pin {pnum} not found on {}", ic.reference)))?;
            pins.push((pad, wt));
        }
        group.push((ref_name.to_string(), pins));
    }

    let mut lifted: BTreeSet<String> = opts.lift.iter().cloned().collect();
    for (r, _) in &group {
        lifted.insert(r.clone());
    }

    let mut current_gaps = BTreeMap::new();
    for (r, pins) in &group {
        let fp = fps[r];
        let mut worst = 0.0f64;
        for &(pin, wt) in pins {
            let g = fp
                .pads
                .iter()
                .filter(|q| q.net == pin.net)
                .map(|q| pad_pad_dist(q, pin) / wt)
                .fold(f64::INFINITY, f64::min);
            if g.is_finite() {
                worst = worst.max(g);
            }
        }
        current_gaps.insert(r.clone(), r3(worst));
    }

    let fixed: Vec<&Footprint> = b.footprints.iter().filter(|f| !lifted.contains(&f.reference)).collect();
    let fixed_occ: Vec<(f64, f64, f64, f64)> = fixed.iter().map(|f| fp_courtyard(f)).collect();
    let group_nets: BTreeSet<&str> = group.iter().flat_map(|(r, _)| fps[r].pads.iter().map(|p| p.net.as_str())).collect();

    // Escaping IC pins whose fan-outs should stay open.
    let escape_lanes: Vec<(&Pad, [(P, P, f64); 3])> = ic
        .pads
        .iter()
        .filter(|p| !p.net.is_empty() && p.net != opts.ground && p.kind == "smd" && !group_nets.contains(p.net.as_str()))
        .map(|p| (p, pin_fanout_lanes(ic, p, opts.front_mm, rules.track_mm, rules.clearance_mm)))
        .collect();
    let fixed_pads: Vec<&Pad> = fixed.iter().filter(|f| f.reference != ic.reference).flat_map(|f| f.pads.iter()).collect();
    let lane_free: Vec<Vec<usize>> = escape_lanes
        .iter()
        .map(|(p, lanes)| {
            (0..3)
                .filter(|&k| !fixed_pads.iter().any(|q| q.net != p.net && lane_hit_by_pad(lanes[k], q)))
                .collect()
        })
        .collect();

    let bbox = b.bbox();
    let (bcx, bcy) = ((bbox.0 + bbox.2) / 2.0, (bbox.1 + bbox.3) / 2.0);
    let step = opts.step_mm.max(0.05);
    let nsteps = (opts.radius_mm / step).ceil() as i32;

    let mut perm: Vec<usize> = (0..group.len()).collect();
    let mut ranked: Vec<(usize, f64, f64, Vec<String>, Vec<GroupPlacement>)> = vec![];
    let mut tried = 0usize;

    loop {
        if tried >= opts.max_orders.max(1) {
            break;
        }
        tried += 1;
        let mut occ = fixed_occ.clone();
        let mut placements: Vec<GroupPlacement> = vec![];
        let mut total_blocks = 0usize;
        let mut ok = true;

        for &gi in &perm {
            let (ref ref_name, ref pins) = group[gi];
            let fp = fps[ref_name];
            let cx = pins.iter().map(|(p, _)| p.x).sum::<f64>() / pins.len() as f64;
            let cy = pins.iter().map(|(p, _)| p.y).sum::<f64>() / pins.len() as f64;
            let mut best: Option<((usize, i64), (f64, f64, f64), f64, (f64, f64, f64, f64))> = None;

            for ix in -nsteps..=nsteps {
                let dx = ix as f64 * step;
                for iy in -nsteps..=nsteps {
                    let dy = iy as f64 * step;
                    if dx.hypot(dy) > opts.radius_mm + 1e-6 {
                        continue;
                    }
                    let (x, y) = (cx + dx, cy + dy);
                    for &rot in &[0.0f64, 90.0, 180.0, 270.0] {
                        let (pads, cyd) = moved_footprint_geometry(fp, x, y, rot);
                        if !rect_in_board(cyd, ring, bbox) {
                            continue;
                        }
                        if occ.iter().any(|&o| rects_overlap(cyd, o)) {
                            continue;
                        }
                        let mut worst_g = 0.0f64;
                        let mut matched_all = true;
                        for &(pin, wt) in pins {
                            let g = pads
                                .iter()
                                .filter(|q| q.net == pin.net)
                                .map(|q| pad_pad_dist(q, pin) / wt)
                                .fold(f64::INFINITY, f64::min);
                            if !g.is_finite() {
                                matched_all = false;
                                break;
                            }
                            worst_g = worst_g.max(g);
                        }
                        if !matched_all {
                            continue;
                        }
                        let mut blocks = 0usize;
                        for (li, (p, lanes)) in escape_lanes.iter().enumerate() {
                            if lane_free[li].is_empty() {
                                continue;
                            }
                            let still_free = lane_free[li]
                                .iter()
                                .any(|&k| !pads.iter().any(|q| q.net != p.net && lane_hit_by_pad(lanes[k], q)));
                            if !still_free {
                                blocks += 1;
                            }
                        }
                        let key = (blocks, (worst_g * 1000.0).round() as i64);
                        if best.as_ref().is_none_or(|b0| key < b0.0) {
                            best = Some((key, (r3(x), r3(y), rot), worst_g, cyd));
                        }
                    }
                }
            }

            if let Some(((bl, _), (bx, by, brot), wg, cyd)) = best {
                total_blocks += bl;
                occ.push(cyd);
                placements.push(GroupPlacement {
                    reference: ref_name.clone(),
                    kicad_at: [bx, by],
                    centred_at: [r3(bx - bcx), r3(bcy - by)],
                    rot_deg: brot,
                    weighted_gap_mm: r3(wg),
                });
            } else {
                ok = false;
                break;
            }
        }

        if ok {
            let worst = placements.iter().map(|p| p.weighted_gap_mm).fold(0.0f64, f64::max);
            let sum: f64 = placements.iter().map(|p| p.weighted_gap_mm).sum();
            let order: Vec<String> = perm.iter().map(|&i| group[i].0.clone()).collect();
            ranked.push((total_blocks, worst, sum, order, placements));
        }

        if !next_permutation(&mut perm) {
            break;
        }
    }

    ranked.sort_by(|a, c| a.0.cmp(&c.0).then_with(|| a.1.total_cmp(&c.1)).then_with(|| a.2.total_cmp(&c.2)));
    let candidates = ranked
        .into_iter()
        .take(opts.top.max(1))
        .map(|(blocked_fanouts, worst, sum, order, placements)| {
            let mut toml = String::new();
            for pl in &placements {
                toml.push_str(&format!(
                    "[[place]]\nref = {:?}\nat = [{}, {}]\nrot_deg = {}\n\n",
                    pl.reference, pl.centred_at[0], pl.centred_at[1], pl.rot_deg
                ));
            }
            GroupCandidate {
                order,
                blocked_fanouts,
                worst_weighted_gap_mm: r3(worst),
                sum_weighted_gap_mm: r3(sum),
                placements,
                toml: toml.trim_end().to_string(),
            }
        })
        .collect();

    Ok(GroupSearchResult { current_gaps, candidates })
}

// --- entry point

pub fn run(b: &Board, board_path: &Path, opts: &AuditOpts) -> Result<AuditReport> {
    if !(opts.front_mm.is_finite() && opts.front_mm > 0.0) {
        return Err(refused("usage", "--front must be a positive number"));
    }
    if !(opts.via_search_mm.is_finite() && opts.via_search_mm > 0.0) {
        return Err(refused("usage", "--via-search must be a positive number"));
    }
    if !opts.chain.is_empty() && !opts.rf_track_mm.is_some_and(|v| v.is_finite() && v > 0.0) {
        return Err(refused("usage", "--chain requires --rf-track MM"));
    }

    let br = board_rules(board_path);
    let rules = AuditRules {
        track_mm: opts.track_mm.unwrap_or(br.board_clearance_mm.max(0.15)),
        clearance_mm: opts.clearance_mm.unwrap_or(br.clearance_mm),
        via_mm: opts.via_mm.unwrap_or(br.via_mm),
        edge_mm: opts.edge_mm.unwrap_or(br.edge_mm),
    };
    if [rules.track_mm, rules.clearance_mm, rules.via_mm, rules.edge_mm].iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return Err(refused("usage", "rules (--track, --clear, --via, --edge) must be positive numbers"));
    }

    let fps: BTreeMap<String, &Footprint> = b.footprints.iter().map(|f| (f.reference.clone(), f)).collect();
    let target_ics: Vec<&Footprint> = if let Some(ref ic_ref) = opts.ic {
        let ic = fps.get(ic_ref).ok_or_else(|| refused("unknown-ref", format!("no footprint {ic_ref} on board")))?;
        vec![*ic]
    } else {
        let mut ics: Vec<&Footprint> = b.footprints.iter().filter(|f| f.pads.len() > 4).collect();
        ics.sort_by(|a, c| c.pads.len().cmp(&a.pads.len()).then_with(|| a.reference.cmp(&c.reference)));
        if ics.is_empty() {
            return Err(refused("usage", "board has no footprint with more than 4 pads; pass --ic REF"));
        }
        ics
    };

    let ring = build_outline_ring(b);
    let bbox = b.bbox();
    let tie_map = eval_ties(&fps, &opts.ties)?;

    let mut ic_audits = vec![];
    let mut sum_wrong = 0usize;
    let mut sum_unreach = 0usize;
    let mut sum_blocked = 0usize;
    let mut sum_stretched = 0usize;
    let mut sum_off_path = 0usize;
    let mut all_local_ok: Option<bool> = None;

    for (idx, ic) in target_ics.iter().enumerate() {
        let small: Vec<&Footprint> = b
            .footprints
            .iter()
            .filter(|f| f.reference != ic.reference && f.pads.len() <= 4)
            .collect();
        let ic_smd_pins: Vec<&Pad> = ic.pads.iter().filter(|p| !p.net.is_empty() && p.kind == "smd").collect();

        let mut pin_sides: Vec<PinSide> = ic
            .pads
            .iter()
            .map(|p| PinSide {
                pin: p.number.clone(),
                net: p.net.clone(),
                side: pin_side(ic, p).to_string(),
                at: [r3(p.x), r3(p.y)],
            })
            .collect();
        pin_sides.sort_by(|a, c| a.side.cmp(&c.side).then_with(|| a.pin.cmp(&c.pin)));

        // 1. IC pins -> nearest small-part pad on same net + ground-pad orientation check.
        let mut pins = vec![];
        for p in &ic_smd_pins {
            if p.net == opts.ground {
                continue;
            }
            let mut best: Option<(f64, &Footprint, &Pad)> = None;
            for fp in &small {
                for q in &fp.pads {
                    if q.net == p.net {
                        let d = pad_pad_dist(p, q);
                        if best.as_ref().is_none_or(|b0| d < b0.0) {
                            best = Some((d, *fp, q));
                        }
                    }
                }
            }
            if let Some((d, fp, q)) = best {
                let gnd_pad = fp.pads.iter().find(|x| x.net == opts.ground);
                let wrong = gnd_pad.is_some_and(|gp| dist((gp.x, gp.y), (p.x, p.y)) < dist((q.x, q.y), (p.x, p.y)));
                if wrong {
                    sum_wrong += 1;
                }
                pins.push(PinGap {
                    pin: p.number.clone(),
                    net: p.net.clone(),
                    gap_mm: r3(d),
                    to_ref: fp.reference.clone(),
                    to_pad: q.number.clone(),
                    ground_pad_faces_pin: wrong,
                });
            }
        }
        pins.sort_by(|a, c| c.gap_mm.total_cmp(&a.gap_mm));

        // 2. Small-part pads -> nearest IC pin on same net.
        let mut parts = vec![];
        for fp in &small {
            for q in &fp.pads {
                if q.net.is_empty() || q.net == opts.ground {
                    continue;
                }
                let mut best: Option<(f64, &Pad)> = None;
                for p in &ic_smd_pins {
                    if p.net == q.net {
                        let d = pad_pad_dist(q, p);
                        if best.as_ref().is_none_or(|b0| d < b0.0) {
                            best = Some((d, *p));
                        }
                    }
                }
                if let Some((d, p)) = best {
                    parts.push(PartGap {
                        reference: fp.reference.clone(),
                        pad: q.number.clone(),
                        net: q.net.clone(),
                        gap_mm: r3(d),
                        to_pin: p.number.clone(),
                    });
                }
            }
        }
        parts.sort_by(|a, c| c.gap_mm.total_cmp(&a.gap_mm));

        // 3. Small-part ground pads -> nearest legal via site (only once for the primary IC or when auditing per IC).
        let mut ground_via_sites = vec![];
        if idx == 0 {
            for fp in &small {
                for q in &fp.pads {
                    if q.net == opts.ground {
                        let site = find_ground_via_site(b, q, &rules, opts.via_search_mm, ring.as_deref(), bbox);
                        if site.is_none() {
                            sum_unreach += 1;
                        }
                        ground_via_sites.push(GroundViaSite {
                            reference: fp.reference.clone(),
                            pad: q.number.clone(),
                            gap_mm: site.map(|(g, _)| r3(g)),
                            via_at: site.map(|(_, p)| [r3(p.0), r3(p.1)]),
                            reachable: site.is_some(),
                        });
                    }
                }
            }
            ground_via_sites.sort_by(|a, c| {
                a.reachable
                    .cmp(&c.reachable)
                    .then_with(|| c.gap_mm.unwrap_or(99.0).total_cmp(&a.gap_mm.unwrap_or(99.0)))
            });
        }

        // 4. Two-pad parts spanning two distinct IC nets (crystals, flying caps).
        let mut pairs = vec![];
        for fp in &small {
            let sig: Vec<&Pad> = fp.pads.iter().filter(|q| !q.net.is_empty() && q.net != opts.ground).collect();
            if sig.len() != 2 || sig[0].net == sig[1].net {
                continue;
            }
            let d0 = ic_smd_pins.iter().filter(|p| p.net == sig[0].net).map(|p| pad_pad_dist(sig[0], p)).fold(f64::INFINITY, f64::min);
            let d1 = ic_smd_pins.iter().filter(|p| p.net == sig[1].net).map(|p| pad_pad_dist(sig[1], p)).fold(f64::INFINITY, f64::min);
            if d0.is_finite() && d1.is_finite() {
                pairs.push(PairSymmetry {
                    reference: fp.reference.clone(),
                    pad_a: sig[0].number.clone(),
                    gap_a_mm: r3(d0),
                    pad_b: sig[1].number.clone(),
                    gap_b_mm: r3(d1),
                    diff_mm: r3((d0 - d1).abs()),
                });
            }
        }
        pairs.sort_by(|a, c| c.diff_mm.total_cmp(&a.diff_mm));

        // 5. Blocked escaping IC signal pin fronts (0° and ±45°).
        let small_nets: BTreeSet<&str> = small.iter().flat_map(|f| f.pads.iter().map(|q| q.net.as_str())).collect();
        let mut blocked_fronts = vec![];
        for p in &ic_smd_pins {
            if p.net == opts.ground || small_nets.contains(p.net.as_str()) {
                continue;
            }
            let lanes = pin_fanout_lanes(ic, p, opts.front_mm, rules.track_mm, rules.clearance_mm);
            let mut hits: BTreeSet<String> = BTreeSet::new();
            let mut any_free = false;
            for lane in &lanes {
                let mut lh = vec![];
                for fp in &small {
                    for q in &fp.pads {
                        if q.net != p.net && lane_hit_by_pad(*lane, q) {
                            lh.push(format!("{}.{}", fp.reference, q.number));
                        }
                    }
                }
                if lh.is_empty() {
                    any_free = true;
                    break;
                }
                hits.extend(lh);
            }
            if !any_free {
                sum_blocked += 1;
                blocked_fronts.push(BlockedFront {
                    pin: p.number.clone(),
                    net: p.net.clone(),
                    blocked_by: hits.into_iter().collect(),
                });
            }
        }

        // 6. Optional chain, ties, dual-order route witness, group search (on primary IC).
        let chain = if idx == 0 && !opts.chain.is_empty() {
            let ca = eval_chain(b, &fps, &small, &opts.chain, opts.rf_track_mm.unwrap(), &opts.ground, &tie_map)?;
            sum_off_path += ca.shunts.iter().filter(|s| !s.inline).count();
            Some(ca)
        } else {
            None
        };
        let ties_vec: Vec<TieAudit> = if idx == 0 {
            let v: Vec<TieAudit> = tie_map.values().cloned().collect();
            sum_stretched += v.iter().filter(|t| t.stretched).count();
            v
        } else {
            vec![]
        };
        let route_check = if opts.route_check {
            let rw = run_route_witness(b, ic, &small, &opts.ground, &rules, ring.as_deref(), &opts.escape, &opts.no_escape);
            all_local_ok = Some(all_local_ok.unwrap_or(true) && rw.local_any_order_ok);
            Some(rw)
        } else {
            None
        };
        let group_search = if idx == 0 && !opts.group.is_empty() {
            Some(run_group_search(b, ic, &fps, opts, &rules, ring.as_deref())?)
        } else {
            None
        };

        ic_audits.push(IcAudit {
            ic: ic.reference.clone(),
            pin_count: ic.pads.len(),
            pin_sides,
            pins,
            parts,
            ground_via_sites,
            pairs,
            blocked_fronts,
            chain,
            ties: ties_vec,
            route_check,
            group_search,
        });
    }

    let summary = AuditSummary {
        ics_audited: ic_audits.len(),
        wrong_orientation: sum_wrong,
        unreachable_gnd_vias: sum_unreach,
        blocked_fronts: sum_blocked,
        stretched_ties: sum_stretched,
        off_path_shunts: sum_off_path,
        local_route_ok: all_local_ok,
    };

    Ok(AuditReport { rules, ics: ic_audits, summary })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::FORMAT_VERSION;

    fn test_board(c1_rot: f64, c2_at: (f64, f64), y1_at: (f64, f64)) -> Board {
        // Minimal 40x30 mm KiCad 10 board with 6-pin U1 at (20, 15), C1 (decoupler), C2 (optional blocker), Y1 (crystal).
        let src = format!(
            r#"(kicad_pcb (version {FORMAT_VERSION}) (generator "test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (gr_rect (start 0 0) (end 40 30) (layer "Edge.Cuts"))
  (footprint "IC" (layer "F.Cu") (at 20 15 0)
    (property "Reference" "U1" (at 0 0 0))
    (property "Value" "MCU" (at 0 0 0))
    (fp_rect (start -2 -2) (end 2 2) (layer "F.CrtYd"))
    (pad "1" smd rect (at -2 -1 0) (size 0.5 0.3) (layers "F.Cu") (net "VDD"))
    (pad "2" smd rect (at -2 0 0) (size 0.5 0.3) (layers "F.Cu") (net "SIG1"))
    (pad "3" smd rect (at -2 1 0) (size 0.5 0.3) (layers "F.Cu") (net "GND"))
    (pad "4" smd rect (at 2 -1 0) (size 0.5 0.3) (layers "F.Cu") (net "XIN"))
    (pad "5" smd rect (at 2 0 0) (size 0.5 0.3) (layers "F.Cu") (net "XOUT"))
    (pad "6" smd rect (at 2 1 0) (size 0.5 0.3) (layers "F.Cu") (net "SIG2"))
  )
  (footprint "C0603" (layer "F.Cu") (at 15 14 {c1_rot})
    (property "Reference" "C1" (at 0 0 0))
    (property "Value" "100nF" (at 0 0 0))
    (fp_rect (start -1.3 -0.6) (end 1.3 0.6) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.8 0 {c1_rot}) (size 0.8 0.8) (layers "F.Cu") (net "GND"))
    (pad "2" smd rect (at 0.8 0 {c1_rot}) (size 0.8 0.8) (layers "F.Cu") (net "VDD"))
  )
  (footprint "C0603" (layer "F.Cu") (at {} {} 0)
    (property "Reference" "C2" (at 0 0 0))
    (property "Value" "10nF" (at 0 0 0))
    (fp_rect (start -1.3 -0.6) (end 1.3 0.6) (layer "F.CrtYd"))
    (pad "1" smd rect (at -0.8 0 0) (size 0.8 0.8) (layers "F.Cu") (net "OTHER"))
    (pad "2" smd rect (at 0.8 0 0) (size 0.8 0.8) (layers "F.Cu") (net "GND"))
  )
  (footprint "XTAL" (layer "F.Cu") (at {} {} 0)
    (property "Reference" "Y1" (at 0 0 0))
    (property "Value" "16MHz" (at 0 0 0))
    (fp_rect (start -1.5 -1.5) (end 1.5 1.5) (layer "F.CrtYd"))
    (pad "1" smd rect (at 0 -0.8 0) (size 0.6 0.6) (layers "F.Cu") (net "XIN"))
    (pad "2" smd rect (at 0 0.8 0) (size 0.6 0.6) (layers "F.Cu") (net "XOUT"))
  )
)"#,
            c2_at.0, c2_at.1, y1_at.0, y1_at.1
        );
        Board::from_str(src).unwrap()
    }

    fn default_opts() -> AuditOpts {
        AuditOpts {
            ic: Some("U1".into()),
            ground: "GND".into(),
            front_mm: 2.0,
            via_search_mm: 1.2,
            track_mm: Some(0.15),
            clearance_mm: Some(0.15),
            via_mm: Some(0.6),
            edge_mm: Some(0.3),
            chain: vec![],
            rf_track_mm: None,
            ties: vec![],
            route_check: true,
            escape: vec![],
            no_escape: vec![],
            group: vec![],
            lift: vec![],
            radius_mm: 2.0,
            step_mm: 0.25,
            max_orders: 6,
            top: 2,
        }
    }

    #[test]
    fn flags_reversed_decoupler_and_blocked_front() {
        // C1 rotated 180 puts its GND pad towards U1.1 (VDD); C2 parked directly in front of U1.2 (SIG1)
        let b = test_board(180.0, (16.5, 15.0), (25.0, 14.5));
        let rep = run(&b, Path::new("t.kicad_pcb"), &default_opts()).unwrap();
        assert_eq!(rep.summary.wrong_orientation, 1);
        assert!(rep.ics[0].pins.iter().any(|p| p.pin == "1" && p.ground_pad_faces_pin));
        assert!(rep.ics[0].blocked_fronts.iter().any(|f| f.pin == "2"));
        assert_eq!(rep.summary.unreachable_gnd_vias, 0);
        // Y1 sits symmetric between XIN (y=14) and XOUT (y=15) when centred at y=14.5
        let pair = rep.ics[0].pairs.iter().find(|p| p.reference == "Y1").unwrap();
        assert!(pair.diff_mm < 0.05, "expected symmetric crystal, got {}", pair.diff_mm);
    }

    #[test]
    fn good_orientation_passes_and_group_search_places_part() {
        // C1 at 0 deg puts VDD pad towards U1.1; C2 moved out of the way
        let b = test_board(0.0, (5.0, 5.0), (25.0, 14.5));
        let mut opts = default_opts();
        opts.group = vec!["C1:1".into()];
        let rep = run(&b, Path::new("t.kicad_pcb"), &opts).unwrap();
        assert_eq!(rep.summary.wrong_orientation, 0);
        assert_eq!(rep.summary.blocked_fronts, 0);
        assert_eq!(rep.summary.local_route_ok, Some(true));
        let gs = rep.ics[0].group_search.as_ref().unwrap();
        assert!(!gs.candidates.is_empty());
        assert!(gs.candidates[0].worst_weighted_gap_mm < 1.5);
    }
}
