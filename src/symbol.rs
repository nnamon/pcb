//! `pcb symbol`: JLCPCB's symbols as a KiCad symbol library (0.10.0).
//!
//! `pcb sync` refuses a schematic whose pin names are not the names in JLCPCB's pin map (or the `[parts.<LCSC>] pins`
//! that correct it). A symbol drawn by hand reaches that refusal late, after the schematic is drawn. This writes the
//! symbol from the same data `pcb sync` checks against, so the pins are right from the start: each pin's number is
//! the footprint pad's, its name is the pin map's, and the symbol carries the LCSC code and the footprint
//! `pcb sync` will fit.
//!
//! From EasyEDA's symbol: the pins where it draws them (its 10 mil unit, so pins land on KiCad's 1.27 mm grid),
//! rectangles, lines, polygons, circles and arcs. Not converted: text, and curves other than arcs. A symbol whose
//! body gives nothing to draw gets a box round its pins. Every pin is `passive`: EasyEDA's electrical types are not
//! kept (the RP2040's ground is "I/O" there), and a wrong type makes KiCad's ERC report or pass the wrong thing.
//! A part of several units keeps them as units.

use crate::contract::{refused, warn, Warning};
use crate::easyeda::U;
use crate::project::Loaded;
use crate::sexpr::{fmt_num as n, quote as q};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// The source statement EasyEDA's library asks every copy to carry.
const SOURCE: &str = "Symbol from the JLCEDA/EasyEDA Official Library (https://lceda.cn/, https://easyeda.com)";

#[derive(Serialize, Clone)]
pub struct Made {
    pub lcsc: String,
    /// The symbol's name in the library.
    pub name: String,
    pub pins: usize,
    pub units: usize,
    /// Pins named by `[parts.<LCSC>] pins` in place of JLCPCB's name.
    pub renamed: Vec<String>,
    /// The footprint the symbol names, which `pcb sync` fits.
    pub footprint: String,
}

#[derive(Serialize, Default)]
pub struct Report {
    pub written: String,
    pub symbols: Vec<Made>,
    pub fetched: usize,
    #[serde(skip)]
    pub warnings: Vec<Warning>,
}

struct Pin {
    number: String,
    name: String,
    x: f64,
    y: f64,
    /// KiCad's pin angle: the way the pin runs from its end towards the body.
    angle: i32,
    length: f64,
    name_shown: bool,
    number_shown: bool,
}

struct Unit {
    pins: Vec<Pin>,
    /// Graphics as KiCad text, one item each.
    gfx: Vec<String>,
    /// Shapes left out, by EasyEDA's kind.
    skipped: BTreeSet<String>,
    /// Pins with no drawn line, whose direction is taken from their rotation.
    unlined: Vec<String>,
    /// The highest and lowest y anything is drawn at, for the fields above and below.
    top: f64,
    bottom: f64,
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok()
}

/// A stroke for a body line: EasyEDA's width is in its own units, KiCad's default is clearer than a hairline.
const STROKE: &str = "(stroke (width 0.254) (type default))";

fn fill(f: &str) -> &'static str {
    if f.is_empty() || f == "none" { "(fill (type none))" } else { "(fill (type background))" }
}

fn points(d: &str) -> Option<Vec<(f64, f64)>> {
    let v: Vec<f64> = d.split([' ', ',']).filter(|s| !s.is_empty()).map(num).collect::<Option<_>>()?;
    (v.len() >= 4 && v.len().is_multiple_of(2)).then(|| v.chunks(2).map(|c| (c[0], c[1])).collect())
}

/// The points of a path made of `M` and `L` only, and whether it closes (`Z`). None for any curve.
fn straight_path(d: &str) -> Option<(Vec<(f64, f64)>, bool)> {
    let closed = d.trim_end().ends_with(['Z', 'z']);
    let body = d.trim().trim_end_matches(['Z', 'z']);
    if body.chars().any(|c| c.is_ascii_alphabetic() && !matches!(c, 'M' | 'L')) {
        return None;
    }
    let pts = points(&body.replace(['M', 'L'], " "))?;
    Some((pts, closed))
}

/// A pin's drawn line: where it starts, whether it runs along x, and how far (signed). `M 380 300 h 10`,
/// `M295,285h10` and `M 400 330 v-10` all read.
fn pin_line(path: &str) -> Option<(f64, f64, bool, f64)> {
    let p = path.trim().strip_prefix(['M', 'm'])?;
    let i = p.find(['h', 'v', 'H', 'V'])?;
    let start: Vec<f64> = p[..i].split([' ', ',']).filter(|w| !w.is_empty()).map(num).collect::<Option<_>>()?;
    let d = num(p[i + 1..].split([' ', ',']).find(|w| !w.is_empty())?)?;
    // an absolute H or V is not a length
    (start.len() == 2 && matches!(&p[i..i + 1], "h" | "v")).then(|| (start[0], start[1], &p[i..i + 1] == "h", d))
}

/// One symbol drawing (`dataStr`) as a unit, in KiCad's frame: mm, y up, about the drawing's origin.
fn unit(ds: &Value) -> Unit {
    let head = ds.get("head");
    let g = |k: &str| head.and_then(|h| h.get(k)).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(num))).unwrap_or(0.0);
    let (ox, oy) = (g("x"), g("y"));
    let at = |x: f64, y: f64| (((x - ox) * U * 1e4).round() / 1e4 + 0.0, (-(y - oy) * U * 1e4).round() / 1e4 + 0.0);
    let poly = |pts: &[(f64, f64)], f: &str| format!("(polyline (pts {}) {STROKE} {})", pts.iter().map(|&(x, y)| { let (a, b) = at(x, y); format!("(xy {} {})", n(a), n(b)) }).collect::<Vec<_>>().join(" "), fill(f));
    let mut u = Unit { pins: vec![], gfx: vec![], skipped: BTreeSet::new(), unlined: vec![], top: f64::MIN, bottom: f64::MAX };
    // every y in a graphic's text, to know how far the drawing reaches
    let reach = |u: &mut Unit, ys: &[f64]| {
        for &y in ys {
            let y = -(y - oy) * U;
            (u.top, u.bottom) = (u.top.max(y), u.bottom.min(y));
        }
    };
    for s in ds.get("shape").and_then(|s| s.as_array()).into_iter().flatten().filter_map(|v| v.as_str()) {
        let f: Vec<&str> = s.split('~').collect();
        let get = |i: usize| f.get(i).copied().unwrap_or("");
        match f[0] {
            "P" => {
                let parts: Vec<&str> = s.split("^^").collect();
                let h: Vec<&str> = parts[0].split('~').collect();
                let (Some(x), Some(y)) = (h.get(4).and_then(|v| num(v)), h.get(5).and_then(|v| num(v))) else { continue };
                let seg = |i: usize, k: usize| parts.get(i).and_then(|p| p.split('~').nth(k)).unwrap_or("");
                // the number the symbol shows is the footprint pad's; the head's is the spice pin number (review 18, 1)
                let number = if seg(4, 4).trim().is_empty() { h.get(3).copied().unwrap_or("") } else { seg(4, 4) };
                if number.trim().is_empty() {
                    continue;
                }
                // the pin's line, `M x y h d` or `M x y v d` (the letter may be glued to its number). It is drawn
                // from the pin's end or from the body's (review 26, 2: four of the paddle-keyer's capacitors draw
                // it from the body, and their pins pointed away from it): the body's end is the one that is not
                // the pin's point
                let line = pin_line(seg(2, 0)).map(|(sx, sy, horizontal, d)| {
                    let (ex, ey) = if horizontal { (sx + d, sy) } else { (sx, sy + d) };
                    let (bx, by) = if (sx - x).hypot(sy - y) <= (ex - x).hypot(ey - y) { (ex, ey) } else { (sx, sy) };
                    (bx - x, by - y)
                }).filter(|(dx, dy)| dx.hypot(*dy) > 1e-9);
                // with no line to read, the rotation says which side of the body the pin is on (review 26, 3)
                let (dx, dy) = line.unwrap_or_else(|| {
                    u.unlined.push(number.to_string());
                    match h.get(6).and_then(|v| num(v)).unwrap_or(0.0).rem_euclid(360.0).round() as i32 {
                        180 => (10.0, 0.0),
                        90 => (0.0, 10.0),
                        270 => (0.0, -10.0),
                        _ => (-10.0, 0.0),
                    }
                });
                let d = dx.abs().max(dy.abs());
                // KiCad's angle is the way the pin runs from its end; EasyEDA's y runs down, KiCad's symbol y up
                let angle = if dx.abs() >= dy.abs() { if dx > 0.0 { 0 } else { 180 } } else if dy > 0.0 { 270 } else { 90 };
                let (px, py) = at(x, y);
                reach(&mut u, &[y]);
                u.pins.push(Pin { number: number.to_string(), name: seg(3, 4).to_string(), x: px, y: py, angle, length: (d * U * 1e4).round() / 1e4, name_shown: seg(3, 0) != "0", number_shown: seg(4, 0) != "0" });
            }
            "R" => {
                if let (Some(x), Some(y), Some(w), Some(h)) = (num(get(1)), num(get(2)), num(get(5)), num(get(6))) {
                    let (a, b) = at(x, y);
                    let (c, d) = at(x + w, y + h);
                    reach(&mut u, &[y, y + h]);
                    u.gfx.push(format!("(rectangle (start {} {}) (end {} {}) {STROKE} (fill (type background)))", n(a), n(b), n(c), n(d)));
                }
            }
            "PL" | "PG" => match points(get(1)) {
                Some(mut pts) => {
                    if f[0] == "PG" {
                        pts.push(pts[0]);
                    }
                    reach(&mut u, &pts.iter().map(|p| p.1).collect::<Vec<_>>());
                    u.gfx.push(poly(&pts, if f[0] == "PG" { get(5) } else { "none" }));
                }
                None => {
                    u.skipped.insert(f[0].to_string());
                }
            },
            "PT" => match straight_path(get(1)) {
                Some((mut pts, closed)) => {
                    if closed {
                        pts.push(pts[0]);
                    }
                    reach(&mut u, &pts.iter().map(|p| p.1).collect::<Vec<_>>());
                    u.gfx.push(poly(&pts, if closed { get(5) } else { "none" }));
                }
                None => {
                    u.skipped.insert("PT".to_string());
                }
            },
            "E" => {
                if let (Some(cx), Some(cy), Some(rx), Some(ry)) = (num(get(1)), num(get(2)), num(get(3)), num(get(4))) {
                    let (a, b) = at(cx, cy);
                    reach(&mut u, &[cy - ry, cy + ry]);
                    if (rx - ry).abs() < 1e-6 {
                        u.gfx.push(format!("(circle (center {} {}) (radius {}) {STROKE} {})", n(a), n(b), n(rx * U), fill(get(8))));
                    } else {
                        let pts: Vec<(f64, f64)> = (0..=36).map(|i| { let t = i as f64 * std::f64::consts::TAU / 36.0; (cx + rx * t.cos(), cy + ry * t.sin()) }).collect();
                        u.gfx.push(poly(&pts, get(8)));
                    }
                }
            }
            "A" => match crate::easyeda::arc_path(get(1)) {
                Ok(pts) => {
                    reach(&mut u, &pts.iter().map(|p| p.1).collect::<Vec<_>>());
                    u.gfx.push(poly(&pts, "none"));
                }
                Err(_) => {
                    u.skipped.insert("A".to_string());
                }
            },
            // text is the part's name or a note, which the symbol's own fields carry
            "T" => {}
            other => {
                u.skipped.insert(other.to_string());
            }
        }
    }
    u
}

/// A name KiCad takes for a symbol: no quote, slash, colon or space.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "_.+-".contains(c) { c } else { '_' }).collect::<String>().trim_matches('_').to_string()
}

/// One part's symbol as KiCad text, with what it holds. `names` are the project's own pin names, over JLCPCB's.
pub fn symbol(raw: &Value, code: &str, names: &BTreeMap<String, String>) -> Result<(String, Made, Vec<String>)> {
    let mut units: Vec<Unit> = vec![];
    if let Some(ds) = raw.pointer("/result/dataStr") {
        units.push(unit(ds));
    }
    for sub in raw.pointer("/result/subparts").and_then(|v| v.as_array()).into_iter().flatten() {
        if let Some(ds) = sub.get("dataStr") {
            units.push(unit(ds));
        }
    }
    // a pin number once: the first drawing that has it (a part of several units lists them under subparts, and its
    // own drawing may repeat them)
    let mut seen = BTreeSet::new();
    for u in units.iter_mut() {
        u.pins.retain(|p| seen.insert(p.number.clone()));
    }
    units.retain(|u| !u.pins.is_empty());
    if units.is_empty() {
        anyhow::bail!("EasyEDA gives {code} no symbol with pins");
    }
    let para = |k: &str| raw.pointer("/result/dataStr/head/c_para").and_then(|c| c.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mpn = [para("Manufacturer Part"), para("name"), raw.pointer("/result/title").and_then(|v| v.as_str()).unwrap_or("").to_string()].into_iter().find(|s| !s.trim().is_empty()).unwrap_or_default();
    let prefix = para("pre").trim_end_matches('?').to_string();
    let prefix = if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_alphabetic()) { "U".to_string() } else { prefix };
    let name = [clean(&mpn), code.to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("_");
    let pkg = crate::easyeda::package_name(raw);
    let footprint = format!("jlc:{}", if pkg.is_empty() { code.to_string() } else { pkg });
    let all_pins: Vec<&Pin> = units.iter().flat_map(|u| u.pins.iter()).collect();
    let mut notes = vec![];
    // every pin on KiCad's 1.27 mm grid, or wires will not meet it
    let off: Vec<&str> = all_pins.iter().filter(|p| [p.x, p.y].iter().any(|v| ((v / 1.27).round() * 1.27 - v).abs() > 1e-3)).map(|p| p.number.as_str()).collect();
    if !off.is_empty() {
        notes.push(format!("{code}: pins {} are off the 1.27 mm grid as EasyEDA draws them; move them in KiCad's symbol editor", off.join(", ")));
    }
    let unlined: Vec<&str> = units.iter().flat_map(|u| u.unlined.iter()).filter(|n| all_pins.iter().any(|p| &p.number == *n)).map(|n| n.as_str()).collect();
    if !unlined.is_empty() {
        notes.push(format!("{code}: pins {} have no line drawn in EasyEDA's symbol; their direction is taken from their rotation and their length is 2.54 mm", unlined.join(", ")));
    }
    let skipped: BTreeSet<&String> = units.iter().flat_map(|u| u.skipped.iter()).collect();
    if !skipped.is_empty() {
        notes.push(format!("{code}: EasyEDA shapes not drawn: {}", skipped.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    let mut renamed = vec![];
    let map = crate::easyeda::pins(raw);
    let font = "(effects (font (size 1.27 1.27)))";
    let hidden = "(effects (font (size 1.27 1.27)) (hide yes))";
    let (top, bottom) = units.iter().fold((f64::MIN, f64::MAX), |a, u| (a.0.max(u.top), a.1.min(u.bottom)));
    // on the 1.27 mm grid, clear of the drawing
    let (top, bottom) = ((top / 1.27).ceil() * 1.27, (bottom / 1.27).floor() * 1.27);
    let mut o = String::new();
    let hide = |shown: bool| if shown { "" } else { " (hide yes)" };
    let names_shown = all_pins.iter().any(|p| p.name_shown && !p.name.trim().is_empty());
    let numbers_shown = all_pins.iter().any(|p| p.number_shown);
    writeln!(o, "  (symbol {}", q(&name))?;
    writeln!(o, "    (pin_numbers{}) (pin_names (offset 1.016){}) (exclude_from_sim no) (in_bom yes) (on_board yes)", hide(numbers_shown), hide(names_shown))?;
    writeln!(o, "    (property \"Reference\" {} (at 0 {} 0) {font})", q(&prefix), n(top + 3.81))?;
    writeln!(o, "    (property \"Value\" {} (at 0 {} 0) {font})", q(&mpn), n(top + 1.905))?;
    writeln!(o, "    (property \"Footprint\" {} (at 0 {} 0) {hidden})", q(&footprint), n(bottom - 2.54))?;
    writeln!(o, "    (property \"Datasheet\" \"\" (at 0 0 0) {hidden})")?;
    writeln!(o, "    (property \"Description\" {} (at 0 0 0) {hidden})", q(format!("{} {}. {SOURCE}", para("Manufacturer"), mpn).trim()))?;
    writeln!(o, "    (property \"LCSC\" {} (at 0 {} 0) {hidden})", q(code), n(bottom - 5.08))?;
    let mut count = 0;
    for (i, u) in units.iter().enumerate() {
        writeln!(o, "    (symbol {}", q(&format!("{name}_{}_1", i + 1)))?;
        if u.gfx.is_empty() {
            // nothing drawn: a box through the pins' inner ends
            let inner: Vec<(f64, f64)> = u.pins.iter().map(|p| match p.angle { 0 => (p.x + p.length, p.y), 180 => (p.x - p.length, p.y), 90 => (p.x, p.y + p.length), _ => (p.x, p.y - p.length) }).collect();
            let (x0, x1) = inner.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
            let (y0, y1) = inner.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
            let pad = |a: f64, b: f64| if (b - a).abs() < 1e-6 { (a - 1.27, b + 1.27) } else { (a, b) };
            let ((x0, x1), (y0, y1)) = (pad(x0, x1), pad(y0, y1));
            writeln!(o, "      (rectangle (start {} {}) (end {} {}) {STROKE} (fill (type background)))", n(x0), n(y1), n(x1), n(y0))?;
        }
        for g in &u.gfx {
            writeln!(o, "      {g}")?;
        }
        for p in &u.pins {
            // JLCPCB's name as the pin map has it (a number on two pins: the map keeps the last; review 26, 15)
            let theirs = map.get(&p.number).unwrap_or(&p.name);
            let nm = match names.get(&p.number) {
                Some(mine) if mine != theirs => {
                    renamed.push(p.number.clone());
                    mine.clone()
                }
                _ => theirs.clone(),
            };
            let nm = if nm.trim().is_empty() { "~".to_string() } else { nm };
            writeln!(o, "      (pin passive line (at {} {} {}) (length {}) (name {} {font}) (number {} {font}))", n(p.x), n(p.y), p.angle, n(p.length), q(&nm), q(&p.number))?;
            count += 1;
        }
        writeln!(o, "    )")?;
    }
    writeln!(o, "    (embedded_fonts no)")?;
    writeln!(o, "  )")?;
    Ok((o, Made { lcsc: code.to_string(), name, pins: count, units: units.len(), renamed, footprint }, notes))
}

/// A library's text with `symbols` (name, text) put in: a symbol of the same name is replaced where it stands, a
/// new one goes at the end, and everything else in the file stays as it is (review 26, 1: symbols without an LCSC
/// field, and a library KiCad had saved, were dropped). None when the text is not a symbol library.
fn merged(text: &str, symbols: &[(String, String)]) -> Option<String> {
    let root = crate::sexpr::parse(text).ok()?;
    if !root.is("kicad_symbol_lib") {
        return None;
    }
    let mut e = crate::sexpr::Edits::default();
    let mut add = String::new();
    for (name, body) in symbols {
        let old: Vec<&crate::sexpr::Node> = root.find_all("symbol").filter(|s| s.arg(1) == Some(name.as_str())).collect();
        match old.first() {
            Some(s) => e.replace(s.span, body.trim()),
            None => add += body,
        }
    }
    let out = e.apply(text).ok()?;
    let end = out.rfind(')')?;
    Some(format!("{}{}{}{}", out[..end].trim_end(), "\n", add, &out[end..]))
}

/// Where the library goes when `--out` does not say: `jlc.kicad_sym` beside the schematic, or beside the board.
pub fn default_out(l: &Loaded) -> PathBuf {
    let dir = l.path.parent().unwrap_or(Path::new("."));
    let beside = l.project.project.netlist.as_ref().map(|x| dir.join(x)).unwrap_or_else(|| l.board_path());
    beside.parent().unwrap_or(dir).join("jlc.kicad_sym")
}

/// `pcb symbol`: the symbols of `codes` (every part in the cache when none is named) into one library. A symbol
/// already in the file under the name this run gives one is written again, hand edits and all; every other symbol
/// and the file's own header stay.
pub fn run(l: &Loaded, codes: &[String], live: bool, out: Option<&str>) -> Result<Report> {
    let dir = crate::parts::dir(l);
    let mut rep = Report::default();
    let mut codes: Vec<String> = codes.iter().map(|c| c.trim().to_ascii_uppercase()).filter(|c| !c.is_empty()).collect();
    for c in &codes {
        if !(c.starts_with('C') && c.len() > 1 && c[1..].chars().all(|x| x.is_ascii_digit())) {
            return Err(refused("usage", format!("{c} is not an LCSC code (C and digits, such as C2040)")));
        }
    }
    if live {
        if codes.is_empty() {
            return Err(refused("usage", "pcb symbol --live needs the LCSC codes to fetch".to_string()));
        }
        let today = crate::gates::today();
        for c in &codes {
            crate::parts::fetch(&dir, c, &today)?;
            rep.fetched += 1;
        }
    }
    if codes.is_empty() {
        codes = std::fs::read_dir(&dir).into_iter().flatten().filter_map(|e| e.ok()).filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".easyeda.json").map(String::from)).collect();
        if codes.is_empty() {
            return Err(refused("parts-cache", format!("no part in {}; name LCSC codes with --live to fetch them", dir.display())));
        }
    }
    codes.sort();
    codes.dedup();
    let out_path = out.map(PathBuf::from).unwrap_or_else(|| default_out(l));
    let mut made_text: Vec<(String, String)> = vec![];
    for code in &codes {
        let eda = crate::parts::easyeda(&dir, code)?;
        let names = l.project.parts.get(code).map(|r| r.pins.clone()).unwrap_or_default();
        let (text, made, notes) = symbol(&eda, code, &names).map_err(|e| refused("parts-cache", format!("{e:#}")))?;
        // the pins must be the map pcb sync checks against
        let map = crate::easyeda::pins(&eda);
        if made.pins != map.len() {
            return Err(crate::contract::failed("symbol", format!("{code}: the symbol has {} pins and the pin map {}; report this part", made.pins, map.len())));
        }
        for note in notes {
            rep.warnings.push(warn("symbol-partial", note));
        }
        made_text.push((made.name.clone(), text));
        rep.symbols.push(made);
    }
    // by LCSC number, so a new file reads in order
    made_text.sort_by_key(|(name, _)| { let code = name.rsplit('_').next().unwrap_or("").to_string(); (code.len(), code) });
    let before = std::fs::read_to_string(&out_path).ok().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| format!("(kicad_symbol_lib\n  (version 20241209)\n  (generator \"pcb\")\n  (generator_version {})\n)\n", q(env!("CARGO_PKG_VERSION"))));
    let text = merged(&before, &made_text).ok_or_else(|| refused("exists", format!("{} is not a KiCad symbol library; name another file with --out", out_path.display())))?;
    if let Some(d) = out_path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&out_path, text)?;
    rep.written = out_path.display().to_string();
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(shapes: &[&str], subparts: &[&[&str]]) -> Value {
        let ds = |s: &[&str]| serde_json::json!({"head": {"x": 400, "y": 300, "c_para": {"Manufacturer Part": "X 1/2", "pre": "U?", "Manufacturer": "M"}}, "shape": s});
        serde_json::json!({"result": {"dataStr": ds(shapes), "subparts": subparts.iter().map(|s| serde_json::json!({"dataStr": ds(s)})).collect::<Vec<_>>(), "packageDetail": {"title": "SOT-23"}}})
    }

    const LEFT: &str = "P~show~0~1~380~300~180~g1~0^^380~300^^M 380 300 h 10~#880000^^1~393~303~0~IN~start~~~#0000FF^^1~389~299~0~1~end~~~#0000FF^^0~387~300^^0~M 0 0";
    const RIGHT: &str = "P~show~0~9~420~310~0~g2~0^^420~310^^M 420 310 h -10~#880000^^1~407~313~0~OUT~end~~~#0000FF^^1~411~309~0~2~start~~~#0000FF^^0~413~310^^0~M 0 0";
    const DOWN: &str = "P~show~0~3~400~330~270~g3~0^^400~330^^M 400 330 v -10~#880000^^1~403~316~270~GND~start~~~#0000FF^^1~399~329~270~3~start~~~#0000FF^^0~400~323^^0~M 0 0";

    #[test]
    fn pins_take_their_place_and_way() {
        // source: Copper comparison (14 Nov 2026): a schematic drawn with hand-made symbols is refused at pcb sync
        // for its pin names, after the drawing is done
        let (t, m, notes) = symbol(&part(&[LEFT, RIGHT, DOWN, "R~390~290~~~20~30~#880000~1~0~none~r~0"], &[]), "C9", &BTreeMap::from([("3".to_string(), "VSS".to_string())])).unwrap();
        assert_eq!((m.name.as_str(), m.pins, m.units, m.footprint.as_str()), ("X_1_2_C9", 3, 1, "jlc:SOT-23"));
        assert_eq!(m.renamed, ["3"]);
        assert!(notes.is_empty(), "{notes:?}");
        // the left pin's end is 20 units left of the origin and it runs right, into the body
        assert!(t.contains("(pin passive line (at -5.08 0 0) (length 2.54) (name \"IN\""), "{t}");
        // the number shown (2), not the spice number (9); the right pin runs left; EasyEDA's y down is KiCad's y up
        assert!(t.contains("(pin passive line (at 5.08 -2.54 180) (length 2.54) (name \"OUT\" (effects (font (size 1.27 1.27)))) (number \"2\""), "{t}");
        // a pin below the body runs up into it, and takes the project's name
        assert!(t.contains("(pin passive line (at 0 -7.62 90) (length 2.54) (name \"VSS\""), "{t}");
        assert!(t.contains("(rectangle (start -2.54 2.54) (end 2.54 -5.08)"), "{t}");
        assert!(t.contains("(property \"LCSC\" \"C9\"") && t.contains("EasyEDA Official Library"));
    }

    #[test]
    fn units_and_a_body_with_nothing_drawn() {
        // review 26, 2 and 3: a line drawn from the body's end, a glued letter, and no line at all
        assert_eq!(pin_line("M295,285h10"), Some((295.0, 285.0, true, 10.0)));
        assert_eq!(pin_line("M 400 330 v-10"), Some((400.0, 330.0, false, -10.0)));
        assert_eq!(pin_line("M 400 270"), None);
        let from_body = "P~show~0~2~420~300~0~g~0^^420~300^^M 410 300 h 10~#880000^^1~407~303~0~B~end~~~#0000FF^^1~411~299~0~2~start~~~#0000FF^^0~413~300^^0~M 0 0";
        let no_line_top = "P~show~0~3~400~270~90~g~0^^400~270^^M 400 270~#880000^^1~403~284~90~T~end~~~#0000FF^^1~399~271~90~3~end~~~#0000FF^^0~400~277^^0~M 0 0";
        let glued = "P~show~0~4~380~310~180~g~0^^380~310^^M380,310h20~#880000^^1~393~313~0~L~start~~~#0000FF^^1~389~309~0~4~end~~~#0000FF^^0~387~310^^0~M 0 0";
        let (t, _, notes) = symbol(&part(&[from_body, no_line_top, glued], &[]), "C9", &BTreeMap::new()).unwrap();
        assert!(t.contains("(pin passive line (at 5.08 0 180) (length 2.54) (name \"B\""), "{t}");
        assert!(t.contains("(pin passive line (at 0 7.62 270) (length 2.54) (name \"T\""), "{t}");
        assert!(t.contains("(pin passive line (at -5.08 -2.54 0) (length 5.08) (name \"L\""), "{t}");
        assert_eq!(notes, ["C9: pins 3 have no line drawn in EasyEDA's symbol; their direction is taken from their rotation and their length is 2.54 mm"]);
        // a symbol put into a library: the same name replaced where it stands, the rest untouched (review 26, 1)
        let lib = "(kicad_symbol_lib (version 20251024) (generator \"kicad_symbol_editor\")\n  (symbol \"R_mine\" (property \"Reference\" \"R\"))\n  (symbol \"X_C9\" (old))\n  (symbol \"D_mine\" (extends \"R_mine\"))\n)\n";
        let out = merged(lib, &[("X_C9".into(), "  (symbol \"X_C9\" (new))\n".into()), ("Y_C8".into(), "  (symbol \"Y_C8\" (new))\n".into())]).unwrap();
        assert_eq!(out, "(kicad_symbol_lib (version 20251024) (generator \"kicad_symbol_editor\")\n  (symbol \"R_mine\" (property \"Reference\" \"R\"))\n  (symbol \"X_C9\" (new))\n  (symbol \"D_mine\" (extends \"R_mine\"))\n  (symbol \"Y_C8\" (new))\n)\n");
        assert!(merged("(kicad_sch)", &[]).is_none() && merged("not a file (", &[]).is_none());
        let (t, m, notes) = symbol(&part(&[], &[&[LEFT, RIGHT], &[DOWN, "PT~M 0 0 C 1 1 2 2 3 3~#880000~1~0~none~g~0"]]), "C9", &BTreeMap::new()).unwrap();
        assert_eq!((m.pins, m.units), (3, 2));
        assert!(t.contains("(symbol \"X_1_2_C9_1_1\"") && t.contains("(symbol \"X_1_2_C9_2_1\""));
        // unit 1 has no body drawn: a box from one pin's inner end to the other's
        assert!(t.contains("(rectangle (start -2.54 0) (end 2.54 -2.54)"), "{t}");
        assert_eq!(notes, ["C9: EasyEDA shapes not drawn: PT"]);
        assert!(symbol(&part(&[], &[]), "C9", &BTreeMap::new()).is_err());
    }
}
