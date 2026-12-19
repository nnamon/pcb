//! Deterministic PathFinder (negotiated-congestion rip-up-and-reroute) engine for `pcb shove`.
//!
//! When Pass 1 (clean grid route) and Pass 2 (local geometric push-and-shove) leave open nets
//! blocked by dense multi-track bundles or topological crossings, Pass 3 runs McMurchie-Ebeling
//! negotiated congestion on a fixed fine grid (0.05 mm pitch, snapped to 0.05 mm multiples so
//! 0.80 mm BGA channels stay aligned).
//!
//! Immutable copper (pads, holes, arcs, keep-outs, board edge, locked copper without `--unlock`,
//! `in_pad` BGA escape vias, and `class = "critical"` nets) is painted into reference-counted
//! hard-obstacle maps and is never crossed or ripped. Unlocked non-critical nets are painted into
//! soft occupancy maps and pulled into the negotiation set lazily only when collided with, up to
//! `--max-shoved-nets`. Every converged solution is verified with exact floating-point clearance
//! checks (`Scene::track_hits` and `Scene::via_hits`) before emitting `pcb edit` operations.

use crate::length::{dist, JOIN_MM, P};
use crate::route::{in_pad, point_in_poly, point_seg_dist};
use crate::shove::{poly_dist, seg_bb, simplify_poly, Anchor, Hit, MTrack, MVia, RoutedNet, Scene, Shover};
use crate::tune::round6;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

const BASE_PITCH: f64 = 0.05;
const MAX_CELLS_PER_LAYER: usize = 3_500_000;
const MAX_ITERS: usize = 60;
const MAX_EXPANSIONS: usize = 200_000;
const CLEAN_EXPANSIONS: usize = 80_000;
const HEUR_WEIGHT: f32 = 1.95;
const GREEDY_HEUR_WEIGHT: f32 = 4.50;
const FAST_HEUR_WEIGHT: f32 = 12.0;
const VIA_COST: f32 = 0.85;
const HIST_CAP: f32 = 12.0;

/// One routed span's geometry (segments and vias) produced by PathFinder for a net.
#[derive(Clone, Default)]
struct TrialRoute {
    tracks: Vec<(usize, P, P)>,
    vias: Vec<P>,
    /// Inflated clearance halo cells stamped into `occ_trk` / `occ_via`.
    trk_cells: Vec<usize>,
    via_cells: Vec<usize>,
    /// Centerline cells checked for true overlap (`occ > 1` on center means another net's halo hits our centerline).
    center_trk: Vec<usize>,
    center_via: Vec<usize>,
    connected: bool,
    after_islands: usize,
}

#[derive(Copy, Clone)]
struct PfState {
    f: f32,
    g: f32,
    node: u32,
}

impl PartialEq for PfState {
    fn eq(&self, other: &Self) -> bool {
        self.f.to_bits() == other.f.to_bits() && self.node == other.node
    }
}
impl Eq for PfState {}
impl Ord for PfState {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.total_cmp(&self.f).then_with(|| self.node.cmp(&other.node))
    }
}
impl PartialOrd for PfState {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct PfGrid {
    x0: f64,
    y0: f64,
    pitch: f64,
    nx: usize,
    ny: usize,
    ncell: usize,
    layers: Vec<usize>,
    base_hw: f64,
    clr: f64,
    vr: f64,
    hr: f64,
    snap_eps: f64,
    /// Reference-counted fixed track obstacles per routed layer (`nl * ncell`).
    fixed_trk: Vec<u16>,
    /// Reference-counted fixed through-via obstacles (`ncell`).
    fixed_via: Vec<u16>,
    /// Soft occupancy count of unlocked/negotiated nets per routed layer (`nl * ncell`).
    occ_trk: Vec<u16>,
    /// Soft occupancy count for through-vias (`ncell`).
    occ_via: Vec<u16>,
    /// Persistent negotiated-congestion history penalty per track cell (`nl * ncell`).
    hist_trk: Vec<f32>,
    /// Persistent negotiated-congestion history penalty per via cell (`ncell`).
    hist_via: Vec<f32>,
    /// Reusable generation-stamped A* buffers (zero allocation across searches).
    gscore: Vec<f32>,
    prev: Vec<u32>,
    stamp: Vec<u32>,
    goal_stamp: Vec<u32>,
    corridor_stamp: Vec<u32>,
    corridor_h: Vec<f32>,
    epoch: u32,
    goal_epoch: u32,
    corridor_epoch: u32,
}

impl PfGrid {
    fn new(sc: &Scene, layers: &[usize], base_hw: f64, clr: f64, via_mm: f64, drill_mm: f64, edge_mm: f64, base_h2h: f64, unlock: bool) -> Self {
        let mut pitch = BASE_PITCH;
        let mut x0 = (sc.bbox.0 / pitch).floor() * pitch;
        let mut y0 = (sc.bbox.1 / pitch).floor() * pitch;
        let mut x1 = (sc.bbox.2 / pitch).ceil() * pitch;
        let mut y1 = (sc.bbox.3 / pitch).ceil() * pitch;
        let mut nx = ((x1 - x0) / pitch).round().max(2.0) as usize + 1;
        let mut ny = ((y1 - y0) / pitch).round().max(2.0) as usize + 1;
        while nx * ny > MAX_CELLS_PER_LAYER {
            pitch *= 1.25;
            x0 = (sc.bbox.0 / pitch).floor() * pitch;
            y0 = (sc.bbox.1 / pitch).floor() * pitch;
            x1 = (sc.bbox.2 / pitch).ceil() * pitch;
            y1 = (sc.bbox.3 / pitch).ceil() * pitch;
            nx = ((x1 - x0) / pitch).round().max(2.0) as usize + 1;
            ny = ((y1 - y0) / pitch).round().max(2.0) as usize + 1;
        }
        let ncell = nx * ny;
        let nl = layers.len();
        let total = nl * ncell;
        let snap_eps = (pitch * 0.14).min(0.007);
        let vr = via_mm / 2.0;
        let hr = drill_mm / 2.0;

        let mut g = PfGrid {
            x0,
            y0,
            pitch,
            nx,
            ny,
            ncell,
            layers: layers.to_vec(),
            base_hw,
            clr,
            vr,
            hr,
            snap_eps,
            fixed_trk: vec![0; total],
            fixed_via: vec![0; ncell],
            occ_trk: vec![0; total],
            occ_via: vec![0; ncell],
            hist_trk: vec![0.0; total],
            hist_via: vec![0.0; ncell],
            gscore: vec![f32::INFINITY; total],
            prev: vec![u32::MAX; total],
            stamp: vec![0; total],
            goal_stamp: vec![0; total],
            corridor_stamp: vec![0; ncell],
            corridor_h: vec![0.0; ncell],
            epoch: 0,
            goal_epoch: 0,
            corridor_epoch: 0,
        };

        let trk_r = base_hw + clr + snap_eps;
        let via_r = vr + clr + snap_eps;
        let via_lo = 0usize;
        let via_hi = sc.st.layers.len().saturating_sub(1);

        // 1. Paint all fixed pads (all nets; active net's own non-NPTH pads are unmasked during its search).
        for pad in &sc.pads {
            g.paint_pad_fixed(sc, pad, trk_r, via_r, via_lo, via_hi, false, 1);
        }
        // 2. Paint all pad drill holes into fixed_via and (when `hole_clearance_mm > clr`) fixed_trk.
        // Same-net PTH drill clearances are unmasked/remasked symmetrically in `mask_own_net`.
        let hclr = sc.hole_clearance_mm;
        for (hp, hrad, _) in &sc.pad_holes {
            let eff_h2h = sc.hole_to_hole_at(*hp, *hrad, base_h2h);
            let r_h2h = hrad + hr + eff_h2h + snap_eps;
            g.paint_disk_via_fixed(*hp, r_h2h, 1);
            if hclr > clr {
                g.paint_disk_trk_fixed(*hp, hrad + base_hw + hclr + snap_eps, 1);
            }
            if hrad + vr + hclr > hrad + hr + eff_h2h {
                g.paint_disk_via_fixed(*hp, hrad + vr + hclr + snap_eps, 1);
            }
        }
        // 3. Paint all fixed arcs (all nets).
        for arc in &sc.arcs {
            g.paint_seg_fixed(arc.a, arc.b, arc.layer, arc.width / 2.0 + trk_r, arc.width / 2.0 + via_r, via_lo, via_hi, 1);
        }
        // 4. Paint track and via keep-out rule areas.
        for (ls, poly, kbb) in &sc.track_keepouts {
            let r = base_hw + snap_eps;
            let (ix0, ix1) = g.span_x(kbb.0 - r, kbb.2 + r);
            let (iy0, iy1) = g.span_y(kbb.1 - r, kbb.3 + r);
            for j in iy0..=iy1 {
                let py = g.y0 + j as f64 * g.pitch;
                for i in ix0..=ix1 {
                    let px = g.x0 + i as f64 * g.pitch;
                    if poly_dist((px, py), poly) < r {
                        let rem = j * g.nx + i;
                        for &l in ls {
                            if let Some(li) = g.layer_pos(l) {
                                g.fixed_trk[li * g.ncell + rem] = g.fixed_trk[li * g.ncell + rem].saturating_add(1);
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
            let r = vr + snap_eps;
            let (ix0, ix1) = g.span_x(kbb.0 - r, kbb.2 + r);
            let (iy0, iy1) = g.span_y(kbb.1 - r, kbb.3 + r);
            for j in iy0..=iy1 {
                let py = g.y0 + j as f64 * g.pitch;
                for i in ix0..=ix1 {
                    let px = g.x0 + i as f64 * g.pitch;
                    if poly_dist((px, py), poly) < r {
                        let rem = j * g.nx + i;
                        g.fixed_via[rem] = g.fixed_via[rem].saturating_add(1);
                    }
                }
            }
        }
        // 5. Paint board edge clearance.
        let edge_r_t = edge_mm + base_hw + snap_eps;
        let edge_r_v = edge_mm + vr + snap_eps;
        let edge_r = edge_r_t.max(edge_r_v);
        for &(e0, e1) in &sc.edge {
            let bb = seg_bb(e0, e1, edge_r);
            let (ix0, ix1) = g.span_x(bb.0, bb.2);
            let (iy0, iy1) = g.span_y(bb.1, bb.3);
            for j in iy0..=iy1 {
                let py = g.y0 + j as f64 * g.pitch;
                for i in ix0..=ix1 {
                    let px = g.x0 + i as f64 * g.pitch;
                    let d = point_seg_dist((px, py), e0, e1);
                    let rem = j * g.nx + i;
                    if d < edge_r_t {
                        for li in 0..nl {
                            g.fixed_trk[li * g.ncell + rem] = g.fixed_trk[li * g.ncell + rem].saturating_add(1);
                        }
                    }
                    if d < edge_r_v {
                        g.fixed_via[rem] = g.fixed_via[rem].saturating_add(1);
                    }
                }
            }
        }
        // 6. Paint existing tracks: immutable -> fixed, movable -> occ.
        for (tid, t) in sc.tracks.iter().enumerate() {
            if !t.alive {
                continue;
            }
            if sc.is_track_movable(tid, unlock) {
                g.paint_track_occ(t, 1);
            } else {
                g.paint_seg_fixed(t.a, t.b, t.layer, t.width / 2.0 + trk_r, t.width / 2.0 + via_r, via_lo, via_hi, 1);
            }
        }
        // 7. Paint existing vias: immutable (locked/critical/in_pad) -> fixed, movable -> occ.
        for (vid, v) in sc.vias.iter().enumerate() {
            if !v.alive {
                continue;
            }
            if sc.is_via_movable(vid, unlock) {
                g.paint_via_occ(sc, v, base_h2h, 1);
            } else {
                g.paint_via_fixed(sc, v, base_h2h, 1);
            }
        }

        g
    }

    #[inline]
    fn layer_pos(&self, board_layer: usize) -> Option<usize> {
        self.layers.iter().position(|&l| l == board_layer)
    }

    #[inline]
    fn xy(&self, i: usize, j: usize) -> P {
        (self.x0 + i as f64 * self.pitch, self.y0 + j as f64 * self.pitch)
    }

    #[inline]
    fn ij(&self, p: P) -> (usize, usize) {
        let i = ((p.0 - self.x0) / self.pitch).round().clamp(0.0, (self.nx - 1) as f64) as usize;
        let j = ((p.1 - self.y0) / self.pitch).round().clamp(0.0, (self.ny - 1) as f64) as usize;
        (i, j)
    }

    #[inline]
    fn span_x(&self, lo: f64, hi: f64) -> (usize, usize) {
        let a = ((lo - self.x0) / self.pitch).floor().max(0.0) as usize;
        let b = ((hi - self.x0) / self.pitch).ceil().max(0.0) as usize;
        (a.min(self.nx - 1), b.min(self.nx - 1))
    }

    #[inline]
    fn span_y(&self, lo: f64, hi: f64) -> (usize, usize) {
        let a = ((lo - self.y0) / self.pitch).floor().max(0.0) as usize;
        let b = ((hi - self.y0) / self.pitch).ceil().max(0.0) as usize;
        (a.min(self.ny - 1), b.min(self.ny - 1))
    }

    #[inline]
    fn adj(buf: &mut [u16], idx: usize, delta: i32) {
        if delta > 0 {
            buf[idx] = buf[idx].saturating_add(delta as u16);
        } else {
            buf[idx] = buf[idx].saturating_sub((-delta) as u16);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_pad_fixed(&mut self, sc: &Scene, pad: &crate::shove::FixedPad, trk_r: f64, via_r: f64, via_lo: usize, via_hi: usize, keep_smd_via: bool, delta: i32) {
        let bb = pad.bbox;
        let reach = trk_r.max(via_r);
        let (ix0, ix1) = self.span_x(bb.0 - reach, bb.2 + reach);
        let (iy0, iy1) = self.span_y(bb.1 - reach, bb.3 + reach);
        let pad_on_via = pad.layers.iter().any(|&l| via_lo <= l && l <= via_hi);
        let bp = &sc.b.footprints[pad.fp].pads[pad.pad];
        let is_smd = !pad.is_npth && bp.kind == "smd";
        for j in iy0..=iy1 {
            let py = self.y0 + j as f64 * self.pitch;
            for i in ix0..=ix1 {
                let px = self.x0 + i as f64 * self.pitch;
                let d = pad.shape.to_point((px, py));
                let rem = j * self.nx + i;
                if d < trk_r {
                    for &pl in &pad.layers {
                        if let Some(li) = self.layer_pos(pl) {
                            Self::adj(&mut self.fixed_trk, li * self.ncell + rem, delta);
                        }
                    }
                }
                if pad_on_via && d < via_r {
                    // When unmasking/restoring a net's own SMD pad (`keep_smd_via`), skip cells
                    // inside the pad symmetrically for both `-1` and `+1` so `fixed_via` stays
                    // blocked against via-in-pad without leaking reference counts.
                    if keep_smd_via && is_smd && in_pad(bp, (px, py)) {
                        continue;
                    }
                    Self::adj(&mut self.fixed_via, rem, delta);
                }
            }
        }
    }

    fn paint_disk_via_fixed(&mut self, c: P, r: f64, delta: i32) {
        let (ix0, ix1) = self.span_x(c.0 - r, c.0 + r);
        let (iy0, iy1) = self.span_y(c.1 - r, c.1 + r);
        let r2 = r * r;
        for j in iy0..=iy1 {
            let dy = self.y0 + j as f64 * self.pitch - c.1;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let dx = self.x0 + i as f64 * self.pitch - c.0;
                if dx * dx + dy * dy < r2 {
                    Self::adj(&mut self.fixed_via, row + i, delta);
                }
            }
        }
    }

    fn paint_disk_trk_fixed(&mut self, c: P, r: f64, delta: i32) {
        let (ix0, ix1) = self.span_x(c.0 - r, c.0 + r);
        let (iy0, iy1) = self.span_y(c.1 - r, c.1 + r);
        let r2 = r * r;
        let nl = self.layers.len();
        for j in iy0..=iy1 {
            let dy = self.y0 + j as f64 * self.pitch - c.1;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let dx = self.x0 + i as f64 * self.pitch - c.0;
                if dx * dx + dy * dy < r2 {
                    for li in 0..nl {
                        Self::adj(&mut self.fixed_trk, li * self.ncell + row + i, delta);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_seg_fixed(&mut self, a: P, b: P, layer: usize, r_t: f64, r_v: f64, via_lo: usize, via_hi: usize, delta: i32) {
        let r = r_t.max(r_v);
        let bb = seg_bb(a, b, r);
        let (ix0, ix1) = self.span_x(bb.0, bb.2);
        let (iy0, iy1) = self.span_y(bb.1, bb.3);
        let li_opt = self.layer_pos(layer);
        let on_via = via_lo <= layer && layer <= via_hi;
        for j in iy0..=iy1 {
            let py = self.y0 + j as f64 * self.pitch;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let px = self.x0 + i as f64 * self.pitch;
                let d = point_seg_dist((px, py), a, b);
                if let Some(li) = li_opt
                    && d < r_t
                {
                    Self::adj(&mut self.fixed_trk, li * self.ncell + row + i, delta);
                }
                if on_via && d < r_v {
                    Self::adj(&mut self.fixed_via, row + i, delta);
                }
            }
        }
    }

    fn paint_via_fixed(&mut self, sc: &Scene, v: &MVia, base_h2h: f64, delta: i32) {
        let trk_r = self.base_hw + self.clr + self.snap_eps;
        let via_r = self.vr + self.clr + self.snap_eps;
        let hclr = sc.hole_clearance_mm;
        let eff_h2h = sc.hole_to_hole_at((v.x, v.y), v.size / 2.0, base_h2h);
        let r_t = (v.size / 2.0 + trk_r).max(v.drill / 2.0 + self.base_hw + hclr + self.snap_eps);
        let r_v = (v.size / 2.0 + via_r)
            .max(v.drill / 2.0 + self.hr + eff_h2h + self.snap_eps)
            .max(v.drill / 2.0 + self.vr + hclr + self.snap_eps)
            .max(v.size / 2.0 + self.hr + hclr + self.snap_eps);
        let r = r_t.max(r_v);
        let (ix0, ix1) = self.span_x(v.x - r, v.x + r);
        let (iy0, iy1) = self.span_y(v.y - r, v.y + r);
        for j in iy0..=iy1 {
            let dy = self.y0 + j as f64 * self.pitch - v.y;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let dx = self.x0 + i as f64 * self.pitch - v.x;
                let d = (dx * dx + dy * dy).sqrt();
                if d < r_t {
                    for l in v.lo..=v.hi {
                        if let Some(li) = self.layer_pos(l) {
                            Self::adj(&mut self.fixed_trk, li * self.ncell + row + i, delta);
                        }
                    }
                }
                if d < r_v {
                    Self::adj(&mut self.fixed_via, row + i, delta);
                }
            }
        }
    }

    /// Paint or unpaint an unlocked track's soft occupancy into `occ_trk` and `occ_via`.
    fn paint_track_occ(&mut self, t: &MTrack, delta: i32) {
        let trk_r = t.width / 2.0 + self.base_hw + self.clr + self.snap_eps;
        let via_r = t.width / 2.0 + self.vr + self.clr + self.snap_eps;
        let r = trk_r.max(via_r);
        let bb = seg_bb(t.a, t.b, r);
        let (ix0, ix1) = self.span_x(bb.0, bb.2);
        let (iy0, iy1) = self.span_y(bb.1, bb.3);
        let li_opt = self.layer_pos(t.layer);
        for j in iy0..=iy1 {
            let py = self.y0 + j as f64 * self.pitch;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let px = self.x0 + i as f64 * self.pitch;
                let d = point_seg_dist((px, py), t.a, t.b);
                if let Some(li) = li_opt
                    && d < trk_r
                {
                    Self::adj(&mut self.occ_trk, li * self.ncell + row + i, delta);
                }
                if d < via_r {
                    Self::adj(&mut self.occ_via, row + i, delta);
                }
            }
        }
    }

    /// Paint or unpaint an unlocked via's soft occupancy into `occ_trk` and `occ_via`.
    fn paint_via_occ(&mut self, sc: &Scene, v: &MVia, base_h2h: f64, delta: i32) {
        let hclr = sc.hole_clearance_mm;
        let trk_r = (v.size / 2.0 + self.base_hw + self.clr + self.snap_eps).max(v.drill / 2.0 + self.base_hw + hclr + self.snap_eps);
        let via_r = v.size / 2.0 + self.vr + self.clr + self.snap_eps;
        let eff_h2h = sc.hole_to_hole_at((v.x, v.y), v.size / 2.0, base_h2h);
        let r_v = via_r
            .max(v.drill / 2.0 + self.hr + eff_h2h + self.snap_eps)
            .max(v.drill / 2.0 + self.vr + hclr + self.snap_eps)
            .max(v.size / 2.0 + self.hr + hclr + self.snap_eps);
        let r = trk_r.max(r_v);
        let (ix0, ix1) = self.span_x(v.x - r, v.x + r);
        let (iy0, iy1) = self.span_y(v.y - r, v.y + r);
        for j in iy0..=iy1 {
            let dy = self.y0 + j as f64 * self.pitch - v.y;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let dx = self.x0 + i as f64 * self.pitch - v.x;
                let d = (dx * dx + dy * dy).sqrt();
                if d < trk_r {
                    for l in v.lo..=v.hi {
                        if let Some(li) = self.layer_pos(l) {
                            Self::adj(&mut self.occ_trk, li * self.ncell + row + i, delta);
                        }
                    }
                }
                if d < r_v {
                    Self::adj(&mut self.occ_via, row + i, delta);
                }
            }
        }
    }

    /// Collect and stamp unique occupancy halo cells and centerline cells for a trial route.
    fn stamp_trial_route(&mut self, sc: &Scene, route: &mut TrialRoute, width: f64, via_mm: f64, drill_mm: f64, base_h2h: f64) {
        let mut trk_cells: Vec<usize> = Vec::with_capacity(route.tracks.len() * 64);
        let mut via_cells: Vec<usize> = Vec::with_capacity(route.tracks.len() * 48 + route.vias.len() * 128);
        let mut center_trk: Vec<usize> = Vec::with_capacity(route.tracks.len() * 16);
        let mut center_via: Vec<usize> = Vec::with_capacity(route.vias.len());
        let trk_r = width / 2.0 + self.base_hw + self.clr + self.snap_eps;
        let via_r_seg = width / 2.0 + self.vr + self.clr + self.snap_eps;
        for &(layer, a, b) in &route.tracks {
            if let Some(li) = self.layer_pos(layer) {
                let steps = (dist(a, b) / (self.pitch * 0.75)).ceil().max(1.0) as usize;
                for s in 0..=steps {
                    let t = s as f64 / steps as f64;
                    let (i, j) = self.ij((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                    center_trk.push(li * self.ncell + j * self.nx + i);
                }
            }
            let r = trk_r.max(via_r_seg);
            let bb = seg_bb(a, b, r);
            let (ix0, ix1) = self.span_x(bb.0, bb.2);
            let (iy0, iy1) = self.span_y(bb.1, bb.3);
            let li_opt = self.layer_pos(layer);
            for j in iy0..=iy1 {
                let py = self.y0 + j as f64 * self.pitch;
                let row = j * self.nx;
                for i in ix0..=ix1 {
                    let px = self.x0 + i as f64 * self.pitch;
                    let d = point_seg_dist((px, py), a, b);
                    if let Some(li) = li_opt
                        && d < trk_r
                    {
                        trk_cells.push(li * self.ncell + row + i);
                    }
                    if d < via_r_seg {
                        via_cells.push(row + i);
                    }
                }
            }
        }
        let hclr = sc.hole_clearance_mm;
        let v_trk_r = (via_mm / 2.0 + self.base_hw + self.clr + self.snap_eps).max(drill_mm / 2.0 + self.base_hw + hclr + self.snap_eps);
        let v_via_r = via_mm / 2.0 + self.vr + self.clr + self.snap_eps;
        for &vp in &route.vias {
            let (vi, vj) = self.ij(vp);
            center_via.push(vj * self.nx + vi);
            let eff_h2h = sc.hole_to_hole_at(vp, via_mm / 2.0, base_h2h);
            let r_v = v_via_r
                .max(drill_mm / 2.0 + self.hr + eff_h2h + self.snap_eps)
                .max(drill_mm / 2.0 + self.vr + hclr + self.snap_eps)
                .max(via_mm / 2.0 + self.hr + hclr + self.snap_eps);
            let r = v_trk_r.max(r_v);
            let (ix0, ix1) = self.span_x(vp.0 - r, vp.0 + r);
            let (iy0, iy1) = self.span_y(vp.1 - r, vp.1 + r);
            for j in iy0..=iy1 {
                let dy = self.y0 + j as f64 * self.pitch - vp.1;
                let row = j * self.nx;
                for i in ix0..=ix1 {
                    let dx = self.x0 + i as f64 * self.pitch - vp.0;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d < v_trk_r {
                        for li in 0..self.layers.len() {
                            trk_cells.push(li * self.ncell + row + i);
                        }
                    }
                    if d < r_v {
                        via_cells.push(row + i);
                    }
                }
            }
        }
        trk_cells.sort_unstable();
        trk_cells.dedup();
        via_cells.sort_unstable();
        via_cells.dedup();
        center_trk.sort_unstable();
        center_trk.dedup();
        center_via.sort_unstable();
        center_via.dedup();
        for &idx in &trk_cells {
            self.occ_trk[idx] = self.occ_trk[idx].saturating_add(1);
        }
        for &idx in &via_cells {
            self.occ_via[idx] = self.occ_via[idx].saturating_add(1);
        }
        route.trk_cells = trk_cells;
        route.via_cells = via_cells;
        route.center_trk = center_trk;
        route.center_via = center_via;
    }

    fn unstamp_trial_route(&mut self, route: &TrialRoute) {
        for &idx in &route.trk_cells {
            self.occ_trk[idx] = self.occ_trk[idx].saturating_sub(1);
        }
        for &idx in &route.via_cells {
            self.occ_via[idx] = self.occ_via[idx].saturating_sub(1);
        }
    }

    /// Temporarily unmask (`delta = -1`) or restore (`delta = +1`) `net`'s own pads, arcs,
    /// locked/in-pad vias, and existing alive tracks/vias so `net` can connect to its own copper
    /// without colliding with itself. Same-net SMD pads stay blocked in `fixed_via` and same-net
    /// via holes stay blocked in `fixed_via` at `hole_to_hole`.
    fn mask_own_net(&mut self, sc: &Scene, net: &str, base_h2h: f64, unlock: bool, delta: i32) {
        let trk_r = self.base_hw + self.clr + self.snap_eps;
        let via_r = self.vr + self.clr + self.snap_eps;
        let via_lo = 0usize;
        let via_hi = sc.st.layers.len().saturating_sub(1);
        for pad in &sc.pads {
            if !pad.is_npth && pad.net == net {
                self.paint_pad_fixed(sc, pad, trk_r, via_r, via_lo, via_hi, true, delta);
            }
        }
        let hclr = sc.hole_clearance_mm;
        for (hp, hrad, hnet) in &sc.pad_holes {
            if !hnet.is_empty() && hnet == net {
                let eff_h2h = sc.hole_to_hole_at(*hp, *hrad, base_h2h);
                if hclr > self.clr {
                    self.paint_disk_trk_fixed(*hp, hrad + self.base_hw + hclr + self.snap_eps, delta);
                }
                if hrad + self.vr + hclr > hrad + self.hr + eff_h2h {
                    self.paint_disk_via_fixed(*hp, hrad + self.vr + hclr + self.snap_eps, delta);
                }
            }
        }
        for arc in &sc.arcs {
            if arc.net == net {
                self.paint_seg_fixed(arc.a, arc.b, arc.layer, arc.width / 2.0 + trk_r, arc.width / 2.0 + via_r, via_lo, via_hi, delta);
            }
        }
        for (tid, t) in sc.tracks.iter().enumerate() {
            if !t.alive || t.net != net {
                continue;
            }
            if sc.is_track_movable(tid, unlock) {
                self.paint_track_occ(t, delta);
            } else {
                self.paint_seg_fixed(t.a, t.b, t.layer, t.width / 2.0 + trk_r, t.width / 2.0 + via_r, via_lo, via_hi, delta);
            }
        }
        for (vid, v) in sc.vias.iter().enumerate() {
            if !v.alive || v.net != net {
                continue;
            }
            if sc.is_via_movable(vid, unlock) {
                // Only unmask track copper of own via; keep hole-to-hole in fixed_via/occ_via.
                self.paint_via_occ(sc, v, base_h2h, delta);
                // Keep hole-to-hole protection against own via hole in fixed_via while searching.
                let eff_h2h = sc.hole_to_hole_at((v.x, v.y), v.size / 2.0, base_h2h);
                self.paint_disk_via_fixed((v.x, v.y), v.drill / 2.0 + self.hr + eff_h2h + self.snap_eps, -delta);
            } else {
                // Unmask track copper (and drill halo) of own locked/in_pad via; keep its hole-to-hole disk in fixed_via.
                let r_t = (v.size / 2.0 + trk_r).max(v.drill / 2.0 + self.base_hw + hclr + self.snap_eps);
                let (ix0, ix1) = self.span_x(v.x - r_t, v.x + r_t);
                let (iy0, iy1) = self.span_y(v.y - r_t, v.y + r_t);
                let r2 = r_t * r_t;
                for j in iy0..=iy1 {
                    let dy = self.y0 + j as f64 * self.pitch - v.y;
                    let row = j * self.nx;
                    for i in ix0..=ix1 {
                        let dx = self.x0 + i as f64 * self.pitch - v.x;
                        if dx * dx + dy * dy < r2 {
                            for l in v.lo..=v.hi {
                                if let Some(li) = self.layer_pos(l) {
                                    Self::adj(&mut self.fixed_trk, li * self.ncell + row + i, delta);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn bump_history_disk(&mut self, p: P, layer: Option<usize>, radius: f64, amount: f32) {
        let (ix0, ix1) = self.span_x(p.0 - radius, p.0 + radius);
        let (iy0, iy1) = self.span_y(p.1 - radius, p.1 + radius);
        let r2 = radius * radius;
        for j in iy0..=iy1 {
            let dy = self.y0 + j as f64 * self.pitch - p.1;
            let row = j * self.nx;
            for i in ix0..=ix1 {
                let dx = self.x0 + i as f64 * self.pitch - p.0;
                if dx * dx + dy * dy <= r2 {
                    let rem = row + i;
                    if let Some(l) = layer {
                        if let Some(li) = self.layer_pos(l) {
                            let idx = li * self.ncell + rem;
                            self.hist_trk[idx] = (self.hist_trk[idx] + amount).min(HIST_CAP);
                        }
                    } else {
                        self.hist_via[rem] = (self.hist_via[rem] + amount).min(HIST_CAP);
                    }
                }
            }
        }
    }

    /// Check if cell `(li, i, j)` is free of fixed obstacles (with optional extra radius for wider nets).
    #[inline]
    fn cell_fixed(&self, li: usize, i: usize, j: usize, extra: isize) -> bool {
        if extra <= 0 {
            return self.fixed_trk[li * self.ncell + j * self.nx + i] > 0;
        }
        let base = li * self.ncell;
        for dj in -extra..=extra {
            let nj = j as isize + dj;
            if nj < 0 || nj as usize >= self.ny {
                return true;
            }
            let row = base + nj as usize * self.nx;
            for di in -extra..=extra {
                let ni = i as isize + di;
                if ni < 0 || ni as usize >= self.nx {
                    return true;
                }
                if self.fixed_trk[row + ni as usize] > 0 {
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    fn cell_occ_hist(&self, li: usize, i: usize, j: usize, extra: isize) -> (u16, f32) {
        let idx = li * self.ncell + j * self.nx + i;
        if extra <= 0 {
            return (self.occ_trk[idx], self.hist_trk[idx]);
        }
        let mut mo = self.occ_trk[idx];
        let mut mh = self.hist_trk[idx];
        let base = li * self.ncell;
        for dj in -extra..=extra {
            let nj = j as isize + dj;
            if nj < 0 || nj as usize >= self.ny {
                continue;
            }
            let row = base + nj as usize * self.nx;
            for di in -extra..=extra {
                let ni = i as isize + di;
                if ni < 0 || ni as usize >= self.nx {
                    continue;
                }
                let k = row + ni as usize;
                mo = mo.max(self.occ_trk[k]);
                mh = mh.max(self.hist_trk[k]);
            }
        }
        (mo, mh)
    }

    /// Weighted A* octile search with PathFinder congestion costs, bounded by an optional grid box `(ix0, iy0, ix1, iy1)`.
    #[allow(clippy::too_many_arguments)]
    fn search_bounded(
        &mut self,
        starts: &[(usize, (usize, usize))],
        goals: &[(usize, (usize, usize))],
        hw: f64,
        pres_fac: f32,
        allow_occ: bool,
        heur_w: f32,
        max_exp: usize,
        bounds: (usize, usize, usize, usize),
        use_corridor: bool,
    ) -> Option<Vec<(usize, (usize, usize))>> {
        if starts.is_empty() || goals.is_empty() {
            return None;
        }
        let (bix0, biy0, bix1, biy1) = bounds;
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
        self.goal_epoch = self.goal_epoch.wrapping_add(1);
        if self.goal_epoch == 0 {
            self.goal_stamp.fill(0);
            self.goal_epoch = 1;
        }
        let ep = self.epoch;
        let gep = self.goal_epoch;
        let nl = self.layers.len();
        let nx = self.nx;
        let ncell = self.ncell;
        let extra = if hw > self.base_hw + 1e-6 { ((hw - self.base_hw) / self.pitch).ceil() as isize } else { 0 };

        let mut all_goal_ij: Vec<(usize, usize)> = Vec::with_capacity(goals.len());
        let mut goal_layers_mask: u32 = 0;
        for &(li, (gi, gj)) in goals {
            let n = li * ncell + gj * nx + gi;
            self.goal_stamp[n] = gep;
            all_goal_ij.push((gi, gj));
            if li < 32 {
                goal_layers_mask |= 1u32 << li;
            }
        }
        all_goal_ij.sort_unstable();
        all_goal_ij.dedup();
        // Keep a compact representative goal set for fast O(1)/O(few) octile heuristic, while
        // preserving the full deduped goal coordinates for `near_terminal`.
        let heur_goal_ij: Vec<(usize, usize)> = if all_goal_ij.len() > 16 {
            let step = (all_goal_ij.len() / 16).max(1);
            all_goal_ij.iter().copied().step_by(step).collect()
        } else {
            all_goal_ij.clone()
        };
        let pitch_f = self.pitch as f32;
        let cor_ep = self.corridor_epoch;
        let heur = |li: usize, i: usize, j: usize| -> f32 {
            let layer_pen = if li < 32 && (goal_layers_mask & (1u32 << li)) == 0 { VIA_COST } else { 0.0 };
            if use_corridor {
                let rem = j * nx + i;
                if self.corridor_stamp[rem] == cor_ep {
                    return self.corridor_h[rem] + layer_pen;
                }
            }
            let mut best = f32::INFINITY;
            for &(gi, gj) in &heur_goal_ij {
                let dx = i.abs_diff(gi) as f32;
                let dy = j.abs_diff(gj) as f32;
                let oct = dx.max(dy) + 0.414_213_56 * dx.min(dy);
                if oct < best {
                    best = oct;
                }
            }
            best * pitch_f + layer_pen
        };

        let mut start_ij: Vec<(usize, usize)> = Vec::with_capacity(starts.len());
        let mut heap = BinaryHeap::new();
        for &(li, (si, sj)) in starts {
            let n = li * ncell + sj * nx + si;
            self.stamp[n] = ep;
            self.gscore[n] = 0.0;
            self.prev[n] = u32::MAX;
            start_ij.push((si, sj));
            heap.push(PfState { f: heur_w * heur(li, si, sj), g: 0.0, node: n as u32 });
        }
        start_ij.sort_unstable();
        start_ij.dedup();
        let near_terminal = |i: usize, j: usize| -> bool {
            start_ij.iter().any(|&(si, sj)| i.abs_diff(si) <= 1 && j.abs_diff(sj) <= 1)
                || all_goal_ij.iter().any(|&(gi, gj)| i.abs_diff(gi) <= 1 && j.abs_diff(gj) <= 1)
        };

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

        let mut reached: Option<usize> = None;
        let mut expansions = 0usize;
        while let Some(PfState { g, node, .. }) = heap.pop() {
            let u = node as usize;
            if g > self.gscore[u] + 1e-6 {
                continue;
            }
            if self.goal_stamp[u] == gep {
                reached = Some(u);
                break;
            }
            expansions += 1;
            if expansions > max_exp {
                break;
            }
            let li = u / ncell;
            let rem = u % ncell;
            let j = rem / nx;
            let i = rem % nx;

            for (di, dj, mul) in DIRS {
                let (ni, nj) = (i as isize + di, j as isize + dj);
                if ni < bix0 as isize || nj < biy0 as isize || ni as usize > bix1 || nj as usize > biy1 {
                    continue;
                }
                let (ni, nj) = (ni as usize, nj as usize);
                let nrem = nj * nx + ni;
                let v = li * ncell + nrem;
                let is_goal = self.goal_stamp[v] == gep;
                if use_corridor && !is_goal && self.corridor_stamp[nrem] != self.corridor_epoch {
                    continue;
                }
                let fixed_hit = !is_goal && self.cell_fixed(li, ni, nj, extra);
                if fixed_hit && !near_terminal(ni, nj) {
                    continue;
                }
                let (o, h) = if is_goal { (0, 0.0) } else { self.cell_occ_hist(li, ni, nj, extra) };
                if o > 0 && !allow_occ {
                    continue;
                }
                let step_d = pitch_f * mul;
                // Textbook McMurchie-Ebeling PathFinder cost, capped per step so large history/present
                // products still outweigh local detours without blinding A*'s heuristic.
                let fixed_pen = if fixed_hit { 6.0 + h * 4.0 } else { 0.0 };
                let mult = ((1.0 + h) * (1.0 + pres_fac * (o as f32))).min(48.0);
                let cong = step_d * mult + fixed_pen;
                let ng = g + cong;
                if self.stamp[v] != ep || ng < self.gscore[v] {
                    self.stamp[v] = ep;
                    self.gscore[v] = ng;
                    self.prev[v] = node;
                    heap.push(PfState { f: ng + heur_w * heur(li, ni, nj), g: ng, node: v as u32 });
                }
            }

            if nl > 1 && self.fixed_via[rem] == 0 {
                let vo = self.occ_via[rem];
                if vo == 0 || allow_occ {
                    let vh = self.hist_via[rem];
                    let vcost = VIA_COST * (1.0 + vh * 0.5) * (1.0 + pres_fac * 0.6 * (vo as f32));
                    for nli in 0..nl {
                        if nli == li {
                            continue;
                        }
                        let v = nli * ncell + rem;
                        let is_goal = self.goal_stamp[v] == gep;
                        if !is_goal && self.cell_fixed(nli, i, j, extra) {
                            continue;
                        }
                        let (to, th) = if is_goal { (0, 0.0) } else { self.cell_occ_hist(nli, i, j, extra) };
                        if to > 0 && !allow_occ {
                            continue;
                        }
                        let tcost = if to == 0 { 0.0 } else { 0.35 * pres_fac * (to as f32) * (1.0 + th) };
                        let ng = g + vcost + tcost;
                        if self.stamp[v] != ep || ng < self.gscore[v] {
                            self.stamp[v] = ep;
                            self.gscore[v] = ng;
                            self.prev[v] = node;
                            heap.push(PfState { f: ng + heur_w * heur(nli, i, j), g: ng, node: v as u32 });
                        }
                    }
                }
            }
        }

        let end = reached?;
        let mut path = vec![];
        let mut cur = end;
        loop {
            let li = cur / ncell;
            let rem = cur % ncell;
            path.push((li, (rem % nx, rem / nx)));
            let p = self.prev[cur];
            if p == u32::MAX {
                break;
            }
            cur = p as usize;
        }
        path.reverse();
        Some(path)
    }

    /// Coarse-to-fine global corridor finder: runs a 4x coarser (0.20 mm) congestion-aware A* across
    /// the full board (16x fewer states, routing around large concave obstacles like BGAs and DDR
    /// buses) and stamps a ±1.5 mm tube around the coarse route into `corridor_stamp`.
    fn build_coarse_corridor(
        &mut self,
        starts: &[(usize, (usize, usize))],
        goals: &[(usize, (usize, usize))],
        pres_fac: f32,
        allow_occ: bool,
    ) -> bool {
        const S: usize = 4;
        let cnx = self.nx.div_ceil(S);
        let cny = self.ny.div_ceil(S);
        let cncell = cnx * cny;
        let nl = self.layers.len();
        let ctotal = nl * cncell;

        // Lazy per-tile cache (0 = uncomputed, 1 = blocked, 2 = passable) so each 4x4 fine block is
        // scanned at most once across the entire coarse search instead of once per incoming edge.
        let mut trk_state = vec![0u8; ctotal];
        let mut trk_occ = vec![0u16; ctotal];
        let mut trk_hist = vec![0.0f32; ctotal];
        let mut via_state = vec![0u8; cncell];
        let mut via_occ = vec![0u16; cncell];
        let mut via_hist = vec![0.0f32; cncell];

        let mut tile_trk = |li: usize, ci: usize, cj: usize| -> Option<(u16, f32)> {
            let idx = li * cncell + cj * cnx + ci;
            match trk_state[idx] {
                2 => return Some((trk_occ[idx], trk_hist[idx])),
                1 => return None,
                _ => {}
            }
            let x0 = ci * S;
            let y0 = cj * S;
            let x1 = (x0 + S).min(self.nx);
            let y1 = (y0 + S).min(self.ny);
            let base = li * self.ncell;
            let mut free_count = 0usize;
            let mut best: Option<(u16, f32)> = None;
            for j in y0..y1 {
                let row = base + j * self.nx;
                for i in x0..x1 {
                    let k = row + i;
                    if self.fixed_trk[k] == 0 {
                        free_count += 1;
                        let o = self.occ_trk[k];
                        let h = self.hist_trk[k];
                        best = match best {
                            None => Some((o, h)),
                            Some((bo, bh)) if o < bo || (o == bo && h < bh) => Some((o, h)),
                            cur => cur,
                        };
                    }
                }
            }
            if free_count < 4 {
                best = None;
            }
            if let Some((o, h)) = best {
                trk_state[idx] = 2;
                trk_occ[idx] = o;
                trk_hist[idx] = h;
            } else {
                trk_state[idx] = 1;
            }
            best
        };
        let mut tile_via = |ci: usize, cj: usize| -> Option<(u16, f32)> {
            let idx = cj * cnx + ci;
            match via_state[idx] {
                2 => return Some((via_occ[idx], via_hist[idx])),
                1 => return None,
                _ => {}
            }
            let x0 = ci * S;
            let y0 = cj * S;
            let x1 = (x0 + S).min(self.nx);
            let y1 = (y0 + S).min(self.ny);
            let mut best: Option<(u16, f32)> = None;
            for j in y0..y1 {
                let row = j * self.nx;
                for i in x0..x1 {
                    let k = row + i;
                    if self.fixed_via[k] == 0 {
                        let o = self.occ_via[k];
                        let h = self.hist_via[k];
                        best = match best {
                            None => Some((o, h)),
                            Some((bo, bh)) if o < bo || (o == bo && h < bh) => Some((o, h)),
                            cur => cur,
                        };
                    }
                }
            }
            if let Some((o, h)) = best {
                via_state[idx] = 2;
                via_occ[idx] = o;
                via_hist[idx] = h;
            } else {
                via_state[idx] = 1;
            }
            best
        };

        let mut is_goal_c = vec![false; ctotal];
        let mut goal_cij: Vec<(usize, usize)> = vec![];
        let mut goal_layers_mask: u32 = 0;
        for &(li, (gi, gj)) in goals {
            let (ci, cj) = (gi / S, gj / S);
            is_goal_c[li * cncell + cj * cnx + ci] = true;
            goal_cij.push((ci, cj));
            if li < 32 {
                goal_layers_mask |= 1u32 << li;
            }
        }
        goal_cij.sort_unstable();
        goal_cij.dedup();
        if goal_cij.len() > 16 {
            let step = (goal_cij.len() / 16).max(1);
            goal_cij = goal_cij.into_iter().step_by(step).collect();
        }
        let cpitch = (self.pitch * S as f64) as f32;
        let heur = |li: usize, ci: usize, cj: usize| -> f32 {
            let mut best = f32::INFINITY;
            for &(gi, gj) in &goal_cij {
                let dx = ci.abs_diff(gi) as f32;
                let dy = cj.abs_diff(gj) as f32;
                let oct = dx.max(dy) + 0.414_213_56 * dx.min(dy);
                if oct < best {
                    best = oct;
                }
            }
            let lpen = if li < 32 && (goal_layers_mask & (1u32 << li)) == 0 { VIA_COST } else { 0.0 };
            best * cpitch + lpen
        };

        let mut gscore = vec![f32::INFINITY; ctotal];
        let mut prev = vec![u32::MAX; ctotal];
        let mut heap = BinaryHeap::new();
        for &(li, (si, sj)) in starts {
            let (ci, cj) = (si / S, sj / S);
            let u = li * cncell + cj * cnx + ci;
            if gscore[u] > 0.0 {
                gscore[u] = 0.0;
                heap.push(PfState { f: 1.35 * heur(li, ci, cj), g: 0.0, node: u as u32 });
            }
        }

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

        let mut reached = None;
        let mut exp = 0usize;
        while let Some(PfState { g, node, .. }) = heap.pop() {
            let u = node as usize;
            if g > gscore[u] + 1e-6 {
                continue;
            }
            if is_goal_c[u] {
                reached = Some(u);
                break;
            }
            exp += 1;
            if exp > 180_000 {
                break;
            }
            let li = u / cncell;
            let rem = u % cncell;
            let cj = rem / cnx;
            let ci = rem % cnx;

            for (di, dj, mul) in DIRS {
                let (ni, nj) = (ci as isize + di, cj as isize + dj);
                if ni < 0 || nj < 0 || ni as usize >= cnx || nj as usize >= cny {
                    continue;
                }
                let (ni, nj) = (ni as usize, nj as usize);
                let v = li * cncell + nj * cnx + ni;
                let ig = is_goal_c[v];
                let (o, h) = if ig {
                    (0, 0.0)
                } else {
                    let Some(res) = tile_trk(li, ni, nj) else {
                        continue;
                    };
                    res
                };
                if o > 0 && !allow_occ {
                    continue;
                }
                let mult = ((1.0 + h) * (1.0 + pres_fac * (o as f32))).min(48.0);
                let ng = g + cpitch * mul * mult;
                if ng < gscore[v] {
                    gscore[v] = ng;
                    prev[v] = node;
                    heap.push(PfState { f: ng + 1.35 * heur(li, ni, nj), g: ng, node: v as u32 });
                }
            }
            if nl > 1
                && let Some((vo, vh)) = tile_via(ci, cj)
                && (vo == 0 || allow_occ)
            {
                let vcost = VIA_COST * (1.0 + vh * 0.5) * (1.0 + pres_fac * 0.6 * (vo as f32));
                for nli in 0..nl {
                    if nli == li {
                        continue;
                    }
                    let v = nli * cncell + rem;
                    let ig = is_goal_c[v];
                    let (to, th) = if ig {
                        (0, 0.0)
                    } else {
                        let Some(res) = tile_trk(nli, ci, cj) else {
                            continue;
                        };
                        res
                    };
                    if to > 0 && !allow_occ {
                        continue;
                    }
                    let tcost = if to == 0 { 0.0 } else { 0.35 * pres_fac * (to as f32) * (1.0 + th) };
                    let ng = g + vcost + tcost;
                    if ng < gscore[v] {
                        gscore[v] = ng;
                        prev[v] = node;
                        heap.push(PfState { f: ng + 1.35 * heur(nli, ci, cj), g: ng, node: v as u32 });
                    }
                }
            }
        }

        let Some(end) = reached else {
            return false;
        };

        self.corridor_epoch = self.corridor_epoch.wrapping_add(1);
        if self.corridor_epoch == 0 {
            self.corridor_stamp.fill(0);
            self.corridor_epoch = 1;
        }
        let cep = self.corridor_epoch;
        let half_w = (1.5 / self.pitch).ceil() as usize;
        let mut stamp_box = |fi: usize, fj: usize, rem_d: f32| {
            let x0 = fi.saturating_sub(half_w);
            let x1 = (fi + half_w).min(self.nx - 1);
            let y0 = fj.saturating_sub(half_w);
            let y1 = (fj + half_w).min(self.ny - 1);
            for j in y0..=y1 {
                let row = j * self.nx;
                for i in x0..=x1 {
                    let idx = row + i;
                    if self.corridor_stamp[idx] != cep || rem_d < self.corridor_h[idx] {
                        self.corridor_stamp[idx] = cep;
                        self.corridor_h[idx] = rem_d;
                    }
                }
            }
        };

        // Walk backward from goal (`rem_d = 0`) to start, accumulating exact path length along the
        // coarse corridor so fine A* flows strictly downhill around concave obstacles.
        let mut cur = end;
        let mut rem_d = 0.0f32;
        let mut prev_ci_cj: Option<(usize, usize)> = None;
        loop {
            let rem = cur % cncell;
            let cj = rem / cnx;
            let ci = rem % cnx;
            if let Some((pci, pcj)) = prev_ci_cj {
                let dx = ci.abs_diff(pci) as f32;
                let dy = cj.abs_diff(pcj) as f32;
                rem_d += cpitch * (dx * dx + dy * dy).sqrt();
            }
            prev_ci_cj = Some((ci, cj));
            stamp_box((ci * S + S / 2).min(self.nx - 1), (cj * S + S / 2).min(self.ny - 1), rem_d);
            let p = prev[cur];
            if p == u32::MAX {
                break;
            }
            cur = p as usize;
        }
        for &(_, (si, sj)) in starts {
            stamp_box(si, sj, rem_d);
        }
        for &(_, (gi, gj)) in goals {
            stamp_box(gi, gj, 0.0);
        }
        true
    }

    fn search(&mut self, starts: &[(usize, (usize, usize))], goals: &[(usize, (usize, usize))], hw: f64, pres_fac: f32, allow_occ: bool) -> Option<Vec<(usize, (usize, usize))>> {
        if starts.is_empty() || goals.is_empty() {
            return None;
        }
        // First search inside a generous 16 mm padded bounding box around starts and goals so
        // A* does not waste expansions across unrelated corners of the board. If starting from the
        // open exterior fails to penetrate a tight BGA target, immediately retry in reverse
        // (escaping out of the BGA first into open space), then use hierarchical 4x coarse-to-fine
        // corridor guidance to route cleanly around large concave obstacles (BGAs / DDR buses).
        let pad = (16.0 / self.pitch).ceil() as usize;
        let mut ix0 = self.nx - 1;
        let mut iy0 = self.ny - 1;
        let mut ix1 = 0usize;
        let mut iy1 = 0usize;
        for &(_, (i, j)) in starts.iter().chain(goals.iter()) {
            ix0 = ix0.min(i);
            iy0 = iy0.min(j);
            ix1 = ix1.max(i);
            iy1 = iy1.max(j);
        }
        let b = (ix0.saturating_sub(pad), iy0.saturating_sub(pad), (ix1 + pad).min(self.nx - 1), (iy1 + pad).min(self.ny - 1));
        let full = (0, 0, self.nx - 1, self.ny - 1);
        let long_span = (ix1 - ix0).max(iy1 - iy0) > (20.0 / self.pitch) as usize;
        if !allow_occ {
            // Fast zero-overlap probe: try bounded greedy search forward and reverse, plus a
            // coarse-corridor downhill clean search for long cross-board spans.
            if let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, false, 2.0, CLEAN_EXPANSIONS, b, false) {
                return Some(p);
            }
            if let Some(mut p) = self.search_bounded(goals, starts, hw, pres_fac, false, 2.0, CLEAN_EXPANSIONS, b, false) {
                p.reverse();
                return Some(p);
            }
            if long_span
                && hw <= self.base_hw + 1e-6
                && self.build_coarse_corridor(starts, goals, pres_fac, false)
                && let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, false, 1.85, 250_000, full, true)
            {
                return Some(p);
            }
            return None;
        }
        // For long cross-board signal spans (>20 mm), run hierarchical 4x coarse-to-fine corridor
        // guidance FIRST so we immediately discover wide-open detours around BGAs/DDR3 instead of
        // burning expansions inside concave pockets.
        if long_span
            && hw <= self.base_hw + 1e-6
            && self.build_coarse_corridor(starts, goals, pres_fac, true)
            && let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, true, 1.85, 350_000, full, true)
        {
            return Some(p);
        }
        if let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, true, HEUR_WEIGHT, MAX_EXPANSIONS, b, false) {
            return Some(p);
        }
        if let Some(mut p) = self.search_bounded(goals, starts, hw, pres_fac, true, HEUR_WEIGHT, MAX_EXPANSIONS, b, false) {
            p.reverse();
            return Some(p);
        }
        if !long_span
            && hw <= self.base_hw + 1e-6
            && self.build_coarse_corridor(starts, goals, pres_fac, true)
            && let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, true, 1.85, 350_000, full, true)
        {
            return Some(p);
        }
        for &hw_f in &[GREEDY_HEUR_WEIGHT, FAST_HEUR_WEIGHT] {
            if let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, true, hw_f, MAX_EXPANSIONS + 50_000, b, false) {
                return Some(p);
            }
            if let Some(mut p) = self.search_bounded(goals, starts, hw, pres_fac, true, hw_f, MAX_EXPANSIONS + 50_000, b, false) {
                p.reverse();
                return Some(p);
            }
        }
        if b == full {
            return None;
        }
        if let Some(p) = self.search_bounded(starts, goals, hw, pres_fac, true, FAST_HEUR_WEIGHT, MAX_EXPANSIONS + 50_000, full, false) {
            return Some(p);
        }
        self.search_bounded(goals, starts, hw, pres_fac, true, FAST_HEUR_WEIGHT, MAX_EXPANSIONS + 50_000, full, false).map(|mut p| {
            p.reverse();
            p
        })
    }

    fn path_to_runs(&self, raw: &[(usize, (usize, usize))], exact_start: P, exact_end: P) -> Vec<(usize, Vec<P>)> {
        let mut runs: Vec<(usize, Vec<(usize, usize)>)> = vec![];
        for &(li, ij) in raw {
            match runs.last_mut() {
                Some(r) if r.0 == li => r.1.push(ij),
                _ => runs.push((li, vec![ij])),
            }
        }
        let nruns = runs.len();
        let mut out = vec![];
        for (ri, (li, pts)) in runs.into_iter().enumerate() {
            // Pure 45-degree / 90-degree O(L) collinear compression: preserves exact grid clearance
            // around every pad corner without arbitrary-angle LOS shortcuts grazing fixed copper.
            let mut keep = vec![pts[0]];
            for k in 1..pts.len() {
                if k + 1 < pts.len() {
                    let d1 = (pts[k].0 as isize - pts[k - 1].0 as isize, pts[k].1 as isize - pts[k - 1].1 as isize);
                    let d2 = (pts[k + 1].0 as isize - pts[k].0 as isize, pts[k + 1].1 as isize - pts[k].1 as isize);
                    if d1 == d2 {
                        continue;
                    }
                }
                keep.push(pts[k]);
            }
            let mut coords: Vec<P> = keep.into_iter().map(|q| round6(self.xy(q.0, q.1))).collect();
            if ri == 0 && !coords.is_empty() {
                let es = round6(exact_start);
                if dist(es, coords[0]) > 1e-6 {
                    // If `es` lies directly on the first segment, trim to `es` instead of folding backwards.
                    if coords.len() >= 2 && point_seg_dist(es, coords[0], coords[1]) <= 1e-4 {
                        coords[0] = es;
                    } else {
                        coords.insert(0, es);
                    }
                }
            }
            if ri + 1 == nruns && !coords.is_empty() {
                let ee = round6(exact_end);
                let last = coords.len() - 1;
                if dist(coords[last], ee) > 1e-6 {
                    if coords.len() >= 2 && point_seg_dist(ee, coords[last - 1], coords[last]) <= 1e-4 {
                        coords[last] = ee;
                    } else {
                        coords.push(ee);
                    }
                }
            }
            coords = simplify_poly(&coords);
            out.push((self.layers[li], coords));
        }
        out
    }
}

/// Rip only the collided unlocked local chain of background neighbor `net` (preserving BGA escape vias
/// inside courtyards or near SMD pads so we never re-trap an escaped BGA ball), updating both `sc` and
/// `grid`'s soft occupancy. Returns `(tracks_ripped, vias_ripped, any_locked)`.
fn rip_background_neighbor(sc: &mut Scene, grid: &mut PfGrid, net: &str, seed_tracks: &[usize], seed_vias: &[usize], base_h2h: f64, unlock: bool) -> (usize, usize, bool) {
    let mut rip_t: BTreeSet<usize> = BTreeSet::new();
    let mut rip_v: BTreeSet<usize> = BTreeSet::new();

    // Protect any via that is an in-pad via or acts as a close dog-bone escape via for an SMD pad
    // of `net`, so ripping a neighbor never traps its own BGA pad (while still allowing non-escape
    // stitch vias elsewhere inside a courtyard to move cleanly).
    let is_escape_via = |vid: usize| -> bool {
        let v = &sc.vias[vid];
        let vp = (v.x, v.y);
        if v.in_pad {
            return true;
        }
        sc.pads.iter().any(|p| !p.is_npth && p.net == net && dist((p.x, p.y), vp) <= 0.65)
    };

    for &tid in seed_tracks {
        if sc.tracks.get(tid).is_some_and(|t| t.net == net && sc.is_track_movable(tid, unlock)) {
            rip_t.insert(tid);
        }
    }
    for &vid in seed_vias {
        if sc.vias.get(vid).is_some_and(|v| v.net == net && sc.is_via_movable(vid, unlock)) && !is_escape_via(vid) {
            rip_v.insert(vid);
            let vp = (sc.vias[vid].x, sc.vias[vid].y);
            let tol = sc.vias[vid].size / 2.0 + JOIN_MM;
            for (tid, t) in sc.tracks.iter().enumerate() {
                if t.net == net && sc.is_track_movable(tid, unlock) && (dist(t.a, vp) <= tol || dist(t.b, vp) <= tol) {
                    rip_t.insert(tid);
                }
            }
        }
    }
    // Expand degree-2 plain track chains up to 5 hops (stopping at pads, escape vias, or junctions) so
    // the rerouted local bridge has clean room to detour around the congestion.
    for _ in 0..5 {
        let mut add = vec![];
        for &tid in &rip_t {
            let t = &sc.tracks[tid];
            for pt in [t.a, t.b] {
                let anchored = sc.pads.iter().any(|p| p.net == net && p.layers.contains(&t.layer) && in_pad(&sc.b.footprints[p.fp].pads[p.pad], pt))
                    || sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= t.layer && t.layer <= v.hi && dist((v.x, v.y), pt) <= v.size / 2.0 + JOIN_MM);
                if anchored {
                    continue;
                }
                let adj: Vec<usize> = sc
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|&(oid, o)| oid != tid && o.alive && o.net == net && o.layer == t.layer && (dist(o.a, pt) <= JOIN_MM || dist(o.b, pt) <= JOIN_MM))
                    .map(|(oid, _)| oid)
                    .collect();
                if adj.len() == 1 && sc.is_track_movable(adj[0], unlock) && !rip_t.contains(&adj[0]) {
                    add.push(adj[0]);
                }
            }
        }
        if add.is_empty() {
            break;
        }
        for id in add {
            rip_t.insert(id);
        }
    }

    let mut any_locked = false;
    for &tid in &rip_t {
        any_locked |= sc.tracks[tid].locked;
        grid.paint_track_occ(&sc.tracks[tid], -1);
        sc.tracks[tid].alive = false;
    }
    for &vid in &rip_v {
        any_locked |= sc.vias[vid].locked;
        grid.paint_via_occ(sc, &sc.vias[vid], base_h2h, -1);
        sc.vias[vid].alive = false;
    }
    (rip_t.len(), rip_v.len(), any_locked)
}

/// Route all open spans of `net` on `grid` using its cached base islands, returning a `TrialRoute`.
#[allow(clippy::too_many_arguments)]
fn route_net_on_grid(
    sc: &Scene,
    grid: &mut PfGrid,
    net: &str,
    base_islands: &[crate::shove::Island],
    width: f64,
    pres_fac: f32,
    base_h2h: f64,
    unlock: bool,
    prefer_clean: bool,
) -> TrialRoute {
    let mut trial = TrialRoute::default();
    if base_islands.len() <= 1 {
        trial.connected = true;
        trial.after_islands = base_islands.len();
        return trial;
    }

    grid.mask_own_net(sc, net, base_h2h, unlock, -1);

    let hw = width / 2.0;
    let route_groups = |grid: &mut PfGrid, mut groups: Vec<Vec<Anchor>>| -> TrialRoute {
        let mut tr = TrialRoute::default();
        while groups.len() > 1 {
            // Pick closest pair of groups deterministically.
            let mut best_pair: Option<(usize, usize, f64)> = None;
            for i in 0..groups.len() {
                for j in (i + 1)..groups.len() {
                    let mut dmin = f64::INFINITY;
                    for a in &groups[i] {
                        for b in &groups[j] {
                            let d = dist(a.p, b.p);
                            if d < dmin {
                                dmin = d;
                            }
                        }
                    }
                    if best_pair.as_ref().is_none_or(|x| dmin < x.2) {
                        best_pair = Some((i, j, dmin));
                    }
                }
            }
            let Some((ia, ib, _)) = best_pair else {
                break;
            };

            // Prefer starting from the island inside a BGA courtyard (escaping out of tight pitch first is
            // exponentially faster than searching from open space into a narrow BGA channel).
            let in_bga = |ancs: &[Anchor]| -> bool {
                ancs.iter()
                    .any(|a| sc.courtyard_h2h.iter().any(|(boxes, _, _)| boxes.iter().any(|&bb| a.p.0 >= bb.0 && a.p.0 <= bb.2 && a.p.1 >= bb.1 && a.p.1 <= bb.3)))
            };
            let (ia, ib) = if !in_bga(&groups[ia]) && in_bga(&groups[ib]) { (ib, ia) } else { (ia, ib) };

            let mut starts = vec![];
            for a in &groups[ia] {
                let ij = grid.ij(a.p);
                for &l in &a.layers {
                    if let Some(li) = grid.layer_pos(l) {
                        starts.push((li, ij));
                    }
                }
            }
            let mut goals = vec![];
            for b in &groups[ib] {
                let ij = grid.ij(b.p);
                for &l in &b.layers {
                    if let Some(li) = grid.layer_pos(l) {
                        goals.push((li, ij));
                    }
                }
            }
            if starts.is_empty() || goals.is_empty() {
                break;
            }

            let raw_opt = if prefer_clean {
                grid.search(&starts, &goals, hw, pres_fac, false)
                    .or_else(|| grid.search(&starts, &goals, hw, pres_fac, true))
            } else {
                grid.search(&starts, &goals, hw, pres_fac, true)
            };
            let Some(raw) = raw_opt else {
                break;
            };

            let s_xy = grid.xy(raw[0].1.0, raw[0].1.1);
            let s_l = grid.layers[raw[0].0];
            let e_xy = grid.xy(raw.last().unwrap().1.0, raw.last().unwrap().1.1);
            let e_l = grid.layers[raw.last().unwrap().0];
            let exact_start = groups[ia]
                .iter()
                .filter(|a| a.layers.contains(&s_l))
                .min_by(|a, b| dist(a.p, s_xy).total_cmp(&dist(b.p, s_xy)))
                .or_else(|| groups[ia].iter().min_by(|a, b| dist(a.p, s_xy).total_cmp(&dist(b.p, s_xy))))
                .map(|a| a.p)
                .unwrap_or(s_xy);
            let exact_end = groups[ib]
                .iter()
                .filter(|a| a.layers.contains(&e_l))
                .min_by(|a, b| dist(a.p, e_xy).total_cmp(&dist(b.p, e_xy)))
                .or_else(|| groups[ib].iter().min_by(|a, b| dist(a.p, e_xy).total_cmp(&dist(b.p, e_xy))))
                .map(|a| a.p)
                .unwrap_or(e_xy);

            let runs = grid.path_to_runs(&raw, exact_start, exact_end);
            let mut new_anchors = vec![];
            for (ri, (layer, pts)) in runs.iter().enumerate() {
                for w in pts.windows(2) {
                    if dist(w[0], w[1]) > 1e-6 {
                        tr.tracks.push((*layer, w[0], w[1]));
                        new_anchors.push(Anchor { p: w[0], layers: vec![*layer] });
                        new_anchors.push(Anchor { p: w[1], layers: vec![*layer] });
                    }
                }
                if ri + 1 < runs.len()
                    && let Some(&vp) = pts.last()
                {
                    let l0 = *layer;
                    let l1 = runs[ri + 1].0;
                    let already = sc
                        .vias
                        .iter()
                        .any(|v| v.alive && v.net == net && v.lo <= l0 && l0 <= v.hi && v.lo <= l1 && l1 <= v.hi && dist((v.x, v.y), vp) <= JOIN_MM)
                        || tr.vias.iter().any(|&v| dist(v, vp) <= JOIN_MM);
                    if !already {
                        tr.vias.push(vp);
                    }
                    new_anchors.push(Anchor { p: vp, layers: grid.layers.clone() });
                }
            }

            let (lo_g, hi_g) = (ia.min(ib), ia.max(ib));
            let merged = groups.remove(hi_g);
            groups[lo_g].extend(merged);
            groups[lo_g].extend(new_anchors);
        }
        tr.after_islands = groups.len();
        tr.connected = groups.len() <= 1;
        tr
    };

    let unstripped_groups: Vec<Vec<Anchor>> = base_islands.iter().map(|isl| isl.anchors.clone()).collect();
    let mut groups = unstripped_groups.clone();
    let mut stripped_any = false;
    // If an island contains a non-removable via (locked, critical, or in-pad) currently connected on
    // only one layer (for example an in-pad BGA escape via whose back-side track was just ripped),
    // prefer connecting to it on a different layer so KiCad DRC never flags `via_dangling`.
    for g in &mut groups {
        let mut forced_away: BTreeSet<usize> = BTreeSet::new();
        for v in &sc.vias {
            if !v.alive || v.net != net || (!v.locked && !v.critical && !v.in_pad) {
                continue;
            }
            let vp = (v.x, v.y);
            if !g.iter().any(|a| dist(a.p, vp) <= v.size / 2.0 + JOIN_MM) {
                continue;
            }
            let tol = v.size / 2.0 + JOIN_MM;
            let mut used: Vec<usize> = vec![];
            for l in v.lo..=v.hi {
                let touched = sc.pads.iter().any(|p| !p.is_npth && p.net == net && p.layers.contains(&l) && p.shape.to_point(vp) <= tol)
                    || sc.tracks.iter().any(|t| t.alive && t.net == net && t.layer == l && point_seg_dist(vp, t.a, t.b) <= tol + t.width / 2.0)
                    || sc.arcs.iter().any(|a| a.net == net && a.layer == l && point_seg_dist(vp, a.a, a.b) <= tol + a.width / 2.0);
                if touched {
                    used.push(l);
                }
            }
            if used.len() == 1 {
                forced_away.insert(used[0]);
            }
        }
        if !forced_away.is_empty() {
            let has_alt = g.iter().any(|a| a.layers.iter().any(|l| grid.layer_pos(*l).is_some() && !forced_away.contains(l)));
            if has_alt {
                for a in g.iter_mut() {
                    a.layers.retain(|l| !forced_away.contains(l));
                }
                g.retain(|a| !a.layers.is_empty());
                stripped_any = true;
            }
        }
    }

    let mut trial = route_groups(grid, groups);
    // If restricting away from single-layer non-removable vias prevented full connection, fall back
    // to the unstripped anchor set so an otherwise-routable island is never stranded.
    if stripped_any && !trial.connected {
        let fallback = route_groups(grid, unstripped_groups);
        if fallback.connected || fallback.after_islands < trial.after_islands {
            trial = fallback;
        }
    }

    grid.mask_own_net(sc, net, base_h2h, unlock, 1);

    trial
}

/// Prune floating (pad-less, zone-less) unlocked pieces, dead-end dangling tracks, and 1-layer
/// dangling vias left behind on `net` after a partial neighbor rip and reconnect.
fn prune_dangling_and_floating(sc: &mut Scene, net: &str, unlock: bool, clr: f64, edge: f64) {
    let before_isl = sc.islands(net).len();
    let has_zone_on = |sc: &Scene, p: P, layer: usize| -> bool {
        let lname = &sc.st.layers[layer];
        sc.b.zones.iter().any(|z| {
            !z.forbids_tracks
                && z.net == net
                && (z.filled.iter().any(|(l, poly)| l == lname && point_in_poly(p, poly))
                    || (z.filled.is_empty()
                        && z.layers.iter().any(|l| l == lname || l == "*.Cu")
                        && point_in_poly(p, &z.outline)
                        && !z.holes.iter().any(|h| point_in_poly(p, h))))
        })
    };

    // 1. Iteratively remove dead-end unlocked tracks and 1-layer unlocked vias, checking per item
    // that deleting it never increases the net's island count.
    for _ in 0..512 {
        let mut changed = false;
        let trk_ids: Vec<usize> = sc.tracks.iter().enumerate().filter(|&(id, t)| t.net == net && sc.is_track_movable(id, unlock)).map(|(i, _)| i).collect();
        for tid in trk_ids {
            let t = sc.tracks[tid].clone();
            let end_anchored = |pt: P| -> bool {
                sc.pads.iter().any(|p| !p.is_npth && p.net == net && p.layers.contains(&t.layer) && p.shape.to_point(pt) <= JOIN_MM)
                    || sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= t.layer && t.layer <= v.hi && dist((v.x, v.y), pt) <= v.size / 2.0)
                    || sc.arcs.iter().any(|a| a.net == net && a.layer == t.layer && point_seg_dist(pt, a.a, a.b) <= JOIN_MM)
                    || has_zone_on(sc, pt, t.layer)
                    || sc.tracks.iter().enumerate().any(|(oid, o)| {
                        oid != tid
                            && o.alive
                            && o.net == net
                            && o.layer == t.layer
                            && (dist(o.a, pt) <= JOIN_MM || dist(o.b, pt) <= JOIN_MM)
                    })
            };
            // A micro-stub (<= 0.025 mm) can have its loose end within JOIN_MM of the same neighbor
            // track that anchors its attached end; detect that without deleting a true degree-2 bridge.
            let micro_stub = dist(t.a, t.b) <= 0.025 && {
                let adj_at = |pt: P| -> Vec<usize> {
                    sc.tracks
                        .iter()
                        .enumerate()
                        .filter(|&(oid, o)| oid != tid && o.alive && o.net == net && o.layer == t.layer && (dist(o.a, pt) <= JOIN_MM || dist(o.b, pt) <= JOIN_MM || point_seg_dist(pt, o.a, o.b) <= JOIN_MM))
                        .map(|(oid, _)| oid)
                        .collect()
                };
                let non_track_at = |pt: P| -> bool {
                    sc.pads.iter().any(|p| !p.is_npth && p.net == net && p.layers.contains(&t.layer) && p.shape.to_point(pt) <= JOIN_MM)
                        || sc.vias.iter().any(|v| v.alive && v.net == net && v.lo <= t.layer && t.layer <= v.hi && dist((v.x, v.y), pt) <= v.size / 2.0)
                        || sc.arcs.iter().any(|a| a.net == net && a.layer == t.layer && point_seg_dist(pt, a.a, a.b) <= JOIN_MM)
                        || has_zone_on(sc, pt, t.layer)
                };
                let aa = adj_at(t.a);
                let ab = adj_at(t.b);
                !non_track_at(t.a) && !non_track_at(t.b) && aa.len() <= 1 && ab.len() <= 1 && aa == ab
            };
            let subsumed = sc.tracks.iter().enumerate().any(|(oid, o)| {
                oid != tid
                    && o.alive
                    && o.net == net
                    && o.layer == t.layer
                    && point_seg_dist(t.a, o.a, o.b) <= JOIN_MM
                    && point_seg_dist(t.b, o.a, o.b) <= JOIN_MM
            });
            let a_ok = end_anchored(t.a);
            let b_ok = end_anchored(t.b);
            if subsumed || micro_stub || !a_ok || !b_ok {
                sc.tracks[tid].alive = false;
                if sc.islands(net).len() <= before_isl {
                    changed = true;
                } else {
                    sc.tracks[tid].alive = true;
                    // If one end is a loose overshoot tail whose segment interior touches a pad or via
                    // of `net`, trim that loose end back to the pad/via center to remove the dangling tail.
                    if a_ok != b_ok {
                        let trim_a = !a_ok;
                        let (old_end, kept_end) = if trim_a { (t.a, t.b) } else { (t.b, t.a) };
                        let mut trimmed = false;
                        // Skip pads and vias that already anchor the kept end so we only trim back
                        // to a pad or via touched along the interior of the overshoot tail.
                        let anchor_pt: Option<(P, bool, f64)> = sc
                            .pads
                            .iter()
                            .find(|p| !p.is_npth && p.net == net && p.layers.contains(&t.layer) && p.shape.to_point(kept_end) > JOIN_MM && p.shape.to_seg(t.a, t.b) <= 0.0)
                            .map(|p| ((p.x, p.y), true, 0.0))
                            .or_else(|| {
                                sc.vias
                                    .iter()
                                    .find(|v| {
                                        v.alive
                                            && v.net == net
                                            && v.lo <= t.layer
                                            && t.layer <= v.hi
                                            && dist((v.x, v.y), kept_end) > v.size / 2.0 + JOIN_MM
                                            && point_seg_dist((v.x, v.y), t.a, t.b) <= v.size / 2.0
                                    })
                                    .map(|v| ((v.x, v.y), false, v.size / 2.0))
                            });
                        if let Some((ap, is_pad, vr_lim)) = anchor_pt {
                            // Project the pad/via center orthogonally onto `t.a -> t.b` so the trimmed
                            // segment is a strict collision-free sub-segment whose new endpoint lies
                            // strictly inside the pad/via copper (passing `pcb edit` join checks).
                            let dx = t.b.0 - t.a.0;
                            let dy = t.b.1 - t.a.1;
                            let l2 = dx * dx + dy * dy;
                            let proj = if l2 > 1e-12 {
                                let u = (((ap.0 - t.a.0) * dx + (ap.1 - t.a.1) * dy) / l2).clamp(0.0, 1.0);
                                round6((t.a.0 + u * dx, t.a.1 + u * dy))
                            } else {
                                ap
                            };
                            let proj_inside = if is_pad {
                                sc.pads.iter().any(|p| !p.is_npth && p.net == net && p.layers.contains(&t.layer) && in_pad(&sc.b.footprints[p.fp].pads[p.pad], proj))
                            } else {
                                dist(proj, ap) <= vr_lim - 1e-4
                            };
                            let (na, nb) = if trim_a { (proj, t.b) } else { (t.a, proj) };
                            if proj_inside && dist(proj, old_end) > 1e-4 && dist(na, nb) > 1e-5 {
                                let snap_trim = sc.snapshot();
                                sc.tracks[tid].alive = false;
                                sc.tracks.push(MTrack {
                                    net: net.to_string(),
                                    layer: t.layer,
                                    a: na,
                                    b: nb,
                                    width: t.width,
                                    locked: t.locked,
                                    critical: false,
                                    uuid: None,
                                    orig_idx: None,
                                    cum_shift: 0.0,
                                    alive: true,
                                });
                                if sc.islands(net).len() <= before_isl {
                                    changed = true;
                                    trimmed = true;
                                } else {
                                    sc.restore(snap_trim);
                                }
                            }
                        }
                        if !trimmed {
                            // Also handle a loose overshoot tail whose interior passes over another
                            // same-net track's endpoint: snap the loose end vertex-to-vertex onto
                            // that endpoint if clearance-free.
                            let mut join_ep: Option<P> = None;
                            for (oid, o) in sc.tracks.iter().enumerate() {
                                if oid == tid || !o.alive || o.net != net || o.layer != t.layer {
                                    continue;
                                }
                                let lim = (t.width + o.width) / 2.0 + 1e-4;
                                for ep in [o.a, o.b] {
                                    if dist(ep, t.a) > JOIN_MM && dist(ep, t.b) > JOIN_MM && point_seg_dist(ep, t.a, t.b) <= lim {
                                        join_ep = Some(ep);
                                        break;
                                    }
                                }
                                if join_ep.is_some() {
                                    break;
                                }
                            }
                            if let Some(ep) = join_ep {
                                let (na, nb) = if trim_a { (ep, t.b) } else { (t.a, ep) };
                                if dist(ep, old_end) > 1e-4
                                    && dist(na, nb) > 1e-5
                                    && sc.track_hits(na, nb, t.width / 2.0, t.layer, &[net], clr, edge, &[tid]).is_empty()
                                {
                                    let snap_trim = sc.snapshot();
                                    sc.tracks[tid].alive = false;
                                    sc.tracks.push(MTrack {
                                        net: net.to_string(),
                                        layer: t.layer,
                                        a: na,
                                        b: nb,
                                        width: t.width,
                                        locked: t.locked,
                                        critical: false,
                                        uuid: None,
                                        orig_idx: None,
                                        cum_shift: 0.0,
                                        alive: true,
                                    });
                                    if sc.islands(net).len() <= before_isl {
                                        changed = true;
                                    } else {
                                        sc.restore(snap_trim);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Check unlocked non-critical, non-in-pad vias (`in_pad` escape vias are never removed).
        let via_ids: Vec<usize> = sc
            .vias
            .iter()
            .enumerate()
            .filter(|&(_, v)| v.alive && v.net == net && !v.critical && !v.in_pad && (unlock || !v.locked))
            .map(|(i, _)| i)
            .collect();
        for vid in via_ids {
            let v = sc.vias[vid].clone();
            let vp = (v.x, v.y);
            let vr = v.size / 2.0;
            let mut connected_layers: BTreeSet<usize> = BTreeSet::new();
            for l in v.lo..=v.hi {
                let touched = sc.pads.iter().any(|p| !p.is_npth && p.net == net && p.layers.contains(&l) && p.shape.to_point(vp) <= vr + JOIN_MM)
                    || sc.tracks.iter().any(|t| t.alive && t.net == net && t.layer == l && point_seg_dist(vp, t.a, t.b) <= vr)
                    || sc.arcs.iter().any(|a| a.net == net && a.layer == l && point_seg_dist(vp, a.a, a.b) <= vr)
                    || has_zone_on(sc, vp, l);
                if touched {
                    connected_layers.insert(l);
                }
            }
            if connected_layers.len() <= 1 {
                sc.vias[vid].alive = false;
                if sc.islands(net).len() <= before_isl {
                    changed = true;
                } else if connected_layers.len() == 1 {
                    // Two tracks on the same layer terminated on opposite edges of this 1-layer via pad:
                    // bridge them directly to the via center on that layer if clearance- and keepout-free
                    // so the dangling via can be removed cleanly without disconnecting.
                    let only_l = *connected_layers.iter().next().unwrap();
                    let snap_v = sc.snapshot();
                    let mut bridges = vec![];
                    for t in &sc.tracks {
                        if !t.alive || t.net != net || t.layer != only_l {
                            continue;
                        }
                        let lim = vr + t.width / 2.0 + JOIN_MM;
                        for pt in [t.a, t.b] {
                            let d = dist(pt, vp);
                            if d > JOIN_MM && d <= lim {
                                bridges.push((pt, t.width, t.locked));
                            }
                        }
                    }
                    let bridges_clear = !bridges.is_empty()
                        && bridges
                            .iter()
                            .all(|&(pt, w, _)| sc.track_hits(pt, vp, w / 2.0, only_l, &[net], clr, edge, &[]).is_empty());
                    if bridges_clear {
                        for (pt, w, lk) in bridges {
                            sc.tracks.push(MTrack {
                                net: net.to_string(),
                                layer: only_l,
                                a: pt,
                                b: vp,
                                width: w,
                                locked: lk,
                                critical: false,
                                uuid: None,
                                orig_idx: None,
                                cum_shift: 0.0,
                                alive: true,
                            });
                        }
                    }
                    if bridges_clear && sc.islands(net).len() <= before_isl {
                        changed = true;
                    } else {
                        sc.restore(snap_v);
                        sc.vias[vid].alive = true;
                    }
                } else {
                    sc.vias[vid].alive = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // 2. Remove any remaining unlocked floating cycle/island that contains neither a pad nor a zone.
    let trk_ids: Vec<usize> = sc.tracks.iter().enumerate().filter(|(_, t)| t.alive && t.net == net).map(|(i, _)| i).collect();
    let via_ids: Vec<usize> = sc.vias.iter().enumerate().filter(|(_, v)| v.alive && v.net == net).map(|(i, _)| i).collect();
    let nt = trk_ids.len();
    let nv = via_ids.len();
    if nt + nv == 0 {
        return;
    }
    let mut parent: Vec<usize> = (0..(nt + nv)).collect();
    let find = |par: &mut [usize], mut x: usize| -> usize {
        while par[x] != x {
            par[x] = par[par[x]];
            x = par[x];
        }
        x
    };
    let unite = |par: &mut [usize], a: usize, b: usize| {
        let ra = find(par, a);
        let rb = find(par, b);
        if ra != rb {
            par[ra] = rb;
        }
    };
    let mut grounded = vec![false; nt + nv];
    for (ti_i, &tid) in trk_ids.iter().enumerate() {
        let t = &sc.tracks[tid];
        if sc.pads.iter().any(|p| !p.is_npth && p.net == net && p.layers.contains(&t.layer) && p.shape.to_seg(t.a, t.b) <= t.width / 2.0 + JOIN_MM)
            || has_zone_on(sc, t.a, t.layer)
            || has_zone_on(sc, t.b, t.layer)
        {
            grounded[ti_i] = true;
        }
        for (tj_i, &tjd) in trk_ids.iter().enumerate().skip(ti_i + 1) {
            let o = &sc.tracks[tjd];
            if t.layer == o.layer && crate::tune::seg_seg(t.a, t.b, o.a, o.b) <= (t.width + o.width) / 2.0 + JOIN_MM {
                unite(&mut parent, ti_i, tj_i);
            }
        }
    }
    for (vi_i, &vid) in via_ids.iter().enumerate() {
        let v = &sc.vias[vid];
        let vp = (v.x, v.y);
        if sc.pads.iter().any(|p| !p.is_npth && p.net == net && (v.lo..=v.hi).any(|l| p.layers.contains(&l)) && p.shape.to_point(vp) <= v.size / 2.0 + JOIN_MM)
            || (v.lo..=v.hi).any(|l| has_zone_on(sc, vp, l))
        {
            grounded[nt + vi_i] = true;
        }
        for (ti_i, &tid) in trk_ids.iter().enumerate() {
            let t = &sc.tracks[tid];
            if v.lo <= t.layer && t.layer <= v.hi && point_seg_dist(vp, t.a, t.b) <= v.size / 2.0 + t.width / 2.0 + JOIN_MM {
                unite(&mut parent, nt + vi_i, ti_i);
            }
        }
        for (vj_i, &vjd) in via_ids.iter().enumerate().skip(vi_i + 1) {
            let o = &sc.vias[vjd];
            if v.lo <= o.hi && o.lo <= v.hi && dist(vp, (o.x, o.y)) <= (v.size + o.size) / 2.0 + JOIN_MM {
                unite(&mut parent, nt + vi_i, nt + vj_i);
            }
        }
    }
    let mut grounded_roots: BTreeSet<usize> = BTreeSet::new();
    for (i, &g) in grounded.iter().enumerate() {
        if g {
            grounded_roots.insert(find(&mut parent, i));
        }
    }
    let snap2 = sc.snapshot();
    for (ti_i, &tid) in trk_ids.iter().enumerate() {
        if !grounded_roots.contains(&find(&mut parent, ti_i)) && sc.is_track_movable(tid, unlock) {
            sc.tracks[tid].alive = false;
        }
    }
    for (vi_i, &vid) in via_ids.iter().enumerate() {
        if !grounded_roots.contains(&find(&mut parent, nt + vi_i)) && sc.is_via_movable(vid, unlock) {
            sc.vias[vid].alive = false;
        }
    }
    if sc.islands(net).len() > before_isl {
        sc.restore(snap2);
    }
}

/// Apply `trial` onto `sc`, returning the newly added track and via indices.
fn apply_trial(sc: &mut Scene, net: &str, width: f64, via_mm: f64, drill_mm: f64, locked: bool, trial: &TrialRoute) -> (Vec<usize>, Vec<usize>) {
    let mut t_ids = vec![];
    let mut v_ids = vec![];
    let hi = sc.st.layers.len().saturating_sub(1);
    for &(layer, a, b) in &trial.tracks {
        if dist(a, b) <= 1e-6 {
            continue;
        }
        let id = sc.tracks.len();
        sc.tracks.push(MTrack {
            net: net.to_string(),
            layer,
            a,
            b,
            width,
            locked,
            critical: false,
            uuid: None,
            orig_idx: None,
            cum_shift: 0.0,
            alive: true,
        });
        t_ids.push(id);
    }
    for &vp in &trial.vias {
        let id = sc.vias.len();
        sc.vias.push(MVia {
            net: net.to_string(),
            x: vp.0,
            y: vp.1,
            orig_x: vp.0,
            orig_y: vp.1,
            size: via_mm,
            drill: drill_mm,
            lo: 0,
            hi,
            locked,
            critical: false,
            in_pad: false,
            uuid: None,
            orig_idx: None,
            alive: true,
        });
        v_ids.push(id);
    }
    (t_ids, v_ids)
}

/// Exact geometric verification of all active nets' added tracks and vias on `sc`.
/// `base_track_len` and `base_via_len` are the lengths of `sc.tracks` and `sc.vias` immediately
/// before the current Pass 3 trial routes were appended, so Pass 1 / Pass 2 copper (`oid < base_*`)
/// is distinguished from Pass 3 trial copper (`oid >= base_*`).
/// Returns `(hit_nets, bg_collisions, exact_hit_points)` where:
/// - `hit_nets`: active nets that have at least one exact geometric violation
/// - `bg_collisions`: `bg_net -> (seed_tracks, seed_vias)` for unlocked background nets collided with
/// - `exact_hit_points`: `(point, Option<layer>, is_fixed)` for history/fixed reinforcement
#[allow(clippy::type_complexity)]
fn verify_exact(
    sc: &Scene,
    active_set: &BTreeSet<String>,
    added: &BTreeMap<String, (f64, Vec<usize>, Vec<usize>)>,
    base_track_len: usize,
    base_via_len: usize,
    shover: &Shover,
) -> (BTreeSet<String>, BTreeMap<String, (Vec<usize>, Vec<usize>)>, Vec<(P, Option<usize>, bool)>) {
    let mut bad_nets: BTreeSet<String> = BTreeSet::new();
    let mut bg_hits: BTreeMap<String, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    let mut hit_pts: Vec<(P, Option<usize>, bool)> = vec![];
    let hi = sc.st.layers.len().saturating_sub(1);
    let clr = shover.rules.clearance_mm;
    let edge = shover.rules.edge_mm;
    let h2h = shover.rules.hole_to_hole_mm;

    for (net, &(width, ref t_ids, ref v_ids)) in added {
        let hw = width / 2.0;
        for &tid in t_ids {
            let t = &sc.tracks[tid];
            if !t.alive {
                continue;
            }
            for h in sc.track_hits(t.a, t.b, hw, t.layer, &[net.as_str()], clr, edge, &[tid]) {
                bad_nets.insert(net.clone());
                let mid = ((t.a.0 + t.b.0) / 2.0, (t.a.1 + t.b.1) / 2.0);
                match h {
                    Hit::Track(oid) => {
                        let onet = sc.tracks[oid].net.clone();
                        let is_trial = oid >= base_track_len;
                        if active_set.contains(&onet) && is_trial {
                            bad_nets.insert(onet);
                            hit_pts.push((mid, Some(t.layer), false));
                        } else if sc.is_track_movable(oid, shover.unlock) {
                            bg_hits.entry(onet).or_default().0.push(oid);
                            hit_pts.push((mid, Some(t.layer), false));
                        } else {
                            hit_pts.push((mid, Some(t.layer), true));
                        }
                    }
                    Hit::Via(oid) => {
                        let onet = sc.vias[oid].net.clone();
                        let vp = (sc.vias[oid].x, sc.vias[oid].y);
                        let is_trial = oid >= base_via_len;
                        if active_set.contains(&onet) && is_trial {
                            bad_nets.insert(onet);
                            hit_pts.push((vp, Some(t.layer), false));
                        } else if sc.is_via_movable(oid, shover.unlock) {
                            bg_hits.entry(onet).or_default().1.push(oid);
                            hit_pts.push((vp, Some(t.layer), false));
                        } else {
                            hit_pts.push((vp, Some(t.layer), true));
                        }
                    }
                    Hit::Pad { layer, .. } | Hit::Arc { layer, .. } | Hit::Keepout { layer, .. } => {
                        // Record the offending track segment midpoint (and quarter points) so A* steers the track clear.
                        hit_pts.push((mid, Some(layer), true));
                        hit_pts.push((((t.a.0 + mid.0) / 2.0, (t.a.1 + mid.1) / 2.0), Some(layer), true));
                        hit_pts.push((((t.b.0 + mid.0) / 2.0, (t.b.1 + mid.1) / 2.0), Some(layer), true));
                    }
                    Hit::Hole { .. } | Hit::Edge { .. } => {
                        hit_pts.push((mid, Some(t.layer), true));
                    }
                }
            }
        }
        for &vid in v_ids {
            let v = &sc.vias[vid];
            if !v.alive {
                continue;
            }
            let vp = (v.x, v.y);
            // Also verify via lies inside outline ring on notched boards.
            if let Some(ring) = &sc.outline_ring
                && !point_in_poly(vp, ring)
            {
                bad_nets.insert(net.clone());
                hit_pts.push((vp, None, true));
                continue;
            }
            for h in sc.via_hits(vp, v.size, v.drill, 0, hi, &[net.as_str()], clr, edge, h2h, Some(vid)) {
                bad_nets.insert(net.clone());
                match h {
                    Hit::Track(oid) => {
                        let onet = sc.tracks[oid].net.clone();
                        let is_trial = oid >= base_track_len;
                        if active_set.contains(&onet) && is_trial {
                            bad_nets.insert(onet);
                            hit_pts.push((vp, None, false));
                        } else if sc.is_track_movable(oid, shover.unlock) {
                            bg_hits.entry(onet).or_default().0.push(oid);
                            hit_pts.push((vp, None, false));
                        } else {
                            hit_pts.push((vp, None, true));
                        }
                    }
                    Hit::Via(oid) => {
                        let onet = sc.vias[oid].net.clone();
                        let is_trial = oid >= base_via_len;
                        if active_set.contains(&onet) && is_trial {
                            bad_nets.insert(onet);
                            hit_pts.push((vp, None, false));
                        } else if sc.is_via_movable(oid, shover.unlock) {
                            bg_hits.entry(onet).or_default().1.push(oid);
                            hit_pts.push((vp, None, false));
                        } else {
                            hit_pts.push((vp, None, true));
                        }
                    }
                    Hit::Pad { at, .. } | Hit::Hole { at, .. } | Hit::Arc { at, .. } | Hit::Keepout { at, .. } | Hit::Edge { at } => {
                        hit_pts.push((vp, None, true));
                        hit_pts.push((at, None, true));
                    }
                }
            }
        }
    }
    (bad_nets, bg_hits, hit_pts)
}

/// Measure maximum displacement (mm) of newly added copper for `net` relative to its pre-Pass-3 copper.
fn neighbor_displacement(sc: &Scene, orig: &crate::shove::SceneSnap, net: &str, pre_tracks: usize, pre_vias: usize) -> f64 {
    let orig_t: Vec<&MTrack> = orig.tracks.iter().filter(|t| t.alive && t.net == net).collect();
    let orig_v: Vec<&MVia> = orig.vias.iter().filter(|v| v.alive && v.net == net).collect();
    if orig_t.is_empty() && orig_v.is_empty() {
        return 0.0;
    }
    let dist_to_orig = |p: P| -> f64 {
        let dt = orig_t.iter().map(|t| point_seg_dist(p, t.a, t.b)).fold(f64::INFINITY, f64::min);
        let dv = orig_v.iter().map(|v| dist(p, (v.x, v.y))).fold(f64::INFINITY, f64::min);
        dt.min(dv)
    };
    let mut max_d = 0.0f64;
    for t in sc.tracks.iter().skip(pre_tracks) {
        if t.alive && t.net == net {
            let mid = ((t.a.0 + t.b.0) / 2.0, (t.a.1 + t.b.1) / 2.0);
            let d = dist_to_orig(mid);
            if d.is_finite() {
                max_d = max_d.max(d);
            }
        }
    }
    for v in sc.vias.iter().skip(pre_vias) {
        if v.alive && v.net == net {
            let d = dist_to_orig((v.x, v.y));
            if d.is_finite() {
                max_d = max_d.max(d);
            }
        }
    }
    max_d
}

/// Pass 3: deterministic PathFinder negotiated-congestion rip-up-and-reroute for nets still
/// blocked after Pass 1 (clean A*) and Pass 2 (local geometric push-and-shove).
pub(crate) fn negotiate_blocked(
    shover: &mut Shover,
    routed: &mut [RoutedNet],
    blocked: &mut Vec<String>,
    net_widths: &BTreeMap<String, f64>,
    override_w: Option<f64>,
) {
    if blocked.is_empty() || shover.layers.is_empty() {
        return;
    }

    // Collect open blocked nets that actually have >= 2 islands, sorted deterministically shortest gap first.
    let mut target_order: Vec<(f64, String)> = vec![];
    for net in blocked.iter() {
        let isl = shover.sc.islands(net);
        if isl.len() >= 2 {
            let gap = Scene::closest_island_pair(&isl).map(|x| x.4).unwrap_or(9999.0);
            target_order.push((gap, net.clone()));
        }
    }
    if target_order.is_empty() {
        return;
    }
    target_order.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let target_nets: Vec<String> = target_order.into_iter().map(|x| x.1).collect();
    let target_set: BTreeSet<String> = target_nets.iter().cloned().collect();

    let mut widths: BTreeMap<String, f64> = BTreeMap::new();
    let mut base_hw = f64::INFINITY;
    for net in &target_nets {
        let w = shover.sc.default_width(net, net_widths, override_w);
        widths.insert(net.clone(), w);
        base_hw = base_hw.min(w / 2.0);
    }
    if !base_hw.is_finite() || base_hw <= 0.0 {
        base_hw = 0.05;
    }

    let orig_snap = shover.sc.snapshot();
    let pre_pf_tracks = shover.sc.tracks.len();
    let pre_pf_vias = shover.sc.vias.len();
    let orig_islands: BTreeMap<String, usize> = target_nets.iter().map(|n| (n.clone(), shover.sc.islands(n).len())).collect();
    let base_h2h = shover.rules.hole_to_hole_mm;
    let via_mm = shover.rules.via_mm;
    let drill_mm = shover.rules.drill_mm;

    let mut grid = PfGrid::new(
        &shover.sc,
        &shover.layers,
        base_hw,
        shover.rules.clearance_mm,
        via_mm,
        drill_mm,
        shover.rules.edge_mm,
        base_h2h,
        shover.unlock,
    );

    let mut active_nets: Vec<String> = target_nets.clone();
    let mut active_set: BTreeSet<String> = target_set.clone();
    // net -> (orig_islands, trk_ripped, via_ripped, was_locked)
    let mut ripped_neighbors: BTreeMap<String, (usize, usize, usize, bool)> = BTreeMap::new();
    let mut base_islands_cache: BTreeMap<String, Vec<crate::shove::Island>> = target_nets.iter().map(|n| (n.clone(), shover.sc.islands(n))).collect();
    let mut unroutable: BTreeSet<String> = BTreeSet::new();
    let mut promoted_fixed_t: BTreeSet<usize> = BTreeSet::new();
    let mut promoted_fixed_v: BTreeSet<usize> = BTreeSet::new();
    let mut trials: BTreeMap<String, TrialRoute> = BTreeMap::new();
    let mut dirty: BTreeSet<String> = active_nets.iter().cloned().collect();

    for iter in 0..MAX_ITERS {
        // Start `pres_fac` high enough (10.0) that hopping to a free layer (2 * VIA_COST = 1.7 mm)
        // is strictly cheaper than plowing through innocent background tracks (~0.35 * 11 = 3.85 mm),
        // keeping the ripped neighbor set minimal while keeping A* focused on cross-board spans.
        let pres_fac: f32 = (10.0 * 1.12_f32.powi(iter as i32)).min(26.0);
        let prefer_clean = iter >= 3;

        // Route only nets that are dirty (unrouted, newly pulled in, or had an exact geometric hit) so
        // already-clean nets stay still and PathFinder converges rapidly without oscillation.
        // Alternate routing order on odd iterations so ripped neighbors claim their BGA escape slots
        // first, breaking symmetric two-net deadlocks.
        let mut to_route: Vec<String> = active_nets
            .iter()
            .filter(|n| !unroutable.contains(*n) && (dirty.contains(*n) || trials.get(*n).is_none_or(|tr| !tr.connected)))
            .cloned()
            .collect();
        if iter % 2 == 1 {
            to_route.reverse();
        }
        dirty.clear();

        for net in to_route {
            let prev_trial = trials.remove(&net);
            if let Some(ref old) = prev_trial {
                grid.unstamp_trial_route(old);
            }
            let w = *widths.entry(net.clone()).or_insert_with(|| shover.sc.default_width(&net, net_widths, override_w));
            let base_isl = base_islands_cache.entry(net.clone()).or_insert_with(|| shover.sc.islands(&net));
            let mut tr = route_net_on_grid(&shover.sc, &mut grid, &net, base_isl, w, pres_fac, base_h2h, shover.unlock, prefer_clean);
            // If a previously-connected route temporarily ran out of search expansions under high
            // congestion, keep its previous route rather than dropping it to empty or marking unroutable.
            if !tr.connected && tr.tracks.is_empty() {
                if let Some(old) = prev_trial
                    && old.connected
                {
                    tr = old;
                } else if iter == 0 && !ripped_neighbors.contains_key(&net) {
                    // Truly disconnected by fixed walls on iter 0 (before any congestion penalties).
                    unroutable.insert(net.clone());
                }
            }
            grid.stamp_trial_route(&shover.sc, &mut tr, w, via_mm, drill_mm, base_h2h);
            trials.insert(net, tr);
        }

        // Check true centerline overlaps (`occ > 1` on centerline cells) and update PathFinder history.
        let mut contested_trk: Vec<usize> = vec![];
        let mut contested_via: Vec<usize> = vec![];
        for tr in trials.values() {
            for &c in &tr.center_trk {
                if grid.occ_trk[c] > 1 {
                    contested_trk.push(c);
                }
            }
            for &c in &tr.center_via {
                if grid.occ_via[c] > 1 {
                    contested_via.push(c);
                }
            }
        }
        contested_trk.sort_unstable();
        contested_trk.dedup();
        contested_via.sort_unstable();
        contested_via.dedup();
        let cell_conflicts = contested_trk.len() + contested_via.len();
        for c in contested_trk {
            grid.hist_trk[c] = (grid.hist_trk[c] + 0.6).min(HIST_CAP);
        }
        for c in contested_via {
            grid.hist_via[c] = (grid.hist_via[c] + 0.8).min(HIST_CAP);
        }

        // Probe exact collisions against background unlocked nets (and active-vs-active / fixed).
        let base_snap = shover.sc.snapshot();
        let base_track_len = shover.sc.tracks.len();
        let base_via_len = shover.sc.vias.len();
        let mut added: BTreeMap<String, (f64, Vec<usize>, Vec<usize>)> = BTreeMap::new();
        for net in &active_nets {
            if let Some(tr) = trials.get(net)
                && (!tr.tracks.is_empty() || !tr.vias.is_empty())
            {
                let w = widths[net];
                let lk = ripped_neighbors.get(net).is_some_and(|x| x.3);
                let (t_ids, v_ids) = apply_trial(&mut shover.sc, net, w, via_mm, drill_mm, lk, tr);
                added.insert(net.clone(), (w, t_ids, v_ids));
            }
        }
        let (bad_nets, bg_hits, hit_pts) = verify_exact(&shover.sc, &active_set, &added, base_track_len, base_via_len, shover);
        let all_connected = active_nets.iter().all(|n| unroutable.contains(n) || trials.get(n).is_some_and(|tr| tr.connected));
        let ripped_ok = bad_nets.is_empty() && bg_hits.is_empty() && all_connected && ripped_neighbors.iter().all(|(n, &(oi, _, _, _))| shover.sc.islands(n).len() <= oi);
        shover.sc.restore(base_snap);

        // Pull colliding unlocked background nets into the active negotiated set lazily, and also
        // incrementally rip newly-collided original copper on already-active neighbors.
        let mut pulled_any = false;
        for (bg_net, (seed_t, seed_v)) in bg_hits {
            if active_set.contains(&bg_net) {
                if let Some(entry) = ripped_neighbors.get_mut(&bg_net) {
                    let (rt, rv, lk) = rip_background_neighbor(&mut shover.sc, &mut grid, &bg_net, &seed_t, &seed_v, base_h2h, shover.unlock);
                    if rt > 0 || rv > 0 {
                        entry.1 += rt;
                        entry.2 += rv;
                        entry.3 |= lk;
                        base_islands_cache.insert(bg_net.clone(), shover.sc.islands(&bg_net));
                        dirty.insert(bg_net);
                        pulled_any = true;
                        continue;
                    }
                }
                for &tid in &seed_t {
                    let t = &shover.sc.tracks[tid];
                    grid.bump_history_disk(((t.a.0 + t.b.0) / 2.0, (t.a.1 + t.b.1) / 2.0), Some(t.layer), 0.30, 4.0);
                }
                for &vid in &seed_v {
                    let v = &shover.sc.vias[vid];
                    grid.bump_history_disk((v.x, v.y), None, 0.45, 5.0);
                }
                continue;
            }
            // Avoid ripping large multi-pad or wide power/ground distribution trunks (like GND, V3V3,
            // V1V8, USB0_VBUS): promote collided segments to hard fixed obstacles so signals route
            // cleanly around power trunks instead of oscillating across them.
            let too_big_plane = shover.sc.pads.iter().filter(|p| !p.is_npth && p.net == bg_net).count() > 18
                || net_widths.get(&bg_net).is_some_and(|&w| w >= 0.35);
            if ripped_neighbors.len() >= shover.max_shoved_nets || too_big_plane {
                let trk_r = grid.base_hw + grid.clr + grid.snap_eps;
                let via_r = grid.vr + grid.clr + grid.snap_eps;
                let via_hi = shover.sc.st.layers.len().saturating_sub(1);
                for &tid in &seed_t {
                    let t = &shover.sc.tracks[tid];
                    if too_big_plane && promoted_fixed_t.insert(tid) {
                        grid.paint_track_occ(t, -1);
                        grid.paint_seg_fixed(t.a, t.b, t.layer, t.width / 2.0 + trk_r, t.width / 2.0 + via_r, 0, via_hi, 1);
                    } else {
                        grid.bump_history_disk(((t.a.0 + t.b.0) / 2.0, (t.a.1 + t.b.1) / 2.0), Some(t.layer), 0.35, 6.0);
                    }
                }
                for &vid in &seed_v {
                    let v = &shover.sc.vias[vid];
                    if too_big_plane && promoted_fixed_v.insert(vid) {
                        grid.paint_via_occ(&shover.sc, v, base_h2h, -1);
                        grid.paint_via_fixed(&shover.sc, v, base_h2h, 1);
                    } else {
                        grid.bump_history_disk((v.x, v.y), None, 0.45, 6.0);
                    }
                }
                continue;
            }
            let bg_orig_isl = shover.sc.islands(&bg_net).len();
            // Capture the neighbor's actual copper width BEFORE ripping its tracks (ripping all tracks
            // would otherwise cause `default_width` to fall back to the board default 0.20 mm).
            let seed_min_w = seed_t
                .iter()
                .filter_map(|&tid| shover.sc.tracks.get(tid).map(|t| t.width))
                .fold(f64::INFINITY, f64::min);
            let pre_rip_w = shover.sc.default_width(&bg_net, net_widths, None);
            let (rt, rv, lk) = rip_background_neighbor(&mut shover.sc, &mut grid, &bg_net, &seed_t, &seed_v, base_h2h, shover.unlock);
            if rt > 0 || rv > 0 {
                let w = if seed_min_w.is_finite() { seed_min_w.min(pre_rip_w) } else { pre_rip_w };
                widths.insert(bg_net.clone(), w);
                base_islands_cache.insert(bg_net.clone(), shover.sc.islands(&bg_net));
                ripped_neighbors.insert(bg_net.clone(), (bg_orig_isl, rt, rv, lk));
                active_nets.push(bg_net.clone());
                active_set.insert(bg_net.clone());
                dirty.insert(bg_net);
                pulled_any = true;
            }
        }

        // Exact floating-point verification is the ground truth: converge immediately once 0 exact
        // hits remain and every ripped neighbor keeps its island count.
        if !pulled_any && ripped_ok {
            break;
        }

        // Reinforce exact geometric collision points via history only (never permanently brick fixed_trk).
        for (pt, lay, is_fixed) in hit_pts {
            grid.bump_history_disk(pt, lay, 0.25, if is_fixed { 8.0 } else { 2.5 });
        }
        for n in bad_nets {
            dirty.insert(n);
        }
        // Only re-route nets that are actually dirty (had exact hits or newly pulled in), or had true overlaps
        // when exact hits still exist.
        if !pulled_any && dirty.is_empty() && cell_conflicts == 0 {
            break;
        }
    }

    // Commit either the full converged solution or the maximal conflict-free subset.
    let base_after_rips = shover.sc.snapshot();
    let mut keep_targets: BTreeSet<String> = target_nets.iter().cloned().collect();

    let commit_ok = loop {
        shover.sc.restore(base_after_rips.clone());
        let base_track_len = shover.sc.tracks.len();
        let base_via_len = shover.sc.vias.len();
        let mut added: BTreeMap<String, (f64, Vec<usize>, Vec<usize>)> = BTreeMap::new();
        // Always include all ripped neighbors plus the currently kept target nets.
        for net in &active_nets {
            if !ripped_neighbors.contains_key(net) && !keep_targets.contains(net) {
                continue;
            }
            if let Some(tr) = trials.get(net)
                && (!tr.tracks.is_empty() || !tr.vias.is_empty())
            {
                let w = widths[net];
                let lk = ripped_neighbors.get(net).is_some_and(|x| x.3);
                let (t_ids, v_ids) = apply_trial(&mut shover.sc, net, w, via_mm, drill_mm, lk, tr);
                added.insert(net.clone(), (w, t_ids, v_ids));
            }
        }
        let (bad_nets, bg_hits, _) = verify_exact(&shover.sc, &active_set, &added, base_track_len, base_via_len, shover);
        let ripped_broken = ripped_neighbors.iter().any(|(n, &(oi, _, _, _))| shover.sc.islands(n).len() > oi || bad_nets.contains(n));
        let any_target_improved = keep_targets.iter().any(|n| shover.sc.islands(n).len() < orig_islands[n]);
        if bad_nets.is_empty() && bg_hits.is_empty() && !ripped_broken && any_target_improved {
            break true;
        }
        // Drop any bad or disconnected target net and retry; if a ripped neighbor itself couldn't
        // reconnect cleanly, we must abort the whole batch and restore `orig_snap`.
        let mut dropped = false;
        let bad_targets: Vec<String> = keep_targets
            .iter()
            .filter(|n| bad_nets.contains(*n) || !trials.get(*n).is_some_and(|tr| tr.connected))
            .cloned()
            .collect();
        for bt in bad_targets {
            keep_targets.remove(&bt);
            dropped = true;
        }
        if !dropped || keep_targets.is_empty() {
            break false;
        }
    };

    if !commit_ok {
        // Fallback: restore `orig_snap` and greedily commit any target net whose trial route alone
        // has 0 exact geometric collisions (needs no neighbor rips at all).
        shover.sc.restore(orig_snap.clone());
        let mut accepted: BTreeSet<String> = BTreeSet::new();
        for net in &target_nets {
            let Some(tr) = trials.get(net) else {
                continue;
            };
            if tr.tracks.is_empty() && tr.vias.is_empty() {
                continue;
            }
            let snap = shover.sc.snapshot();
            let base_track_len = shover.sc.tracks.len();
            let base_via_len = shover.sc.vias.len();
            let w = widths[net];
            let (t_ids, v_ids) = apply_trial(&mut shover.sc, net, w, via_mm, drill_mm, false, tr);
            let mut one = BTreeMap::new();
            one.insert(net.clone(), (w, t_ids, v_ids));
            let single_set: BTreeSet<String> = [net.clone()].into_iter().collect();
            let (bad, bg, _) = verify_exact(&shover.sc, &single_set, &one, base_track_len, base_via_len, shover);
            let after = shover.sc.islands(net).len();
            if bad.is_empty() && bg.is_empty() && after < orig_islands[net] {
                accepted.insert(net.clone());
            } else {
                shover.sc.restore(snap);
            }
        }
        for n in &accepted {
            prune_dangling_and_floating(&mut shover.sc, n, shover.unlock, shover.rules.clearance_mm, shover.rules.edge_mm);
        }
        update_reports(shover, routed, blocked, &accepted, pre_pf_tracks, pre_pf_vias, &orig_snap, &BTreeMap::new());
        return;
    }

    // Prune any dangling stubs, 1-layer vias, or floating pad-less pieces left behind on ripped neighbors
    // and newly routed target nets so KiCad DRC sees zero track_dangling / via_dangling regressions.
    for n in ripped_neighbors.keys() {
        prune_dangling_and_floating(&mut shover.sc, n, shover.unlock, shover.rules.clearance_mm, shover.rules.edge_mm);
    }
    for n in &keep_targets {
        prune_dangling_and_floating(&mut shover.sc, n, shover.unlock, shover.rules.clearance_mm, shover.rules.edge_mm);
    }

    // Record shoved/rerouted neighbor stats for every ripped neighbor whose copper moved.
    for (n, &(_, rt, rv, _)) in &ripped_neighbors {
        let disp = neighbor_displacement(&shover.sc, &orig_snap, n, pre_pf_tracks, pre_pf_vias);
        for _ in 0..rt {
            shover.stats.record_track(n, disp, "negotiate");
        }
        for _ in 0..rv {
            shover.stats.record_via_with_method(n, disp, "negotiate");
        }
    }
    update_reports(shover, routed, blocked, &keep_targets, pre_pf_tracks, pre_pf_vias, &orig_snap, &ripped_neighbors);
}

#[allow(clippy::too_many_arguments)]
fn update_reports(
    shover: &Shover,
    routed: &mut [RoutedNet],
    blocked: &mut Vec<String>,
    committed_targets: &BTreeSet<String>,
    pre_pf_tracks: usize,
    pre_pf_vias: usize,
    orig_snap: &crate::shove::SceneSnap,
    ripped_neighbors: &BTreeMap<String, (usize, usize, usize, bool)>,
) {
    let shoved_list: Vec<String> = ripped_neighbors.keys().cloned().collect();
    let multi_target = committed_targets.len() > 1 && !shoved_list.is_empty();
    let clr = shover.rules.clearance_mm;

    for r in routed.iter_mut() {
        if !committed_targets.contains(&r.net) {
            continue;
        }
        let after = shover.sc.islands(&r.net).len();
        r.after_islands = after;
        r.connected = after <= 1;
        let segs_added = shover.sc.tracks.iter().skip(pre_pf_tracks).filter(|t| t.alive && t.net == r.net).count();
        let vias_added = shover.sc.vias.iter().skip(pre_pf_vias).filter(|v| v.alive && v.net == r.net).count();
        r.segments_added += segs_added;
        r.vias_added += vias_added;

        let net_shoved: Vec<String> = if !multi_target {
            shoved_list.clone()
        } else {
            // Attribute ripped neighbors whose ripped original copper overlaps this target's new
            // tracks/vias; if none match directly (indirect cascade), report the batch list.
            let mut direct = vec![];
            for bn in &shoved_list {
                let hit = orig_snap.tracks.iter().enumerate().any(|(tid, ot)| {
                    ot.alive
                        && ot.net == *bn
                        && !shover.sc.tracks.get(tid).is_some_and(|cur| cur.alive)
                        && (shover.sc.tracks.iter().skip(pre_pf_tracks).any(|nt| {
                            nt.alive && nt.net == r.net && nt.layer == ot.layer && crate::tune::seg_seg(nt.a, nt.b, ot.a, ot.b) < (nt.width + ot.width) / 2.0 + clr + 0.05
                        }) || shover.sc.vias.iter().skip(pre_pf_vias).any(|nv| {
                            nv.alive && nv.net == r.net && point_seg_dist((nv.x, nv.y), ot.a, ot.b) < nv.size / 2.0 + ot.width / 2.0 + clr + 0.05
                        }))
                }) || orig_snap.vias.iter().enumerate().any(|(vid, ov)| {
                    ov.alive
                        && ov.net == *bn
                        && !shover.sc.vias.get(vid).is_some_and(|cur| cur.alive)
                        && (shover.sc.tracks.iter().skip(pre_pf_tracks).any(|nt| {
                            nt.alive && nt.net == r.net && ov.lo <= nt.layer && nt.layer <= ov.hi && point_seg_dist((ov.x, ov.y), nt.a, nt.b) < nt.width / 2.0 + ov.size / 2.0 + clr + 0.05
                        }) || shover.sc.vias.iter().skip(pre_pf_vias).any(|nv| {
                            nv.alive && nv.net == r.net && dist((nv.x, nv.y), (ov.x, ov.y)) < (nv.size + ov.size) / 2.0 + clr + 0.05
                        }))
                });
                if hit {
                    direct.push(bn.clone());
                }
            }
            if direct.is_empty() { shoved_list.clone() } else { direct }
        };

        if r.connected {
            r.blocked_at = None;
            r.blockers.clear();
            for s in &net_shoved {
                if !r.shoved_nets.contains(s) {
                    r.shoved_nets.push(s.clone());
                }
            }
            r.done.push(if net_shoved.is_empty() {
                "routed via PathFinder grid".to_string()
            } else {
                format!("routed via PathFinder negotiating {} neighbor net(s)", net_shoved.len())
            });
        } else if after < r.before_islands {
            r.done.push(format!("partially closed {} -> {} islands via PathFinder", r.before_islands, after));
        }
    }
    blocked.retain(|n| {
        routed
            .iter()
            .find(|r| &r.net == n)
            .is_none_or(|r| !r.connected)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;
    use crate::length;
    use crate::shove::{RoutedNet, Scene, ShoveStats, Shover};
    use crate::tune::Rules;

    fn pf_test_board(extra: &str) -> Board {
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
  (gr_rect (start 0 0) (end 24 18) (layer "Edge.Cuts") (stroke (width 0.1)))
{extra}
)"#
        );
        Board::from_str(s).expect("parse board")
    }

    fn pad_fp(refdes: &str, x: f64, y: f64, net: &str, layer: &str) -> String {
        format!(
            r#"  (footprint "t:p" (layer "{layer}") (at {x} {y})
    (property "Reference" "{refdes}" (at 0 0))
    (pad "1" smd rect (at 0 0) (size 0.5 0.5) (layers "{layer}") (net "{net}"))
  )"#
        )
    }

    fn seg(net: &str, layer: &str, x0: f64, y0: f64, x1: f64, y1: f64, w: f64, locked: bool, uuid: &str) -> String {
        let lk = if locked { " (locked yes)" } else { "" };
        format!(r#"  (segment (start {x0} {y0}) (end {x1} {y1}) (width {w}){lk} (layer "{layer}") (net "{net}") (uuid "{uuid}"))"#)
    }

    fn default_rules() -> Rules {
        Rules { board_clearance_mm: 0.15, clearance_mm: 0.16, edge_mm: 0.3, hole_to_hole_mm: 0.5, via_mm: 0.4, drill_mm: 0.2 }
    }

    #[test]
    fn pathfinder_resolves_walled_crossing_deterministically() {
        // Locked horizontal fences K box in a corridor (y = 6..12) on both F.Cu and B.Cu extending
        // close enough to the board edges that no track can detour outside. Inside the corridor,
        // unlocked vertical tracks B (F.Cu) and C (B.Cu) both sit at x = 12.0 (0 shorts to K,
        // since their pads stay strictly inside y = 6.7..11.3). Neither layer has an unobstructed
        // crossing and no via fits between B and C without moving one of them, so PathFinder must
        // negotiate and reroute at least one neighbor deterministically.
        let extra = [
            pad_fp("A1", 4.0, 9.0, "A", "F.Cu"),
            pad_fp("A2", 20.0, 9.0, "A", "F.Cu"),
            pad_fp("B1", 12.0, 6.7, "B", "F.Cu"),
            pad_fp("B2", 12.0, 11.3, "B", "F.Cu"),
            pad_fp("C1", 12.0, 6.7, "C", "B.Cu"),
            pad_fp("C2", 12.0, 11.3, "C", "B.Cu"),
            pad_fp("KF1", 0.7, 6.0, "K", "F.Cu"),
            pad_fp("KF2", 23.3, 6.0, "K", "F.Cu"),
            pad_fp("KF3", 0.7, 12.0, "K", "F.Cu"),
            pad_fp("KF4", 23.3, 12.0, "K", "F.Cu"),
            pad_fp("KB1", 0.7, 6.0, "K", "B.Cu"),
            pad_fp("KB2", 23.3, 6.0, "K", "B.Cu"),
            pad_fp("KB3", 0.7, 12.0, "K", "B.Cu"),
            pad_fp("KB4", 23.3, 12.0, "K", "B.Cu"),
            seg("K", "F.Cu", 0.7, 6.0, 23.3, 6.0, 0.3, true, "u-kf1"),
            seg("K", "F.Cu", 0.7, 12.0, 23.3, 12.0, 0.3, true, "u-kf2"),
            seg("K", "B.Cu", 0.7, 6.0, 23.3, 6.0, 0.3, true, "u-kb1"),
            seg("K", "B.Cu", 0.7, 12.0, 23.3, 12.0, 0.3, true, "u-kb2"),
            seg("B", "F.Cu", 12.0, 6.7, 12.0, 11.3, 0.15, false, "u-b1"),
            seg("C", "B.Cu", 12.0, 6.7, 12.0, 11.3, 0.15, false, "u-c1"),
        ]
        .join("\n");
        let b = pf_test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let net_widths = BTreeMap::new();

        let run_once = || {
            let mut sh = Shover {
                sc: Scene::build(&b, &st, &crit),
                rules: default_rules(),
                layers: vec![0, 1],
                max_shove_mm: 2.0,
                max_shoved_nets: 6,
                unlock: false,
                min_width_mm: None,
                stats: ShoveStats::default(),
            };
            let mut routed = vec![RoutedNet {
                net: "A".into(),
                before_islands: 2,
                after_islands: 2,
                connected: false,
                segments_added: 0,
                vias_added: 0,
                shoved_nets: vec![],
                done: vec![],
                blocked_at: None,
                blockers: vec![],
                pad_escape_impossible: false,
            }];
            let mut blocked = vec!["A".to_string()];
            negotiate_blocked(&mut sh, &mut routed, &mut blocked, &net_widths, Some(0.15));
            assert!(routed[0].connected, "PathFinder must connect A");
            assert!(routed[0].done.iter().any(|s| s.contains("PathFinder")), "done must report PathFinder: {:?}", routed[0].done);
            assert!(!routed[0].shoved_nets.is_empty(), "PathFinder must negotiate at least one crossing neighbor");
            let shoved_rep = sh.stats.to_report();
            assert!(shoved_rep.iter().any(|s| s.method.contains("negotiate")), "stats must record negotiate method: {:?}", shoved_rep);
            assert!(blocked.is_empty());
            assert_eq!(sh.sc.islands("A").len(), 1);
            assert_eq!(sh.sc.islands("B").len(), 1);
            assert_eq!(sh.sc.islands("C").len(), 1);
            // Locked wall tracks K must remain untouched.
            assert!(sh.sc.tracks.iter().filter(|t| t.net == "K").all(|t| t.alive && t.orig_idx.is_some()));
            let ops = sh.emit_ops();
            assert!(crate::edit::apply(&b, &ops).is_ok());
            serde_json::to_string(&ops).unwrap()
        };

        let ops1 = run_once();
        let ops2 = run_once();
        assert_eq!(ops1, ops2, "PathFinder must be bit-for-bit deterministic across runs");
    }

    #[test]
    fn pathfinder_handles_empty_layer_anchors_without_panic() {
        // B.Cu-only open net A routed with --layers F.Cu has no anchors on the routed layers;
        // PfGrid::search must return None cleanly instead of panicking on bbox underflow.
        let extra = [
            pad_fp("A1", 4.0, 9.0, "A", "B.Cu"),
            pad_fp("A2", 20.0, 9.0, "A", "B.Cu"),
        ]
        .join("\n");
        let b = pf_test_board(&extra);
        let st = length::stack(&b);
        let crit = BTreeSet::new();
        let net_widths = BTreeMap::new();
        let mut sh = Shover {
            sc: Scene::build(&b, &st, &crit),
            rules: default_rules(),
            layers: vec![0],
            max_shove_mm: 2.0,
            max_shoved_nets: 6,
            unlock: false,
            min_width_mm: None,
            stats: ShoveStats::default(),
        };
        let mut routed = vec![RoutedNet {
            net: "A".into(),
            before_islands: 2,
            after_islands: 2,
            connected: false,
            segments_added: 0,
            vias_added: 0,
            shoved_nets: vec![],
            done: vec![],
            blocked_at: None,
            blockers: vec![],
            pad_escape_impossible: false,
        }];
        let mut blocked = vec!["A".to_string()];
        negotiate_blocked(&mut sh, &mut routed, &mut blocked, &net_widths, Some(0.15));
        assert!(!routed[0].connected);
        assert_eq!(blocked, vec!["A"]);
    }

    #[test]
    fn pathfinder_refuses_to_rip_critical_wall() {
        // Complete locked + critical F.Cu wall sealing A1 from A2 on a 1-layer search must never be crossed.
        let extra = [
            pad_fp("A1", 4.0, 9.0, "A", "F.Cu"),
            pad_fp("A2", 20.0, 9.0, "A", "F.Cu"),
            pad_fp("K1", 12.0, 0.5, "K", "F.Cu"),
            pad_fp("K2", 12.0, 17.5, "K", "F.Cu"),
            seg("K", "F.Cu", 12.0, 0.5, 12.0, 17.5, 0.25, false, "u-crit"),
        ]
        .join("\n");
        let b = pf_test_board(&extra);
        let st = length::stack(&b);
        let crit: BTreeSet<String> = ["K".to_string()].into_iter().collect();
        let net_widths = BTreeMap::new();
        let mut sh = Shover {
            sc: Scene::build(&b, &st, &crit),
            rules: default_rules(),
            layers: vec![0],
            max_shove_mm: 2.0,
            max_shoved_nets: 6,
            unlock: true,
            min_width_mm: None,
            stats: ShoveStats::default(),
        };
        let mut routed = vec![RoutedNet {
            net: "A".into(),
            before_islands: 2,
            after_islands: 2,
            connected: false,
            segments_added: 0,
            vias_added: 0,
            shoved_nets: vec![],
            done: vec![],
            blocked_at: None,
            blockers: vec![],
            pad_escape_impossible: false,
        }];
        let mut blocked = vec!["A".to_string()];
        negotiate_blocked(&mut sh, &mut routed, &mut blocked, &net_widths, Some(0.15));
        assert!(!routed[0].connected);
        assert_eq!(blocked, vec!["A"]);
        assert!(sh.sc.tracks.iter().any(|t| t.net == "K" && t.alive && t.orig_idx.is_some()));
    }
}
