//! 3D mechanical checks and STEP export (`pcb mechanical`, `mechanical` findings in `pcb check`, 0.20.0).
//!
//! Checks component Z-heights against `[mechanical]` and `[[height_keepout]]` limits (reading explicit
//! `[parts.<LCSC>] height_mm`, cached JLCPCB height attributes, or standard SMD chip heights), checks
//! edge accessibility of switches and connectors, reports 3D `(model ...)` coverage on footprints, and
//! wraps `kicad-cli pcb export step`.

use crate::board::Board;
use crate::contract::failed;
use crate::parts;
use crate::project::{Loaded, Project};
use crate::route::point_seg_dist;
use crate::sexpr;
use anyhow::Result;
use serde::Serialize;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct PartHeight {
    pub reference: String,
    pub side: String,
    pub lcsc: Option<String>,
    pub height_mm: Option<f64>,
    pub source: String,
    pub has_3d_model: bool,
    pub edge_dist_mm: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MechFinding {
    pub item: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub parts_total: usize,
    pub parts_with_height: usize,
    pub parts_with_3d_model: usize,
    pub tallest_top_mm: Option<f64>,
    pub tallest_top_ref: Option<String>,
    pub tallest_bottom_mm: Option<f64>,
    pub tallest_bottom_ref: Option<String>,
    pub parts: Vec<PartHeight>,
    pub findings: Vec<MechFinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_exported: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_bytes: Option<u64>,
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Parse a height string like `"1.25mm"`, `"0.55 mm"`, `"2.5mm(Max)"` into mm.
pub fn parse_height_mm(raw: &str) -> Option<f64> {
    let s = raw.trim().to_ascii_lowercase();
    let idx = s.find("mm")?;
    let before = s[..idx].trim();
    // Take the trailing numeric token before "mm" (handles e.g. "0.8~1.2mm" -> 1.2)
    let num_str: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let v = num_str.parse::<f64>().ok()?;
    (v.is_finite() && v > 0.0 && v < 500.0).then_some(v)
}

fn default_chip_height(pkg: &str) -> Option<f64> {
    match pkg {
        "0201" => Some(0.35),
        "0402" => Some(0.55),
        "0603" => Some(0.90),
        "0805" => Some(1.35),
        "1206" => Some(1.70),
        "1210" => Some(2.00),
        "2010" => Some(1.70),
        "2512" => Some(1.70),
        _ => None,
    }
}

fn resolve_height(p: &Project, parts_dir: &Path, lcsc: Option<&str>, lib_id: &str) -> (Option<f64>, String) {
    if let Some(code) = lcsc {
        if let Some(h) = p.parts.get(code).and_then(|r| r.height_mm) {
            return (Some(h), "pcb.toml".into());
        }
        let jlc_path = parts_dir.join(format!("{code}.jlc.json"));
        if let Ok(text) = std::fs::read_to_string(&jlc_path)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(attrs) = v.pointer("/part/attributes").and_then(|a| a.as_array())
        {
            for a in attrs {
                let k = a.get("attribute_name_en").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
                let val = a.get("attribute_value_name").and_then(|x| x.as_str()).unwrap_or("");
                if (k.contains("height") || k == "thickness")
                    && let Some(h) = parse_height_mm(val)
                {
                    return (Some(h), "jlc-cache".into());
                }
            }
            if let Some(spec) = v.pointer("/part/componentSpecificationEn").and_then(|x| x.as_str())
                && let Some(pkg) = parts::imperial_package(spec)
                && let Some(h) = default_chip_height(pkg)
            {
                return (Some(h), format!("package-default:{pkg}"));
            }
        }
    }
    if let Some(pkg) = parts::imperial_package(lib_id)
        && let Some(h) = default_chip_height(pkg)
    {
        return (Some(h), format!("package-default:{pkg}"));
    }
    (None, "unknown".into())
}

fn nearest_edge_mm(b: &Board, x: f64, y: f64) -> Option<f64> {
    if b.outline.is_empty() {
        return None;
    }
    let d = b
        .outline
        .iter()
        .map(|s| point_seg_dist((x, y), (s.x0, s.y0), (s.x1, s.y1)))
        .fold(f64::MAX, f64::min);
    (d < f64::MAX).then_some(d)
}

fn rect_overlaps(a: (f64, f64, f64, f64), r: [f64; 4]) -> bool {
    a.0 < r[2] && a.2 > r[0] && a.1 < r[3] && a.3 > r[1]
}

/// Analyze mechanical height ceilings, regional height keepouts, edge access and 3D model bindings.
pub fn analyze(l: &Loaded, b: &Board) -> Report {
    let p = &l.project;
    let parts_dir = l.path.parent().unwrap_or(Path::new(".")).join("parts");
    let mut part_rows = vec![];
    let mut findings = vec![];
    let mut tallest_top: Option<(f64, String)> = None;
    let mut tallest_bot: Option<(f64, String)> = None;
    let mut with_height = 0usize;
    let mut with_3d = 0usize;

    for fp in &b.footprints {
        let side = if fp.layer == "B.Cu" { "bottom" } else { "top" };
        let node = sexpr::parse(&b.src[fp.span.0..fp.span.1]).ok();
        let lcsc = node
            .as_ref()
            .and_then(|n| {
                n.find_all("property")
                    .find(|q| matches!(q.arg(1), Some("LCSC" | "LCSC Part #")))
                    .and_then(|q| q.arg(2))
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty());
        let has_3d = node.as_ref().is_some_and(|n| n.find("model").is_some());
        if has_3d {
            with_3d += 1;
        }
        let (h_opt, src) = resolve_height(p, &parts_dir, lcsc.as_deref(), &fp.lib_id);
        if let Some(h) = h_opt {
            with_height += 1;
            if side == "top" {
                if tallest_top.as_ref().is_none_or(|(bh, _)| h > *bh) {
                    tallest_top = Some((h, fp.reference.clone()));
                }
            } else if tallest_bot.as_ref().is_none_or(|(bh, _)| h > *bh) {
                tallest_bot = Some((h, fp.reference.clone()));
            }
        }
        let edge_d = nearest_edge_mm(b, fp.x, fp.y);

        // Board-wide max height check
        if let (Some(mech), Some(h)) = (&p.mechanical, h_opt) {
            let lim = if side == "top" { mech.max_height_mm } else { mech.bottom_max_height_mm };
            if let Some(max_h) = lim
                && h > max_h + 1e-6
            {
                findings.push(MechFinding {
                    item: format!("height {}", fp.reference),
                    message: format!("{} ({side}) height is {h:.2} mm ({src}), over [mechanical] limit {max_h:.2} mm", fp.reference),
                });
            }
        }

        // Regional [[height_keepout]] checks
        if let Some(h) = h_opt {
            let bbox = fp.courtyard.unwrap_or((fp.x - 0.5, fp.y - 0.5, fp.x + 0.5, fp.y + 0.5));
            for hk in &p.height_keepout {
                let hk_side = hk.side.as_deref().unwrap_or("top");
                let side_match = hk_side == "both" || hk_side == side;
                if side_match && rect_overlaps(bbox, hk.rect) && h > hk.max_height_mm + 1e-6 {
                    findings.push(MechFinding {
                        item: format!("keepout {} {}", hk.name, fp.reference),
                        message: format!(
                            "{} ({side}) height is {h:.2} mm ({src}) inside height_keepout {:?} (max {:.2} mm: {})",
                            fp.reference, hk.name, hk.max_height_mm, hk.why
                        ),
                    });
                }
            }
        }

        part_rows.push(PartHeight {
            reference: fp.reference.clone(),
            side: side.into(),
            lcsc,
            height_mm: h_opt.map(r3),
            source: src,
            has_3d_model: has_3d,
            edge_dist_mm: edge_d.map(r3),
        });
    }

    // Edge-access check for configured switches/connectors
    if let Some(mech) = &p.mechanical {
        let max_d = mech.edge_access_max_mm.unwrap_or(5.0);
        for r in &mech.edge_access_refs {
            let Some(fp) = b.footprints.iter().find(|f| f.reference == *r) else {
                findings.push(MechFinding { item: format!("edge-access {r}"), message: format!("{r} in [mechanical] edge_access_refs is not on the board") });
                continue;
            };
            if let Some(d) = nearest_edge_mm(b, fp.x, fp.y)
                && d > max_d + 1e-6
            {
                findings.push(MechFinding {
                    item: format!("edge-access {r}"),
                    message: format!("{r} is {d:.2} mm from the nearest board edge, over edge_access_max_mm {max_d:.2} mm; check enclosure access"),
                });
            }
            // Check if a significantly taller neighbour sits within 3 mm on the same side
            if let Some(own_h) = part_rows.iter().find(|x| x.reference == *r).and_then(|x| x.height_mm) {
                let own_side = if fp.layer == "B.Cu" { "bottom" } else { "top" };
                for other in &b.footprints {
                    if other.reference == *r {
                        continue;
                    }
                    let oside = if other.layer == "B.Cu" { "bottom" } else { "top" };
                    if oside != own_side {
                        continue;
                    }
                    let dist = (other.x - fp.x).hypot(other.y - fp.y);
                    if dist <= 3.0
                        && let Some(oh) = part_rows.iter().find(|x| x.reference == other.reference).and_then(|x| x.height_mm)
                        && oh > own_h + 1.5
                    {
                        findings.push(MechFinding {
                            item: format!("recessed {r}"),
                            message: format!(
                                "{r} ({own_h:.2} mm) is recessed beside taller neighbour {} ({oh:.2} mm, {dist:.2} mm away)",
                                other.reference
                            ),
                        });
                    }
                }
            }
        }
    }

    Report {
        parts_total: b.footprints.len(),
        parts_with_height: with_height,
        parts_with_3d_model: with_3d,
        tallest_top_mm: tallest_top.as_ref().map(|x| r3(x.0)),
        tallest_top_ref: tallest_top.map(|x| x.1),
        tallest_bottom_mm: tallest_bot.as_ref().map(|x| r3(x.0)),
        tallest_bottom_ref: tallest_bot.map(|x| x.1),
        parts: part_rows,
        findings,
        step_exported: None,
        step_bytes: None,
    }
}

/// Findings hook for `pcb check`.
pub fn findings(l: &Loaded, b: &Board) -> Vec<(String, String)> {
    analyze(l, b).findings.into_iter().map(|f| (f.item, f.message)).collect()
}

/// Run `pcb mechanical [--export-step PATH]`.
pub fn run(l: &Loaded, export_step: Option<&str>) -> Result<Report> {
    let board_path = l.board_path();
    let b = Board::load(&board_path.to_string_lossy())?;
    let mut rep = analyze(l, &b);
    if let Some(out) = export_step {
        let out_p = Path::new(out);
        if let Some(parent) = out_p.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let r = Command::new("kicad-cli")
            .args(["pcb", "export", "step", "--subst-models", "--force", "-o", out, &board_path.to_string_lossy()])
            .output()
            .map_err(|e| failed("kicad-cli", format!("running kicad-cli export step: {e}")))?;
        if !r.status.success() {
            return Err(failed(
                "kicad-cli",
                format!("kicad-cli pcb export step failed: {}", String::from_utf8_lossy(&r.stderr).trim()),
            ));
        }
        let bytes = std::fs::metadata(out_p).map(|m| m.len()).unwrap_or(0);
        rep.step_exported = Some(out.to_string());
        rep.step_bytes = Some(bytes);
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_parsing_and_keepout_checks() {
        assert_eq!(parse_height_mm("1.25mm"), Some(1.25));
        assert_eq!(parse_height_mm("0.8~1.6 mm(Max)"), Some(1.6));
        assert_eq!(parse_height_mm("-"), None);

        let src = r#"(kicad_pcb (version 20260206) (generator "test")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (44 "Edge.Cuts" user))
  (net 0 "")
  (gr_rect (start 0 0) (end 40 30) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (footprint "Test:CAP" (layer "F.Cu") (at 10 10 0)
    (property "Reference" "C1") (property "Value" "470uF") (property "LCSC" "C99999")
    (fp_rect (start -2 -2) (end 2 2) (layer "F.CrtYd"))
  )
  (footprint "Test:SW" (layer "F.Cu") (at 20 15 0)
    (property "Reference" "SW1") (property "Value" "TACT") (property "LCSC" "C88888")
    (fp_rect (start -1 -1) (end 1 1) (layer "F.CrtYd"))
  )
)"#
        .to_string();
        let b = Board::from_str(src).unwrap();
        let proj = crate::project::parse(
            r#"schema = 1
[project]
name = "m"
version = "0.1.0"
board = "b.kicad_pcb"
layers = 2
fab = "jlcpcb-2layer-1.6mm"

[parts.C99999]
source = "datasheet"
height_mm = 8.5

[parts.C88888]
source = "datasheet"
height_mm = 2.5

[mechanical]
max_height_mm = 6.0
edge_access_refs = ["SW1"]
edge_access_max_mm = 4.0

[[height_keepout]]
name = "shield"
rect = [5.0, 5.0, 15.0, 15.0]
max_height_mm = 3.0
why = "RF shield can"
"#,
        )
        .unwrap();
        let loaded = Loaded { path: std::path::PathBuf::from("pcb.toml"), project: proj };
        let rep = analyze(&loaded, &b);
        assert_eq!(rep.tallest_top_ref.as_deref(), Some("C1"));
        assert_eq!(rep.findings.len(), 3, "expected height, keepout and edge-access findings: {:?}", rep.findings);
    }
}
