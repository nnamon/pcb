//! `pcb review-packet`: Gate 1 / Gate 2 datasheet-audit evidence packet and judged-finding recorder (0.19.0).
//!
//! Ported from Backplane's `review/judged.rs`: extracts a compact evidence packet for every review-worthy part
//! (ICs, connectors, transistors, crystals, regulators, or any part with 6+ pads) sorted most pins first, with
//! symbol pin tables, footprint pad counts/numbers, minimum pad pitch, LCSC/MPN/datasheet links, and pin-to-pad
//! discrepancies. Also validates agent-judged datasheet findings (`--record`) enforcing mandatory datasheet page
//! citations and confidence levels, strictly separated from deterministic `pcb check` findings.

use crate::board::Board;
use crate::contract::refused;
use crate::length::{dist, r3};
use crate::netlist;
use crate::project::Loaded;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct ReviewPin {
    pub number: String,
    pub name: String,
    pub pintype: String,
    pub net: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewPart {
    pub reference: String,
    pub value: String,
    pub lcsc: Option<String>,
    pub mpn: Option<String>,
    pub manufacturer: Option<String>,
    pub datasheet: Option<String>,
    pub footprint: String,
    pub dnp: bool,
    pub pin_count: usize,
    pub pad_count: usize,
    pub min_pitch_mm: Option<f64>,
    pub pins: Vec<ReviewPin>,
    pub pad_numbers: Vec<String>,
    pub pin_pad_mismatches: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgedFinding {
    pub reference: String,
    #[serde(default)]
    pub pin: Option<String>,
    /// "blocker", "should-fix", or "note".
    pub severity: String,
    pub title: String,
    pub detail: String,
    /// Required datasheet page or section citation (e.g. "p. 14, Table 6-1").
    pub page: String,
    /// "high", "medium", or "low".
    pub confidence: String,
    #[serde(default)]
    pub fix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgedSubmission {
    #[serde(default)]
    pub checked: Vec<String>,
    #[serde(default)]
    pub unchecked: Vec<String>,
    #[serde(default)]
    pub findings: Vec<JudgedFinding>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JudgedSummary {
    pub blockers: usize,
    pub should_fix: usize,
    pub notes: usize,
    pub checked: Vec<String>,
    pub unchecked: Vec<String>,
    pub findings: Vec<JudgedFinding>,
    pub verdict: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewPacketReport {
    pub project: String,
    pub version: String,
    pub total_components: usize,
    pub review_worthy: usize,
    pub shown: usize,
    pub more: usize,
    pub parts: Vec<ReviewPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub judged: Option<JudgedSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
}

fn is_review_worthy(reference: &str, pad_count: usize, pin_count: usize) -> bool {
    if pad_count >= 6 || pin_count >= 6 {
        return true;
    }
    let prefix: String = reference.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    matches!(prefix.as_str(), "U" | "IC" | "J" | "P" | "Q" | "Y" | "X" | "VR" | "MOD" | "SW" | "D" | "T" | "K")
}

fn read_cached_jlc(parts_dir: &Path, lcsc: &str) -> (Option<String>, Option<String>, Option<String>) {
    let p = parts_dir.join(format!("{lcsc}.jlc.json"));
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return (None, None, None);
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return (None, None, None);
    };
    let part = v.get("part").unwrap_or(&v);
    let pick = |keys: &[&str]| -> Option<String> {
        keys.iter()
            .find_map(|k| part.get(k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let mpn = pick(&["componentModelEn", "mpn", "manufacturerPartNumber"]);
    let brand = pick(&["componentBrandEn", "manufacturer", "brand"]);
    let ds = pick(&["dataManualUrl", "datasheet", "pdfUrl"]);
    (mpn, brand, ds)
}

fn natural_pin_key(s: &str) -> (u8, u64, String) {
    if let Ok(n) = s.parse::<u64>() {
        (0, n, String::new())
    } else {
        (1, 0, s.to_string())
    }
}

fn min_pad_pitch(pads: &[crate::board::Pad]) -> Option<f64> {
    let mut best = f64::INFINITY;
    for i in 0..pads.len() {
        for j in (i + 1)..pads.len() {
            if pads[i].number == pads[j].number {
                continue;
            }
            let d = dist((pads[i].x, pads[i].y), (pads[j].x, pads[j].y));
            if d > 1e-4 && d < best {
                best = d;
            }
        }
    }
    best.is_finite().then(|| r3(best))
}

fn render_markdown(project: &str, version: &str, parts: &[ReviewPart], judged: Option<&JudgedSummary>) -> String {
    let mut out = format!("# Datasheet review packet: {project} v{version}\n\n");
    out.push_str("## Parts to verify against datasheets\n\n");
    out.push_str("| Ref | Value | LCSC | MPN | Pins | Pads | Min pitch (mm) | Mismatches |\n");
    out.push_str("| --- | --- | --- | --- | --- | --- | --- | --- |\n");
    for p in parts {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            p.reference,
            p.value,
            p.lcsc.as_deref().unwrap_or("-"),
            p.mpn.as_deref().unwrap_or("-"),
            p.pin_count,
            p.pad_count,
            p.min_pitch_mm.map(|v| format!("{v:.3}")).unwrap_or_else(|| "-".into()),
            if p.pin_pad_mismatches.is_empty() {
                "none".to_string()
            } else {
                p.pin_pad_mismatches.join("; ")
            }
        ));
    }
    if let Some(j) = judged {
        out.push_str(&format!(
            "\n## Agent-judged findings (verdict: {})\n\nChecked: {}. Unchecked: {}.\n\n",
            j.verdict,
            if j.checked.is_empty() { "none".to_string() } else { j.checked.join(", ") },
            if j.unchecked.is_empty() { "none".to_string() } else { j.unchecked.join(", ") }
        ));
        if j.findings.is_empty() {
            out.push_str("No findings recorded.\n");
        } else {
            out.push_str("| Severity | Ref | Pin | Title | Citation | Confidence | Detail |\n");
            out.push_str("| --- | --- | --- | --- | --- | --- | --- |\n");
            for f in &j.findings {
                out.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} |\n",
                    f.severity,
                    f.reference,
                    f.pin.as_deref().unwrap_or("-"),
                    f.title,
                    f.page,
                    f.confidence,
                    f.detail
                ));
            }
        }
    }
    out
}

pub fn run(
    l: &Loaded,
    limit: usize,
    all_parts: bool,
    record_path: Option<&Path>,
    md_out: Option<&Path>,
    work: &Path,
) -> Result<ReviewPacketReport> {
    let proj_dir = l.path.parent().unwrap_or(Path::new("."));
    let nl_rel = l.project.project.netlist.as_deref().ok_or_else(|| refused("config", "pcb.toml has no [project] netlist"))?;
    let nl_path = proj_dir.join(nl_rel);
    crate::gate::make_work(work)?;
    let nl = netlist::load(&nl_path, work)?;

    let board_path = l.board_path();
    let board = if board_path.is_file() {
        Some(Board::load(board_path.to_str().unwrap_or(""))?)
    } else {
        None
    };

    // Index netlist pin connections per reference.
    let mut pins_by_ref: BTreeMap<String, Vec<ReviewPin>> = BTreeMap::new();
    for net in &nl.nets {
        for n in &net.nodes {
            pins_by_ref.entry(n.reference.clone()).or_default().push(ReviewPin {
                number: n.pin.clone(),
                name: n.function.clone(),
                pintype: n.pintype.clone(),
                net: net.name.clone(),
            });
        }
    }
    for ps in pins_by_ref.values_mut() {
        ps.sort_by_key(|a| natural_pin_key(&a.number));
    }

    let parts_dir = proj_dir.join("parts");
    let mut all_refs: BTreeSet<String> = BTreeSet::new();
    let mut items: Vec<ReviewPart> = vec![];

    for comp in &nl.comps {
        all_refs.insert(comp.reference.clone());
        let pins = pins_by_ref.get(&comp.reference).cloned().unwrap_or_default();
        let fp = board.as_ref().and_then(|b| b.footprint_by_ref(&comp.reference));
        let pad_count = fp.map(|f| f.pads.len()).unwrap_or(0);
        if !all_parts && !is_review_worthy(&comp.reference, pad_count, pins.len()) {
            continue;
        }
        let lcsc = comp.lcsc();
        let (cached_mpn, cached_brand, cached_ds) = lcsc
            .as_deref()
            .map(|c| read_cached_jlc(&parts_dir, c))
            .unwrap_or((None, None, None));
        let field_ci = |name: &str| -> Option<String> {
            comp.fields
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let mpn = field_ci("MPN").or(cached_mpn);
        let manufacturer = field_ci("Manufacturer").or(cached_brand);
        let datasheet = field_ci("Datasheet").filter(|s| s != "~").or(cached_ds);

        let mut pad_numbers: Vec<String> = fp
            .map(|f| {
                let s: BTreeSet<String> = f.pads.iter().map(|p| p.number.clone()).filter(|n| !n.is_empty()).collect();
                s.into_iter().collect()
            })
            .unwrap_or_default();
        pad_numbers.sort_by_key(|a| natural_pin_key(a));

        let mut mismatches = vec![];
        if fp.is_some() {
            let pad_set: BTreeSet<&str> = pad_numbers.iter().map(|s| s.as_str()).collect();
            for p in &pins {
                if !pad_set.contains(p.number.as_str()) {
                    mismatches.push(format!("schematic pin {} ({}) has no footprint pad", p.number, p.name));
                }
            }
        }

        let dnp = comp.flags().contains(&"dnp");
        items.push(ReviewPart {
            reference: comp.reference.clone(),
            value: comp.value.clone(),
            lcsc,
            mpn,
            manufacturer,
            datasheet,
            footprint: comp.footprint.clone(),
            dnp,
            pin_count: pins.len(),
            pad_count,
            min_pitch_mm: fp.and_then(|f| min_pad_pitch(&f.pads)),
            pins,
            pad_numbers,
            pin_pad_mismatches: mismatches,
        });
    }

    // Sort most pins/pads first, then reference.
    items.sort_by(|a, b| {
        b.pin_count
            .max(b.pad_count)
            .cmp(&a.pin_count.max(a.pad_count))
            .then_with(|| a.reference.cmp(&b.reference))
    });
    let review_worthy = items.len();
    let cap = if limit == 0 { items.len() } else { limit };
    let more = review_worthy.saturating_sub(cap);
    items.truncate(cap);

    // Optional validation & recording of agent-judged datasheet findings.
    let judged = if let Some(rp) = record_path {
        let raw = std::fs::read_to_string(rp).with_context(|| format!("reading {}", rp.display()))?;
        let sub: JudgedSubmission = serde_json::from_str(&raw).map_err(|e| refused("config", format!("{}: {e}", rp.display())))?;
        let mut blockers = 0usize;
        let mut should_fix = 0usize;
        let mut notes = 0usize;
        for f in &sub.findings {
            if !all_refs.contains(&f.reference) {
                return Err(refused("unknown-ref", format!("judged finding names unknown reference {:?}", f.reference)));
            }
            if f.page.trim().is_empty() {
                return Err(refused("usage", format!("judged finding for {} ({:?}) must include a non-empty datasheet `page` citation", f.reference, f.title)));
            }
            match f.severity.as_str() {
                "blocker" => blockers += 1,
                "should-fix" => should_fix += 1,
                "note" => notes += 1,
                other => return Err(refused("usage", format!("invalid finding severity {other:?}: use blocker, should-fix or note"))),
            }
            if !matches!(f.confidence.as_str(), "high" | "medium" | "low") {
                return Err(refused("usage", format!("invalid finding confidence {:?}: use high, medium or low", f.confidence)));
            }
        }
        let verdict = if blockers > 0 {
            "issues".to_string()
        } else if should_fix > 0 {
            "warnings".to_string()
        } else {
            "ok".to_string()
        };
        Some(JudgedSummary {
            blockers,
            should_fix,
            notes,
            checked: sub.checked,
            unchecked: sub.unchecked,
            findings: sub.findings,
            verdict,
        })
    } else {
        None
    };

    let md = render_markdown(&l.project.project.name, &l.project.project.version, &items, judged.as_ref());
    let mut written = None;
    if let Some(out_p) = md_out {
        if let Some(parent) = out_p.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(out_p, &md)?;
        written = Some(out_p.to_string_lossy().to_string());
    }

    Ok(ReviewPacketReport {
        project: l.project.project.name.clone(),
        version: l.project.project.version.clone(),
        total_components: nl.comps.len(),
        review_worthy,
        shown: items.len(),
        more,
        parts: items,
        judged,
        markdown: if md_out.is_none() { Some(md) } else { None },
        written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_pin_ordering_sorts_numerically_before_alpha() {
        let mut xs = vec!["10", "2", "1", "A1", "B2"];
        xs.sort_by_key(|a| natural_pin_key(a));
        assert_eq!(xs, vec!["1", "2", "10", "A1", "B2"]);
    }

    #[test]
    fn review_worthy_filters_two_pin_passives() {
        assert!(!is_review_worthy("R1", 2, 2));
        assert!(!is_review_worthy("C12", 2, 2));
        assert!(is_review_worthy("U1", 8, 8));
        assert!(is_review_worthy("J1", 4, 4));
        assert!(is_review_worthy("Y1", 4, 4));
        assert!(is_review_worthy("RN1", 8, 8));
    }
}
