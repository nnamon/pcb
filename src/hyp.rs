//! HyperLynx `.hyp` (BoardSim ASCII `VERSION=2.11`) exporter (`pcb export-hyp`, 0.20.0).
//!
//! Emits board outline (`{BOARD}`), stackup plies (`{STACKUP}`), devices (`{DEVICES}`), padstacks
//! (`{PADSTACK=...}`), and per-net pins, segments, arcs, vias and filled copper pours (`{NET=...}`) in
//! inches (`UNITS=ENGLISH LENGTH`, y-up) so a KiCad 10 board can be loaded directly in HyperLynx,
//! SIwave, OpenEMS/hyp2mat, or other SI/PI tools.

use crate::board::{Board, Footprint, Pad};
use crate::fab::{self, FabStackup, Ply};
use crate::si_pi;
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

const MM_PER_INCH: f64 = 25.4;

#[derive(Debug, Clone, Serialize)]
pub struct HypReport {
    pub out: String,
    pub stackup_source: String,
    pub layers: usize,
    pub devices: usize,
    pub padstacks: usize,
    pub nets: usize,
    pub segments: usize,
    pub vias: usize,
    pub polygons: usize,
    pub bytes: usize,
}

fn inch(mm: f64) -> f64 {
    mm / MM_PER_INCH
}

fn hyp_name(s: &str) -> String {
    if s.is_empty() {
        return "UNNETTED".into();
    }
    let clean: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/') { c } else { '_' })
        .collect();
    if clean.contains([' ', '(', ')', '{', '}', '=']) { format!("\"{clean}\"") } else { clean }
}

fn device_type(reference: &str) -> &'static str {
    let end = reference.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(reference.len());
    match reference[..end].to_ascii_uppercase().as_str() {
        "R" | "RN" => "RES",
        "C" => "CAP",
        "L" | "FB" => "IND",
        "U" | "IC" => "IC",
        "J" | "P" | "CN" | "USB" => "CON",
        "D" | "LED" => "DIO",
        "Q" => "TRA",
        "Y" | "X" => "OSC",
        _ => "?",
    }
}

fn stackup_plies(b: &Board, fab_name: Option<&str>) -> (String, Vec<(String, Ply)>) {
    // Try board (stackup ...) first
    if let Some(st) = b.root.find("setup").and_then(|s| s.find("stackup")) {
        let mut out = vec![];
        let mut diel_n = 0usize;
        for l in st.find_all("layer") {
            let Some(name) = l.arg(1) else { continue };
            let kind = l.find("type").and_then(|x| x.arg(1)).unwrap_or("");
            let th = l.find("thickness").and_then(|x| x.num(1)).unwrap_or(0.0);
            let er = l.find("epsilon_r").and_then(|x| x.num(1));
            if kind == "copper" && th > 0.0 {
                out.push((name.to_string(), Ply { kind: "copper".into(), thickness_mm: th, er: None, material: None }));
            } else if matches!(kind, "core" | "prepreg" | "dielectric") && th > 0.0 {
                diel_n += 1;
                out.push((format!("DIELECTRIC_{diel_n}"), Ply { kind: kind.into(), thickness_mm: th, er: Some(er.unwrap_or(4.4)), material: None }));
            }
        }
        if out.iter().filter(|(_, p)| p.kind == "copper").count() >= 2 {
            return ("board".into(), out);
        }
    }
    // Try fab default stackup
    if let Some(name) = fab_name
        && let Some(f) = fab::load(name)
        && let Some(st) = f.stackups.iter().find(|s| s.default).or_else(|| f.stackups.first())
    {
        return (format!("fab:{}", st.id), expand_fab_plies(st));
    }
    // Fallback
    let (_, _, geoms) = si_pi::resolve_stackup(b, fab_name);
    let mut out = vec![];
    let mut cu_layers: Vec<String> = geoms.keys().cloned().collect();
    cu_layers.sort_by_key(|l| match l.as_str() {
        "F.Cu" => 0,
        "B.Cu" => 1_000_000,
        _ => l.trim_start_matches("In").trim_end_matches(".Cu").parse::<i64>().unwrap_or(500),
    });
    for (i, l) in cu_layers.iter().enumerate() {
        let t = geoms.get(l).map(|g| g.copper_mm).unwrap_or(0.035);
        out.push((l.clone(), Ply { kind: "copper".into(), thickness_mm: t, er: None, material: None }));
        if i + 1 < cu_layers.len() {
            let h = if cu_layers.len() == 2 { 1.53 } else { 0.45 };
            out.push((format!("DIELECTRIC_{}", i + 1), Ply { kind: "dielectric".into(), thickness_mm: h, er: Some(4.4), material: None }));
        }
    }
    ("default".into(), out)
}

fn expand_fab_plies(st: &FabStackup) -> Vec<(String, Ply)> {
    let cu_count = st.plies.iter().filter(|p| p.kind == "copper").count();
    let names = crate::stackup::layer_names(cu_count);
    let mut ci = 0usize;
    let mut di = 0usize;
    let mut out = vec![];
    for p in &st.plies {
        if p.kind == "copper" {
            let nm = names.get(ci).cloned().unwrap_or_else(|| format!("In{ci}.Cu"));
            ci += 1;
            out.push((nm, p.clone()));
        } else {
            di += 1;
            out.push((format!("DIELECTRIC_{di}"), p.clone()));
        }
    }
    out
}

/// Generate HyperLynx `.hyp` ASCII text from a parsed `Board`.
pub fn generate(b: &Board, fab_name: Option<&str>) -> (String, HypReport) {
    let (stackup_source, plies) = stackup_plies(b, fab_name);
    let cu_layers: Vec<String> = plies.iter().filter(|(_, p)| p.kind == "copper").map(|(n, _)| n.clone()).collect();
    let plane_layers: std::collections::BTreeSet<String> = b
        .zones
        .iter()
        .filter(|z| !z.net.is_empty() && !z.filled.is_empty())
        .flat_map(|z| z.layers.iter().cloned())
        .collect();

    // Flip y to HyperLynx y-up coordinates anchored at board outline max-y (or 0)
    let max_y = b.outline.iter().map(|s| s.y0.max(s.y1)).fold(0.0_f64, f64::max);
    let hy = |y: f64| inch(max_y - y);
    let hx = inch;

    let mut s = String::with_capacity(64 * 1024);
    let _ = writeln!(s, "{{VERSION=2.11}}");
    let _ = writeln!(s, "{{DATA_MODE=DETAILED}}");
    let _ = writeln!(s, "{{UNITS=ENGLISH LENGTH}}");
    let _ = writeln!(s, "{{BOARD");
    for seg in &b.outline {
        let _ = writeln!(
            s,
            "  (PERIMETER_SEGMENT X1={:.5} Y1={:.5} X2={:.5} Y2={:.5})",
            hx(seg.x0),
            hy(seg.y0),
            hx(seg.x1),
            hy(seg.y1)
        );
    }
    let _ = writeln!(s, "}}");

    // Stackup
    let _ = writeln!(s, "{{STACKUP");
    for (name, ply) in &plies {
        if ply.kind == "copper" {
            let kind = if name != "F.Cu" && name != "B.Cu" && plane_layers.contains(name) { "PLANE" } else { "SIGNAL" };
            let _ = writeln!(s, "  ({kind} T={:.5} L={})", inch(ply.thickness_mm), hyp_name(name));
        } else {
            let er = ply.er.unwrap_or(4.4);
            let _ = writeln!(s, "  (DIELECTRIC T={:.5} C={:.3} L={})", inch(ply.thickness_mm), er, hyp_name(name));
        }
    }
    let _ = writeln!(s, "}}");

    // Devices
    let _ = writeln!(s, "{{DEVICES");
    for fp in &b.footprints {
        let side = if fp.layer == "B.Cu" { "B.Cu" } else { "F.Cu" };
        let _ = writeln!(
            s,
            "  ({} REF={} PKG={} VAL={} L={})",
            device_type(&fp.reference),
            hyp_name(&fp.reference),
            hyp_name(&fp.lib_id),
            hyp_name(&fp.value),
            hyp_name(side)
        );
    }
    let _ = writeln!(s, "}}");

    // Padstacks (unique by shape/size/drill/layers)
    let mut padstacks: BTreeMap<String, String> = BTreeMap::new();
    let mut ps_defs: Vec<(String, String)> = vec![];
    // Pre-collect per-net pins, then vias (separately so closures don't alias padstacks/ps_defs)
    let mut net_pins: BTreeMap<String, Vec<(&Footprint, &Pad, String)>> = BTreeMap::new();
    {
        let mut pad_ps_key = |pad: &Pad| -> String {
            let drill = pad.drill.map(|(a, c)| a.max(c)).unwrap_or(0.0);
            let shape = match pad.shape.as_str() {
                "circle" => 0,
                "oval" => 2,
                _ => 1,
            };
            let layer_tag = if pad.kind == "thru_hole" {
                "TH".to_string()
            } else if pad.layers.iter().any(|l| l == "B.Cu") {
                "B.Cu".to_string()
            } else {
                "F.Cu".to_string()
            };
            let key = format!("{layer_tag}_{shape}_{:.3}_{:.3}_{:.3}", pad.w, pad.h, drill);
            if let Some(name) = padstacks.get(&key) {
                return name.clone();
            }
            let name = format!("PS_{}", padstacks.len() + 1);
            let mut def = format!("{{PADSTACK={name},{:.5}\n", inch(drill));
            let layers_list: Vec<&str> = if layer_tag == "TH" {
                cu_layers.iter().map(|x| x.as_str()).collect()
            } else {
                vec![layer_tag.as_str()]
            };
            for l in layers_list {
                let _ = writeln!(def, "  ({}, {shape}, {:.5}, {:.5}, {:.1})", hyp_name(l), inch(pad.w), inch(pad.h), pad.rot);
            }
            def.push_str("}\n");
            padstacks.insert(key, name.clone());
            ps_defs.push((name.clone(), def));
            name
        };
        for fp in &b.footprints {
            for q in &fp.pads {
                if !q.net.is_empty() && q.kind != "np_thru_hole" {
                    let ps = pad_ps_key(q);
                    net_pins.entry(q.net.clone()).or_default().push((fp, q, ps));
                }
            }
        }
    }
    let mut via_ps: Vec<String> = vec![];
    {
        let mut via_ps_key = |size: f64, drill: f64| -> String {
            let key = format!("VIA_{:.3}_{:.3}", size, drill);
            if let Some(name) = padstacks.get(&key) {
                return name.clone();
            }
            let name = format!("VIA_{}", padstacks.len() + 1);
            let mut def = format!("{{PADSTACK={name},{:.5}\n", inch(drill));
            for l in &cu_layers {
                let _ = writeln!(def, "  ({}, 0, {:.5}, {:.5}, 0.0)", hyp_name(l), inch(size), inch(size));
            }
            def.push_str("}\n");
            padstacks.insert(key, name.clone());
            ps_defs.push((name.clone(), def));
            name
        };
        for v in &b.vias {
            via_ps.push(via_ps_key(v.size, v.drill));
        }
    }

    for (_, def) in &ps_defs {
        s.push_str(def);
    }

    let mut nets_emitted = 0usize;
    let mut segs_emitted = 0usize;
    let mut vias_emitted = 0usize;
    let mut polys_emitted = 0usize;

    for net in b.nets.iter().filter(|n| !n.is_empty()) {
        nets_emitted += 1;
        let _ = writeln!(s, "{{NET={}", hyp_name(net));
        if let Some(pins) = net_pins.get(net) {
            for (fp, q, ps) in pins {
                let _ = writeln!(
                    s,
                    "  (PIN X={:.5} Y={:.5} R={}.{} P={ps})",
                    hx(q.x),
                    hy(q.y),
                    hyp_name(&fp.reference),
                    hyp_name(&q.number)
                );
            }
        }
        for t in b.tracks.iter().filter(|t| t.net == *net) {
            segs_emitted += 1;
            let _ = writeln!(
                s,
                "  (SEG X1={:.5} Y1={:.5} X2={:.5} Y2={:.5} W={:.5} L={})",
                hx(t.x0),
                hy(t.y0),
                hx(t.x1),
                hy(t.y1),
                inch(t.width),
                hyp_name(&t.layer)
            );
        }
        for a in b.arcs.iter().filter(|a| a.net == *net) {
            for win in a.pts.windows(2) {
                segs_emitted += 1;
                let _ = writeln!(
                    s,
                    "  (SEG X1={:.5} Y1={:.5} X2={:.5} Y2={:.5} W={:.5} L={})",
                    hx(win[0].0),
                    hy(win[0].1),
                    hx(win[1].0),
                    hy(win[1].1),
                    inch(a.width),
                    hyp_name(&a.layer)
                );
            }
        }
        for (v, ps) in b.vias.iter().zip(&via_ps).filter(|(v, _)| v.net == *net) {
            vias_emitted += 1;
            let _ = writeln!(s, "  (VIA X={:.5} Y={:.5} P={ps})", hx(v.x), hy(v.y));
        }
        for z in b.zones.iter().filter(|z| z.net == *net) {
            for (layer, poly) in &z.filled {
                if poly.len() < 3 {
                    continue;
                }
                polys_emitted += 1;
                let _ = writeln!(s, "  {{POLYGON L={} T=POUR ID={polys_emitted}", hyp_name(layer));
                for (k, &(px, py)) in poly.iter().enumerate() {
                    let kw = if k == 0 { "ORIGIN" } else { "LINE" };
                    let _ = writeln!(s, "    ({kw} X={:.5} Y={:.5})", hx(px), hy(py));
                }
                let _ = writeln!(s, "  }}");
            }
        }
        let _ = writeln!(s, "}}");
    }
    let _ = writeln!(s, "{{END}}");

    let rep = HypReport {
        out: String::new(),
        stackup_source,
        layers: cu_layers.len(),
        devices: b.footprints.len(),
        padstacks: ps_defs.len(),
        nets: nets_emitted,
        segments: segs_emitted,
        vias: vias_emitted,
        polygons: polys_emitted,
        bytes: s.len(),
    };
    (s, rep)
}

pub fn export_file(board_path: &Path, out_path: &Path, fab_name: Option<&str>) -> Result<HypReport> {
    let b = Board::load(&board_path.to_string_lossy())?;
    let (content, mut rep) = generate(&b, fab_name);
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out_path, &content)?;
    rep.out = out_path.to_string_lossy().to_string();
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_hyperlynx_sections() {
        let src = r#"(kicad_pcb (version 20260206) (generator "test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (44 "Edge.Cuts" user))
  (net 0 "") (net 1 "SIG1") (net 2 "GND")
  (gr_rect (start 0 0) (end 25.4 25.4) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (footprint "R:R_0603" (layer "F.Cu") (at 5 5 0) (property "Reference" "R1") (property "Value" "10k")
    (pad "1" smd rect (at -0.75 0) (size 0.8 0.8) (layers "F.Cu") (net "SIG1"))
    (pad "2" smd rect (at 0.75 0) (size 0.8 0.8) (layers "F.Cu") (net "GND")))
  (via (at 12.7 12.7) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "SIG1"))
  (segment (start 4.25 5) (end 12.7 12.7) (width 0.2) (layer "F.Cu") (net "SIG1"))
)"#
        .to_string();
        let b = Board::from_str(src).unwrap();
        let (hyp, rep) = generate(&b, Some("jlcpcb-2layer-1.6mm"));
        assert!(hyp.starts_with("{VERSION=2.11}\n"));
        assert!(hyp.contains("{BOARD\n"));
        assert!(hyp.contains("{STACKUP\n"));
        assert!(hyp.contains("{DEVICES\n"));
        assert!(hyp.contains("{PADSTACK="));
        assert!(hyp.contains("{NET=SIG1\n"));
        assert!(hyp.trim_end().ends_with("{END}"));
        assert_eq!(rep.devices, 1);
        assert_eq!(rep.nets, 2);
        assert_eq!(rep.segments, 1);
        assert_eq!(rep.vias, 1);
    }
}
