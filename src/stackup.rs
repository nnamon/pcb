//! `pcb fab`: published JLCPCB stackups, closed-form impedance solver, tiered fab profiles, and managed `.kicad_dru` (0.19.0).
//!
//! Ported from Backplane's `fab/stackup.rs` and `fab/drc.rs`. Outer copper layers are modelled as microstrips
//! (Hammerstad and Jensen with copper thickness correction) and inner layers as striplines (IPC-2141), with
//! edge-coupled differential pair factors. Values are closed-form estimates without solder mask; JLCPCB's own
//! impedance calculator stays the reference for impedance-controlled orders.

use crate::board::Board;
use crate::contract::refused;
use crate::fab::{self, Fab, FabStackup};
use crate::gate::Gate;
use crate::project::Loaded;
use crate::sexpr;
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

pub const DRU_BEGIN: &str = "# BEGIN pcb fab profile";
pub const DRU_END: &str = "# END pcb fab profile";

/// KiCad copper layer names from top to bottom.
pub fn layer_names(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            if i == 0 {
                "F.Cu".to_string()
            } else if i + 1 == n {
                "B.Cu".to_string()
            } else {
                format!("In{i}.Cu")
            }
        })
        .collect()
}

/// Dielectric height (mm) and effective series Er between two copper plies (exclusive).
fn dielectric_between(s: &FabStackup, a: usize, b: usize) -> (f64, f64) {
    let ps = &s.plies[a + 1..b];
    let h: f64 = ps.iter().map(|p| p.thickness_mm).sum();
    let inv: f64 = ps.iter().map(|p| p.thickness_mm / p.er.unwrap_or(f64::NAN)).sum();
    (h, if inv > 0.0 { h / inv } else { f64::NAN })
}

/// Hammerstad and Jensen microstrip impedance (ohms) with finite copper thickness `t` (mm).
pub fn microstrip(w: f64, h: f64, t: f64, er: f64) -> f64 {
    let we = w + (t / std::f64::consts::PI) * (1.0 + (2.0 * h / t).ln());
    let u = we / h;
    let mut ee = (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 12.0 / u).sqrt();
    if u < 1.0 {
        ee += 0.04 * (1.0 - u).powi(2) * (er - 1.0) / 2.0;
    }
    if u <= 1.0 {
        60.0 / ee.sqrt() * (8.0 / u + u / 4.0).ln()
    } else {
        120.0 * std::f64::consts::PI / (ee.sqrt() * (u + 1.393 + 0.667 * (u + 1.444).ln()))
    }
}

/// IPC-2141 centered stripline impedance (ohms) with dielectric separation `b = h_above + h_below + t` (mm).
pub fn stripline(w: f64, b: f64, t: f64, er: f64) -> f64 {
    60.0 / er.sqrt() * (4.0 * b / (0.67 * std::f64::consts::PI * (0.8 * w + t))).ln()
}

/// Edge-coupled differential microstrip impedance (ohms) at pair gap `s` (mm).
pub fn diff_microstrip(w: f64, s: f64, h: f64, t: f64, er: f64) -> f64 {
    2.0 * microstrip(w, h, t, er) * (1.0 - 0.48 * (-0.96 * s / h).exp())
}

/// Edge-coupled differential stripline impedance (ohms) at pair gap `s` (mm).
pub fn diff_stripline(w: f64, s: f64, b: f64, t: f64, er: f64) -> f64 {
    2.0 * stripline(w, b, t, er) * (1.0 - 0.347 * (-2.9 * s / b).exp())
}

/// Solve for the trace width (mm) giving impedance `z` ohms by bisection on `[0.02, 5.0]` mm.
pub fn solve_width(f: impl Fn(f64) -> f64, z: f64) -> Option<f64> {
    let (mut lo, mut hi) = (0.02, 5.0);
    if !(f(lo) > z && f(hi) < z) {
        return None;
    }
    for _ in 0..60 {
        let m = (lo + hi) / 2.0;
        if f(m) > z {
            lo = m;
        } else {
            hi = m;
        }
    }
    Some(((lo + hi) / 2.0 * 1000.0).round() / 1000.0)
}

#[derive(Debug, Clone, Serialize)]
pub struct RefPlane {
    pub layer: String,
    pub h_mm: f64,
    pub er: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LayerImpedance {
    pub layer: String,
    pub copper_mm: f64,
    pub kind: String,
    pub above: Option<RefPlane>,
    pub below: Option<RefPlane>,
    pub widths_mm: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StackupProposal {
    pub id: String,
    pub default: bool,
    pub thickness_mm: f64,
    pub feasible: bool,
    pub why: String,
    pub outer_50_mm: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TierNote {
    pub rule: String,
    pub measured_mm: f64,
    pub free_mm: f64,
    pub extra_mm: f64,
    pub recommended_mm: f64,
    pub tier: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DruConflict {
    pub rule: String,
    pub constraint: String,
    pub user_min_mm: f64,
    pub fab_min_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FabReport {
    pub fab: String,
    pub layers: u32,
    pub checked: String,
    pub tier: String,
    pub limits: fab::Limits,
    pub extra_limits: fab::TierLimits,
    pub recommended_limits: fab::TierLimits,
    pub diff_gap_mm: f64,
    pub chosen_stackup: Option<String>,
    pub proposals: Vec<StackupProposal>,
    pub layer_impedances: Vec<LayerImpedance>,
    pub tier_notes: Vec<TierNote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dru_file: Option<String>,
    pub dru_conflicts: Vec<DruConflict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
}

pub fn layer_impedances(s: &FabStackup, single: &[f64], diff: &[f64], diff_gap_mm: f64) -> Vec<LayerImpedance> {
    let cu: Vec<usize> = s.plies.iter().enumerate().filter(|(_, p)| p.kind == "copper").map(|(i, _)| i).collect();
    let names = layer_names(cu.len());
    let r4 = |v: f64| (v * 10000.0).round() / 10000.0;
    let r2 = |v: f64| (v * 100.0).round() / 100.0;

    cu.iter()
        .enumerate()
        .map(|(k, &i)| {
            let t = s.plies[i].thickness_mm;
            let above = (k > 0).then(|| {
                let (h, er) = dielectric_between(s, cu[k - 1], i);
                RefPlane { layer: names[k - 1].clone(), h_mm: r4(h), er: r2(er) }
            });
            let below = (k + 1 < cu.len()).then(|| {
                let (h, er) = dielectric_between(s, i, cu[k + 1]);
                RefPlane { layer: names[k + 1].clone(), h_mm: r4(h), er: r2(er) }
            });
            let outer = k == 0 || k + 1 == cu.len();
            let mut widths = BTreeMap::new();
            if outer {
                if let Some(rp) = above.as_ref().or(below.as_ref())
                    && rp.h_mm > 0.0
                    && rp.er.is_finite()
                {
                    for &z in single {
                        if let Some(w) = solve_width(|w| microstrip(w, rp.h_mm, t, rp.er), z) {
                            widths.insert(format!("{z}"), w);
                        }
                    }
                    for &z in diff {
                        if let Some(w) = solve_width(|w| diff_microstrip(w, diff_gap_mm, rp.h_mm, t, rp.er), z) {
                            widths.insert(format!("{z}d"), w);
                        }
                    }
                }
            } else if let (Some(a), Some(b)) = (&above, &below) {
                let bb = a.h_mm + b.h_mm + t;
                let er = (a.h_mm + b.h_mm) / (a.h_mm / a.er + b.h_mm / b.er);
                if bb > 0.0 && er.is_finite() {
                    for &z in single {
                        if let Some(w) = solve_width(|w| stripline(w, bb, t, er), z) {
                            widths.insert(format!("{z}"), w);
                        }
                    }
                    for &z in diff {
                        if let Some(w) = solve_width(|w| diff_stripline(w, diff_gap_mm, bb, t, er), z) {
                            widths.insert(format!("{z}d"), w);
                        }
                    }
                }
            }
            LayerImpedance {
                layer: names[k].clone(),
                copper_mm: t,
                kind: if outer { "microstrip" } else { "stripline" }.to_string(),
                above,
                below,
                widths_mm: widths,
            }
        })
        .collect()
}

pub fn propose_stackups(fab: &Fab, single: &[f64], diff: &[f64], diff_gap_mm: f64, given_needs: bool, tier: &str) -> Vec<StackupProposal> {
    let track_min = if tier == "extra" {
        fab.extra_limits.track_mm.unwrap_or(fab.limits.track_mm)
    } else {
        fab.limits.track_mm
    };
    let space_min = if tier == "extra" {
        fab.extra_limits.gap_mm.unwrap_or(fab.limits.gap_mm)
    } else {
        fab.limits.gap_mm
    };
    let mut ranked: Vec<(bool, bool, f64, StackupProposal)> = fab
        .stackups
        .iter()
        .map(|s| {
            let ls = layer_impedances(s, single, diff, diff_gap_mm);
            let ws: Vec<f64> = ls.iter().flat_map(|l| l.widths_mm.values().copied()).collect();
            let feasible = !ws.is_empty() && ws.iter().all(|w| *w >= track_min - 1e-9) && diff_gap_mm >= space_min - 1e-9;
            let w50 = ls.first().and_then(|l| l.widths_mm.get("50").copied());
            let why = if !given_needs {
                if s.default {
                    "fab default stackup (no impedance targets given)".to_string()
                } else {
                    "fits board layer count and thickness".to_string()
                }
            } else if feasible {
                format!("all target widths meet the {track_min} mm track minimum")
            } else {
                format!("at least one target width is under {track_min} mm or pair gap under {space_min} mm")
            };
            let ok = feasible || !given_needs;
            (
                ok,
                s.default,
                w50.unwrap_or(f64::MAX),
                StackupProposal {
                    id: s.id.clone(),
                    default: s.default,
                    thickness_mm: s.thickness_mm,
                    feasible: ok,
                    why,
                    outer_50_mm: w50,
                },
            )
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            if given_needs {
                a.2.total_cmp(&b.2).then_with(|| b.1.cmp(&a.1))
            } else {
                b.1.cmp(&a.1).then_with(|| a.2.total_cmp(&b.2))
            }
        })
    });
    ranked.into_iter().map(|x| x.3).collect()
}

/// Format a KiCad 10 `(stackup ...)` S-expression block from a published fab stackup.
pub fn kicad_stackup_sexpr(s: &FabStackup) -> String {
    let cu_count = s.plies.iter().filter(|p| p.kind == "copper").count();
    let names = layer_names(cu_count);
    let mut out = String::from("\t\t(stackup\n\t\t\t(layer \"F.SilkS\" (type \"Top Silk Screen\"))\n\t\t\t(layer \"F.Paste\" (type \"Top Solder Paste\"))\n\t\t\t(layer \"F.Mask\" (type \"Top Solder Mask\") (thickness 0.01))\n");
    let mut cu_i = 0usize;
    let mut diel_i = 0usize;
    for ply in &s.plies {
        if ply.kind == "copper" {
            out.push_str(&format!(
                "\t\t\t(layer \"{}\" (type \"copper\") (thickness {}))\n",
                names[cu_i], ply.thickness_mm
            ));
            cu_i += 1;
        } else {
            diel_i += 1;
            let mat = ply.material.as_deref().unwrap_or("FR4");
            let er = ply.er.unwrap_or(4.5);
            out.push_str(&format!(
                "\t\t\t(layer \"dielectric {diel_i}\" (type \"{}\") (thickness {}) (material \"{mat}\") (epsilon_r {er}) (loss_tangent 0.02))\n",
                ply.kind, ply.thickness_mm
            ));
        }
    }
    out.push_str("\t\t\t(layer \"B.Mask\" (type \"Bottom Solder Mask\") (thickness 0.01))\n\t\t\t(layer \"B.Paste\" (type \"Bottom Solder Paste\"))\n\t\t\t(layer \"B.SilkS\" (type \"Bottom Silk Screen\"))\n\t\t\t(copper_finish \"None\")\n\t\t\t(dielectric_constraints no)\n\t\t)");
    out
}

/// Insert or replace the `(stackup ...)` block inside a KiCad 10 board's `(setup ...)` section.
pub fn replace_board_stackup(src: &str, s: &FabStackup) -> Result<String> {
    let root = sexpr::parse(src)?;
    let setup = root.find("setup").ok_or_else(|| refused("kicad-format", "board has no (setup ...) section"))?;
    let block = kicad_stackup_sexpr(s);
    if let Some(old) = setup.find("stackup") {
        let mut out = String::with_capacity(src.len() + block.len());
        out.push_str(&src[..old.span.0]);
        out.push_str(block.trim_start());
        out.push_str(&src[old.span.1..]);
        Ok(out)
    } else {
        let pos = setup.span.1 - 1;
        let mut out = String::with_capacity(src.len() + block.len() + 4);
        out.push_str(&src[..pos]);
        out.push('\n');
        out.push_str(&block);
        out.push('\n');
        out.push('\t');
        out.push_str(&src[pos..]);
        Ok(out)
    }
}

/// Evaluate board features (narrowest track, smallest via drill/pad) against free / extra / recommended tiers.
pub fn tier_notes(b: &Board, fab: &Fab) -> Vec<TierNote> {
    let mut notes = vec![];
    let judge = |rule: &str, measured: f64, free: f64, extra: Option<f64>, rec: Option<f64>| -> Option<TierNote> {
        let ex = extra.unwrap_or(free);
        let rc = rec.unwrap_or(free);
        if measured < ex - 1e-6 {
            Some(TierNote {
                rule: rule.into(),
                measured_mm: (measured * 1000.0).round() / 1000.0,
                free_mm: free,
                extra_mm: ex,
                recommended_mm: rc,
                tier: "below-fab".into(),
                message: format!("{rule} {measured:.3} mm is under the fab's extra-cost minimum {ex} mm"),
            })
        } else if measured < free - 1e-6 {
            Some(TierNote {
                rule: rule.into(),
                measured_mm: (measured * 1000.0).round() / 1000.0,
                free_mm: free,
                extra_mm: ex,
                recommended_mm: rc,
                tier: "extra-cost".into(),
                message: format!("{rule} {measured:.3} mm is under the free limit {free} mm (manufacturable at extra cost down to {ex} mm)"),
            })
        } else if measured < rc - 1e-6 {
            Some(TierNote {
                rule: rule.into(),
                measured_mm: (measured * 1000.0).round() / 1000.0,
                free_mm: free,
                extra_mm: ex,
                recommended_mm: rc,
                tier: "below-recommended".into(),
                message: format!("{rule} {measured:.3} mm meets the fab limit {free} mm, under the recommended {rc} mm"),
            })
        } else {
            None
        }
    };
    if let Some(min_w) = b.tracks.iter().map(|t| t.width).filter(|&w| w > 0.0).reduce(f64::min)
        && let Some(n) = judge("track_width", min_w, fab.limits.track_mm, fab.extra_limits.track_mm, fab.recommended_limits.track_mm)
    {
        notes.push(n);
    }
    if let Some(min_d) = b.vias.iter().map(|v| v.drill).filter(|&d| d > 0.0).reduce(f64::min)
        && let Some(n) = judge("via_drill", min_d, fab.limits.via_drill_mm, fab.extra_limits.via_drill_mm, fab.recommended_limits.via_drill_mm)
    {
        notes.push(n);
    }
    if let Some(min_p) = b.vias.iter().map(|v| v.size).filter(|&p| p > 0.0).reduce(f64::min)
        && let Some(n) = judge("via_pad", min_p, fab.limits.via_pad_mm, fab.extra_limits.via_pad_mm, fab.recommended_limits.via_pad_mm)
    {
        notes.push(n);
    }
    notes
}

fn parse_dim_mm(tok: &str) -> Option<f64> {
    let s = tok.trim().trim_end_matches(')');
    if let Some(v) = s.strip_suffix("mm") {
        v.parse::<f64>().ok()
    } else if let Some(v) = s.strip_suffix("mil") {
        v.parse::<f64>().ok().map(|m| m * 0.0254)
    } else {
        s.parse::<f64>().ok()
    }
}

/// Merge `# BEGIN pcb fab profile` ... `# END pcb fab profile` right after `(version 1)` in a `.kicad_dru` file,
/// preserving every byte outside the managed section, and report user rules that loosen below the fab minimums.
pub fn merge_dru(existing: Option<&str>, fab: &Fab, tier: &str) -> (String, Vec<DruConflict>) {
    let section = format!(
        "{DRU_BEGIN} ({}, tier={tier}, checked={})\n{}{DRU_END}",
        fab.name,
        fab.checked,
        fab.kicad_rules_for_tier(tier)
    );

    let (header, user_tail) = if let Some(raw) = existing {
        // Strip any existing managed section while preserving user text verbatim.
        let mut kept_lines: Vec<&str> = vec![];
        let mut in_managed = false;
        for line in raw.lines() {
            if line.trim_start().starts_with(DRU_BEGIN) {
                in_managed = true;
                continue;
            }
            if in_managed {
                if line.trim_start().starts_with(DRU_END) {
                    in_managed = false;
                }
                continue;
            }
            kept_lines.push(line);
        }
        // Separate `(version 1)` header if present.
        let mut hdr = String::new();
        let mut tail_lines: Vec<&str> = vec![];
        let mut saw_version = false;
        for line in kept_lines {
            if !saw_version && line.trim().starts_with("(version") {
                hdr = line.to_string();
                saw_version = true;
            } else {
                tail_lines.push(line);
            }
        }
        if !saw_version {
            hdr = "(version 1)".to_string();
        }
        let tail = tail_lines.join("\n");
        let tail_trimmed = tail.trim_start_matches('\n').to_string();
        (hdr, tail_trimmed)
    } else {
        ("(version 1)".to_string(), String::new())
    };

    // Detect user rules that specify a constraint min looser than the fab floor.
    let fab_floors: [(&str, f64); 5] = [
        ("track_width", if tier == "extra" { fab.extra_limits.track_mm.unwrap_or(fab.limits.track_mm) } else { fab.limits.track_mm }),
        ("clearance", if tier == "extra" { fab.extra_limits.gap_mm.unwrap_or(fab.limits.gap_mm) } else { fab.limits.gap_mm }),
        ("via_diameter", if tier == "extra" { fab.extra_limits.via_pad_mm.unwrap_or(fab.limits.via_pad_mm) } else { fab.limits.via_pad_mm }),
        ("edge_clearance", if tier == "extra" { fab.extra_limits.cu_edge_mm.unwrap_or(fab.limits.cu_edge_mm) } else { fab.limits.cu_edge_mm }),
        ("hole_to_hole", fab.limits.hole_hole_mm),
    ];
    let mut conflicts = vec![];
    // Strip comment lines before parsing user rules with sexpr.
    let uncommented: String = user_tail
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    if let Ok(doc) = sexpr::parse(&format!("(dru {uncommented})")) {
        for r in doc.find_all("rule") {
            let rname = r.arg(1).unwrap_or("unnamed").to_string();
            for c in r.find_all("constraint") {
                let Some(cname) = c.arg(1) else { continue };
                let Some(&(_, floor)) = fab_floors.iter().find(|&&(k, _)| k == cname) else { continue };
                if let Some(mn) = c.find("min").and_then(|m| m.arg(1)).and_then(parse_dim_mm)
                    && mn < floor - 1e-6
                {
                    conflicts.push(DruConflict {
                        rule: rname.clone(),
                        constraint: cname.to_string(),
                        user_min_mm: (mn * 1000.0).round() / 1000.0,
                        fab_min_mm: floor,
                    });
                }
            }
        }
    }

    let mut merged = format!("{header}\n{section}\n");
    if !user_tail.is_empty() {
        merged.push('\n');
        merged.push_str(&user_tail);
        if !merged.ends_with('\n') {
            merged.push('\n');
        }
    }
    (merged, conflicts)
}

pub struct FabOpts {
    pub fab_name: Option<String>,
    pub project: Option<String>,
    pub tier: String,
    pub single_ohms: Vec<f64>,
    pub diff_ohms: Vec<f64>,
    pub diff_gap_mm: Option<f64>,
    pub stackup_id: Option<String>,
    pub write_stackup: bool,
    pub sync_dru: bool,
    pub write_dru: bool,
    pub work: String,
}

pub fn run(opts: &FabOpts) -> Result<FabReport> {
    if opts.tier != "free" && opts.tier != "extra" {
        return Err(refused("usage", format!("--tier must be free or extra, got {:?}", opts.tier)));
    }
    let loaded: Option<Loaded> = match &opts.project {
        Some(p) => Some(crate::project::load(Path::new(p))?),
        None => None,
    };
    let fab_name = opts
        .fab_name
        .clone()
        .or_else(|| loaded.as_ref().map(|l| l.project.project.fab.clone()))
        .ok_or_else(|| refused("usage", "pass --fab NAME or --project DIR"))?;
    let fab = fab::load(&fab_name).ok_or_else(|| refused("config", format!("unknown fab {fab_name:?}; known: {}", fab::names().join(", "))))?;

    let given_needs = !opts.single_ohms.is_empty() || !opts.diff_ohms.is_empty();
    let single = if opts.single_ohms.is_empty() { vec![50.0] } else { opts.single_ohms.clone() };
    let diff = if opts.diff_ohms.is_empty() { vec![90.0, 100.0] } else { opts.diff_ohms.clone() };
    let gap_default = if opts.tier == "extra" {
        fab.extra_limits.gap_mm.unwrap_or(fab.limits.gap_mm)
    } else {
        fab.limits.gap_mm
    };
    let diff_gap = opts.diff_gap_mm.unwrap_or(gap_default);
    if !diff_gap.is_finite() || diff_gap <= 0.0 {
        return Err(refused("usage", "--diff-gap must be a positive number"));
    }

    let proposals = propose_stackups(&fab, &single, &diff, diff_gap, given_needs, &opts.tier);
    let chosen_id = if let Some(ref want) = opts.stackup_id {
        if !fab.stackups.iter().any(|s| s.id == *want) {
            return Err(refused(
                "usage",
                format!(
                    "unknown stackup {want:?} for {fab_name}; available: {}",
                    fab.stackups.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        Some(want.clone())
    } else {
        proposals.first().map(|p| p.id.clone())
    };
    let chosen = chosen_id.as_deref().and_then(|id| fab.stackups.iter().find(|s| s.id == id));
    let layer_impedances = chosen.map(|s| layer_impedances(s, &single, &diff, diff_gap)).unwrap_or_default();

    let mut notes = vec![];
    let mut dru_file = None;
    let mut dru_conflicts = vec![];
    let mut written = None;

    if let Some(ref l) = loaded {
        let board_path = l.board_path();
        let b = Board::load(board_path.to_str().unwrap_or(""))?;
        notes = tier_notes(&b, &fab);

        if opts.write_stackup {
            let st = chosen.ok_or_else(|| refused("usage", format!("no stackup defined for {fab_name}")))?;
            let new_src = replace_board_stackup(&b.src, st)?;
            let work = Path::new(&opts.work);
            crate::gate::make_work(work)?;
            let out_str = board_path.to_string_lossy().to_string();
            let gate = Gate::begin(work, board_path.to_str().unwrap_or(""))?;
            let g = gate.finish_allowing(&new_src, &out_str, !b.zones.is_empty(), &l.project.drc_allow)?;
            if !g.regressions.is_empty() {
                return Err(refused("refused", format!("writing stackup regressed DRC: {}", g.regressions.join(", "))));
            }
            written = Some(out_str);
        }

        if opts.sync_dru || opts.write_dru {
            let dp = board_path.with_extension("kicad_dru");
            let existing = std::fs::read_to_string(&dp).ok();
            let (merged, conflicts) = merge_dru(existing.as_deref(), &fab, &opts.tier);
            dru_conflicts = conflicts;
            let dp_str = dp.to_string_lossy().to_string();
            dru_file = Some(dp_str.clone());
            if opts.write_dru {
                std::fs::write(&dp, merged)?;
                written = Some(dp_str);
            }
        }
    } else if opts.write_stackup || opts.sync_dru || opts.write_dru {
        return Err(refused("usage", "--write-stackup, --dru and --write-dru require --project DIR"));
    }

    Ok(FabReport {
        fab: fab.name,
        layers: fab.layers,
        checked: fab.checked,
        tier: opts.tier.clone(),
        limits: fab.limits,
        extra_limits: fab.extra_limits,
        recommended_limits: fab.recommended_limits,
        diff_gap_mm: diff_gap,
        chosen_stackup: chosen_id,
        proposals,
        layer_impedances,
        tier_notes: notes,
        dru_file,
        dru_conflicts,
        written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microstrip_and_stripline_match_textbook_values() {
        // JLC04161H-7628 outer 50 ohm microstrip: h=0.2104, t=0.035, Er=4.4 -> ~0.367 mm
        let w7628 = solve_width(|w| microstrip(w, 0.2104, 0.035, 4.4), 50.0).unwrap();
        assert!((w7628 - 0.367).abs() < 0.01, "got {w7628}");
        // JLC04161H-3313 outer 50 ohm microstrip: h=0.0994, t=0.035, Er=4.1 -> ~0.171 mm
        let w3313 = solve_width(|w| microstrip(w, 0.0994, 0.035, 4.1), 50.0).unwrap();
        assert!((w3313 - 0.171).abs() < 0.01, "got {w3313}");
        // 500 ohm is unsolvable in [0.02, 5.0] mm
        assert!(solve_width(|w| microstrip(w, 0.2, 0.035, 4.4), 500.0).is_none());
    }

    #[test]
    fn four_layer_proposal_and_stackup_sexpr() {
        let f = fab::load("jlcpcb-4layer-1.6mm").unwrap();
        let props = propose_stackups(&f, &[50.0], &[90.0], 0.15, false, "free");
        assert_eq!(props[0].id, "JLC04161H-7628");
        // With extra tier (0.09 mm min) and impedance needs, narrower 3313/1080 stackups rank ahead of 7628
        let props_need = propose_stackups(&f, &[50.0], &[90.0], 0.15, true, "extra");
        assert!(props_need[0].feasible);
        assert!(props_need[0].outer_50_mm.unwrap() < 0.367);
        let sexpr = kicad_stackup_sexpr(&f.stackups[0]);
        assert!(sexpr.contains("In1.Cu") && sexpr.contains("7628"));
    }

    #[test]
    fn managed_dru_preserves_user_rules_and_flags_conflicts() {
        let f = fab::load("jlcpcb-4layer-1.6mm").unwrap();
        let existing = "(version 1)\n# user comment\n(rule \"my_tight_bga\" (constraint clearance (min 0.10mm)))\n";
        let (merged, conflicts) = merge_dru(Some(existing), &f, "free");
        assert!(merged.contains(DRU_BEGIN));
        assert!(merged.contains(DRU_END));
        assert!(merged.contains("# user comment"));
        assert!(merged.contains("my_tight_bga"));
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].rule, "my_tight_bga");
        assert_eq!(conflicts[0].constraint, "clearance");
        // Running a second time is idempotent
        let (merged2, _) = merge_dru(Some(&merged), &f, "free");
        assert_eq!(merged, merged2);
    }
}
