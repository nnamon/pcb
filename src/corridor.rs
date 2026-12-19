//! `pcb corridor`: straight cross-section channel capacity probe on a copper layer (0.19.0).
//!
//! Ported from Backplane's `kicad_edit` `{corridor: {from, to, layer, nets, width, gap}}`. Measures the clear
//! opening around the cut's midpoint against all obstacles (pads, tracks, arcs, vias, drilled holes, keep-outs,
//! board edge) not belonging to the target net(s), identifies both flanks, and compares `available_mm` against
//! `required_mm` for single traces or differential pairs / buses.

use crate::board::Board;
use crate::contract::refused;
use crate::length::{self, dist, r3, P};
use crate::route::{point_in_poly, point_seg_dist};
use crate::shove::{effective_rules, Scene};
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

pub struct CorridorOpts {
    pub from: P,
    pub to: P,
    pub layer: String,
    pub nets: Vec<String>,
    pub width_mm: Option<f64>,
    pub gap_mm: Option<f64>,
    pub clearance_mm: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Flank {
    pub side: String,
    pub kind: String,
    pub net: String,
    pub at: [f64; 2],
    pub offset_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CorridorReport {
    pub layer: String,
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub cut_length_mm: f64,
    pub nets: Vec<String>,
    pub count: usize,
    pub width_mm: f64,
    pub gap_mm: f64,
    pub clearance_mm: f64,
    pub available_mm: f64,
    pub required_mm: f64,
    pub deficit_mm: f64,
    pub fits: bool,
    pub flanks: Vec<Flank>,
}

/// Measure obstacle clearance from point `p` along the cut on `layer`, returning the first hit kind/net if obstructed.
fn point_obstacle(sc: &Scene, p: P, layer: usize, skip: &BTreeSet<&str>, edge_clr: f64, hole_clr: f64) -> Option<(String, String)> {
    for &(e0, e1) in &sc.edge {
        if point_seg_dist(p, e0, e1) < edge_clr - 1e-6 {
            return Some(("edge".into(), String::new()));
        }
    }
    if let Some(ref ring) = sc.outline_ring
        && !point_in_poly(p, ring)
    {
        return Some(("edge".into(), String::new()));
    }
    for (ls, poly, _) in &sc.track_keepouts {
        if ls.contains(&layer) && point_in_poly(p, poly) {
            return Some(("keepout".into(), String::new()));
        }
    }
    for pad in &sc.pads {
        if !pad.layers.contains(&layer) || (!pad.is_npth && skip.contains(pad.net.as_str())) {
            continue;
        }
        if pad.shape.to_point(p) <= 1e-6 {
            return Some((if pad.is_npth { "hole" } else { "pad" }.into(), pad.net.clone()));
        }
    }
    if hole_clr > 0.0 {
        for (hp, hrad, hnet) in &sc.pad_holes {
            if !hnet.is_empty() && skip.contains(hnet.as_str()) {
                continue;
            }
            if dist(p, *hp) - hrad < hole_clr - 1e-6 {
                return Some(("hole".into(), hnet.clone()));
            }
        }
    }
    for arc in &sc.arcs {
        if arc.layer == layer && !skip.contains(arc.net.as_str()) && point_seg_dist(p, arc.a, arc.b) <= arc.width / 2.0 + 1e-6 {
            return Some(("arc".into(), arc.net.clone()));
        }
    }
    for t in &sc.tracks {
        if t.alive && t.layer == layer && !skip.contains(t.net.as_str()) && point_seg_dist(p, t.a, t.b) <= t.width / 2.0 + 1e-6 {
            return Some(("track".into(), t.net.clone()));
        }
    }
    for v in &sc.vias {
        if v.alive && v.lo <= layer && layer <= v.hi && !skip.contains(v.net.as_str()) {
            let r = (v.size / 2.0).max(v.drill / 2.0 + hole_clr);
            if dist(p, (v.x, v.y)) <= r + 1e-6 {
                return Some(("via".into(), v.net.clone()));
            }
        }
    }
    None
}

pub fn run(b: &Board, board_path: &Path, opts: &CorridorOpts) -> Result<CorridorReport> {
    let len = dist(opts.from, opts.to);
    if !len.is_finite() || len < 1e-3 {
        return Err(refused("usage", "--from and --to must be distinct finite points"));
    }
    let st = length::stack(b);
    let Some(layer_idx) = st.index(&opts.layer) else {
        return Err(refused("bad-layer", format!("{} is not a copper layer of this board", opts.layer)));
    };
    let rules = effective_rules(board_path, opts.clearance_mm, None, None);
    let width_mm = opts.width_mm.unwrap_or(rules.board_clearance_mm.max(0.15));
    let clr_mm = opts.clearance_mm.unwrap_or(rules.clearance_mm);
    let gap_mm = opts.gap_mm.unwrap_or(clr_mm);
    if [width_mm, gap_mm, clr_mm].iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return Err(refused("usage", "--width, --gap and --clearance must be positive numbers"));
    }

    let crit = BTreeSet::new();
    let mut sc = Scene::build(b, &st, &crit);
    sc.attach_dru_courtyards(board_path);
    let skip: BTreeSet<&str> = opts.nets.iter().map(|s| s.as_str()).collect();
    let hole_extra = (sc.hole_clearance_mm - clr_mm).max(0.0);

    let mid = ((opts.from.0 + opts.to.0) / 2.0, (opts.from.1 + opts.to.1) / 2.0);
    let ux = (opts.to.0 - opts.from.0) / len;
    let uy = (opts.to.1 - opts.from.1) / len;
    let half = len / 2.0;
    let step = 0.005; // 5 um sampling resolution along the straight cut

    let mut flanks = vec![];
    let mut span_neg = half;
    let mut span_pos = half;

    // If midpoint itself is obstructed, available opening is 0.
    if let Some((kind, net)) = point_obstacle(&sc, mid, layer_idx, &skip, rules.edge_mm, hole_extra) {
        span_neg = 0.0;
        span_pos = 0.0;
        flanks.push(Flank { side: "midpoint".into(), kind, net, at: [r3(mid.0), r3(mid.1)], offset_mm: 0.0 });
    } else {
        for (dir_sign, side_name, out_span) in [(-1.0f64, "from", &mut span_neg), (1.0f64, "to", &mut span_pos)] {
            let nsteps = (half / step).ceil() as usize;
            let mut hit_flank: Option<Flank> = None;
            for k in 1..=nsteps {
                let d = (k as f64 * step).min(half);
                let p = (mid.0 + dir_sign * ux * d, mid.1 + dir_sign * uy * d);
                if let Some((kind, net)) = point_obstacle(&sc, p, layer_idx, &skip, rules.edge_mm, hole_extra) {
                    *out_span = (d - step).max(0.0);
                    hit_flank = Some(Flank { side: side_name.into(), kind, net, at: [r3(p.0), r3(p.1)], offset_mm: r3(dir_sign * d) });
                    break;
                }
            }
            if let Some(f) = hit_flank {
                flanks.push(f);
            } else {
                let end = if dir_sign < 0.0 { opts.from } else { opts.to };
                flanks.push(Flank {
                    side: side_name.into(),
                    kind: "free".into(),
                    net: String::new(),
                    at: [r3(end.0), r3(end.1)],
                    offset_mm: r3(dir_sign * half),
                });
            }
        }
    }

    let available_mm = (span_neg + span_pos).max(0.0);
    let count = opts.nets.len().max(1);
    let required_mm = count as f64 * width_mm + (count - 1) as f64 * gap_mm + 2.0 * clr_mm;
    let deficit_mm = (required_mm - available_mm).max(0.0);

    Ok(CorridorReport {
        layer: opts.layer.clone(),
        from: [r3(opts.from.0), r3(opts.from.1)],
        to: [r3(opts.to.0), r3(opts.to.1)],
        cut_length_mm: r3(len),
        nets: opts.nets.clone(),
        count,
        width_mm: r3(width_mm),
        gap_mm: r3(gap_mm),
        clearance_mm: r3(clr_mm),
        available_mm: r3(available_mm),
        required_mm: r3(required_mm),
        deficit_mm: r3(deficit_mm),
        fits: deficit_mm <= 1e-6,
        flanks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::FORMAT_VERSION;

    #[test]
    fn corridor_measures_between_two_tracks_for_diff_pair() {
        let src = format!(
            r#"(kicad_pcb (version {FORMAT_VERSION}) (generator "test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (gr_rect (start 0 0) (end 40 30) (layer "Edge.Cuts"))
  (segment (start 5 10) (end 35 10) (width 0.2) (layer "F.Cu") (net "GND"))
  (segment (start 5 11.2) (end 35 11.2) (width 0.2) (layer "F.Cu") (net "VCC"))
)"#
        );
        let b = Board::from_str(src).unwrap();
        // Gap between copper edges: 10.1 to 11.1 = 1.00 mm.
        // Diff pair of 2 x 0.20 mm tracks + 0.15 mm gap + 2 x 0.15 mm clearance = 0.85 mm -> fits.
        let r1 = run(
            &b,
            Path::new("t.kicad_pcb"),
            &CorridorOpts {
                from: (20.0, 9.8),
                to: (20.0, 11.4),
                layer: "F.Cu".into(),
                nets: vec!["DP".into(), "DM".into()],
                width_mm: Some(0.20),
                gap_mm: Some(0.15),
                clearance_mm: Some(0.15),
            },
        )
        .unwrap();
        assert!(r1.fits, "expected diff pair to fit in 1.0 mm opening: {r1:?}");
        assert!((r1.available_mm - 1.0).abs() < 0.02, "available {}", r1.available_mm);
        assert_eq!(r1.flanks.len(), 2);

        // Wider pair: 2 x 0.35 + 0.2 + 2 x 0.15 = 1.20 mm -> deficit ~0.20 mm.
        let r2 = run(
            &b,
            Path::new("t.kicad_pcb"),
            &CorridorOpts {
                from: (20.0, 9.8),
                to: (20.0, 11.4),
                layer: "F.Cu".into(),
                nets: vec!["DP".into(), "DM".into()],
                width_mm: Some(0.35),
                gap_mm: Some(0.20),
                clearance_mm: Some(0.15),
            },
        )
        .unwrap();
        assert!(!r2.fits);
        assert!((r2.deficit_mm - 0.20).abs() < 0.02, "deficit {}", r2.deficit_mm);
    }
}
