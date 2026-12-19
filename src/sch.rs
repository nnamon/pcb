//! `pcb sch`: declarative JSON schematic planner, offline plan checker, and KiCad 10 `.kicad_sch` builder (0.19.0).
//!
//! Ported from Backplane's `kicad-schematic-capture` workflow so board projects can replace ad-hoc Python
//! S-expression generators with a checked, block-structured JSON plan in 50-mil (1.27 mm) grid units.
//!
//! Subcommands:
//! - `pcb sch pins LIB [--symbol NAME] [--rot DEG]`: inspect pin positions, sides and types in a `.kicad_sym` file.
//! - `pcb sch check PLAN.json [--lib LIB ...] [--expect NETLIST] [--partial]`: offline netlist, ERC pin-type,
//!   overlap, power-polarity and sheet-packing check before writing any KiCad file.
//! - `pcb sch build PLAN.json -o OUT.kicad_sch [--lib LIB ...] [--expect NETLIST] [--no-erc]`: check the plan,
//!   write a self-contained KiCad 10 `.kicad_sch` with titled colored blocks, wires, junctions, power symbols
//!   (rails UP, ground DOWN), labels, no-connects and notes, then optionally run `kicad-cli sch erc` and netlist read-back.

use crate::contract::refused;
use crate::sexpr::{self, Node};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// One grid unit = 50 mil = 1.27 mm (KiCad schematic standard grid).
pub const UNIT_MM: f64 = 1.27;

// --- symbol library model

#[derive(Debug, Clone, Serialize)]
pub struct SymPin {
    pub number: String,
    pub name: String,
    pub pin_type: String,
    /// Offset from symbol origin in schematic y-down grid units (1 unit = 1.27 mm).
    pub dx: i32,
    pub dy: i32,
    /// Pin tip direction facing outward from body: "left", "right", "top", "bottom".
    pub side: String,
    /// Original KiCad pin angle (degrees) in symbol y-up coordinates.
    pub angle: f64,
}

#[derive(Debug, Clone)]
pub struct SymDef {
    pub lib_id: String,
    pub pins: Vec<SymPin>,
    /// Raw KiCad `(symbol ...)` S-expression body (renamed to `lib_id`) for embedding into `(lib_symbols ...)`.
    pub raw_sexpr: String,
    /// Body bounding box in schematic y-down grid units `(min_x, min_y, max_x, max_y)`.
    pub body_units: (i32, i32, i32, i32),
    pub default_fp: String,
    pub default_lcsc: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolPinsReport {
    pub lib_id: String,
    pub rot_deg: i32,
    pub body_units: [i32; 4],
    pub pins: Vec<SymPin>,
}

fn mm_to_units(mm: f64) -> i32 {
    (mm / UNIT_MM).round() as i32
}

fn units_to_mm(u: i32) -> f64 {
    ((u as f64) * UNIT_MM * 1000.0).round() / 1000.0
}

fn rotate_grid(dx: i32, dy: i32, rot: i32) -> (i32, i32) {
    // KiCad schematic rotation is CCW in y-up, which is CW in y-down: (x', y') for +90 deg CCW in y-up is (dy, -dx) in y-down.
    match rot.rem_euclid(360) {
        90 => (dy, -dx),
        180 => (-dx, -dy),
        270 => (-dy, dx),
        _ => (dx, dy),
    }
}

fn rotate_side(side: &str, rot: i32) -> &'static str {
    let idx = match side {
        "right" => 0,
        "top" => 1,
        "left" => 2,
        "bottom" => 3,
        _ => 0,
    };
    let steps = (rot.rem_euclid(360) / 90) as usize;
    match (idx + steps) % 4 {
        0 => "right",
        1 => "top",
        2 => "left",
        _ => "bottom",
    }
}

/// KiCad pin angle in symbol y-up coords points *into* the body:
/// 0° -> pin tip is on the LEFT (line goes right), 180° -> RIGHT, 90° -> BOTTOM (line goes up), 270° -> TOP.
fn pin_side_from_angle(angle: f64) -> &'static str {
    match (angle.round() as i32).rem_euclid(360) {
        0 => "left",
        90 => "bottom",
        180 => "right",
        270 => "top",
        _ => "left",
    }
}

fn transform_pins(pins: &[SymPin], rot: i32) -> Vec<SymPin> {
    pins.iter()
        .map(|p| {
            let (dx, dy) = rotate_grid(p.dx, p.dy, rot);
            SymPin {
                number: p.number.clone(),
                name: p.name.clone(),
                pin_type: p.pin_type.clone(),
                dx,
                dy,
                side: rotate_side(&p.side, rot).to_string(),
                angle: p.angle,
            }
        })
        .collect()
}

fn transform_box(b: (i32, i32, i32, i32), rot: i32) -> (i32, i32, i32, i32) {
    let cs = [(b.0, b.1), (b.2, b.1), (b.2, b.3), (b.0, b.3)];
    let mut out = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (x, y) in cs {
        let (rx, ry) = rotate_grid(x, y, rot);
        out = (out.0.min(rx), out.1.min(ry), out.2.max(rx), out.3.max(ry));
    }
    out
}

/// Parse all symbols from a `.kicad_sym` file into a map keyed by `<nick>:<name>` and bare `<name>`.
pub fn load_sym_lib(path: &Path, nick: &str) -> Result<BTreeMap<String, SymDef>> {
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let root = sexpr::parse(&src)?;
    if !root.is("kicad_symbol_lib") {
        return Err(refused("usage", format!("{}: not a kicad_symbol_lib file", path.display())));
    }
    let mut out = BTreeMap::new();
    for sym in root.find_all("symbol") {
        let Some(name) = sym.arg(1) else { continue };
        let lib_id = if name.contains(':') { name.to_string() } else { format!("{nick}:{name}") };
        let mut pins = vec![];
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        let mut add_xy = |x_mm: f64, y_mm: f64| {
            let ux = mm_to_units(x_mm);
            // KiCad symbol coordinates are y-up; schematic coordinates are y-down.
            let uy = mm_to_units(-y_mm);
            min_x = min_x.min(ux);
            min_y = min_y.min(uy);
            max_x = max_x.max(ux);
            max_y = max_y.max(uy);
        };
        let mut default_fp = String::new();
        let mut default_lcsc = String::new();
        for prop in sym.find_all("property") {
            match prop.arg(1) {
                Some("Footprint") => default_fp = prop.arg(2).unwrap_or("").to_string(),
                Some("LCSC") | Some("LCSC Part #") => default_lcsc = prop.arg(2).unwrap_or("").to_string(),
                _ => {}
            }
        }
        fn walk_sub(n: &Node, pins: &mut Vec<SymPin>, add_xy: &mut impl FnMut(f64, f64)) {
            for item in n.items() {
                match item.head() {
                    Some("pin") => {
                        let pin_type = item.arg(1).unwrap_or("passive").to_string();
                        let (px, py, pang) = item
                            .find("at")
                            .map(|a| (a.num(1).unwrap_or(0.0), a.num(2).unwrap_or(0.0), a.num(3).unwrap_or(0.0)))
                            .unwrap_or((0.0, 0.0, 0.0));
                        let pname = item.find("name").and_then(|x| x.arg(1)).unwrap_or("").to_string();
                        let pnum = item.find("number").and_then(|x| x.arg(1)).unwrap_or("").to_string();
                        add_xy(px, py);
                        pins.push(SymPin {
                            number: pnum,
                            name: pname,
                            pin_type,
                            dx: mm_to_units(px),
                            dy: mm_to_units(-py),
                            side: pin_side_from_angle(pang).to_string(),
                            angle: pang,
                        });
                    }
                    Some("rectangle") => {
                        for k in ["start", "end"] {
                            if let Some(p) = item.find(k) {
                                add_xy(p.num(1).unwrap_or(0.0), p.num(2).unwrap_or(0.0));
                            }
                        }
                    }
                    Some("polyline") => {
                        if let Some(pts) = item.find("pts") {
                            for xy in pts.find_all("xy") {
                                add_xy(xy.num(1).unwrap_or(0.0), xy.num(2).unwrap_or(0.0));
                            }
                        }
                    }
                    Some("symbol") => walk_sub(item, pins, add_xy),
                    _ => {}
                }
            }
        }
        walk_sub(sym, &mut pins, &mut add_xy);
        if min_x > max_x {
            (min_x, min_y, max_x, max_y) = (-2, -2, 2, 2);
        }
        // Rewrite the outer symbol header to carry the qualified `lib_id`.
        let raw_orig = &src[sym.span.0..sym.span.1];
        let raw_sexpr = raw_orig.replacen(&format!("\"{name}\""), &format!("\"{lib_id}\""), 1);
        let def = SymDef {
            lib_id: lib_id.clone(),
            pins,
            raw_sexpr,
            body_units: (min_x, min_y, max_x, max_y),
            default_fp,
            default_lcsc,
        };
        out.insert(lib_id, def);
    }
    Ok(out)
}

/// Built-in compact passive and standard symbols so plans work standalone without external KiCad system paths.
fn builtin_symbol(lib_id: &str) -> Option<SymDef> {
    let make_two_pin = |id: &str, prefix: &str, drawing: &str, p1_name: &str, p2_name: &str| SymDef {
        lib_id: id.to_string(),
        pins: vec![
            SymPin { number: "1".into(), name: p1_name.into(), pin_type: "passive".into(), dx: 0, dy: -3, side: "top".into(), angle: 270.0 },
            SymPin { number: "2".into(), name: p2_name.into(), pin_type: "passive".into(), dx: 0, dy: 3, side: "bottom".into(), angle: 90.0 },
        ],
        raw_sexpr: format!(
            r#"(symbol "{id}" (pin_numbers (hide yes)) (pin_names (offset 0.254) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
    (property "Reference" "{prefix}" (at 2.032 0 0) (effects (font (size 1.27 1.27)) (justify left)))
    (property "Value" "{prefix}" (at 2.032 -2.032 0) (effects (font (size 1.27 1.27)) (justify left)))
    (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (symbol "{base}_0_1"
      {drawing}
    )
    (symbol "{base}_1_1"
      (pin passive line (at 0 3.81 270) (length 1.27) (name "{p1_name}" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
      (pin passive line (at 0 -3.81 90) (length 1.27) (name "{p2_name}" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))
    )
    (embedded_fonts no)
  )"#,
            base = id.split(':').nth(1).unwrap_or(id)
        ),
        body_units: (-1, -3, 1, 3),
        default_fp: String::new(),
        default_lcsc: String::new(),
    };

    match lib_id {
        "Device:R_Small" | "Device:R_Small_US" | "Device:R" => Some(make_two_pin(
            lib_id,
            "R",
            r#"(rectangle (start -0.762 2.54) (end 0.762 -2.54) (stroke (width 0.254) (type default)) (fill (type none)))"#,
            "~",
            "~",
        )),
        "Device:C_Small" | "Device:C" => Some(make_two_pin(
            lib_id,
            "C",
            r#"(polyline (pts (xy -1.524 0.508) (xy 1.524 0.508)) (stroke (width 0.3048) (type default)) (fill (type none)))
      (polyline (pts (xy -1.524 -0.508) (xy 1.524 -0.508)) (stroke (width 0.3048) (type default)) (fill (type none)))
      (polyline (pts (xy 0 2.54) (xy 0 0.508)) (stroke (width 0.1524) (type default)) (fill (type none)))
      (polyline (pts (xy 0 -2.54) (xy 0 -0.508)) (stroke (width 0.1524) (type default)) (fill (type none)))"#,
            "~",
            "~",
        )),
        "Device:L_Small" | "Device:L" => Some(make_two_pin(
            lib_id,
            "L",
            r#"(arc (start 0 2.54) (mid 0.635 1.905) (end 0 1.27) (stroke (width 0.254) (type default)) (fill (type none)))
      (arc (start 0 1.27) (mid 0.635 0.635) (end 0 0) (stroke (width 0.254) (type default)) (fill (type none)))
      (arc (start 0 0) (mid 0.635 -0.635) (end 0 -1.27) (stroke (width 0.254) (type default)) (fill (type none)))
      (arc (start 0 -1.27) (mid 0.635 -1.905) (end 0 -2.54) (stroke (width 0.254) (type default)) (fill (type none)))"#,
            "~",
            "~",
        )),
        "Device:D_Small" | "Device:D" | "Device:LED_Small" | "Device:LED" => Some(make_two_pin(
            lib_id,
            "D",
            r#"(polyline (pts (xy -1.27 1.27) (xy 1.27 1.27) (xy 0 -1.27) (xy -1.27 1.27)) (stroke (width 0.254) (type default)) (fill (type none)))
      (polyline (pts (xy -1.27 -1.27) (xy 1.27 -1.27)) (stroke (width 0.254) (type default)) (fill (type none)))
      (polyline (pts (xy 0 2.54) (xy 0 1.27)) (stroke (width 0.1524) (type default)) (fill (type none)))
      (polyline (pts (xy 0 -2.54) (xy 0 -1.27)) (stroke (width 0.1524) (type default)) (fill (type none)))"#,
            "A",
            "K",
        )),
        "Connector:TestPoint" => Some(SymDef {
            lib_id: lib_id.to_string(),
            pins: vec![SymPin { number: "1".into(), name: "1".into(), pin_type: "passive".into(), dx: 0, dy: 2, side: "bottom".into(), angle: 90.0 }],
            raw_sexpr: r#"(symbol "Connector:TestPoint" (pin_numbers (hide yes)) (pin_names (offset 0.762) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
    (property "Reference" "TP" (at 0 2.54 0) (effects (font (size 1.27 1.27))))
    (property "Value" "TestPoint" (at 0 -3.81 0) (effects (font (size 1.27 1.27))))
    (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (symbol "TestPoint_0_1"
      (circle (center 0 0) (radius 0.762) (stroke (width 0.254) (type default)) (fill (type none)))
    )
    (symbol "TestPoint_1_1"
      (pin passive line (at 0 -2.54 90) (length 1.778) (name "1" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    )
    (embedded_fonts no)
  )"#.to_string(),
            body_units: (-1, -1, 1, 2),
            default_fp: String::new(),
            default_lcsc: String::new(),
        }),
        _ => None,
    }
}

fn is_ground_or_negative(net: &str) -> bool {
    let u = net.to_ascii_uppercase();
    u == "GND" || u.starts_with("GND") || u.ends_with("GND") || u == "VSS" || u.starts_with("VSS") || u.starts_with('-')
}

/// Generate a KiCad power symbol definition (`power:<NET>`): GND/negative points DOWN, positive rails point UP.
fn power_symbol_sexpr(net: &str) -> String {
    let down = is_ground_or_negative(net);
    let draw = if down {
        r#"(polyline (pts (xy 0 0) (xy 0 -1.27) (xy 1.27 -1.27) (xy 0 -2.54) (xy -1.27 -1.27) (xy 0 -1.27)) (stroke (width 0) (type default)) (fill (type none)))"#
    } else {
        r#"(polyline (pts (xy -0.762 1.27) (xy 0 2.54) (xy 0.762 1.27)) (stroke (width 0) (type default)) (fill (type none)))
      (polyline (pts (xy 0 0) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))"#
    };
    let val_y = if down { -3.81 } else { 3.556 };
    let pin_ang = if down { 270 } else { 90 };
    format!(
        r##"(symbol "power:{net}" (power) (pin_numbers (hide yes)) (pin_names (offset 0) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
    (property "Reference" "#PWR" (at 0 -6.35 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Value" "{net}" (at 0 {val_y} 0) (effects (font (size 1.27 1.27))))
    (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (symbol "{net}_0_1"
      {draw}
    )
    (symbol "{net}_1_1"
      (pin power_in line (at 0 0 {pin_ang}) (length 0) (name "{net}" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    )
    (embedded_fonts no)
  )"##
    )
}

fn pwr_flag_symbol_sexpr() -> &'static str {
    r##"(symbol "power:PWR_FLAG" (power) (pin_numbers (hide yes)) (pin_names (offset 0) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
    (property "Reference" "#FLG" (at 0 1.905 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Value" "PWR_FLAG" (at 0 3.81 0) (effects (font (size 1.27 1.27))))
    (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (symbol "PWR_FLAG_0_1"
      (polyline (pts (xy 0 0) (xy 0 1.27) (xy -1.016 1.905) (xy 0 2.54) (xy 1.016 1.905) (xy 0 1.27)) (stroke (width 0) (type default)) (fill (type none)))
    )
    (symbol "PWR_FLAG_1_1"
      (pin power_out line (at 0 0 90) (length 0) (name "pwr" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    )
    (embedded_fonts no)
  )"##
}

// --- declarative JSON schematic plan

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default = "default_paper")]
    pub paper: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub rev: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub comments: Vec<String>,
    #[serde(default)]
    pub libs: Vec<String>,
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub netclasses: Vec<NetClass>,
    #[serde(default)]
    pub notes: Vec<String>,
}

fn default_paper() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub title: String,
    #[serde(default)]
    pub color: Option<String>,
    pub parts: Vec<PlanPart>,
    #[serde(default)]
    pub wires: Vec<Vec<WirePt>>,
    #[serde(default)]
    pub power: Vec<PowerPlacement>,
    #[serde(default)]
    pub labels: Vec<LabelPlacement>,
    #[serde(default)]
    pub nc: Vec<String>,
    #[serde(default)]
    pub flags: Vec<FlagPlacement>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanPart {
    #[serde(rename = "ref")]
    pub reference: String,
    pub lib: String,
    pub value: String,
    pub at: [i32; 2],
    #[serde(default)]
    pub rot: i32,
    #[serde(default)]
    pub fp: Option<String>,
    #[serde(default)]
    pub lcsc: Option<String>,
    #[serde(default)]
    pub mpn: Option<String>,
    #[serde(default)]
    pub dnp: bool,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum WirePt {
    Pin(String),
    Grid([i32; 2]),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerPlacement {
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub at: Option<[i32; 2]>,
    pub net: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelPlacement {
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub at: Option<[i32; 2]>,
    pub net: String,
    #[serde(default)]
    pub dir: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlagPlacement {
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub at: Option<[i32; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetClass {
    pub name: String,
    pub color: String,
    pub nets: Vec<String>,
}

// --- check report

#[derive(Debug, Clone, Serialize)]
pub struct PlanFinding {
    pub severity: String,
    pub code: String,
    pub block: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockLayout {
    pub title: String,
    pub origin_units: [i32; 2],
    pub size_units: [i32; 2],
}

#[derive(Debug, Clone, Serialize)]
pub struct SchCheckReport {
    pub clean: bool,
    pub paper: String,
    pub part_count: usize,
    pub net_count: usize,
    pub blocks: Vec<BlockLayout>,
    pub findings: Vec<PlanFinding>,
    pub advice: Vec<PlanFinding>,
    pub nets: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erc_errors: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erc_warnings: Option<usize>,
}

/// Parse an expected netlist: either JSON `{ "NET": ["U1.1", "R1.1"] }` or line format `NAME: REF.PIN REF.PIN ...`.
pub fn parse_expected_netlist(text: &str) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        let map: BTreeMap<String, Vec<String>> = serde_json::from_str(trimmed).context("parsing expected netlist JSON")?;
        return Ok(map.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect());
    }
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut anon = 0usize;
    for (li, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((name_raw, rest)) = line.split_once(':') else {
            return Err(refused("usage", format!("expected netlist line {}: missing ':' in {line:?}", li + 1)));
        };
        let name = name_raw.trim();
        let key = if name == "-" {
            anon += 1;
            format!("_anon_{anon}")
        } else {
            name.to_string()
        };
        let entry = out.entry(key).or_default();
        for tok in rest.split_whitespace() {
            entry.insert(tok.to_string());
        }
    }
    Ok(out)
}

/// KiCad ERC pin-type matrix: returns Some(reason) when two pin types on the same net conflict.
fn pin_type_conflict(a: &str, b: &str) -> Option<&'static str> {
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    match (x, y) {
        ("output", "output") => Some("two output pins tied together"),
        ("output", "power_out") => Some("signal output tied to power_out"),
        ("power_out", "power_out") => Some("two power_out pins tied together"),
        _ => None,
    }
}

fn color_rgba(name: &str) -> (u8, u8, u8, f64) {
    match name.to_ascii_lowercase().as_str() {
        "red" => (204, 41, 41, 1.0),
        "orange" => (217, 119, 6, 1.0),
        "yellow" => (180, 140, 0, 1.0),
        "green" => (22, 130, 62, 1.0),
        "teal" => (15, 118, 110, 1.0),
        "blue" => (37, 99, 235, 1.0),
        "purple" => (124, 58, 237, 1.0),
        "magenta" => (192, 38, 211, 1.0),
        "brown" => (146, 64, 14, 1.0),
        "grey" | "gray" => (107, 114, 128, 1.0),
        s if s.starts_with('#') && s.len() == 7 => {
            let r = u8::from_str_radix(&s[1..3], 16).unwrap_or(80);
            let g = u8::from_str_radix(&s[3..5], 16).unwrap_or(80);
            let b = u8::from_str_radix(&s[5..7], 16).unwrap_or(80);
            (r, g, b, 1.0)
        }
        _ => (60, 90, 140, 1.0),
    }
}

fn wildcard_match(pat: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star = None;
    let mut match_t = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            match_t = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            match_t += 1;
            ti = match_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

// --- resolved internal model for both check and build

struct ResolvedBlock {
    title: String,
    color: Option<String>,
    origin_u: (i32, i32),
    min_u: (i32, i32),
    size_u: (i32, i32),
    /// Resolved parts with their absolute-in-block pin coordinates.
    parts: Vec<(PlanPart, SymDef, Vec<SymPin>)>,
    /// Expanded orthogonal wire segments `(a, b)` in block-local grid units.
    wire_segs: Vec<((i32, i32), (i32, i32))>,
    /// Power placements `((x, y), net)` in block-local grid units.
    powers: Vec<((i32, i32), String)>,
    /// Label placements `((x, y), net, dir)` in block-local grid units.
    labels: Vec<((i32, i32), String, String)>,
    /// No-connect points in block-local grid units.
    ncs: Vec<(i32, i32)>,
    /// PWR_FLAG points in block-local grid units.
    flags: Vec<(i32, i32)>,
}

fn load_all_libs(plan_path: &Path, plan: &Plan, extra_libs: &[String]) -> Result<BTreeMap<String, SymDef>> {
    let mut libs = BTreeMap::new();
    let base_dir = plan_path.parent().unwrap_or(Path::new("."));
    for raw in plan.libs.iter().chain(extra_libs.iter()) {
        let p = Path::new(raw);
        let full = if p.is_absolute() { p.to_path_buf() } else { base_dir.join(p) };
        let nick = full.file_stem().and_then(|s| s.to_str()).unwrap_or("jlc");
        let loaded = load_sym_lib(&full, nick)?;
        libs.extend(loaded);
    }
    Ok(libs)
}

fn resolve_sym(lib_id: &str, libs: &BTreeMap<String, SymDef>) -> Option<SymDef> {
    if let Some(d) = libs.get(lib_id) {
        return Some(d.clone());
    }
    if let Some(d) = builtin_symbol(lib_id) {
        return Some(d);
    }
    // Also allow matching by suffix after ':' when library nick differs.
    let bare = lib_id.split(':').nth(1).unwrap_or(lib_id);
    libs.iter().find(|(k, _)| k.split(':').nth(1) == Some(bare)).map(|(_, v)| v.clone())
}

fn paper_size_units(paper: &str) -> Option<(i32, i32)> {
    // Printable inside border in 50-mil (1.27 mm) units.
    match paper {
        "A4" => Some((218, 150)),
        "A3" => Some((314, 218)),
        "A2" => Some((450, 314)),
        _ => None,
    }
}

fn point_on_ortho_seg(p: (i32, i32), a: (i32, i32), b: (i32, i32)) -> bool {
    if a.0 == b.0 && p.0 == a.0 {
        p.1 >= a.1.min(b.1) && p.1 <= a.1.max(b.1)
    } else if a.1 == b.1 && p.1 == a.1 {
        p.0 >= a.0.min(b.0) && p.0 <= a.0.max(b.0)
    } else {
        false
    }
}

fn ortho_segs_touch(a0: (i32, i32), a1: (i32, i32), b0: (i32, i32), b1: (i32, i32)) -> bool {
    // Only connect at endpoints or T-junctions (not pure interior crossings, which do not join in KiCad without a junction dot!).
    point_on_ortho_seg(a0, b0, b1)
        || point_on_ortho_seg(a1, b0, b1)
        || point_on_ortho_seg(b0, a0, a1)
        || point_on_ortho_seg(b1, a0, a1)
}

fn ortho_segs_proper_cross(a0: (i32, i32), a1: (i32, i32), b0: (i32, i32), b1: (i32, i32)) -> bool {
    let a_h = a0.1 == a1.1;
    let b_h = b0.1 == b1.1;
    if a_h == b_h {
        return false;
    }
    let ((hx0, hx1, hy), (vx, vy0, vy1)) = if a_h {
        ((a0.0.min(a1.0), a0.0.max(a1.0), a0.1), (b0.0, b0.1.min(b1.1), b0.1.max(b1.1)))
    } else {
        ((b0.0.min(b1.0), b0.0.max(b1.0), b0.1), (a0.0, a0.1.min(a1.1), a0.1.max(a1.1)))
    };
    vx > hx0 && vx < hx1 && hy > vy0 && hy < vy1
}

/// Union-Find over integer node IDs.
struct Dsu(Vec<usize>);
impl Dsu {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.0[ra] = rb;
        }
    }
}

fn check_and_resolve(
    plan_path: &Path,
    plan: &Plan,
    extra_libs: &[String],
    expect: Option<&BTreeMap<String, BTreeSet<String>>>,
    partial: bool,
) -> Result<(SchCheckReport, Vec<ResolvedBlock>, BTreeSet<String>)> {
    let libs = load_all_libs(plan_path, plan, extra_libs)?;
    let mut findings: Vec<PlanFinding> = vec![];
    let mut advice: Vec<PlanFinding> = vec![];
    let mut resolved_blocks: Vec<ResolvedBlock> = vec![];
    let mut seen_refs: BTreeSet<String> = BTreeSet::new();
    let mut net_blocks: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();

    // Global net connectivity table: each pin instance / power / label / wire vertex gets a global node ID.
    #[derive(Clone)]
    struct PinNode {
        node_id: usize,
        ref_pin: String,
        pin_type: String,
        block: String,
    }
    let mut next_node = 0usize;
    let mut alloc = || {
        let id = next_node;
        next_node += 1;
        id
    };
    let mut edges: Vec<(usize, usize)> = vec![];
    let mut named_nodes: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut pin_nodes: Vec<PinNode> = vec![];
    let mut nc_pin_set: BTreeSet<String> = BTreeSet::new();
    let mut flag_nets: Vec<usize> = vec![];

    for (bi, blk) in plan.blocks.iter().enumerate() {
        let mut rparts = vec![];
        let mut pin_pos: BTreeMap<String, ((i32, i32), String, usize)> = BTreeMap::new();
        let mut body_boxes: Vec<(String, (i32, i32, i32, i32))> = vec![];
        let mut bmin = (i32::MAX, i32::MAX);
        let mut bmax = (i32::MIN, i32::MIN);
        let mut grow = |x: i32, y: i32| {
            bmin = (bmin.0.min(x), bmin.1.min(y));
            bmax = (bmax.0.max(x), bmax.1.max(y));
        };

        for part in &blk.parts {
            if !seen_refs.insert(part.reference.clone()) {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "duplicate-ref".into(),
                    block: Some(blk.title.clone()),
                    message: format!("duplicate reference {}", part.reference),
                });
            }
            if part.rot.rem_euclid(90) != 0 {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "bad-rot".into(),
                    block: Some(blk.title.clone()),
                    message: format!("{}: rot {} must be a multiple of 90", part.reference, part.rot),
                });
            }
            let Some(sym) = resolve_sym(&part.lib, &libs) else {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "unknown-symbol".into(),
                    block: Some(blk.title.clone()),
                    message: format!("{}: symbol {:?} not found in loaded libraries or built-ins", part.reference, part.lib),
                });
                continue;
            };
            let tpins = transform_pins(&sym.pins, part.rot);
            let tb = transform_box(sym.body_units, part.rot);
            let abs_box = (part.at[0] + tb.0, part.at[1] + tb.1, part.at[0] + tb.2, part.at[1] + tb.3);
            grow(abs_box.0 - 2, abs_box.1 - 3);
            grow(abs_box.2 + 2, abs_box.3 + 2);
            body_boxes.push((part.reference.clone(), abs_box));
            for tp in &tpins {
                let pxy = (part.at[0] + tp.dx, part.at[1] + tp.dy);
                grow(pxy.0, pxy.1);
                let nid = alloc();
                let rp = format!("{}.{}", part.reference, tp.number);
                pin_pos.insert(rp.clone(), (pxy, tp.side.clone(), nid));
                pin_nodes.push(PinNode {
                    node_id: nid,
                    ref_pin: rp,
                    pin_type: tp.pin_type.clone(),
                    block: blk.title.clone(),
                });
            }
            rparts.push((part.clone(), sym, tpins));
        }

        // Check symbol body overlaps inside block.
        for i in 0..body_boxes.len() {
            for j in (i + 1)..body_boxes.len() {
                let (ref r1, b1) = body_boxes[i];
                let (ref r2, b2) = body_boxes[j];
                if b1.0 < b2.2 && b1.2 > b2.0 && b1.1 < b2.3 && b1.3 > b2.1 {
                    findings.push(PlanFinding {
                        severity: "error".into(),
                        code: "overlap".into(),
                        block: Some(blk.title.clone()),
                        message: format!("symbols {r1} and {r2} overlap in block {:?}", blk.title),
                    });
                }
            }
        }

        // Expand wires into orthogonal segments (square corner if diagonal).
        let mut wire_segs: Vec<((i32, i32), (i32, i32))> = vec![];
        let mut seg_nodes: Vec<usize> = vec![];
        for w in &blk.wires {
            let mut pts: Vec<(i32, i32)> = vec![];
            for wp in w {
                match wp {
                    WirePt::Grid(g) => pts.push((g[0], g[1])),
                    WirePt::Pin(rp) => {
                        if let Some((pxy, _, _)) = pin_pos.get(rp) {
                            pts.push(*pxy);
                        } else {
                            findings.push(PlanFinding {
                                severity: "error".into(),
                                code: "unknown-pin".into(),
                                block: Some(blk.title.clone()),
                                message: format!("wire references unknown pin {rp:?}"),
                            });
                        }
                    }
                }
            }
            for pair in pts.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if a == b {
                    continue;
                }
                grow(a.0, a.1);
                grow(b.0, b.1);
                if a.0 == b.0 || a.1 == b.1 {
                    wire_segs.push((a, b));
                    seg_nodes.push(alloc());
                } else {
                    let mid = (b.0, a.1);
                    grow(mid.0, mid.1);
                    let n1 = alloc();
                    let n2 = alloc();
                    wire_segs.push((a, mid));
                    seg_nodes.push(n1);
                    wire_segs.push((mid, b));
                    seg_nodes.push(n2);
                    edges.push((n1, n2));
                }
            }
        }

        // Connect touching wire segments and advise on proper crossings.
        for i in 0..wire_segs.len() {
            for j in (i + 1)..wire_segs.len() {
                if ortho_segs_touch(wire_segs[i].0, wire_segs[i].1, wire_segs[j].0, wire_segs[j].1) {
                    edges.push((seg_nodes[i], seg_nodes[j]));
                } else if ortho_segs_proper_cross(wire_segs[i].0, wire_segs[i].1, wire_segs[j].0, wire_segs[j].1) {
                    advice.push(PlanFinding {
                        severity: "advice".into(),
                        code: "wire-cross".into(),
                        block: Some(blk.title.clone()),
                        message: format!("wires cross in block {:?}", blk.title),
                    });
                }
            }
        }

        // Connect pins to coincident wire segments and other coincident pins.
        let pin_list: Vec<(String, (i32, i32), usize)> = pin_pos.iter().map(|(k, &(xy, _, nid))| (k.clone(), xy, nid)).collect();
        for i in 0..pin_list.len() {
            for j in (i + 1)..pin_list.len() {
                if pin_list[i].1 == pin_list[j].1 {
                    edges.push((pin_list[i].2, pin_list[j].2));
                }
            }
            for (si, seg) in wire_segs.iter().enumerate() {
                if point_on_ortho_seg(pin_list[i].1, seg.0, seg.1) {
                    edges.push((pin_list[i].2, seg_nodes[si]));
                }
            }
        }

        // Power symbols.
        let mut powers = vec![];
        for pw in &blk.power {
            let pxy = if let Some(ref rp) = pw.pin {
                match pin_pos.get(rp) {
                    Some(&(xy, _, _)) => xy,
                    None => {
                        findings.push(PlanFinding {
                            severity: "error".into(),
                            code: "unknown-pin".into(),
                            block: Some(blk.title.clone()),
                            message: format!("power symbol references unknown pin {rp:?}"),
                        });
                        continue;
                    }
                }
            } else if let Some(at) = pw.at {
                (at[0], at[1])
            } else {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "bad-power".into(),
                    block: Some(blk.title.clone()),
                    message: format!("power entry for {:?} needs `pin` or `at`", pw.net),
                });
                continue;
            };
            grow(pxy.0 - 2, pxy.1 - 3);
            grow(pxy.0 + 2, pxy.1 + 3);
            let nid = alloc();
            named_nodes.entry(pw.net.clone()).or_default().push(nid);
            net_blocks.entry(pw.net.clone()).or_default().insert(bi);
            for (_, xy, pid) in &pin_list {
                if *xy == pxy {
                    edges.push((nid, *pid));
                }
            }
            for (si, seg) in wire_segs.iter().enumerate() {
                if point_on_ortho_seg(pxy, seg.0, seg.1) {
                    edges.push((nid, seg_nodes[si]));
                }
            }
            powers.push((pxy, pw.net.clone()));
        }

        // Labels.
        let mut labels = vec![];
        for lb in &blk.labels {
            let (pxy, default_dir) = if let Some(ref rp) = lb.pin {
                match pin_pos.get(rp) {
                    Some((xy, side, _)) => (*xy, side.clone()),
                    None => {
                        findings.push(PlanFinding {
                            severity: "error".into(),
                            code: "unknown-pin".into(),
                            block: Some(blk.title.clone()),
                            message: format!("label references unknown pin {rp:?}"),
                        });
                        continue;
                    }
                }
            } else if let Some(at) = lb.at {
                ((at[0], at[1]), "right".to_string())
            } else {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "bad-label".into(),
                    block: Some(blk.title.clone()),
                    message: format!("label {:?} needs `pin` or `at`", lb.net),
                });
                continue;
            };
            let dir = lb.dir.clone().unwrap_or(default_dir);
            let label_len = (lb.net.len() as i32).max(2) + 2;
            match dir.as_str() {
                "left" => grow(pxy.0 - label_len, pxy.1),
                "right" => grow(pxy.0 + label_len, pxy.1),
                "top" | "up" => grow(pxy.0, pxy.1 - label_len),
                _ => grow(pxy.0, pxy.1 + label_len),
            }
            let nid = alloc();
            named_nodes.entry(lb.net.clone()).or_default().push(nid);
            net_blocks.entry(lb.net.clone()).or_default().insert(bi);
            for (_, xy, pid) in &pin_list {
                if *xy == pxy {
                    edges.push((nid, *pid));
                }
            }
            for (si, seg) in wire_segs.iter().enumerate() {
                if point_on_ortho_seg(pxy, seg.0, seg.1) {
                    edges.push((nid, seg_nodes[si]));
                }
            }
            labels.push((pxy, lb.net.clone(), dir));
        }

        // No-connects.
        let mut ncs = vec![];
        for rp in &blk.nc {
            if let Some(&(xy, _, _)) = pin_pos.get(rp) {
                ncs.push(xy);
                nc_pin_set.insert(rp.clone());
            } else {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "unknown-pin".into(),
                    block: Some(blk.title.clone()),
                    message: format!("nc references unknown pin {rp:?}"),
                });
            }
        }

        // PWR_FLAGs.
        let mut flags = vec![];
        for fl in &blk.flags {
            let pxy = if let Some(ref rp) = fl.pin {
                match pin_pos.get(rp) {
                    Some(&(xy, _, _)) => xy,
                    None => {
                        findings.push(PlanFinding {
                            severity: "error".into(),
                            code: "unknown-pin".into(),
                            block: Some(blk.title.clone()),
                            message: format!("flag references unknown pin {rp:?}"),
                        });
                        continue;
                    }
                }
            } else if let Some(at) = fl.at {
                (at[0], at[1])
            } else {
                continue;
            };
            let nid = alloc();
            flag_nets.push(nid);
            for (_, xy, pid) in &pin_list {
                if *xy == pxy {
                    edges.push((nid, *pid));
                }
            }
            for (si, seg) in wire_segs.iter().enumerate() {
                if point_on_ortho_seg(pxy, seg.0, seg.1) {
                    edges.push((nid, seg_nodes[si]));
                }
            }
            for (pw_xy, pw_net) in &powers {
                if *pw_xy == pxy {
                    named_nodes.entry(pw_net.clone()).or_default().push(nid);
                }
            }
            flags.push(pxy);
        }

        if bmin.0 > bmax.0 {
            bmin = (-4, -4);
            bmax = (4, 4);
        }
        // Add comfortable margin around block contents for title header and border.
        let pad_x = 4;
        let pad_top = 5;
        let pad_bot = 3;
        let min_u = (bmin.0 - pad_x, bmin.1 - pad_top);
        let size_u = ((bmax.0 - bmin.0 + 2 * pad_x).max(16), (bmax.1 - bmin.1 + pad_top + pad_bot).max(12));
        resolved_blocks.push(ResolvedBlock {
            title: blk.title.clone(),
            color: blk.color.clone(),
            origin_u: (0, 0),
            min_u,
            size_u,
            parts: rparts,
            wire_segs,
            powers,
            labels,
            ncs,
            flags,
        });
    }

    // Unite nodes sharing the same net name (power symbols and labels).
    let mut dsu = Dsu::new(next_node);
    for &(a, b) in &edges {
        dsu.union(a, b);
    }
    for ids in named_nodes.values() {
        for w in ids.windows(2) {
            dsu.union(w[0], w[1]);
        }
    }

    // Build canonical root -> net name map.
    let mut root_names: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (name, ids) in &named_nodes {
        if let Some(&first) = ids.first() {
            root_names.entry(dsu.find(first)).or_default().insert(name.clone());
        }
    }
    // Report shorted distinct net names.
    for names in root_names.values() {
        if names.len() > 1 {
            findings.push(PlanFinding {
                severity: "error".into(),
                code: "net-short".into(),
                block: None,
                message: format!("distinct net names shorted together: {}", names.iter().cloned().collect::<Vec<_>>().join(", ")),
            });
        }
    }

    // Group pins by connected component.
    let mut comp_pins: BTreeMap<usize, Vec<&PinNode>> = BTreeMap::new();
    for pn in &pin_nodes {
        comp_pins.entry(dsu.find(pn.node_id)).or_default().push(pn);
    }
    let flagged_roots: BTreeSet<usize> = flag_nets.iter().map(|&id| dsu.find(id)).collect();

    let mut net_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut anon_i = 0usize;
    for (root, pns) in &comp_pins {
        let name = root_names
            .get(root)
            .and_then(|s| s.iter().next().cloned())
            .unwrap_or_else(|| {
                anon_i += 1;
                format!("Net-({anon_i})")
            });
        // Check unconnected pins (singleton component with no net name and not marked nc).
        if pns.len() == 1 && !root_names.contains_key(root) && !nc_pin_set.contains(&pns[0].ref_pin) {
            findings.push(PlanFinding {
                severity: "error".into(),
                code: "unconnected-pin".into(),
                block: Some(pns[0].block.clone()),
                message: format!("pin {} is unconnected and not in nc", pns[0].ref_pin),
            });
            continue;
        }
        // Check ERC pin-type conflicts on this net.
        for i in 0..pns.len() {
            for j in (i + 1)..pns.len() {
                if let Some(why) = pin_type_conflict(&pns[i].pin_type, &pns[j].pin_type) {
                    findings.push(PlanFinding {
                        severity: "error".into(),
                        code: "pin-conflict".into(),
                        block: None,
                        message: format!("net {name}: {} ({}) and {} ({}): {why}", pns[i].ref_pin, pns[i].pin_type, pns[j].ref_pin, pns[j].pin_type),
                    });
                }
            }
        }
        // Check needs_pwr_flag: power_in present, no power_out, no output, no PWR_FLAG.
        let has_pwr_in = pns.iter().any(|p| p.pin_type == "power_in");
        let has_driver = pns.iter().any(|p| p.pin_type == "power_out" || p.pin_type == "output") || flagged_roots.contains(root);
        if has_pwr_in && !has_driver {
            findings.push(PlanFinding {
                severity: "error".into(),
                code: "needs-pwr-flag".into(),
                block: None,
                message: format!("net {name} has power_in pin(s) with no power_out or PWR_FLAG"),
            });
        }
        let mut members: Vec<String> = pns.iter().map(|p| p.ref_pin.clone()).collect();
        members.sort();
        net_map.insert(name, members);
    }

    // Compare against expected netlist if provided.
    if let Some(exp) = expect {
        let drawn_refs: BTreeSet<String> = seen_refs.clone();
        for (enet, epins) in exp {
            let filtered: BTreeSet<String> = if partial {
                epins.iter().filter(|rp| drawn_refs.contains(rp.split('.').next().unwrap_or(""))).cloned().collect()
            } else {
                epins.clone()
            };
            if filtered.is_empty() {
                continue;
            }
            if enet.starts_with("_anon_") {
                // Match by exact pin set membership on any component.
                let matched = net_map.values().any(|v| {
                    let s: BTreeSet<String> = v.iter().cloned().collect();
                    filtered.is_subset(&s) && (partial || s == filtered)
                });
                if !matched {
                    findings.push(PlanFinding {
                        severity: "error".into(),
                        code: "netlist-mismatch".into(),
                        block: None,
                        message: format!("expected unnamed net {:?} not matched in plan", filtered.iter().cloned().collect::<Vec<_>>()),
                    });
                }
            } else if let Some(got) = net_map.get(enet) {
                let got_set: BTreeSet<String> = got.iter().cloned().collect();
                let missing: Vec<String> = filtered.difference(&got_set).cloned().collect();
                let extra: Vec<String> = if partial { vec![] } else { got_set.difference(&filtered).cloned().collect() };
                if !missing.is_empty() || !extra.is_empty() {
                    findings.push(PlanFinding {
                        severity: "error".into(),
                        code: "netlist-mismatch".into(),
                        block: None,
                        message: format!("net {enet}: missing {missing:?}, extra {extra:?}"),
                    });
                }
            } else {
                findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "netlist-missing".into(),
                    block: None,
                    message: format!("expected net {enet} is missing from plan"),
                });
            }
        }
        if !partial {
            let exp_named: BTreeSet<&str> = exp.keys().filter(|k| !k.starts_with("_anon_")).map(|s| s.as_str()).collect();
            for got_net in net_map.keys() {
                if !got_net.starts_with("Net-(") && !exp_named.contains(got_net.as_str()) {
                    findings.push(PlanFinding {
                        severity: "error".into(),
                        code: "netlist-extra".into(),
                        block: None,
                        message: format!("unexpected net {got_net} in plan"),
                    });
                }
            }
        }
    }

    // Pack blocks into rows on paper (A4 -> A3 -> A2 if paper == "auto").
    let candidates: Vec<&str> = if plan.paper.eq_ignore_ascii_case("auto") {
        vec!["A4", "A3", "A2"]
    } else {
        vec![plan.paper.as_str()]
    };
    let mut chosen_paper = "A3".to_string();
    let mut packed_ok = false;
    let gap = 4i32;
    let margin_x = 12i32;
    let margin_y = 12i32;

    for &cand in &candidates {
        let Some((pw, ph)) = paper_size_units(cand) else {
            findings.push(PlanFinding {
                severity: "error".into(),
                code: "bad-paper".into(),
                block: None,
                message: format!("unknown paper {cand:?}; use auto, A4, A3 or A2"),
            });
            break;
        };
        let mut x = margin_x;
        let mut y = margin_y;
        let mut row_h = 0i32;
        let mut fits = true;
        let mut origins = Vec::with_capacity(resolved_blocks.len());
        for rb in &resolved_blocks {
            if x > margin_x && x + rb.size_u.0 > pw - margin_x {
                x = margin_x;
                y += row_h + gap;
                row_h = 0;
            }
            if x + rb.size_u.0 > pw - margin_x || y + rb.size_u.1 > ph - margin_y {
                fits = false;
                break;
            }
            // Place block so its min_u maps to (x, y), snapped to even grid (100 mil).
            let ox = ((x - rb.min_u.0 + 1) / 2) * 2;
            let oy = ((y - rb.min_u.1 + 1) / 2) * 2;
            origins.push((ox, oy));
            x += rb.size_u.0 + gap;
            row_h = row_h.max(rb.size_u.1);
        }
        if fits {
            chosen_paper = cand.to_string();
            for (rb, orig) in resolved_blocks.iter_mut().zip(origins) {
                rb.origin_u = orig;
            }
            packed_ok = true;
            break;
        }
    }
    if !packed_ok {
        let sizes: Vec<String> = resolved_blocks.iter().map(|b| format!("{} ({}x{})", b.title, b.size_u.0, b.size_u.1)).collect();
        findings.push(PlanFinding {
            severity: "error".into(),
            code: "no-room".into(),
            block: None,
            message: format!("blocks do not fit on {}: {}", plan.paper, sizes.join(", ")),
        });
    }

    let global_nets: BTreeSet<String> = net_blocks
        .iter()
        .filter(|(_, bs)| bs.len() >= 2)
        .map(|(n, _)| n.clone())
        .collect();

    let blocks_out: Vec<BlockLayout> = resolved_blocks
        .iter()
        .map(|b| BlockLayout {
            title: b.title.clone(),
            origin_units: [b.origin_u.0, b.origin_u.1],
            size_units: [b.size_u.0, b.size_u.1],
        })
        .collect();

    let rep = SchCheckReport {
        clean: findings.is_empty(),
        paper: chosen_paper,
        part_count: seen_refs.len(),
        net_count: net_map.len(),
        blocks: blocks_out,
        findings,
        advice,
        nets: net_map,
        written: None,
        erc_errors: None,
        erc_warnings: None,
    };
    Ok((rep, resolved_blocks, global_nets))
}

fn uuid_n(n: &mut u64) -> String {
    *n += 1;
    format!("00000000-0000-4000-8000-{:012x}", *n)
}

fn escape_q(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Emit a complete KiCad 10 `.kicad_sch` from a checked plan.
fn render_kicad_sch(plan: &Plan, paper: &str, blocks: &[ResolvedBlock], global_nets: &BTreeSet<String>, project_name: &str) -> String {
    let mut uid = 1u64;
    let root_uuid = "00000000-0000-4000-8000-000000000001";
    let mut out = format!(
        "(kicad_sch (version 20250114) (generator \"pcb\") (generator_version \"{}\") (uuid {root_uuid}) (paper \"{paper}\")\n",
        env!("CARGO_PKG_VERSION")
    );
    // Title block.
    out.push_str(&format!("  (title_block\n    (title \"{}\")\n", escape_q(&plan.title)));
    if !plan.rev.is_empty() {
        out.push_str(&format!("    (rev \"{}\")\n", escape_q(&plan.rev)));
    }
    if !plan.company.is_empty() {
        out.push_str(&format!("    (company \"{}\")\n", escape_q(&plan.company)));
    }
    for (i, c) in plan.comments.iter().take(9).enumerate() {
        out.push_str(&format!("    (comment {} \"{}\")\n", i + 1, escape_q(c)));
    }
    out.push_str("  )\n");

    // Collect unique library symbols, power symbols, and PWR_FLAG.
    let mut lib_syms: BTreeMap<String, String> = BTreeMap::new();
    let mut pwr_nets: BTreeSet<String> = BTreeSet::new();
    let mut need_flag = false;
    for b in blocks {
        for (_, sym, _) in &b.parts {
            lib_syms.entry(sym.lib_id.clone()).or_insert_with(|| sym.raw_sexpr.clone());
        }
        for (_, net) in &b.powers {
            pwr_nets.insert(net.clone());
        }
        if !b.flags.is_empty() {
            need_flag = true;
        }
    }
    out.push_str("  (lib_symbols\n");
    for raw in lib_syms.values() {
        out.push_str("    ");
        out.push_str(raw);
        out.push('\n');
    }
    for net in &pwr_nets {
        out.push_str("    ");
        out.push_str(&power_symbol_sexpr(net));
        out.push('\n');
    }
    if need_flag {
        out.push_str("    ");
        out.push_str(pwr_flag_symbol_sexpr());
        out.push('\n');
    }
    out.push_str("  )\n");

    // Helper: pick wire color from netclasses when a block has matching labels/powers.
    let net_color = |net: &str| -> Option<(u8, u8, u8, f64)> {
        for nc in &plan.netclasses {
            if nc.nets.iter().any(|p| wildcard_match(p, net)) {
                return Some(color_rgba(&nc.color));
            }
        }
        None
    };

    let mut pwr_idx = 0usize;
    let mut flg_idx = 0usize;

    for blk in blocks {
        let (ox, oy) = blk.origin_u;
        let x0 = units_to_mm(ox + blk.min_u.0);
        let y0 = units_to_mm(oy + blk.min_u.1);
        let x1 = units_to_mm(ox + blk.min_u.0 + blk.size_u.0);
        let y1 = units_to_mm(oy + blk.min_u.1 + blk.size_u.1);
        let (r, g, b, _) = color_rgba(blk.color.as_deref().unwrap_or("grey"));

        // Block box and title banner.
        out.push_str(&format!(
            "  (rectangle (start {x0} {y0}) (end {x1} {y1}) (stroke (width 0.254) (type dash) (color {r} {g} {b} 0.7)) (fill (type color) (color {r} {g} {b} 0.05)) (uuid {}))\n",
            uuid_n(&mut uid)
        ));
        out.push_str(&format!(
            "  (text \"{}\" (exclude_from_sim no) (at {} {} 0) (effects (font (size 2.0 2.0) (bold yes) (color {r} {g} {b} 1)) (justify left top)) (uuid {}))\n",
            escape_q(&blk.title),
            x0 + 1.27,
            y0 + 1.0,
            uuid_n(&mut uid)
        ));

        // Wires & automatic junction dots where 3+ wire endpoints/T-joins meet.
        let mut pt_degree: BTreeMap<(i32, i32), usize> = BTreeMap::new();
        for &(a, c) in &blk.wire_segs {
            *pt_degree.entry(a).or_insert(0) += 1;
            *pt_degree.entry(c).or_insert(0) += 1;
            let (ax, ay) = (units_to_mm(ox + a.0), units_to_mm(oy + a.1));
            let (cx, cy) = (units_to_mm(ox + c.0), units_to_mm(oy + c.1));
            out.push_str(&format!(
                "  (wire (pts (xy {ax} {ay}) (xy {cx} {cy})) (stroke (width 0) (type default)) (uuid {}))\n",
                uuid_n(&mut uid)
            ));
        }
        // Add T-junction count for wire endpoints landing inside another segment.
        for &(a, c) in &blk.wire_segs {
            for pt in [a, c] {
                for &(s0, s1) in &blk.wire_segs {
                    if pt != s0 && pt != s1 && point_on_ortho_seg(pt, s0, s1) {
                        *pt_degree.entry(pt).or_insert(0) += 2;
                    }
                }
            }
        }
        for (pt, deg) in pt_degree {
            if deg >= 3 {
                out.push_str(&format!(
                    "  (junction (at {} {}) (diameter 0) (color 0 0 0 0) (uuid {}))\n",
                    units_to_mm(ox + pt.0),
                    units_to_mm(oy + pt.1),
                    uuid_n(&mut uid)
                ));
            }
        }

        // Part symbol instances.
        for (part, sym, pins) in &blk.parts {
            let px = units_to_mm(ox + part.at[0]);
            let py = units_to_mm(oy + part.at[1]);
            let fp = part.fp.as_deref().filter(|s| !s.is_empty()).unwrap_or(&sym.default_fp);
            let lcsc = part.lcsc.as_deref().filter(|s| !s.is_empty()).unwrap_or(&sym.default_lcsc);
            let dnp = if part.dnp { "yes" } else { "no" };
            let in_bom = if part.dnp { "no" } else { "yes" };
            out.push_str(&format!(
                "  (symbol (lib_id \"{}\") (at {px} {py} {}) (unit 1) (exclude_from_sim no) (in_bom {in_bom}) (on_board yes) (dnp {dnp}) (uuid {})\n",
                escape_q(&sym.lib_id),
                part.rot.rem_euclid(360),
                uuid_n(&mut uid)
            ));
            out.push_str(&format!(
                "    (property \"Reference\" \"{}\" (at {px} {} 0) (effects (font (size 1.27 1.27))))\n",
                escape_q(&part.reference),
                py - 3.81
            ));
            out.push_str(&format!(
                "    (property \"Value\" \"{}\" (at {px} {} 0) (effects (font (size 1.27 1.27))))\n",
                escape_q(&part.value),
                py - 2.032
            ));
            out.push_str(&format!(
                "    (property \"Footprint\" \"{}\" (at {px} {py} 0) (effects (font (size 1.27 1.27)) (hide yes)))\n",
                escape_q(fp)
            ));
            if !lcsc.is_empty() {
                out.push_str(&format!(
                    "    (property \"LCSC\" \"{}\" (at {px} {py} 0) (effects (font (size 1.27 1.27)) (hide yes)))\n",
                    escape_q(lcsc)
                ));
            }
            if let Some(ref mpn) = part.mpn {
                out.push_str(&format!(
                    "    (property \"MPN\" \"{}\" (at {px} {py} 0) (effects (font (size 1.27 1.27)) (hide yes)))\n",
                    escape_q(mpn)
                ));
            }
            for (fk, fv) in &part.fields {
                out.push_str(&format!(
                    "    (property \"{}\" \"{}\" (at {px} {py} 0) (effects (font (size 1.27 1.27)) (hide yes)))\n",
                    escape_q(fk),
                    escape_q(fv)
                ));
            }
            for p in pins {
                out.push_str(&format!("    (pin \"{}\" (uuid {}))\n", escape_q(&p.number), uuid_n(&mut uid)));
            }
            out.push_str(&format!(
                "    (instances (project \"{}\" (path \"/{root_uuid}\" (reference \"{}\") (unit 1))))\n  )\n",
                escape_q(project_name),
                escape_q(&part.reference)
            ));
        }

        // Power symbols (rails UP, ground DOWN).
        for (pt, net) in &blk.powers {
            pwr_idx += 1;
            let pref = format!("#PWR{pwr_idx:02}");
            let px = units_to_mm(ox + pt.0);
            let py = units_to_mm(oy + pt.1);
            let vy = if is_ground_or_negative(net) { py + 3.81 } else { py - 3.556 };
            out.push_str(&format!(
                "  (symbol (lib_id \"power:{}\") (at {px} {py} 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid {})\n",
                escape_q(net),
                uuid_n(&mut uid)
            ));
            out.push_str(&format!("    (property \"Reference\" \"{pref}\" (at {px} {py} 0) (effects (font (size 1.27 1.27)) (hide yes)))\n"));
            out.push_str(&format!("    (property \"Value\" \"{}\" (at {px} {vy} 0) (effects (font (size 1.27 1.27))))\n", escape_q(net)));
            out.push_str(&format!("    (pin \"1\" (uuid {}))\n", uuid_n(&mut uid)));
            out.push_str(&format!(
                "    (instances (project \"{}\" (path \"/{root_uuid}\" (reference \"{pref}\") (unit 1))))\n  )\n",
                escape_q(project_name)
            ));
        }

        // PWR_FLAG symbols.
        for pt in &blk.flags {
            flg_idx += 1;
            let fref = format!("#FLG{flg_idx:02}");
            let px = units_to_mm(ox + pt.0);
            let py = units_to_mm(oy + pt.1);
            out.push_str(&format!(
                "  (symbol (lib_id \"power:PWR_FLAG\") (at {px} {py} 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid {})\n",
                uuid_n(&mut uid)
            ));
            out.push_str(&format!("    (property \"Reference\" \"{fref}\" (at {px} {py} 0) (effects (font (size 1.27 1.27)) (hide yes)))\n"));
            out.push_str(&format!("    (property \"Value\" \"PWR_FLAG\" (at {px} {} 0) (effects (font (size 1.27 1.27))))\n", py - 3.81));
            out.push_str(&format!("    (pin \"1\" (uuid {}))\n", uuid_n(&mut uid)));
            out.push_str(&format!(
                "    (instances (project \"{}\" (path \"/{root_uuid}\" (reference \"{fref}\") (unit 1))))\n  )\n",
                escape_q(project_name)
            ));
        }

        // Labels (global if net appears in >= 2 blocks, else local).
        for (pt, net, dir) in &blk.labels {
            let px = units_to_mm(ox + pt.0);
            let py = units_to_mm(oy + pt.1);
            let (ang, just) = match dir.as_str() {
                "left" => (180, "right"),
                "top" | "up" => (90, "left"),
                "bottom" | "down" => (270, "right"),
                _ => (0, "left"),
            };
            let color_frag = net_color(net)
                .map(|(cr, cg, cb, _)| format!(" (color {cr} {cg} {cb} 1)"))
                .unwrap_or_default();
            if global_nets.contains(net) {
                out.push_str(&format!(
                    "  (global_label \"{}\" (shape passive) (at {px} {py} {ang}) (effects (font (size 1.27 1.27){color_frag}) (justify {just})) (uuid {}))\n",
                    escape_q(net),
                    uuid_n(&mut uid)
                ));
            } else {
                out.push_str(&format!(
                    "  (label \"{}\" (at {px} {py} {ang}) (effects (font (size 1.27 1.27){color_frag}) (justify {just})) (uuid {}))\n",
                    escape_q(net),
                    uuid_n(&mut uid)
                ));
            }
        }

        // No-connects.
        for pt in &blk.ncs {
            out.push_str(&format!(
                "  (no_connect (at {} {}) (uuid {}))\n",
                units_to_mm(ox + pt.0),
                units_to_mm(oy + pt.1),
                uuid_n(&mut uid)
            ));
        }
    }

    // Netclass colour legend & notes block at the bottom-left of the sheet.
    let mut foot_y = blocks
        .iter()
        .map(|b| b.origin_u.1 + b.min_u.1 + b.size_u.1)
        .max()
        .unwrap_or(20)
        + 4;
    if !plan.netclasses.is_empty() {
        let legend: Vec<String> = plan.netclasses.iter().map(|nc| format!("{} ({}): {}", nc.name, nc.color, nc.nets.join(", "))).collect();
        out.push_str(&format!(
            "  (text \"NET CLASSES:\\n{}\" (exclude_from_sim no) (at {} {} 0) (effects (font (size 1.27 1.27)) (justify left top)) (uuid {}))\n",
            escape_q(&legend.join("\\n")),
            units_to_mm(12),
            units_to_mm(foot_y),
            uuid_n(&mut uid)
        ));
        foot_y += (plan.netclasses.len() as i32) * 2 + 4;
    }
    if !plan.notes.is_empty() {
        let text = plan.notes.join("\\n");
        out.push_str(&format!(
            "  (text \"NOTES:\\n{}\" (exclude_from_sim no) (at {} {} 0) (effects (font (size 1.27 1.27)) (justify left top)) (uuid {}))\n",
            escape_q(&text),
            units_to_mm(12),
            units_to_mm(foot_y),
            uuid_n(&mut uid)
        ));
    }

    out.push_str("  (sheet_instances (path \"/\" (page \"1\")))\n  (embedded_fonts no)\n)\n");
    out
}

// --- public commands

pub fn cmd_pins(lib_path: &Path, symbol_filter: Option<&str>, rot: i32) -> Result<Vec<SymbolPinsReport>> {
    if rot.rem_euclid(90) != 0 {
        return Err(refused("usage", "--rot must be a multiple of 90"));
    }
    let nick = lib_path.file_stem().and_then(|s| s.to_str()).unwrap_or("jlc");
    let map = load_sym_lib(lib_path, nick)?;
    let mut out = vec![];
    for (id, def) in map {
        if let Some(f) = symbol_filter {
            let bare = id.split(':').nth(1).unwrap_or(&id);
            if id != f && bare != f && !id.contains(f) {
                continue;
            }
        }
        let tb = transform_box(def.body_units, rot);
        out.push(SymbolPinsReport {
            lib_id: id,
            rot_deg: rot.rem_euclid(360),
            body_units: [tb.0, tb.1, tb.2, tb.3],
            pins: transform_pins(&def.pins, rot),
        });
    }
    if out.is_empty() {
        return Err(refused("usage", format!("no matching symbol found in {}", lib_path.display())));
    }
    Ok(out)
}

pub fn cmd_check(plan_path: &Path, extra_libs: &[String], expect_path: Option<&Path>, partial: bool) -> Result<SchCheckReport> {
    let raw = std::fs::read_to_string(plan_path).with_context(|| format!("reading {}", plan_path.display()))?;
    let plan: Plan = serde_json::from_str(&raw).map_err(|e| refused("config", format!("{}: {e}", plan_path.display())))?;
    let expect = match expect_path {
        Some(p) => Some(parse_expected_netlist(&std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?)?),
        None => None,
    };
    let (rep, _, _) = check_and_resolve(plan_path, &plan, extra_libs, expect.as_ref(), partial)?;
    Ok(rep)
}

pub fn cmd_build(
    plan_path: &Path,
    out_path: &Path,
    extra_libs: &[String],
    expect_path: Option<&Path>,
    run_erc: bool,
    work: &Path,
) -> Result<SchCheckReport> {
    let raw = std::fs::read_to_string(plan_path).with_context(|| format!("reading {}", plan_path.display()))?;
    let plan: Plan = serde_json::from_str(&raw).map_err(|e| refused("config", format!("{}: {e}", plan_path.display())))?;
    let expect = match expect_path {
        Some(p) => Some(parse_expected_netlist(&std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?)?),
        None => None,
    };
    let (mut rep, blocks, global_nets) = check_and_resolve(plan_path, &plan, extra_libs, expect.as_ref(), false)?;
    if !rep.clean {
        return Ok(rep);
    }
    let proj_name = out_path.file_stem().and_then(|s| s.to_str()).unwrap_or("board");
    let sch_text = render_kicad_sch(&plan, &rep.paper, &blocks, &global_nets, proj_name);
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out_path, &sch_text)?;
    rep.written = Some(out_path.to_string_lossy().to_string());

    if run_erc {
        crate::gate::make_work(work)?;
        let erc_rep = crate::erc::run(out_path, work)?;
        let err_n: usize = erc_rep.errors.values().map(|(n, _)| *n).sum();
        let warn_n: usize = erc_rep.warnings.values().sum();
        rep.erc_errors = Some(err_n);
        rep.erc_warnings = Some(warn_n);
        if err_n > 0 {
            for (k, (n, sample)) in &erc_rep.errors {
                rep.findings.push(PlanFinding {
                    severity: "error".into(),
                    code: "kicad-erc".into(),
                    block: None,
                    message: format!("kicad-cli ERC error: {k} ({n}): {sample}"),
                });
            }
            rep.clean = false;
        }
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_plan_check_verifies_netlist_and_catches_errors() {
        let plan_json = r#"{
          "paper": "auto",
          "title": "LED Test",
          "rev": "0.1.0",
          "blocks": [
            {
              "title": "Indicator",
              "color": "green",
              "parts": [
                {"ref": "R1", "lib": "Device:R_Small", "value": "1k", "at": [0, 0], "fp": "jlc:R0603", "lcsc": "C21190"},
                {"ref": "D1", "lib": "Device:LED_Small", "value": "red", "at": [0, 8], "fp": "jlc:LED0603", "lcsc": "C2286"}
              ],
              "wires": [["R1.2", "D1.1"]],
              "power": [
                {"pin": "R1.1", "net": "+3V3"},
                {"pin": "D1.2", "net": "GND"}
              ],
              "flags": [
                {"pin": "R1.1"},
                {"pin": "D1.2"}
              ]
            }
          ],
          "notes": ["1. Indicator LED driven from +3V3."]
        }"#;
        let plan: Plan = serde_json::from_str(plan_json).unwrap();
        let expect = parse_expected_netlist("+3V3: R1.1\nGND: D1.2\n-: R1.2 D1.1\n").unwrap();
        let (rep, blocks, globals) = check_and_resolve(Path::new("plan.json"), &plan, &[], Some(&expect), false).unwrap();
        assert!(rep.clean, "expected clean plan, got {:?}", rep.findings);
        assert_eq!(rep.paper, "A4");
        assert_eq!(rep.part_count, 2);
        let sch = render_kicad_sch(&plan, &rep.paper, &blocks, &globals, "led-test");
        assert!(sch.contains("(kicad_sch"));
        assert!(sch.contains("power:+3V3"));
        assert!(sch.contains("power:GND"));
        assert!(sch.contains("Device:R_Small"));

        // Mismatched expected netlist must fail cleanly.
        let bad_expect = parse_expected_netlist("+5V: R1.1\nGND: D1.2\n").unwrap();
        let (bad_rep, _, _) = check_and_resolve(Path::new("plan.json"), &plan, &[], Some(&bad_expect), false).unwrap();
        assert!(!bad_rep.clean);
        assert!(bad_rep.findings.iter().any(|f| f.code == "netlist-missing"));
    }
}
