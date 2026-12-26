//! Signal and power integrity checks (`pcb sipi`, `ir-drop`, `impedance`, `crosstalk` in `pcb check`, 0.20.0).
//!
//! Three deterministic board-level checks derived from the board's copper geometry and stackup:
//! - **DC IR-drop & Joule heating:** computes worst-case pad-to-pad resistance (at 70 °C copper resistivity,
//!   including via barrels with 18 µm plating and sheet resistance of pours) on every net carrying `current_a`,
//!   reporting voltage drop (`drop_mv`, `drop_pct`) and power loss (`power_mw`).
//! - **Routed impedance:** evaluates actual routed segment widths (and coupled pair gaps) on nets with `z0_ohm`
//!   or `zdiff_ohm` against the board's `(stackup ...)` (or fab default stackup) using Hammerstad-Jensen
//!   microstrip and IPC-2141 stripline equations from `stackup.rs`.
//! - **Same-layer parallel crosstalk:** sums same-layer parallel overlap between distinct non-DC, non-paired
//!   signal nets closer than `min(3 * h, 0.75)` mm, estimating worst NEXT coupling ratio `1 / (1 + (s/h)^2)`.

use crate::board::{Board, Pad, Track};
use crate::fab::{self, FabStackup, Ply};
use crate::project::{carrying_pads, Loaded, Project};
use crate::route::{in_pad, pad_on_layer, point_in_poly, point_seg_dist};
use crate::stackup::{diff_microstrip, diff_stripline, microstrip, stripline};
use anyhow::Result;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// Copper resistivity at 70 °C in ohm·mm (`1.724e-5 * (1 + 0.00393 * 45)`).
/// Dividing `RHO_70_OHM_MM * L_mm / (W_mm * t_mm)` yields ohms; `* 1000.0` yields milliohms.
const RHO_70_MOHM_MM: f64 = 0.02029;
/// Minimum via barrel plating thickness (mm), matching JLCPCB's 18 µm spec and `copper.rs`.
const VIA_PLATING_MM: f64 = 0.018;
/// Default dielectric height (mm) when no stackup is present: 2-layer vs 4+ layer.
const DEFAULT_2L_H_MM: f64 = 1.50;
const DEFAULT_ML_H_MM: f64 = 0.2104;
const DEFAULT_ER: f64 = 4.4;
/// Ignore pad-entry necks shorter than this when judging routed characteristic impedance.
const IMPEDANCE_MIN_SEG_MM: f64 = 0.5;

#[derive(Debug, Clone)]
pub struct LayerGeom {
    pub copper_mm: f64,
    /// Dielectric distance to nearest reference plane, mm.
    pub h_mm: f64,
    /// Stripline total dielectric `b = h_above + h_below + t` (None for microstrip).
    pub b_mm: Option<f64>,
    pub er: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IrDropRow {
    pub net: String,
    pub current_a: f64,
    pub voltage_v: Option<f64>,
    pub from: String,
    pub to: String,
    pub resistance_mohm: f64,
    pub drop_mv: f64,
    pub drop_pct: Option<f64>,
    pub power_mw: f64,
    pub limit_mv: Option<f64>,
    pub limit_pct: Option<f64>,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImpedanceRow {
    pub net: String,
    pub kind: String,
    pub target_ohm: f64,
    pub tol_pct: f64,
    pub min_ohm: f64,
    pub max_ohm: f64,
    pub mean_ohm: f64,
    pub checked_mm: f64,
    pub out_of_spec_mm: f64,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrosstalkRow {
    pub net_a: String,
    pub net_b: String,
    pub layer: String,
    pub parallel_mm: f64,
    pub min_gap_mm: f64,
    pub threshold_mm: f64,
    pub est_coupling_pct: f64,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub stackup_source: String,
    pub board_thickness_mm: f64,
    pub ir_drop: Vec<IrDropRow>,
    pub impedance: Vec<ImpedanceRow>,
    pub crosstalk: Vec<CrosstalkRow>,
    pub findings: Vec<(String, String, String)>,
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Extract copper/dielectric geometry per copper layer from the board's `(stackup ...)` or fab default.
pub fn resolve_stackup(b: &Board, fab_name: Option<&str>) -> (String, f64, BTreeMap<String, LayerGeom>) {
    if let Some((total, geoms)) = parse_board_stackup(b) {
        return ("board".into(), total, geoms);
    }
    if let Some(name) = fab_name
        && let Some(f) = fab::load(name)
        && let Some(st) = f.stackups.iter().find(|s| s.default).or_else(|| f.stackups.first())
    {
        let (total, geoms) = from_fab_stackup(st);
        return (format!("fab:{}", st.id), total, geoms);
    }
    // Fallback when neither board nor fab carries a stackup
    let mut layers = b.copper_layers.clone();
    if layers.is_empty() {
        layers = vec!["F.Cu".into(), "B.Cu".into()];
    }
    let multi = layers.len() > 2;
    let mut map = BTreeMap::new();
    for l in &layers {
        let is_outer = l == "F.Cu" || l == "B.Cu";
        let t = if is_outer { 0.035 } else { 0.0175 };
        let h = if multi { DEFAULT_ML_H_MM } else { DEFAULT_2L_H_MM };
        map.insert(
            l.clone(),
            LayerGeom {
                copper_mm: t,
                h_mm: h,
                b_mm: if is_outer { None } else { Some(h + 1.065 + t) },
                er: DEFAULT_ER,
            },
        );
    }
    ("default".into(), 1.6, map)
}

fn parse_board_stackup(b: &Board) -> Option<(f64, BTreeMap<String, LayerGeom>)> {
    let st = b.root.find("setup")?.find("stackup")?;
    let mut plies: Vec<Ply> = vec![];
    for l in st.find_all("layer") {
        let name = l.arg(1)?.to_string();
        let kind = l.find("type").and_then(|x| x.arg(1)).unwrap_or("");
        let thickness = l.find("thickness").and_then(|x| x.num(1)).unwrap_or(0.0);
        let er = l.find("epsilon_r").and_then(|x| x.num(1));
        if kind == "copper" && thickness > 0.0 {
            plies.push(Ply { kind: "copper".into(), thickness_mm: thickness, er: None, material: None });
        } else if matches!(kind, "core" | "prepreg" | "dielectric") && thickness > 0.0 {
            plies.push(Ply { kind: kind.into(), thickness_mm: thickness, er: Some(er.unwrap_or(DEFAULT_ER)), material: None });
        } else if name.ends_with(".Cu") && thickness > 0.0 {
            plies.push(Ply { kind: "copper".into(), thickness_mm: thickness, er: None, material: None });
        }
    }
    let cu_count = plies.iter().filter(|p| p.kind == "copper").count();
    if cu_count < 2 {
        return None;
    }
    let total: f64 = plies.iter().map(|p| p.thickness_mm).sum();
    let fs = FabStackup { id: "board".into(), default: true, thickness_mm: total, plies };
    Some(from_fab_stackup(&fs))
}

fn from_fab_stackup(st: &FabStackup) -> (f64, BTreeMap<String, LayerGeom>) {
    let cu_idx: Vec<usize> = st.plies.iter().enumerate().filter(|(_, p)| p.kind == "copper").map(|(i, _)| i).collect();
    let names = crate::stackup::layer_names(cu_idx.len());
    let diel = |a: usize, b: usize| -> (f64, f64) {
        let ps = &st.plies[a + 1..b];
        let h: f64 = ps.iter().map(|p| p.thickness_mm).sum();
        let inv: f64 = ps.iter().map(|p| p.thickness_mm / p.er.unwrap_or(DEFAULT_ER)).sum();
        (h, if inv > 0.0 { h / inv } else { DEFAULT_ER })
    };
    let mut map = BTreeMap::new();
    for (ci, &pi) in cu_idx.iter().enumerate() {
        let t = st.plies[pi].thickness_mm;
        let above = if ci > 0 { Some(diel(cu_idx[ci - 1], pi)) } else { None };
        let below = if ci + 1 < cu_idx.len() { Some(diel(pi, cu_idx[ci + 1])) } else { None };
        let (h, b_mm, er) = match (above, below) {
            (None, Some((h, er))) | (Some((h, er)), None) => (h, None, er),
            (Some((ha, era)), Some((hb, erb))) => {
                let b_tot = ha + hb + t;
                let er_eff = (ha + hb) / (ha / era + hb / erb);
                (ha.min(hb), Some(b_tot), er_eff)
            }
            (None, None) => (DEFAULT_2L_H_MM, None, DEFAULT_ER),
        };
        map.insert(names[ci].clone(), LayerGeom { copper_mm: t, h_mm: h, b_mm, er });
    }
    (st.thickness_mm, map)
}

// --- 1. DC IR-drop & Joule heating ---

#[derive(Copy, Clone)]
struct State {
    cost: f64,
    node: usize,
}
impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.cost.to_bits() == other.cost.to_bits() && self.node == other.node
    }
}
impl Eq for State {}
impl Ord for State {
    fn cmp(&self, other: &Self) -> Ordering {
        other.cost.total_cmp(&self.cost).then_with(|| self.node.cmp(&other.node))
    }
}
impl PartialOrd for State {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Compute worst-case DC path resistance (mOhm) between `targets` pads (or all pads if `targets` is empty) on `net`.
pub fn dc_resistance_mohm(
    b: &Board,
    net: &str,
    targets: &[(usize, usize)],
    geoms: &BTreeMap<String, LayerGeom>,
    board_h_mm: f64,
) -> Option<(String, String, f64)> {
    // Nodes: pads first, then cut segments, then vias, then zone fill islands.
    let mut pads: Vec<(usize, usize, &Pad)> = vec![];
    for (fi, f) in b.footprints.iter().enumerate() {
        for (pi, q) in f.pads.iter().enumerate() {
            if q.net == net {
                pads.push((fi, pi, q));
            }
        }
    }
    if pads.len() < 2 {
        return None;
    }

    // Cut segments at junctions/vias/pads so resistance counts only the traversed portion.
    let raw: Vec<((f64, f64), (f64, f64), &str, f64)> = b
        .tracks
        .iter()
        .filter(|t| t.net == net)
        .map(|t| ((t.x0, t.y0), (t.x1, t.y1), t.layer.as_str(), t.width))
        .chain(b.arcs.iter().filter(|a| a.net == net).map(|a| (a.start, a.end, a.layer.as_str(), a.width)))
        .collect();
    let vias: Vec<&crate::board::Via> = b.vias.iter().filter(|v| v.net == net).collect();

    let mut segs: Vec<((f64, f64), (f64, f64), &str, f64)> = vec![];
    for (i, &(p0, p1, layer, width)) in raw.iter().enumerate() {
        let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
        let len2 = dx * dx + dy * dy;
        if len2 < 1e-12 {
            continue;
        }
        let along = |q: (f64, f64)| ((q.0 - p0.0) * dx + (q.1 - p0.1) * dy) / len2;
        let on = |t: f64| (p0.0 + dx * t, p0.1 + dy * t);
        let mut cuts = vec![];
        for (j, &(q0, q1, ol, _)) in raw.iter().enumerate() {
            if j != i && ol == layer {
                for q in [q0, q1] {
                    if point_seg_dist(q, p0, p1) <= 1e-3 {
                        cuts.push(along(q));
                    }
                }
            }
        }
        for v in &vias {
            if point_seg_dist((v.x, v.y), p0, p1) <= v.size / 2.0 + 1e-3 {
                cuts.push(along((v.x, v.y)));
            }
        }
        for &(_, _, q) in &pads {
            let t = along((q.x, q.y));
            if pad_on_layer(q, layer) && (0.0..=1.0).contains(&t) && in_pad(q, on(t)) {
                cuts.push(t);
            }
        }
        let eps = 1e-3 / len2.sqrt();
        cuts.retain(|t| *t > eps && *t < 1.0 - eps);
        cuts.sort_by(|a, c| a.total_cmp(c));
        cuts.dedup_by(|a, c| (*a - *c).abs() < eps);
        let mut cur = p0;
        for t in cuts {
            let nxt = on(t);
            segs.push((cur, nxt, layer, width));
            cur = nxt;
        }
        segs.push((cur, p1, layer, width));
    }

    let np = pads.len();
    let ns = segs.len();
    let nv = vias.len();
    let mut fills: Vec<(&str, &Vec<(f64, f64)>)> = vec![];
    for z in b.zones.iter().filter(|z| z.net == net) {
        for (layer, poly) in &z.filled {
            if poly.len() >= 3 {
                fills.push((layer.as_str(), poly));
            }
        }
    }
    let nf = fills.len();
    let n_nodes = np + ns + nv + nf;
    let mut r_node = vec![0.0_f64; n_nodes];
    let thickness_of = |layer: &str| geoms.get(layer).map(|g| g.copper_mm).unwrap_or(if layer == "F.Cu" || layer == "B.Cu" { 0.035 } else { 0.0175 });

    for (i, &(p0, p1, layer, width)) in segs.iter().enumerate() {
        let len = (p1.0 - p0.0).hypot(p1.1 - p0.1);
        let w = width.max(0.05);
        let t = thickness_of(layer);
        // Resistance in mOhm: RHO_70_MOHM_MM * 1000 * L / (W * t)
        // Wait: R = rho * L / (W * t). rho_70 = 2.029e-8 ohm*m = 2.029e-5 ohm*mm = 0.02029 mOhm*mm.
        // Check: 10 mm track, 0.25 mm wide, 0.035 mm thick -> 0.02029 * 10 / (0.25 * 0.035) = 23.19 mOhm. Exact!
        r_node[np + i] = RHO_70_MOHM_MM * len / (w * t);
    }
    for (i, v) in vias.iter().enumerate() {
        let d = v.drill.max(0.15);
        let area = std::f64::consts::PI * d * VIA_PLATING_MM;
        r_node[np + ns + i] = RHO_70_MOHM_MM * board_h_mm / area;
    }

    let mut adj: Vec<Vec<(usize, f64)>> = vec![vec![]; n_nodes];
    let mut link = |a: usize, b_idx: usize, extra: f64| {
        adj[a].push((b_idx, r_node[b_idx] + extra));
        adj[b_idx].push((a, r_node[a] + extra));
    };

    // Track-track endpoints
    for (i, &(a0, a1, la, _)) in segs.iter().enumerate() {
        for (j, &(b0, b1, lb, _)) in segs.iter().enumerate().skip(i + 1) {
            if la == lb
                && ((a0.0 - b0.0).hypot(a0.1 - b0.1) <= 5e-3
                    || (a0.0 - b1.0).hypot(a0.1 - b1.1) <= 5e-3
                    || (a1.0 - b0.0).hypot(a1.1 - b0.1) <= 5e-3
                    || (a1.0 - b1.0).hypot(a1.1 - b1.1) <= 5e-3)
            {
                link(np + i, np + j, 0.0);
            }
        }
    }
    // Pad-track and pad-via
    for (pi, &(_, _, q)) in pads.iter().enumerate() {
        for (si, &(a0, a1, la, _)) in segs.iter().enumerate() {
            if pad_on_layer(q, la) && (in_pad(q, a0) || in_pad(q, a1)) {
                link(pi, np + si, 0.0);
            }
        }
        for (vi, v) in vias.iter().enumerate() {
            if v.layers.iter().any(|l| pad_on_layer(q, l)) && in_pad(q, (v.x, v.y)) {
                link(pi, np + ns + vi, 0.0);
            }
        }
    }
    // Via-track and via-via
    for (vi, v) in vias.iter().enumerate() {
        for (si, &(a0, a1, la, _)) in segs.iter().enumerate() {
            let r = v.size / 2.0 + 5e-3;
            if (a0.0 - v.x).hypot(a0.1 - v.y) <= r || (a1.0 - v.x).hypot(a1.1 - v.y) <= r {
                let _ = la;
                link(np + ns + vi, np + si, 0.0);
            }
        }
        for (vj, v2) in vias.iter().enumerate().skip(vi + 1) {
            if (v.x - v2.x).hypot(v.y - v2.y) <= (v.size + v2.size) / 2.0 + 5e-3 {
                link(np + ns + vi, np + ns + vj, 0.0);
            }
        }
    }
    // Zone fill connections (low sheet resistance: 1 square ~ RHO_70_MOHM_MM / t ≈ 0.58 mOhm on 1 oz)
    for (fi_idx, &(flayer, poly)) in fills.iter().enumerate() {
        let fnode = np + ns + nv + fi_idx;
        let sheet_half = 0.5 * RHO_70_MOHM_MM / thickness_of(flayer);
        for (pi, &(_, _, q)) in pads.iter().enumerate() {
            if pad_on_layer(q, flayer) && point_in_poly((q.x, q.y), poly) {
                link(pi, fnode, sheet_half);
            }
        }
        for (vi, v) in vias.iter().enumerate() {
            if point_in_poly((v.x, v.y), poly) {
                link(np + ns + vi, fnode, sheet_half);
            }
        }
        for (si, &(a0, a1, la, _)) in segs.iter().enumerate() {
            if la == flayer && (point_in_poly(a0, poly) || point_in_poly(a1, poly)) {
                link(np + si, fnode, sheet_half);
            }
        }
    }

    let pad_indices: Vec<usize> = if targets.len() >= 2 {
        pads.iter().enumerate().filter(|(_, (fi, pi, _))| targets.contains(&(*fi, *pi))).map(|(i, _)| i).collect()
    } else {
        (0..np).collect()
    };
    if pad_indices.len() < 2 {
        return None;
    }

    let mut worst: Option<(usize, usize, f64)> = None;
    for &src in &pad_indices {
        let mut dist = vec![f64::INFINITY; n_nodes];
        let mut heap = BinaryHeap::new();
        dist[src] = 0.0;
        heap.push(State { cost: 0.0, node: src });
        while let Some(State { cost, node }) = heap.pop() {
            if cost > dist[node] + 1e-12 {
                continue;
            }
            for &(nxt, w) in &adj[node] {
                let nc = cost + w;
                if nc + 1e-12 < dist[nxt] {
                    dist[nxt] = nc;
                    heap.push(State { cost: nc, node: nxt });
                }
            }
        }
        for &dst in &pad_indices {
            if dst <= src {
                continue;
            }
            if dist[dst].is_finite() && worst.is_none_or(|(_, _, best_r)| dist[dst] > best_r) {
                worst = Some((src, dst, dist[dst]));
            }
        }
    }
    let (a, c, r_mohm) = worst?;
    let label = |idx: usize| {
        let (fi, _, q) = pads[idx];
        format!("{}.{}", b.footprints[fi].reference, q.number)
    };
    Some((label(a), label(c), r_mohm))
}

// --- 2. Routed impedance & 3. Same-layer parallel crosstalk ---

/// Parallel overlap length (mm) and edge-to-edge spacing (mm) between two coplanar segments, if nearly parallel.
fn parallel_overlap(a: &Track, b: &Track) -> Option<(f64, f64)> {
    let (ax, ay) = (a.x1 - a.x0, a.y1 - a.y0);
    let la = ax.hypot(ay);
    let (bx, by) = (b.x1 - b.x0, b.y1 - b.y0);
    let lb = bx.hypot(by);
    if la < 1e-6 || lb < 1e-6 {
        return None;
    }
    let (ux, uy) = (ax / la, ay / la);
    let cos = (ux * bx + uy * by) / lb;
    if cos.abs() < 0.985 {
        return None;
    }
    // Project b's endpoints onto a's axis
    let p0 = (b.x0 - a.x0) * ux + (b.y0 - a.y0) * uy;
    let p1 = (b.x1 - a.x0) * ux + (b.y1 - a.y0) * uy;
    let lo = p0.min(p1).max(0.0);
    let hi = p0.max(p1).min(la);
    let ov = hi - lo;
    if ov <= 1e-4 {
        return None;
    }
    // Perpendicular centre-to-centre distance at the midpoint of the overlap
    let bm_x = 0.5 * (b.x0 + b.x1);
    let bm_y = 0.5 * (b.y0 + b.y1);
    let perp = ((bm_x - a.x0) * (-uy) + (bm_y - a.y0) * ux).abs();
    let gap = (perp - 0.5 * (a.width + b.width)).max(0.0);
    Some((ov, gap))
}

fn seg_z0(w: f64, g: &LayerGeom) -> f64 {
    if let Some(b) = g.b_mm {
        stripline(w, b, g.copper_mm, g.er)
    } else {
        microstrip(w, g.h_mm, g.copper_mm, g.er)
    }
}

fn seg_zdiff(w: f64, s: f64, g: &LayerGeom) -> f64 {
    if let Some(b) = g.b_mm {
        diff_stripline(w, s, b, g.copper_mm, g.er)
    } else {
        diff_microstrip(w, s, g.h_mm, g.copper_mm, g.er)
    }
}

/// Run all SI/PI analyses on a board against `Project`.
pub fn analyze(b: &Board, p: &Project) -> Report {
    let (stackup_source, board_h_mm, geoms) = resolve_stackup(b, Some(&p.project.fab));
    let mut ir_drop = vec![];
    let mut impedance = vec![];
    let mut crosstalk = vec![];
    let mut findings: Vec<(String, String, String)> = vec![];

    // 1. DC IR-Drop on every net with `current_a`
    for (net, rule) in &p.nets {
        let Some(amps) = rule.current_a else { continue };
        let targets = if rule.carries.is_empty() { vec![] } else { carrying_pads(b, net, &rule.carries) };
        let Some((from, to, r_mohm)) = dc_resistance_mohm(b, net, &targets, &geoms, board_h_mm) else { continue };
        let drop_mv = amps * r_mohm;
        let drop_pct = rule.voltage_v.filter(|v| *v > 0.0).map(|v| (drop_mv / (v * 1000.0)) * 100.0);
        let power_mw = amps * amps * r_mohm;
        let over_mv = rule.max_drop_mv.is_some_and(|lim| drop_mv > lim + 1e-6);
        let over_pct = rule.max_drop_pct.is_some_and(|lim| drop_pct.is_some_and(|pct| pct > lim + 1e-6));
        let ok = !over_mv && !over_pct;
        if !ok {
            let lim_str = match (rule.max_drop_mv, rule.max_drop_pct) {
                (Some(mv), Some(pc)) => format!("limits {mv} mV / {pc}%"),
                (Some(mv), None) => format!("limit {mv} mV"),
                (None, Some(pc)) => format!("limit {pc}%"),
                (None, None) => String::new(),
            };
            let pct_str = drop_pct.map(|v| format!(" ({v:.2}%)")).unwrap_or_default();
            findings.push((
                "ir-drop".into(),
                net.clone(),
                format!(
                    "{net} ({from} -> {to}) at {amps} A drops {drop_mv:.1} mV{pct_str} across {r_mohm:.1} mΩ ({power_mw:.1} mW Joule heating; {lim_str})"
                ),
            ));
        }
        ir_drop.push(IrDropRow {
            net: net.clone(),
            current_a: amps,
            voltage_v: rule.voltage_v,
            from,
            to,
            resistance_mohm: r2(r_mohm),
            drop_mv: r2(drop_mv),
            drop_pct: drop_pct.map(r2),
            power_mw: r2(power_mw),
            limit_mv: rule.max_drop_mv,
            limit_pct: rule.max_drop_pct,
            ok,
        });
    }

    // Collect known differential pairs from `[nets.*].pair_with` and `[[length]].pairs`
    let mut diff_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for g in &p.length {
        for [a, c] in &g.pairs {
            let (lo, hi) = if a < c { (a.clone(), c.clone()) } else { (c.clone(), a.clone()) };
            diff_pairs.insert((lo, hi));
        }
    }
    for (net, rule) in &p.nets {
        if let Some(ref partner) = rule.pair_with {
            let (lo, hi) = if net < partner { (net.clone(), partner.clone()) } else { (partner.clone(), net.clone()) };
            diff_pairs.insert((lo, hi));
        }
    }

    // 2. Routed impedance (single-ended and differential)
    let mut checked_diff_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for (net, rule) in &p.nets {
        let tol = rule.z_tol_pct.unwrap_or(10.0);
        if let Some(target) = rule.z0_ohm {
            let mut sum_zl = 0.0;
            let mut sum_l = 0.0;
            let mut out_l = 0.0;
            let mut min_z = f64::INFINITY;
            let mut max_z = 0.0_f64;
            for t in b.tracks.iter().filter(|t| t.net == *net) {
                let len = (t.x1 - t.x0).hypot(t.y1 - t.y0);
                if len < IMPEDANCE_MIN_SEG_MM {
                    continue;
                }
                let Some(g) = geoms.get(&t.layer) else { continue };
                let z = seg_z0(t.width, g);
                if !z.is_finite() {
                    continue;
                }
                sum_zl += z * len;
                sum_l += len;
                min_z = min_z.min(z);
                max_z = max_z.max(z);
                if (z - target).abs() / target * 100.0 > tol + 1e-6 {
                    out_l += len;
                }
            }
            if sum_l > 0.0 {
                let mean = sum_zl / sum_l;
                let ok = out_l <= 1e-6;
                let detail = format!("stackup {stackup_source}, {sum_l:.2} mm checked ({out_l:.2} mm out of ±{tol:.1}% spec)");
                if !ok {
                    findings.push((
                        "impedance".into(),
                        net.clone(),
                        format!(
                            "{net} targets {target:.1} Ω (±{tol:.1}%), routed {min_z:.1}..{max_z:.1} Ω (mean {mean:.1} Ω); {out_l:.2} mm out of spec ({stackup_source})"
                        ),
                    ));
                }
                impedance.push(ImpedanceRow {
                    net: net.clone(),
                    kind: "single".into(),
                    target_ohm: target,
                    tol_pct: tol,
                    min_ohm: r2(min_z),
                    max_ohm: r2(max_z),
                    mean_ohm: r2(mean),
                    checked_mm: r2(sum_l),
                    out_of_spec_mm: r2(out_l),
                    ok,
                    detail,
                });
            }
        }
        if let Some(target) = rule.zdiff_ohm {
            let partner = rule.pair_with.clone().or_else(|| {
                diff_pairs.iter().find_map(|(a, c)| {
                    if a == net {
                        Some(c.clone())
                    } else if c == net {
                        Some(a.clone())
                    } else {
                        None
                    }
                })
            });
            if let Some(partner) = partner {
                let key = if net < &partner { (net.clone(), partner.clone()) } else { (partner.clone(), net.clone()) };
                if !checked_diff_pairs.insert(key.clone()) {
                    continue;
                }
                let mut sum_zl = 0.0;
                let mut sum_l = 0.0;
                let mut out_l = 0.0;
                let mut min_z = f64::INFINITY;
                let mut max_z = 0.0_f64;
                let ta: Vec<&Track> = b.tracks.iter().filter(|t| t.net == key.0).collect();
                let tb: Vec<&Track> = b.tracks.iter().filter(|t| t.net == key.1).collect();
                for a in &ta {
                    let Some(g) = geoms.get(&a.layer) else { continue };
                    for c in tb.iter().filter(|c| c.layer == a.layer) {
                        if let Some((ov, gap)) = parallel_overlap(a, c)
                            && ov >= IMPEDANCE_MIN_SEG_MM
                            && gap <= 2.0
                        {
                            let w = 0.5 * (a.width + c.width);
                            let z = seg_zdiff(w, gap.max(0.05), g);
                            if !z.is_finite() {
                                continue;
                            }
                            sum_zl += z * ov;
                            sum_l += ov;
                            min_z = min_z.min(z);
                            max_z = max_z.max(z);
                            if (z - target).abs() / target * 100.0 > tol + 1e-6 {
                                out_l += ov;
                            }
                        }
                    }
                }
                if sum_l > 0.0 {
                    let mean = sum_zl / sum_l;
                    let ok = out_l <= 1e-6;
                    let item = format!("{} {}", key.0, key.1);
                    let detail = format!("stackup {stackup_source}, {sum_l:.2} mm coupled ({out_l:.2} mm out of ±{tol:.1}% spec)");
                    if !ok {
                        findings.push((
                            "impedance".into(),
                            item.clone(),
                            format!(
                                "diff pair {item} targets {target:.1} Ω (±{tol:.1}%), routed {min_z:.1}..{max_z:.1} Ω (mean {mean:.1} Ω); {out_l:.2} mm out of spec ({stackup_source})"
                            ),
                        ));
                    }
                    impedance.push(ImpedanceRow {
                        net: item,
                        kind: "diff".into(),
                        target_ohm: target,
                        tol_pct: tol,
                        min_ohm: r2(min_z),
                        max_ohm: r2(max_z),
                        mean_ohm: r2(mean),
                        checked_mm: r2(sum_l),
                        out_of_spec_mm: r2(out_l),
                        ok,
                        detail,
                    });
                }
            }
        }
    }

    // 3. Same-layer parallel crosstalk between non-DC, non-paired signal nets
    let dc_nets: BTreeSet<&str> = p
        .nets
        .iter()
        .filter(|(_, r)| r.class.as_deref() == Some("power") || r.current_a.is_some() || r.voltage_v.is_some())
        .map(|(n, _)| n.as_str())
        .chain(b.zones.iter().filter(|z| !z.net.is_empty()).map(|z| z.net.as_str()))
        .collect();
    let is_dc = |net: &str| {
        let u = net.to_ascii_uppercase();
        net.is_empty()
            || dc_nets.contains(net)
            || u == "GND"
            || u == "AGND"
            || u == "DGND"
            || u == "PGND"
            || u.starts_with("GND")
            || u.starts_with("VCC")
            || u.starts_with("VDD")
            || u.starts_with("VBUS")
            || u.starts_with("+3V")
            || u.starts_with("+5V")
            || u.starts_with("3V3")
            || u.starts_with("5V")
    };
    let max_par = p.quality.as_ref().and_then(|q| q.max_parallel_mm);
    let mut by_layer: BTreeMap<&str, Vec<&Track>> = BTreeMap::new();
    for t in &b.tracks {
        if !is_dc(&t.net) {
            by_layer.entry(t.layer.as_str()).or_default().push(t);
        }
    }
    for (layer, tracks) in by_layer {
        let h = geoms.get(layer).map(|g| g.h_mm).unwrap_or(DEFAULT_ML_H_MM);
        let thresh = (3.0 * h).min(0.75);
        let mut pair_acc: BTreeMap<(String, String), (f64, f64)> = BTreeMap::new();
        for i in 0..tracks.len() {
            let a = tracks[i];
            for c in tracks.iter().skip(i + 1) {
                if a.net == c.net {
                    continue;
                }
                let key = if a.net < c.net { (a.net.clone(), c.net.clone()) } else { (c.net.clone(), a.net.clone()) };
                if diff_pairs.contains(&key) {
                    continue;
                }
                if let Some((ov, gap)) = parallel_overlap(a, c)
                    && gap < thresh
                {
                    let e = pair_acc.entry(key).or_insert((0.0, f64::INFINITY));
                    e.0 += ov;
                    e.1 = e.1.min(gap);
                }
            }
        }
        for ((na, nb), (par_mm, min_gap)) in pair_acc {
            if par_mm < 1.0 {
                continue;
            }
            let ratio = min_gap / h.max(0.05);
            let kb_pct = 100.0 / (1.0 + ratio * ratio);
            let ok = max_par.is_none_or(|lim| par_mm <= lim + 1e-6);
            if let Some(lim) = max_par
                && !ok
            {
                findings.push((
                    "crosstalk".into(),
                    format!("{na} {nb} {layer}"),
                    format!(
                        "{na} and {nb} run parallel on {layer} for {par_mm:.2} mm at {min_gap:.3} mm spacing (under 3h threshold {thresh:.2} mm; limit {lim} mm)"
                    ),
                ));
            }
            crosstalk.push(CrosstalkRow {
                net_a: na,
                net_b: nb,
                layer: layer.to_string(),
                parallel_mm: r2(par_mm),
                min_gap_mm: r3(min_gap),
                threshold_mm: r3(thresh),
                est_coupling_pct: r2(kb_pct),
                ok,
            });
        }
    }
    crosstalk.sort_by(|a, c| c.parallel_mm.total_cmp(&a.parallel_mm));

    Report { stackup_source, board_thickness_mm: r3(board_h_mm), ir_drop, impedance, crosstalk, findings }
}

pub fn run(l: &Loaded) -> Result<Report> {
    let b = Board::load(&l.board_path().to_string_lossy())?;
    Ok(analyze(&b, &l.project))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_board(extra: &str) -> Board {
        let src = format!(
            r#"(kicad_pcb (version 20260206) (generator "test")
  (layers (0 "F.Cu" signal) (1 "In1.Cu" signal) (2 "In2.Cu" signal) (3 "B.Cu" signal) (44 "Edge.Cuts" user))
  (setup
    (stackup
      (layer "F.Cu" (type "copper") (thickness 0.035))
      (layer "dielectric 1" (type "prepreg") (thickness 0.2104) (epsilon_r 4.4))
      (layer "In1.Cu" (type "copper") (thickness 0.0152))
      (layer "dielectric 2" (type "core") (thickness 1.065) (epsilon_r 4.6))
      (layer "In2.Cu" (type "copper") (thickness 0.0152))
      (layer "dielectric 3" (type "prepreg") (thickness 0.2104) (epsilon_r 4.4))
      (layer "B.Cu" (type "copper") (thickness 0.035))
    )
  )
  (net 0 "") (net 1 "V5") (net 2 "RF") (net 3 "DP") (net 4 "DM") (net 5 "SIGA") (net 6 "SIGB")
  {extra}
)"#
        );
        Board::from_str(src).unwrap()
    }

    #[test]
    fn ir_drop_impedance_and_crosstalk_detect_violations() {
        let b = test_board(
            r#"
  (footprint "T:P" (layer "F.Cu") (at 5 5 0) (property "Reference" "U1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "V5")))
  (footprint "T:P" (layer "F.Cu") (at 55 5 0) (property "Reference" "U2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "V5")))
  (segment (start 5 5) (end 55 5) (width 0.2) (layer "F.Cu") (net "V5"))
  (segment (start 5 10) (end 30 10) (width 0.367) (layer "F.Cu") (net "RF"))
  (segment (start 5 12) (end 30 12) (width 0.15) (layer "F.Cu") (net "RF"))
  (segment (start 5 20) (end 25 20) (width 0.2) (layer "F.Cu") (net "SIGA"))
  (segment (start 5 20.35) (end 25 20.35) (width 0.2) (layer "F.Cu") (net "SIGB"))
"#,
        );
        let p = crate::project::parse(
            r#"schema = 1
[project]
name = "t"
version = "0.1.0"
board = "b.kicad_pcb"
layers = 4
fab = "jlcpcb-4layer-1.6mm"

[nets.V5]
current_a = 1.0
voltage_v = 5.0
max_drop_mv = 100.0

[nets.RF]
z0_ohm = 50.0
z_tol_pct = 10.0

[quality]
max_parallel_mm = 10.0
"#,
        )
        .unwrap();
        let rep = analyze(&b, &p);
        assert_eq!(rep.stackup_source, "board");
        // 50 mm of 0.2 mm x 0.035 mm track at 70C: ~144.9 mOhm -> 144.9 mV > 100 mV
        assert_eq!(rep.ir_drop.len(), 1);
        assert!(!rep.ir_drop[0].ok);
        assert!((rep.ir_drop[0].drop_mv - 144.9).abs() < 3.0, "got {}", rep.ir_drop[0].drop_mv);
        // RF has 25 mm at 0.367 mm (~50 ohm) and 25 mm at 0.15 mm (~79 ohm) -> out of spec
        assert_eq!(rep.impedance.len(), 1);
        assert!(!rep.impedance[0].ok);
        assert!((rep.impedance[0].out_of_spec_mm - 25.0).abs() < 0.1);
        // SIGA/SIGB run 20 mm parallel at 0.15 mm edge gap (< 3 * 0.2104 = 0.631 mm) > 10 mm limit
        assert_eq!(rep.crosstalk.len(), 1);
        assert!(!rep.crosstalk[0].ok);
        assert_eq!(rep.findings.len(), 3);
    }
}
