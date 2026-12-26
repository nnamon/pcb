//! `pcb parts`: JLCPCB's data for every assembled part, and the footprint offsets the CPL needs (milestone M4).
//!
//! The cache is `parts/` beside pcb.toml, committed with the project:
//! - `<LCSC>.easyeda.json`: the EasyEDA component (JLCPCB's footprint and symbol), as the EasyEDA API returns it;
//! - `<LCSC>.jlc.json`: `{"fetched": "YYYY-MM-DD", "part": {...}}`, the JLCPCB parts API record.
//!
//! `--live` fetches both for every part and rewrites the cache; without it the cache is read and nothing touches the
//! network (every test runs that way). The checks (GUIDELINES.md check 3 and the CPL rule of check 17):
//! - **missing:** a part with no cache entry, or one JLCPCB does not list.
//! - **stock:** stock under what the order needs (`[assembly] boards` times the part's count) fails; under 20 times
//!   that, or under 1000, is a `buy-ahead` warning.
//! - **economic:** `componentProductType` 2 is Standard assembly only.
//! - **footprint:** with a board, each assembled part's pads are matched to JLCPCB's footprint (by pad
//!   number when the numbers are the same, else by shape) over the four quarter turns. The turn and the
//!   footprint origin's place are the rotation and CPL offsets the release needs; they must equal the
//!   `[parts.<LCSC>]` entry (zero when there is none), and the pads must land within 0.05 mm (0.15 mm for
//!   two-pad parts).
//!
//! - **alternatives:** `--live` asks JLCPCB for parts that could stand in for one short on stock: the same kind
//!   of part in the same package with stock for the order, found by its manufacturer's number and by its value.
//!   They are kept in `<LCSC>.alt.json` and named in the stock finding, each with the attributes in which it differs
//!   from the part. JLCPCB's attributes are not a datasheet: a candidate is somewhere to start reading.
//!
//! Library type (Basic or Extended) and JLCPCB's Preferred flag are reported per part; Extended parts that are not
//! Preferred are listed in a warning, each a loading fee.

use crate::board::Board;
use crate::contract::{failed, refused, warn, Warning};
use crate::project::Loaded;
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const EASYEDA_URL: &str = "https://lceda.cn/api/products/{}/components?version=6.4.19.5";
const JLC_URL: &str = "https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList";
/// Days after which cached JLCPCB data is stale.
pub const STALE_DAYS: i64 = 30;

#[derive(Serialize, Clone, Default)]
pub struct PartInfo {
    pub lcsc: String,
    pub refs: Vec<String>,
    pub need: u64,
    pub stock: Option<u64>,
    /// "Basic" or "Extended".
    pub library: Option<String>,
    /// JLCPCB's preferredComponentFlag: an Extended part that carries no loading fee in Economic assembly.
    pub preferred: bool,
    /// JLCPCB's componentProductType: 0 Economic and Standard, 2 Standard only.
    pub product_type: Option<i64>,
    pub fetched: Option<String>,
    pub mpn: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct Solved {
    pub reference: String,
    pub lcsc: String,
    pub rotation_offset_deg: f64,
    pub cpl_offset_mm: [f64; 2],
    pub residual_mm: f64,
    pub by_number: bool,
}

#[derive(Serialize, Clone)]
pub struct Finding {
    pub item: String,
    pub message: String,
}

/// A part that could stand in for one short on stock.
#[derive(Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
pub struct Alternative {
    pub lcsc: String,
    pub mpn: String,
    pub brand: String,
    /// "Basic", "Preferred" or "Extended".
    pub library: String,
    pub stock: u64,
    /// JLCPCB's attributes whose values are not the part's own, as "Tolerance ±5% (±1%)": the candidate's value,
    /// then the part's. Empty when every attribute both carry is the same.
    pub differs: Vec<String>,
}

#[derive(Serialize, Clone)]
pub struct Alternatives {
    #[serde(rename = "for")]
    pub for_lcsc: String,
    pub fetched: Option<String>,
    pub candidates: Vec<Alternative>,
}

#[derive(Serialize, Default)]
pub struct Report {
    pub parts: Vec<PartInfo>,
    /// For each part short on stock with a `<LCSC>.alt.json` in the cache: what `--live` found to replace it.
    pub alternatives: Vec<Alternatives>,
    pub solved: Vec<Solved>,
    pub findings: Vec<Finding>,
    #[serde(skip)]
    pub warnings: Vec<Warning>,
    pub fetched: usize,
}

pub fn dir(l: &Loaded) -> PathBuf {
    l.path.parent().unwrap_or(Path::new(".")).join("parts")
}

fn curl(args: &[&str]) -> Result<Vec<u8>> {
    let r = std::process::Command::new("curl")
        .args(["-sS", "--fail", "-m", "60", "-A", "pcb (board tool)"])
        .args(args)
        .output()
        .map_err(|e| failed("network", format!("running curl: {e}")))?;
    if !r.status.success() {
        return Err(failed("network", format!("curl {}: {}", args.last().unwrap_or(&""), String::from_utf8_lossy(&r.stderr).trim())));
    }
    Ok(r.stdout)
}

/// Fetch one part's EasyEDA component and JLCPCB record into the cache.
pub fn fetch(dir: &Path, code: &str, today: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let eda = curl(&[&EASYEDA_URL.replace("{}", code)])?;
    let v: Value = serde_json::from_slice(&eda).map_err(|e| failed("network", format!("EasyEDA reply for {code}: {e}")))?;
    if !v.get("result").map(|r| r.is_object()).unwrap_or(false) {
        return Err(failed("network", format!("EasyEDA has no component {code}")));
    }
    let body = serde_json::json!({ "keyword": code, "currentPage": 1, "pageSize": 10, "searchSource": "search" }).to_string();
    let jlc = curl(&["-H", "Content-Type: application/json", "-d", &body, JLC_URL])?;
    let j: Value = serde_json::from_slice(&jlc).map_err(|e| failed("network", format!("JLCPCB reply for {code}: {e}")))?;
    let part = j.pointer("/data/componentPageInfo/list").and_then(|l| l.as_array()).and_then(|l| l.iter().find(|c| c.get("componentCode").and_then(|x| x.as_str()) == Some(code))).cloned().unwrap_or(Value::Null);
    std::fs::write(dir.join(format!("{code}.easyeda.json")), serde_json::to_string(&v)?)?;
    // only what the checks read and a person would look at; the rest of the record is prices and images
    let keep = ["componentCode", "componentModelEn", "componentBrandEn", "componentSpecificationEn", "componentLibraryType", "componentProductType", "stockCount", "preferredComponentFlag", "describe", "componentTypeEn", "attributes"];
    let slim: serde_json::Map<String, Value> = part.as_object().map(|o| o.iter().filter(|(k, _)| keep.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    let rec = serde_json::json!({ "fetched": today, "part": slim });
    std::fs::write(dir.join(format!("{code}.jlc.json")), serde_json::to_string_pretty(&rec)? + "\n")?;
    Ok(())
}

pub fn easyeda(dir: &Path, code: &str) -> Result<Value> {
    let p = dir.join(format!("{code}.easyeda.json"));
    let t = std::fs::read_to_string(&p).map_err(|_| refused("parts-cache", format!("no EasyEDA data for {code} in {}; run `pcb parts --live`", dir.display())))?;
    serde_json::from_str(&t).map_err(|e| refused("parts-cache", format!("{}: {e}", p.display())))
}

fn jlc(dir: &Path, code: &str) -> Option<Value> {
    std::fs::read_to_string(dir.join(format!("{code}.jlc.json"))).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// The candidates `--live` kept for a part, less the ones without stock for today's `need` (the list may have been
/// made for a smaller order; review 26, 9), five at most.
fn cached_alternatives(dir: &Path, code: &str, need: u64) -> Option<Alternatives> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{code}.alt.json"))).ok()?).ok()?;
    let mut candidates: Vec<Alternative> = serde_json::from_value(v.get("candidates")?.clone()).ok()?;
    candidates.retain(|c| c.stock >= need);
    candidates.truncate(5);
    Some(Alternatives { for_lcsc: code.to_string(), fetched: v.get("fetched").and_then(|x| x.as_str()).map(String::from), candidates })
}

/// A JLCPCB record's attributes, name to value, without the ones that say nothing ("-" or empty).
fn attributes(part: &Value) -> BTreeMap<String, String> {
    part.get("attributes").and_then(|a| a.as_array()).into_iter().flatten().filter_map(|a| Some((a.get("attribute_name_en")?.as_str()?.to_string(), a.get("attribute_value_name")?.as_str()?.trim().to_string()))).filter(|(_, v)| !v.is_empty() && v != "-").collect()
}

/// The attributes that say what a passive part is; `value_words` searches by them.
const VALUE_ATTRIBUTES: [&str; 6] = ["Resistance", "Tolerance", "Capacitance", "Voltage Rating", "Temperature Coefficient", "Inductance"];

/// The words to search JLCPCB for parts of the same value: a resistor's resistance and tolerance, a capacitor's
/// capacitance, voltage and dielectric, an inductor's inductance. None for a part with no such value (an IC, a
/// connector): its manufacturer's number is the only search.
pub fn value_words(part: &Value) -> Option<String> {
    let a = attributes(part);
    let get = |k: &str| a.get(k).cloned();
    let words: Vec<String> = if let Some(r) = get("Resistance") {
        [Some(r), get("Tolerance")].into_iter().flatten().collect()
    } else if let Some(c) = get("Capacitance") {
        [Some(c), get("Voltage Rating"), get("Temperature Coefficient")].into_iter().flatten().collect()
    } else {
        vec![get("Inductance")?]
    };
    Some(words.join(" "))
}

/// The parts in JLCPCB's replies that could replace `part` (its JLCPCB record): the same kind (`componentTypeEn`)
/// in the same package, with at least `need` in stock, taken by Economic assembly. The ones whose attributes all
/// equal the part's come first, then Basic, Preferred and Extended, the largest stock first.
pub fn alternatives(part: &Value, replies: &[Value], need: u64, limit: usize) -> Vec<Alternative> {
    let s = |c: &Value, k: &str| c.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let (code, kind, package) = (s(part, "componentCode"), s(part, "componentTypeEn"), s(part, "componentSpecificationEn"));
    let own = attributes(part);
    let mut seen = std::collections::BTreeSet::new();
    let mut v: Vec<Alternative> = replies
        .iter()
        .flat_map(|r| r.pointer("/data/componentPageInfo/list").and_then(|l| l.as_array()).cloned().unwrap_or_default())
        .filter(|c| {
            let lcsc = s(c, "componentCode");
            !lcsc.is_empty() && lcsc != code && !kind.is_empty() && s(c, "componentTypeEn") == kind && s(c, "componentSpecificationEn") == package
                && c.get("stockCount").and_then(|x| x.as_u64()).unwrap_or(0) >= need.max(1)
                && c.get("componentProductType").and_then(|x| x.as_i64()) == Some(0)
                && seen.insert(lcsc)
        })
        .filter_map(|c| {
            let h = hit(&c)?;
            let theirs = attributes(&c);
            // an attribute both carry and differ in; and one of the part's value attributes the candidate does not
            // give at all, which says nothing of being the same (review 26, 10)
            let differs = own.iter().filter_map(|(k, mine)| match theirs.get(k) {
                Some(t) if t != mine => Some(format!("{k} {t} ({mine})")),
                None if VALUE_ATTRIBUTES.contains(&k.as_str()) => Some(format!("{k} not given ({mine})")),
                _ => None,
            }).collect();
            Some(Alternative { lcsc: h.lcsc, mpn: h.mpn, brand: h.brand, library: h.library, stock: h.stock, differs })
        })
        .collect();
    let order = |a: &Alternative| match a.library.as_str() {
        "Basic" => 0,
        "Preferred" => 1,
        _ => 2,
    };
    v.sort_by(|a, b| a.differs.len().min(1).cmp(&b.differs.len().min(1)).then(order(a).cmp(&order(b))).then(a.differs.len().cmp(&b.differs.len())).then(b.stock.cmp(&a.stock)).then(a.lcsc.cmp(&b.lcsc)));
    v.truncate(limit);
    v
}

/// Ask JLCPCB for parts that could replace `code`, short of `need`, and keep them in `<code>.alt.json`.
fn fetch_alternatives(dir: &Path, code: &str, need: u64, today: &str) -> Result<()> {
    let Some(part) = jlc(dir, code).and_then(|j| j.get("part").cloned()).filter(|p| p.as_object().is_some_and(|o| !o.is_empty())) else { return Ok(()) };
    let s = |k: &str| part.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let mut words = vec![s("componentModelEn")];
    words.extend(value_words(&part));
    let mut replies = vec![];
    for w in words.iter().filter(|w| !w.trim().is_empty()) {
        let body = serde_json::json!({ "keyword": w, "componentSpecification": s("componentSpecificationEn"), "currentPage": 1, "pageSize": 50, "searchSource": "search" }).to_string();
        let r = curl(&["-H", "Content-Type: application/json", "-d", &body, JLC_URL])?;
        replies.push(serde_json::from_slice::<Value>(&r).map_err(|e| failed("network", format!("JLCPCB reply for {w:?}: {e}")))?);
    }
    let rec = serde_json::json!({ "fetched": today, "need": need, "searched": words, "candidates": alternatives(&part, &replies, need, 5) });
    std::fs::write(dir.join(format!("{code}.alt.json")), serde_json::to_string_pretty(&rec)? + "\n")?;
    Ok(())
}

/// Days from one YYYY-MM-DD to another.
fn days_between(a: &str, b: &str) -> Option<i64> {
    let d = |s: &str| -> Option<i64> {
        let (y, m, dd): (i64, i64, i64) = (s.get(0..4)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(8..10)?.parse().ok()?);
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + dd - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(era * 146097 + doe - 719468)
    };
    Some(d(b)? - d(a)?)
}

/// The assembled parts and their references: from the board when there is one, else from the netlist.
pub fn assembled(l: &Loaded, b: Option<&Board>, work: &Path) -> Result<BTreeMap<String, Vec<String>>> {
    let p = &l.project;
    let asm = p.assembly.as_ref();
    let hand: Vec<String> = asm.map(|x| x.hand_fit.clone()).unwrap_or_default();
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(b) = b {
        for fp in &b.footprints {
            let node = crate::sexpr::parse(&b.src[fp.span.0..fp.span.1])?;
            let prop = |k: &str| node.find_all("property").find(|q| q.arg(1) == Some(k)).and_then(|q| q.arg(2)).unwrap_or("").to_string();
            let attrs: Vec<String> = node.find("attr").map(|a| a.items()[1..].iter().filter_map(|x| x.atom().map(String::from)).collect()).unwrap_or_default();
            let lcsc = prop("LCSC");
            if lcsc.is_empty() || hand.contains(&fp.reference) || attrs.iter().any(|a| a == "exclude_from_bom" || a == "exclude_from_pos_files" || a == "dnp") {
                continue;
            }
            m.entry(lcsc).or_default().push(fp.reference.clone());
        }
    } else if let Some(nl) = &p.project.netlist {
        let path = l.path.parent().unwrap_or(Path::new(".")).join(nl);
        let n = crate::netlist::load(&path, work)?;
        for c in &n.comps {
            if let Some(code) = c.lcsc()
                && !hand.contains(&c.reference) && !c.flags().contains(&"exclude_from_bom") {
                m.entry(code).or_default().push(c.reference.clone());
            }
        }
    }
    Ok(m)
}

/// A footprint's pads in its own frame: mm, y up, as (number, x, y).
fn board_pads(b: &Board, reference: &str) -> Vec<(String, f64, f64)> {
    let Some(f) = b.footprint_by_ref(reference) else { return vec![] };
    f.pads
        .iter()
        .filter(|q| q.kind != "np_thru_hole" && q.layers.iter().any(|x| x.ends_with(".Cu")))
        .map(|q| {
            // a custom pad by the middle of its copper, as JLCPCB's polygon pads are (crate::easyeda::footprint)
            let (px, py) = match q.prims {
                Some((x0, y0, x1, y1)) => {
                    let (ox, oy) = crate::board::rotate((x0 + x1) / 2.0, (y0 + y1) / 2.0, q.rot);
                    (q.x + ox, q.y + oy)
                }
                None => (q.x, q.y),
            };
            // undo the footprint's turn: board (y down) to the footprint's own frame, then y up
            let (dx, dy) = (px - f.x, py - f.y);
            let a = f.rot.to_radians();
            // rotate() turns local to board as (x cos + y sin, -x sin + y cos); its inverse
            let lx = dx * a.cos() - dy * a.sin();
            let ly = dx * a.sin() + dy * a.cos();
            // KiCad keeps a flipped footprint mirrored top to bottom in its own frame (its y negated; pcbnew 10.0.8,
            // either flip direction), so a bottom part's pads are mirrored back to the footprint as its library has it
            (q.number.clone(), lx, if f.layer == "B.Cu" { ly } else { -ly })
        })
        .collect()
}

/// Match JLCPCB's pads (y up) onto the board footprint's (y up): the turn (anticlockwise, degrees) and where
/// JLCPCB's origin lands, with the largest pad-centre miss.
/// Also whether, matched by shape, more than one turn fits (a pattern that repeats under a turn: the turn is unknown).
pub fn solve(board: &[(String, f64, f64)], jlc: &[(String, f64, f64)]) -> Option<(f64, [f64; 2], f64, bool, bool)> {
    if board.is_empty() || jlc.is_empty() {
        return None;
    }
    let names = |v: &[(String, f64, f64)]| {
        let mut s: Vec<String> = v.iter().map(|p| p.0.clone()).collect();
        s.sort();
        s
    };
    let by_number = board.len() == jlc.len() && names(board) == names(jlc) && {
        let mut u = names(board);
        u.dedup();
        u.len() == board.len()
    };
    let mut residuals: Vec<f64> = vec![];
    let mut best: Option<(f64, f64, [f64; 2])> = None;
    for rot in [0.0f64, 90.0, 180.0, 270.0] {
        let a = rot.to_radians();
        let rp: Vec<(String, f64, f64)> = jlc.iter().map(|(n, x, y)| (n.clone(), x * a.cos() - y * a.sin(), x * a.sin() + y * a.cos())).collect();
        let (res, t) = if by_number {
            let pairs: Vec<((f64, f64), (f64, f64))> = rp.iter().map(|(n, x, y)| {
                let q = board.iter().find(|b| &b.0 == n).unwrap();
                ((*x, *y), (q.1, q.2))
            }).collect();
            let k = pairs.len() as f64;
            let tx = pairs.iter().map(|(p, q)| q.0 - p.0).sum::<f64>() / k;
            let ty = pairs.iter().map(|(p, q)| q.1 - p.1).sum::<f64>() / k;
            (pairs.iter().map(|(p, q)| (p.0 + tx - q.0).hypot(p.1 + ty - q.1)).fold(0.0, f64::max), [tx, ty])
        } else {
            let mean = |v: &[(String, f64, f64)]| (v.iter().map(|p| p.1).sum::<f64>() / v.len() as f64, v.iter().map(|p| p.2).sum::<f64>() / v.len() as f64);
            let (bx, by) = mean(board);
            let (jx, jy) = mean(&rp);
            let (tx, ty) = (bx - jx, by - jy);
            let miss = |from: &[(String, f64, f64)], to: &[(String, f64, f64)], sx: f64, sy: f64| from.iter().map(|p| to.iter().map(|q| (p.1 + sx - q.1).hypot(p.2 + sy - q.2)).fold(f64::MAX, f64::min)).fold(0.0, f64::max);
            let mut r = miss(&rp, board, tx, ty).max(miss(board, &rp, -tx, -ty));
            if rp.len() != board.len() {
                r += 99.0;
            }
            (r, [tx, ty])
        };
        residuals.push(res);
        if best.map(|b| res < b.0 - 1e-9).unwrap_or(true) {
            best = Some((res, rot, t));
        }
    }
    // review 20, 58: an SOIC with an exposed pad, or a QFN, numbered unlike JLCPCB's fits at 180 or 90 degrees too
    let fitting = residuals.iter().filter(|r| **r <= best.map(|b| b.0).unwrap_or(0.0) + 0.05).count();
    let ambiguous = !by_number && fitting > 1;
    // to the micrometre, no negative zero
    let um = |v: f64| (v * 1e3).round() / 1e3 + 0.0;
    best.map(|(res, rot, t)| (rot, [um(t[0]), um(t[1])], res, by_number, ambiguous))
}

/// The checks (see the module documentation), from the cache.
pub fn check(l: &Loaded, b: Option<&Board>, work: &Path) -> Result<Report> {
    let p = &l.project;
    let d = dir(l);
    let boards = p.assembly.as_ref().and_then(|a| a.boards).unwrap_or(5) as u64;
    let today = crate::gates::today();
    let mut r = Report::default();
    let parts = assembled(l, b, work)?;
    let (mut extended, mut preferred) = (vec![], vec![]);
    let mut stale = vec![];
    for (code, refs) in &parts {
        let need = refs.len() as u64 * boards;
        let mut info = PartInfo { lcsc: code.clone(), refs: refs.clone(), need, ..Default::default() };
        match jlc(&d, code) {
            None => r.findings.push(Finding { item: format!("{code} missing"), message: format!("{code} ({}) has no JLCPCB data in {}; run `pcb parts --live`", refs.join(", "), d.display()) }),
            Some(j) => {
                info.fetched = j.get("fetched").and_then(|x| x.as_str()).map(String::from);
                let part = j.get("part").cloned().unwrap_or(Value::Null);
                if part.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                    r.findings.push(Finding { item: format!("{code} missing"), message: format!("JLCPCB does not list {code} ({})", refs.join(", ")) });
                } else {
                    info.stock = part.get("stockCount").and_then(|x| x.as_u64());
                    info.library = part.get("componentLibraryType").and_then(|x| x.as_str()).map(|s| if s == "base" { "Basic".into() } else { "Extended".into() });
                    info.product_type = part.get("componentProductType").and_then(|x| x.as_i64());
                    info.mpn = part.get("componentModelEn").and_then(|x| x.as_str()).map(String::from);
                    let stock = info.stock.unwrap_or(0);
                    if stock < need {
                        let alt = cached_alternatives(&d, code, need);
                        let tail = match &alt {
                            None => "; `pcb parts --live` looks for parts that could replace it".to_string(),
                            Some(a) if a.candidates.is_empty() => "; `pcb parts --live` found no part of its kind in its package with that stock".to_string(),
                            Some(a) => format!("; of its kind, in its package and in stock: {}; read each one's datasheet before changing the LCSC code", a.candidates.iter().take(3).map(|c| format!("{} ({}, {}, {})", c.lcsc, c.mpn, c.library, if c.differs.is_empty() { "JLCPCB's attributes the same".to_string() } else { format!("differs in {}", c.differs.join(", ")) })).collect::<Vec<_>>().join("; ")),
                        };
                        r.findings.push(Finding { item: format!("{code} stock"), message: format!("{code} ({}): JLCPCB has {stock}; the order needs {need}{tail}", refs.join(", ")) });
                        if let Some(a) = alt {
                            r.alternatives.push(a);
                        }
                    } else if stock < (20 * need).max(1000) {
                        r.warnings.push(warn("buy-ahead", format!("{code} ({}): stock {stock} is under 20 times the need ({need}) or under 1000; buy it ahead into the JLCPCB parts library", refs.join(", "))));
                    }
                    if info.product_type.is_none() {
                        r.warnings.push(warn("economic-unknown", format!("JLCPCB's record for {code} gives no componentProductType; check Economic eligibility by hand")));
                    }
                    if info.product_type == Some(2) {
                        r.findings.push(Finding { item: format!("{code} economic"), message: format!("{code} ({}) is Standard assembly only (componentProductType 2)", refs.join(", ")) });
                    }
                    info.preferred = part.get("preferredComponentFlag").and_then(|x| x.as_bool()).unwrap_or(false);
                    // a Preferred Extended part carries no loading fee (GUIDELINES check 3); 0.5.1 and earlier
                    // counted it as one
                    if info.library.as_deref() == Some("Extended") {
                        if info.preferred { preferred.push(code.clone()) } else { extended.push(code.clone()) }
                    }
                    // BOM value & package vs. JLCPCB attribute consistency (0.20.0): catches copy-pasted LCSC
                    // codes whose resistance/capacitance/inductance, voltage rating or chip package contradicts
                    // the schematic value or footprint.
                    let jlc_attrs = attributes(&part);
                    let jlc_pkg = part.get("componentSpecificationEn").and_then(|x| x.as_str()).unwrap_or("");
                    for reference in refs {
                        let (val_opt, fp_opt) = comp_val_and_fp(l, b, reference, work);
                        if let Some(ref val) = val_opt
                            && let Some(msg) = bom_value_mismatch(reference, code, val, &jlc_attrs)
                        {
                            r.findings.push(Finding { item: format!("{reference} value"), message: msg });
                        }
                        if let Some(ref fp) = fp_opt
                            && let (Some(fp_pkg), Some(part_pkg)) = (imperial_package(fp), imperial_package(jlc_pkg))
                            && fp_pkg != part_pkg
                        {
                            r.findings.push(Finding {
                                item: format!("{reference} package"),
                                message: format!("{reference} ({code}): footprint package is {fp_pkg}, JLCPCB part package is {part_pkg} ({jlc_pkg})"),
                            });
                        }
                    }
                }
                if let Some(f) = &info.fetched
                    && days_between(f, &today).map(|n| n > STALE_DAYS).unwrap_or(true) {
                    stale.push(format!("{code} ({f})"));
                }
            }
        }
        // the footprint against JLCPCB's
        if let Some(b) = b {
            let eda = match easyeda(&d, code) {
                Ok(v) => Some(v),
                Err(_) => {
                    r.findings.push(Finding { item: format!("{code} missing"), message: format!("{code} has no EasyEDA footprint in {}; run `pcb parts --live`", d.display()) });
                    None
                }
            };
            if let Some(eda) = eda {
                let (_, ep) = crate::easyeda::footprint(&eda, code).map_err(|e| refused("parts-cache", format!("{code}: {e:#}")))?;
                let jp: Vec<(String, f64, f64)> = ep.iter().map(|q| (q.number.clone(), q.x, -q.y)).collect();
                let rule = p.parts.get(code);
                for reference in refs {
                    if b.footprint_by_ref(reference).is_none() {
                        continue;
                    }
                    let bp = board_pads(b, reference);
                    let Some((rot, t, res, by_number, ambiguous)) = solve(&bp, &jp) else { continue };
                    if ambiguous && bp.len() > 2 {
                        r.findings.push(Finding { item: format!("{reference} turn"), message: format!("{reference} ({code}): its pads are numbered unlike JLCPCB's footprint and fit it at more than one turn, so the turn is unknown; number them as JLCPCB's footprint does") });
                    }
                    let tol = if bp.len() <= 2 { 0.15 } else { 0.05 };
                    if res > tol {
                        r.findings.push(Finding { item: format!("{reference} footprint"), message: format!("{reference} ({code}): JLCPCB's footprint misses the board's pads by {res:.3} mm at best (limit {tol} mm)") });
                    } else {
                        let want_rot = rule.map(|x| x.rotation_offset_deg).unwrap_or(0.0).rem_euclid(360.0);
                        let want_t = rule.and_then(|x| x.cpl_offset_mm).unwrap_or([0.0, 0.0]);
                        let turn_ok = ((rot - want_rot + 180.0).rem_euclid(360.0) - 180.0).abs() < 1e-6;
                        // for two-pad parts only the turn modulo 180 is known, and the pads' own spread sets the tolerance
                        // matched by shape only, a two-pad part's turn is known modulo 180; matched by number it is exact,
                        // so a diode or LED cannot pass reversed (review 18, 5)
                        let turn_ok = turn_ok || (!by_number && bp.len() <= 2 && ((rot - want_rot).rem_euclid(180.0)).abs() < 1e-6);
                        if !by_number && bp.len() <= 2 {
                            // which pad is which is unknown, so a polarised part could be placed reversed (review 19, 48)
                            r.findings.push(Finding { item: format!("{reference} polarity"), message: format!("{reference} ({code}): its two pads are numbered unlike JLCPCB's footprint, so its turn is known only to 180 degrees; number them as JLCPCB's footprint does") });
                        }
                        if !turn_ok {
                            r.findings.push(Finding { item: format!("{reference} rotation"), message: format!("{reference} ({code}): JLCPCB's footprint is turned {rot} degrees from the board's; parts.{code}.rotation_offset_deg says {want_rot}") });
                        }
                        let off_tol = if bp.len() <= 2 { 0.1 } else { 0.02 };
                        if (t[0] - want_t[0]).hypot(t[1] - want_t[1]) > off_tol {
                            r.findings.push(Finding { item: format!("{reference} cpl-offset"), message: format!("{reference} ({code}): JLCPCB's origin is at [{}, {}] mm in the footprint's frame; parts.{code}.cpl_offset_mm says [{}, {}]", t[0], t[1], want_t[0], want_t[1]) });
                        }
                    }
                    r.solved.push(Solved { reference: reference.clone(), lcsc: code.clone(), rotation_offset_deg: rot, cpl_offset_mm: t, residual_mm: (res * 1e4).round() / 1e4, by_number });
                }
            }
        }
        r.parts.push(info);
    }
    if !extended.is_empty() {
        r.warnings.push(warn("extended-parts", format!("{} Extended part(s), each a loading fee: {}{}", extended.len(), extended.join(", "), if preferred.is_empty() { String::new() } else { format!(" ({} Preferred Extended part(s) carry none: {})", preferred.len(), preferred.join(", ")) })));
    }
    if !stale.is_empty() {
        r.warnings.push(warn("parts-stale", format!("JLCPCB data older than {STALE_DAYS} days for {}; run `pcb parts --live` before ordering", stale.join(", "))));
    }
    Ok(r)
}

/// Look up a component's schematic/board Value and footprint name by reference.
fn comp_val_and_fp(l: &Loaded, b: Option<&Board>, reference: &str, work: &Path) -> (Option<String>, Option<String>) {
    if let Some(fp) = b.and_then(|board| board.footprint_by_ref(reference)) {
        return (Some(fp.value.clone()), Some(fp.lib_id.clone()));
    }
    if let Some(nl_rel) = l.project.project.netlist.as_ref() {
        let p = l.path.parent().unwrap_or(Path::new(".")).join(nl_rel);
        if let Ok(nl) = crate::netlist::load(&p, work)
            && let Some(c) = nl.comps.iter().find(|c| c.reference == reference)
        {
            return (Some(c.value.clone()), Some(c.footprint.clone()));
        }
    }
    (None, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PassiveKind {
    Resistance,
    Capacitance,
    Inductance,
}

impl PassiveKind {
    fn label(self) -> &'static str {
        match self {
            PassiveKind::Resistance => "Resistance",
            PassiveKind::Capacitance => "Capacitance",
            PassiveKind::Inductance => "Inductance",
        }
    }
}

/// Extract a standard imperial SMD chip size (`0201`..`2512`) from a footprint or package string.
pub fn imperial_package(s: &str) -> Option<&'static str> {
    const CODES: [&str; 8] = ["0201", "0402", "0603", "0805", "1206", "1210", "2010", "2512"];
    let bytes = s.as_bytes();
    for code in CODES {
        let cb = code.as_bytes();
        let mut i = 0;
        while i + cb.len() <= bytes.len() {
            if &bytes[i..i + cb.len()] == cb {
                let left_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
                let right_ok = i + cb.len() == bytes.len() || !bytes[i + cb.len()].is_ascii_digit();
                if left_ok && right_ok {
                    return Some(code);
                }
            }
            i += 1;
        }
    }
    None
}

/// Parse a value token like `10k`, `4k7`, `100nF`, `0.1uF`, `4.7uH`, `22pF` into `(kind, SI value)`.
fn parse_passive_token(ref_prefix: &str, tok: &str) -> Option<(PassiveKind, f64)> {
    let had_omega = tok.contains('Ω');
    let t = tok.trim().trim_end_matches(',').replace('Ω', "").replace(['µ', 'μ'], "u");
    if t.is_empty() {
        return None;
    }
    if let Some(v) = parse_unit_val(&t, &["f", "F"], ref_prefix == "C") {
        return Some((PassiveKind::Capacitance, v));
    }
    if let Some(v) = parse_unit_val(&t, &["h", "H"], ref_prefix == "L") {
        return Some((PassiveKind::Inductance, v));
    }
    let explicit_ohm = had_omega || t.to_ascii_lowercase().ends_with("ohm") || t.to_ascii_lowercase().ends_with("ohms") || t.ends_with('R') || t.ends_with('r');
    if (ref_prefix == "R" || explicit_ohm)
        && let Some(o) = crate::circuit::ohms(&t)
    {
        return Some((PassiveKind::Resistance, o));
    }
    None
}

fn parse_unit_val(raw: &str, unit_chars: &[&str], allow_bare_prefix: bool) -> Option<f64> {
    let mut s = raw.to_string();
    let mut had_unit = false;
    for u in unit_chars {
        if let Some(rest) = s.strip_suffix(u) {
            s = rest.to_string();
            had_unit = true;
            break;
        }
    }
    if !had_unit && !allow_bare_prefix {
        return None;
    }
    let mult = |c: char| -> Option<f64> {
        match c {
            'p' | 'P' => Some(1e-12),
            'n' | 'N' => Some(1e-9),
            'u' | 'U' => Some(1e-6),
            'm' => Some(1e-3),
            'k' | 'K' => Some(1e3),
            'M' => Some(1e6),
            _ => None,
        }
    };
    if let Some(last) = s.chars().last()
        && let Some(m) = mult(last)
    {
        let num = s[..s.len() - last.len_utf8()].parse::<f64>().ok()?;
        return (num > 0.0).then_some(num * m);
    }
    for (idx, ch) in s.char_indices() {
        if idx > 0
            && idx + ch.len_utf8() < s.len()
            && let Some(m) = mult(ch)
        {
            let a = &s[..idx];
            let b = &s[idx + ch.len_utf8()..];
            if a.chars().all(|c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit()) {
                let num = format!("{a}.{b}").parse::<f64>().ok()?;
                return (num > 0.0).then_some(num * m);
            }
        }
    }
    if had_unit {
        let num = s.parse::<f64>().ok()?;
        return (num > 0.0).then_some(num);
    }
    None
}

fn parse_volts_token(tok: &str) -> Option<f64> {
    let s = tok.trim().strip_suffix('V').or_else(|| tok.trim().strip_suffix('v'))?;
    let v = s.parse::<f64>().ok()?;
    (v > 0.0 && v <= 2000.0).then_some(v)
}

/// Compare schematic value against JLCPCB cached `attributes` for R/C/L passives.
pub fn bom_value_mismatch(reference: &str, code: &str, sch_val: &str, attrs: &BTreeMap<String, String>) -> Option<String> {
    let prefix_end = reference.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(reference.len());
    let prefix = reference[..prefix_end].to_ascii_uppercase();
    if !matches!(prefix.as_str(), "R" | "C" | "L") {
        return None;
    }
    let mut sch_main: Option<(PassiveKind, f64)> = None;
    let mut sch_volts: Option<f64> = None;
    for tok in sch_val.split(|c: char| c.is_whitespace() || c == '/' || c == ',') {
        if sch_main.is_none() {
            sch_main = parse_passive_token(&prefix, tok);
        }
        if sch_volts.is_none() {
            sch_volts = parse_volts_token(tok);
        }
    }
    let (skind, sval) = sch_main?;

    let jlc_val = |k: PassiveKind| -> Option<(PassiveKind, f64, &str)> {
        let raw = attrs.get(k.label())?;
        let pfx = match k {
            PassiveKind::Resistance => "R",
            PassiveKind::Capacitance => "C",
            PassiveKind::Inductance => "L",
        };
        let first = raw.split_whitespace().next()?;
        let (_, v) = parse_passive_token(pfx, first)?;
        Some((k, v, raw.as_str()))
    };
    let jlc_primary = jlc_val(skind)
        .or_else(|| jlc_val(PassiveKind::Resistance))
        .or_else(|| jlc_val(PassiveKind::Capacitance))
        .or_else(|| jlc_val(PassiveKind::Inductance));

    if let Some((jkind, jval, jraw)) = jlc_primary {
        if jkind != skind {
            return Some(format!(
                "{reference} ({code}): schematic value is {sch_val:?} ({}), but JLCPCB part has {} = {jraw}",
                skind.label(),
                jkind.label()
            ));
        }
        let denom = sval.abs().max(jval.abs()).max(1e-18);
        if (sval - jval).abs() / denom > 0.05 {
            return Some(format!(
                "{reference} ({code}): schematic value is {sch_val:?}, but JLCPCB part {} is {jraw}",
                skind.label()
            ));
        }
    }

    if let Some(sv) = sch_volts
        && let Some(jv_raw) = attrs.get("Voltage Rated")
        && let Some(jv) = jv_raw.split_whitespace().next().and_then(parse_volts_token)
        && jv + 1e-6 < sv
    {
        return Some(format!(
            "{reference} ({code}): schematic specifies {sv} V ({sch_val:?}), but JLCPCB Voltage Rated is {jv_raw}"
        ));
    }
    None
}

/// The LCSC codes `pcb parts --live` fetches: every assembled part, and every part of the netlist with a code,
/// with or without a board. `pcb sync` converts the footprint of every part with a code, DNP, BOM-excluded and
/// hand-fitted ones included, so a first `--live` that skipped them left a new project unable to make its board.
fn live_codes(l: &Loaded, b: Option<&Board>, work: &Path) -> Result<Vec<String>> {
    let mut codes: Vec<String> = assembled(l, b, work)?.into_keys().collect();
    if let Some(netlist) = l.project.project.netlist.as_ref() {
        let nl = l.path.parent().unwrap_or(Path::new(".")).join(netlist);
        for c in crate::netlist::load(&nl, work)?.comps {
            if let Some(code) = c.lcsc() {
                codes.push(code);
            }
        }
    }
    codes.sort();
    codes.dedup();
    Ok(codes)
}

/// `pcb parts`: fetch (with `live`), then check.
pub fn run(l: &Loaded, live: bool, work: &Path) -> Result<Report> {
    let problems = crate::project::check(&l.project);
    if !problems.is_empty() {
        return Err(refused("config", format!("{} problem(s) in {}: {}", problems.len(), l.path.display(), problems.join("; "))));
    }
    let bp = l.board_path();
    let b = if bp.exists() { Some(Board::load(&bp.to_string_lossy())?) } else { None };
    let mut fetched = 0;
    if live {
        let today = crate::gates::today();
        for c in &live_codes(l, b.as_ref(), work)? {
            fetch(&dir(l), c, &today)?;
            fetched += 1;
        }
        // a part short on stock gets its candidates; one no longer short loses the list an earlier run kept
        let boards = l.project.assembly.as_ref().and_then(|a| a.boards).unwrap_or(5) as u64;
        for (code, refs) in &assembled(l, b.as_ref(), work)? {
            let need = refs.len() as u64 * boards;
            let stock = jlc(&dir(l), code).and_then(|j| j.pointer("/part/stockCount").and_then(|x| x.as_u64()));
            if stock.is_some_and(|s| s < need) {
                fetch_alternatives(&dir(l), code, need, &today)?;
            } else {
                let _ = std::fs::remove_file(dir(l).join(format!("{code}.alt.json")));
            }
        }
    }
    let mut r = check(l, b.as_ref(), work)?;
    r.fetched = fetched;
    Ok(r)
}

/// One part `pcb search` found.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Hit {
    pub lcsc: String,
    pub mpn: String,
    pub brand: String,
    pub package: String,
    /// "Basic", "Preferred" (Extended with no loading fee) or "Extended".
    pub library: String,
    /// Economic assembly takes it (componentProductType 0).
    pub economic: bool,
    pub stock: u64,
    /// USD each at the smallest quantity JLCPCB prices.
    pub price_usd: Option<f64>,
    pub description: String,
}

#[derive(Serialize, Default)]
pub struct SearchReport {
    pub query: String,
    pub package: Option<String>,
    /// Basic first, then Preferred, then Extended; within each, the largest stock first.
    pub hits: Vec<Hit>,
    /// With `--package` and no Basic or Preferred hit in it: Basic parts for the same words in other packages
    /// (GUIDELINES check 3: try the next package size before an Extended part).
    pub basic_in_other_packages: Vec<Hit>,
    /// Parts left out because Economic assembly does not take them (`--standard` lists them).
    pub standard_only_left_out: usize,
}

fn hit(c: &Value) -> Option<Hit> {
    let s = |k: &str| c.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let lcsc = s("componentCode");
    if lcsc.is_empty() {
        return None;
    }
    let preferred = c.get("preferredComponentFlag").and_then(|x| x.as_bool()).unwrap_or(false);
    let library = if s("componentLibraryType") == "base" { "Basic" } else if preferred { "Preferred" } else { "Extended" };
    let price_usd = c.get("componentPrices").and_then(|x| x.as_array()).and_then(|v| v.iter().min_by_key(|t| t.get("startNumber").and_then(|n| n.as_i64()).unwrap_or(i64::MAX))).and_then(|t| t.get("productPrice")).and_then(|x| x.as_f64());
    Some(Hit { lcsc, mpn: s("componentModelEn"), brand: s("componentBrandEn"), package: s("componentSpecificationEn"), library: library.into(), economic: c.get("componentProductType").and_then(|x| x.as_i64()) == Some(0), stock: c.get("stockCount").and_then(|x| x.as_u64()).unwrap_or(0), price_usd, description: s("describe") })
}

/// The hits of several replies as one ranked list: no part twice, none out of stock, Standard-only parts only when
/// asked for; Basic, then Preferred, then Extended, the largest stock first. Returns the list and how many
/// Standard-only parts were left out.
pub fn rank(replies: &[Value], standard: bool, limit: usize) -> (Vec<Hit>, usize) {
    let mut seen = std::collections::BTreeSet::new();
    let mut hits: Vec<Hit> = replies
        .iter()
        .flat_map(|r| r.pointer("/data/componentPageInfo/list").and_then(|l| l.as_array()).cloned().unwrap_or_default())
        .filter_map(|c| hit(&c))
        .filter(|h| h.stock > 0 && seen.insert(h.lcsc.clone()))
        .collect();
    let left_out = if standard { 0 } else { hits.iter().filter(|h| !h.economic).count() };
    hits.retain(|h| standard || h.economic);
    let order = |h: &Hit| match h.library.as_str() {
        "Basic" => 0,
        "Preferred" => 1,
        _ => 2,
    };
    hits.sort_by(|a, b| order(a).cmp(&order(b)).then(b.stock.cmp(&a.stock)).then(a.lcsc.cmp(&b.lcsc)));
    hits.truncate(limit);
    (hits, left_out)
}

/// `pcb search`: JLCPCB's assembly parts for some words, the cheapest kind to assemble first. Three questions to
/// JLCPCB's parts API (Basic parts, Preferred parts, all parts), each for the words and the package; nothing is
/// cached. `PCB_SEARCH_REPLIES` names a folder of recorded replies (`base.json`, `preferred.json`, `all.json`,
/// `base_any.json`) read in place of the network, for the tests.
pub fn search(words: &str, package: Option<&str>, standard: bool, limit: usize) -> Result<SearchReport> {
    if words.trim().is_empty() {
        return Err(refused("usage", "pcb search needs words to search for, such as \"10k 0603\" or an MPN"));
    }
    let recorded = std::env::var("PCB_SEARCH_REPLIES").ok();
    let ask = |name: &str, extra: &[(&str, Value)]| -> Result<Value> {
        if let Some(d) = &recorded {
            let p = Path::new(d).join(format!("{name}.json"));
            let t = std::fs::read_to_string(&p).map_err(|e| failed("io", format!("{}: {e}", p.display())))?;
            return serde_json::from_str(&t).map_err(|e| failed("network", format!("{}: {e}", p.display())));
        }
        let mut body = serde_json::json!({ "keyword": words, "currentPage": 1, "pageSize": 25, "searchSource": "search" });
        for (k, v) in extra {
            body[*k] = v.clone();
        }
        let r = curl(&["-H", "Content-Type: application/json", "-d", &body.to_string(), JLC_URL])?;
        let v: Value = serde_json::from_slice(&r).map_err(|e| failed("network", format!("JLCPCB reply for {words:?}: {e}")))?;
        // a reply with no page of results is an error from JLCPCB, not an empty search (review 22, 13)
        if v.pointer("/data/componentPageInfo").is_none_or(|p| p.is_null()) {
            return Err(failed("network", format!("JLCPCB's parts API gave no result page for {words:?}: {}", v.get("message").and_then(|m| m.as_str()).unwrap_or("no message"))));
        }
        Ok(v)
    };
    let spec: Vec<(&str, Value)> = package.map(|p| vec![("componentSpecification", Value::from(p))]).unwrap_or_default();
    let with = |more: (&'static str, Value)| {
        let mut v = spec.clone();
        v.push(more);
        v
    };
    let replies = [ask("base", &with(("componentLibraryType", "base".into())))?, ask("preferred", &with(("preferredComponentFlag", true.into())))?, ask("all", &spec)?];
    let (hits, standard_only_left_out) = rank(&replies, standard, limit);
    let mut r = SearchReport { query: words.to_string(), package: package.map(String::from), hits, standard_only_left_out, ..Default::default() };
    if package.is_some() && !r.hits.iter().any(|h| h.library != "Extended") {
        r.basic_in_other_packages = rank(&[ask("base_any", &[("componentLibraryType", "base".into())])?], false, limit).0;
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_fetches_every_netlist_part_before_a_board_exists() {
        // source: pcb 0.5.1 README review. With no board, --live fetched only assembled parts, and pcb sync then
        // refused the DNP, BOM-excluded and hand-fitted parts for want of their footprints.
        let d = std::env::temp_dir().join(format!("pcb-live-codes-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("pcb.toml"), "schema = 1\n[project]\nname = \"t\"\nversion = \"0.1.0\"\nboard = \"t.kicad_pcb\"\nnetlist = \"t.net\"\nlayers = 2\nfab = \"jlcpcb-2layer-1.6mm\"\n[assembly]\nmachine_sides = [\"top\"]\nhand_fit = [\"J1\"]\n").unwrap();
        std::fs::write(
            d.join("t.net"),
            r#"(export (version "E")
  (components
    (comp (ref "U1") (value "MCU") (fields (field (name "LCSC") "C100")))
    (comp (ref "R1") (value "10k") (fields (field (name "LCSC") "C200") (field (name "DNP"))))
    (comp (ref "R2") (value "1k") (fields (field (name "LCSC") "C300") (field (name "exclude_from_bom") "yes")))
    (comp (ref "J1") (value "JACK") (fields (field (name "LCSC") "C400")))
    (comp (ref "TP1") (value "TP") (fields (field (name "Footprint") "pcb:TP"))))
  (nets))"#,
        )
        .unwrap();
        let l = crate::project::load(&d.join("pcb.toml")).unwrap();
        assert!(!l.board_path().exists());
        let codes = live_codes(&l, None, &d.join("work")).unwrap();
        assert_eq!(codes, vec!["C100", "C200", "C300", "C400"]);
        let assembled_only: Vec<String> = assembled(&l, None, &d.join("work")).unwrap().into_keys().collect();
        assert_eq!(assembled_only, vec!["C100"], "the assembled set alone is what 0.5.0 fetched");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn pads(v: &[(&str, f64, f64)]) -> Vec<(String, f64, f64)> {
        v.iter().map(|(n, x, y)| (n.to_string(), *x, *y)).collect()
    }

    #[test]
    fn solves_turn_and_offset_by_number() {
        // JLCPCB's SOT-23: pad 1 lower left, 2 lower right, 3 top; the board's is the same turned 90 degrees and
        // its origin 0.1 mm off
        let j = pads(&[("1", -0.95, -1.1), ("2", 0.95, -1.1), ("3", 0.0, 1.1)]);
        let b: Vec<(String, f64, f64)> = j.iter().map(|(n, x, y)| (n.clone(), -y + 0.1, *x)).collect();
        let (rot, t, res, by, _) = solve(&b, &j).unwrap();
        assert_eq!(rot, 90.0);
        assert!((t[0] - 0.1).abs() < 1e-9 && t[1].abs() < 1e-9 && res < 1e-9 && by);
    }

    #[test]
    fn solves_by_shape_when_numbers_differ() {
        let j = pads(&[("A1", -1.0, 0.0), ("A2", 1.0, 0.0), ("A3", 0.0, 2.0)]);
        let b = pads(&[("1", -1.0, 0.5), ("2", 1.0, 0.5), ("3", 0.0, 2.5)]);
        let (rot, t, res, by, _) = solve(&b, &j).unwrap();
        assert_eq!(rot, 0.0);
        assert!((t[1] - 0.5).abs() < 1e-9 && res < 1e-9 && !by);
    }

    #[test]
    fn alternatives_are_the_same_kind_and_package_with_stock() {
        // source: Copper comparison (14 Nov 2026): a part short on stock stopped `pcb parts` with nothing to try next
        let part = |code: &str, lib: &str, kind: &str, pkg: &str, stock: u64, tol: &str, ptype: i64| serde_json::json!({"componentCode": code, "componentModelEn": format!("M{code}"), "componentBrandEn": "B", "componentLibraryType": lib, "componentTypeEn": kind, "componentSpecificationEn": pkg, "stockCount": stock, "componentProductType": ptype, "preferredComponentFlag": false,
            "attributes": [{"attribute_name_en": "Resistance", "attribute_value_name": "10kΩ"}, {"attribute_name_en": "Tolerance", "attribute_value_name": tol}, {"attribute_name_en": "Noise", "attribute_value_name": "-"}]});
        let own = part("C1", "base", "Chip Resistor", "0603", 3, "±1%", 0);
        assert_eq!(value_words(&own).as_deref(), Some("10kΩ ±1%"));
        let reply = serde_json::json!({"data": {"componentPageInfo": {"list": [
            own.clone(),
            part("C2", "expand", "Chip Resistor", "0603", 900, "±5%", 0),
            part("C3", "expand", "Chip Resistor", "0603", 500, "±1%", 0),
            part("C4", "base", "Chip Resistor", "0402", 9000, "±1%", 0),
            part("C5", "base", "Resistor Network", "0603", 9000, "±1%", 0),
            part("C6", "base", "Chip Resistor", "0603", 40, "±1%", 0),
            part("C7", "base", "Chip Resistor", "0603", 9000, "±1%", 2),
            part("C8", "base", "Chip Resistor", "0603", 100, "±5%", 0),
        ]}}});
        let a = alternatives(&own, &[reply.clone(), reply], 50, 5);
        // the one with the same attributes first, though Extended; then Basic before Extended; no part twice
        assert_eq!(a.iter().map(|x| x.lcsc.as_str()).collect::<Vec<_>>(), ["C3", "C8", "C2"]);
        assert!(a[0].differs.is_empty());
        assert_eq!(a[1].differs, ["Tolerance ±5% (±1%)"]);
        // review 26, 10: a candidate that gives no resistance is not "the same"
        let mut blank = part("C9", "base", "Chip Resistor", "0603", 9000, "±1%", 0);
        blank["attributes"] = serde_json::json!([{"attribute_name_en": "Resistance", "attribute_value_name": "-"}]);
        let a = alternatives(&own, &[serde_json::json!({"data": {"componentPageInfo": {"list": [blank, part("C3", "expand", "Chip Resistor", "0603", 500, "±1%", 0)]}}})], 50, 5);
        assert_eq!(a.iter().map(|x| x.lcsc.as_str()).collect::<Vec<_>>(), ["C3", "C9"]);
        assert_eq!(a[1].differs, ["Resistance not given (10kΩ)", "Tolerance not given (±1%)"]);
        // an IC has no value to search by
        assert_eq!(value_words(&serde_json::json!({"attributes": [{"attribute_name_en": "Output Voltage", "attribute_value_name": "3.3V"}]})), None);
    }

    #[test]
    fn day_counts() {
        assert_eq!(days_between("2026-10-01", "2026-11-04"), Some(34));
        assert_eq!(days_between("2024-02-28", "2024-03-01"), Some(2));
    }

    #[test]
    fn search_ranks_basic_then_preferred_then_stock() {
        let part = |code: &str, lib: &str, pref: bool, kind: i64, stock: u64| serde_json::json!({"componentCode": code, "componentLibraryType": lib, "preferredComponentFlag": pref, "componentProductType": kind, "stockCount": stock, "componentSpecificationEn": "0603", "componentPrices": [{"startNumber": 100, "productPrice": 0.001}, {"startNumber": 1, "productPrice": 0.002}]});
        let reply = |v: Vec<Value>| serde_json::json!({"data": {"componentPageInfo": {"list": v}}});
        let replies = [
            reply(vec![part("C2", "base", false, 0, 10)]),
            reply(vec![part("C3", "expand", true, 0, 5)]),
            reply(vec![part("C4", "expand", false, 0, 900), part("C2", "base", false, 0, 10), part("C5", "expand", false, 2, 9999), part("C6", "expand", false, 0, 0), part("C7", "expand", false, 0, 950)]),
        ];
        let (hits, left) = rank(&replies, false, 10);
        assert_eq!(hits.iter().map(|h| (h.lcsc.as_str(), h.library.as_str())).collect::<Vec<_>>(), [("C2", "Basic"), ("C3", "Preferred"), ("C7", "Extended"), ("C4", "Extended")]);
        assert_eq!(left, 1, "the Standard-only part is counted, the one out of stock is not");
        assert_eq!(hits[0].price_usd, Some(0.002));
        let (all, left) = rank(&replies, true, 2);
        assert_eq!((all.len(), left), (2, 0));
        // an empty reply (JLCPCB sends list: null) is no hits
        assert!(rank(&[serde_json::json!({"data": {"componentPageInfo": {"list": null}}})], false, 10).0.is_empty());
    }

    #[test]
    fn bom_value_and_package_checks_catch_mismatches() {
        let mut r_attrs = BTreeMap::new();
        r_attrs.insert("Resistance".into(), "10kΩ".into());
        assert!(bom_value_mismatch("R1", "C25804", "10k", &r_attrs).is_none());
        assert!(bom_value_mismatch("R1", "C25804", "1k", &r_attrs).is_some());

        let mut c_attrs = BTreeMap::new();
        c_attrs.insert("Capacitance".into(), "100nF".into());
        c_attrs.insert("Voltage Rated".into(), "16V".into());
        assert!(bom_value_mismatch("C1", "C25744", "100nF", &c_attrs).is_none());
        assert!(bom_value_mismatch("C1", "C25744", "0.1uF 16V", &c_attrs).is_none());
        assert!(bom_value_mismatch("C1", "C25744", "100nF 50V", &c_attrs).is_some());
        assert!(bom_value_mismatch("R2", "C25744", "10k", &c_attrs).is_some());

        assert_eq!(imperial_package("Resistor_SMD:R_0603_1608Metric"), Some("0603"));
        assert_eq!(imperial_package("0402"), Some("0402"));
        assert_eq!(imperial_package("QFN-56-1EP_7x7mm"), None);
    }
}
