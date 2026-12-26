//! Circuit checks over the netlist, run by `pcb check` as check `circuit`: faults a schematic can carry through ERC
//! and DRC and that stop a board working. Each is a rule of thumb that reads reference prefixes, pin names and net
//! names, so each finding can be waived with the reason it does not apply.
//!
//! - **decoupling:** a supply pin of an IC (reference `U` or `IC`) on a net with no capacitor to ground.
//! - **usb-cc:** a USB-C receptacle's CC1 or CC2 with neither a resistor nor a controller on it, the two tied
//!   together, or a pull-down that is not 5.1 kΩ. Without its own 5.1 kΩ on each, a USB-C source supplies no power.
//! - **i2c-pullup:** an I2C net (SDA or SCL by pin or net name) with no resistor to a supply.
//! - **crystal-load:** a crystal (reference `Y`) terminal with no capacitor to ground.
//! - **led-resistor:** a two-pin LED with no resistor on either terminal.
//! - **led-current** (0.9.0): an LED whose series resistor passes more than 20 mA from a rail of known voltage.
//! - **enable-floating** (0.9.0): an IC's enable or shutdown pin connected to nothing that sets its level.
//! - **feedback** (0.9.0): a regulator's feedback divider that is half missing, or that does not set the voltage
//!   the output net has.
//!
//! Source: the comparison with Copper's design review (14 Nov 2026), which lists these among the faults agents
//! leave in schematics.

use crate::netlist::{Comp, Netlist};
use std::collections::{BTreeMap, BTreeSet};

/// What the project file says of the circuit that the netlist does not.
#[derive(Default)]
pub struct Stated {
    /// A rail's voltage by net name (`[nets.<NET>] voltage_v`); its name is read when it has none here.
    pub volts: BTreeMap<String, f64>,
    /// A regulator's feedback reference voltage by LCSC code (`[parts.<LCSC>] vref_v`).
    pub vref: BTreeMap<String, f64>,
}

/// The current an indicator LED is held to, and the least voltage one drops (red). Most 0603 and 0805 indicator
/// LEDs are rated 20 mA continuous.
const LED_MAX_A: f64 = 0.020;
const LED_DROP_V: f64 = 1.8;
/// The reference voltages regulators regulate their feedback pin to: 0.5 V to 1.25 V covers the common ones.
const VREF_RANGE: (f64, f64) = (0.4, 1.3);
/// How far a divider's output may be from the rail's voltage.
const FEEDBACK_TOL: f64 = 0.05;

pub struct Fault {
    /// `<kind> <reference> [<net or pin>]`: what a waiver names.
    pub item: String,
    pub message: String,
}

fn prefix(reference: &str) -> &str {
    let end = reference.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(reference.len());
    &reference[..end]
}

fn is(c: &str, kinds: &[&str]) -> bool {
    kinds.iter().any(|k| prefix(c).eq_ignore_ascii_case(k))
}

/// The tokens of a pin or net name: runs of letters and digits, upper case.
fn tokens(name: &str) -> Vec<String> {
    name.to_ascii_uppercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).map(String::from).collect()
}

/// A net's own name: the last part of a hierarchical path (`/sensors/SDA` is `SDA`).
fn leaf(net: &str) -> &str {
    net.rsplit('/').next().unwrap_or(net)
}

pub fn is_ground(net: &str) -> bool {
    tokens(leaf(net)).iter().any(|t| t.contains("GND") || matches!(t.as_str(), "VSS" | "VSSA" | "VSSD" | "0V" | "EARTH"))
}

/// A supply by its name: `+3V3`, `VCC`, `VBUS`, `5V` and the like.
fn rail_name(net: &str) -> bool {
    let n = leaf(net);
    if n.starts_with('+') {
        return true;
    }
    let t = tokens(n);
    // an enable, a detect or a sense line of a supply is a signal
    if t.iter().any(|x| matches!(x.as_str(), "EN" | "DET" | "SENSE" | "GOOD" | "OK" | "PG" | "FLT" | "FAULT")) {
        return false;
    }
    t.iter().any(|t| {
        let volts = |t: &str| {
            let d: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
            !d.is_empty() && t.contains('V') && t.chars().all(|c| c.is_ascii_digit() || c == 'V')
        };
        volts(t) || ["VCC", "VDD", "VBUS", "VBAT", "VIN", "VSYS", "VOUT", "AVDD", "DVDD", "VDDA", "VDDIO", "VREF"].iter().any(|k| t.starts_with(k))
    })
}

/// Volts from a rail's name: `3V3`, `+3.3V`, `5V`, `1V8`, `V5`, `V3V3`, `VBUS` (5). None when the name gives none
/// (`VBAT`, `V33`, `V12`, `3_3V`, `-5V`), or the net is not a supply by its name.
pub fn name_volts(net: &str) -> Option<f64> {
    if !rail_name(net) {
        return None;
    }
    let n = leaf(net).to_ascii_uppercase();
    // a negative rail is not judged (review 25, 4)
    if n.starts_with('-') {
        return None;
    }
    let c: Vec<char> = n.chars().collect();
    let digits = |i: usize| -> usize { c[i..].iter().take_while(|x| x.is_ascii_digit()).count() };
    let mut i = 0;
    while i < c.len() {
        let d = digits(i);
        if d > 0 {
            // 3.3V, 5V, 3V3
            let mut j = i + d;
            let mut frac = String::new();
            let dotted = j + 1 < c.len() && c[j] == '.' && digits(j + 1) > 0;
            if dotted {
                let f = digits(j + 1);
                frac = c[j + 1..j + 1 + f].iter().collect();
                j += 1 + f;
            }
            if j < c.len() && c[j] == 'V' {
                // 3_3V may be 3.3 V or the third 3 V rail: no reading (review 25, 4)
                if i >= 2 && c[i - 1] == '_' && c[i - 2].is_ascii_digit() {
                    return None;
                }
                if !dotted {
                    let f = digits(j + 1);
                    frac = c[j + 1..j + 1 + f].iter().collect();
                }
                let whole: String = c[i..i + d].iter().collect();
                return format!("{whole}.{}", if frac.is_empty() { "0" } else { &frac }).parse().ok();
            }
            i = j.max(i + d);
        } else {
            i += 1;
        }
    }
    // V5 alone among the bare V<digits> names: where V33 is 3.3 V, V12 is 1.2 V and V15 1.5 V (review 25, 4)
    let t = tokens(&n);
    if let Some(i) = t.iter().position(|x| x == "V5")
        && !t.get(i + 1).is_some_and(|x| x.chars().all(|c| c.is_ascii_digit())) {
        return Some(5.0);
    }
    t.iter().any(|t| t == "VBUS").then_some(5.0)
}

/// A pin name's words without the pin number some symbols put after it (`EN_1`, `FB_4`), and without the digits
/// that number a channel (`EN2`, `FB1`).
fn pin_words(function: &str) -> Vec<String> {
    tokens(function).into_iter().filter(|t| !t.chars().all(|c| c.is_ascii_digit())).map(|t| t.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()).collect()
}

/// A supply pin by its name, for netlists that give no pin type. `VIN`, `PVIN` and `AVIN` are a regulator's
/// input (0.12.0: `pcb symbol` types every pin passive, so a TPS54331's VIN was read as no supply and neither its
/// capacitor nor its loop was judged). `VIN+`, `VIN-`, `VINP` and `VINN` are an amplifier's inputs and stay out.
fn supply_pin(function: &str) -> bool {
    let up = function.to_ascii_uppercase();
    let t = tokens(function);
    // an amplifier's or a sense input, however it is written: a sign after VIN and its channel digit (`VIN+`,
    // `VIN1-`, `VIN(+)`, a Unicode minus), or a word after it that says so (`VIN_P`, `VIN_N`, `VIN_SNS`); a pin
    // number after it (`VIN_2`) is no such word (review 28, 3)
    let signed = up.find("VIN").is_some_and(|i| up[i + 3..].trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(['+', '-', '(', '\u{2212}', '\u{2013}']));
    let sense = t.iter().any(|x| matches!(x.as_str(), "P" | "N" | "SNS" | "SENSE" | "POS" | "NEG"));
    let input = |x: &str| ["VIN", "PVIN", "AVIN"].iter().any(|k| x.strip_prefix(k).is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))) && !signed && !sense;
    t.iter().any(|x| ["VCC", "VDD", "AVDD", "DVDD", "VDDA", "VDDIO", "VBAT", "IOVDD", "VCCIO"].iter().any(|k| x.starts_with(k)) || input(x))
}

/// A regulator's or a reference's output pin, by KiCad's pin type or, where a netlist gives none, by name (`VOUT`,
/// `Vout`, `VREG_VOUT`, `OUT`, `VO`).
pub fn output_pin(function: &str, pintype: &str) -> bool {
    pintype == "power_out" || (pintype.is_empty() || pintype == "passive") && tokens(function).iter().any(|t| matches!(t.trim_end_matches(|c: char| c.is_ascii_digit()), "VOUT" | "OUT" | "VO" | "OUTPUT"))
}

/// Ohms from a resistor's value: `5.1k`, `5k1`, `5.1 kΩ`, `5100`, `4R7`, `0R`.
pub fn ohms(value: &str) -> Option<f64> {
    let mut words = value.split_whitespace();
    let mut v = words.next()?.to_string();
    // "5.1 kΩ": the unit is its own word
    if let Some(w) = words.next()
        && w.chars().next().is_some_and(|c| matches!(c, 'R' | 'r' | 'k' | 'K' | 'M' | 'm' | '\u{2126}' | '\u{3a9}')) {
        v.push_str(w);
    }
    let lower = v.to_lowercase();
    for unit in ["ohms", "ohm", "ω"] {
        if lower.ends_with(unit) {
            v.truncate(v.len() - v.chars().rev().take(unit.chars().count()).map(char::len_utf8).sum::<usize>());
            break;
        }
    }
    let mult = |c: char| match c {
        'R' | 'r' => Some(1.0),
        'k' | 'K' => Some(1e3),
        'M' => Some(1e6),
        'm' => Some(1e-3),
        _ => None,
    };
    if let Some(i) = v.find(|c: char| mult(c).is_some()) {
        let m = mult(v[i..].chars().next()?)?;
        let (a, b) = (&v[..i], &v[i + 1..]);
        if a.is_empty() && b.is_empty() {
            return None;
        }
        // 5k1 is 5.1k; 5.1k has nothing after the letter
        let num: f64 = if b.is_empty() { a.parse().ok()? } else { format!("{}.{}", if a.is_empty() { "0" } else { a }, b).parse().ok()? };
        return Some(num * m);
    }
    v.parse().ok()
}

/// An IC's supply net and the capacitors on it that go to ground: what a decoupling loop is measured between.
pub struct Decap {
    pub ic: String,
    pub net: String,
    /// The IC's supply pins on the net.
    pub ic_pins: Vec<String>,
    /// The IC's pins on ground nets, as (pin, net).
    pub ground_pins: Vec<(String, String)>,
    /// (capacitor, its pin on the supply net, its pin on ground, the ground net).
    pub caps: Vec<(String, String, String, String)>,
}

/// Every IC supply net with a capacitor to ground on the net itself, by the `decoupling` rule's reading of the
/// netlist.
pub fn decoupling_pairs(n: &Netlist) -> Vec<Decap> {
    let mut pins: BTreeMap<&str, Vec<(&str, &str, &str, &str)>> = BTreeMap::new();
    for net in &n.nets {
        for x in &net.nodes {
            pins.entry(x.reference.as_str()).or_default().push((&x.pin, &x.function, &x.pintype, &net.name));
        }
    }
    let mut out = vec![];
    for c in n.comps.iter().filter(|c| is(&c.reference, &["U", "IC"])) {
        let Some(ps) = pins.get(c.reference.as_str()) else { continue };
        let is_supply = |q: &(&str, &str, &str, &str)| (q.2 == "power_in" || (q.2.is_empty() || q.2 == "passive") && supply_pin(q.1)) && !is_ground(q.3);
        let supply: BTreeSet<&str> = ps.iter().filter(|q| is_supply(q)).map(|q| q.3).collect();
        let ground_pins: Vec<(String, String)> = ps.iter().filter(|q| is_ground(q.3)).map(|q| (q.0.to_string(), q.3.to_string())).collect();
        for net in supply {
            let caps: Vec<(String, String, String, String)> = pins
                .iter()
                .filter(|(r, v)| is(r, &["C"]) && v.len() == 2 && v.iter().any(|q| q.3 == net) && v.iter().any(|q| is_ground(q.3)))
                .map(|(r, v)| {
                    let (s, g) = (v.iter().find(|q| q.3 == net).unwrap(), v.iter().find(|q| is_ground(q.3)).unwrap());
                    (r.to_string(), s.0.to_string(), g.0.to_string(), g.3.to_string())
                })
                .collect();
            if !caps.is_empty() {
                out.push(Decap { ic: c.reference.clone(), net: net.to_string(), // the pins that make it a supply net: an enable or strap pin tied to the rail has no loop of its own (review 27, 3)
                    ic_pins: ps.iter().filter(|q| q.3 == net && is_supply(q)).map(|q| q.0.to_string()).collect(), ground_pins: ground_pins.clone(), caps });
            }
        }
    }
    out
}

#[cfg(test)]
pub fn run(n: &Netlist, stated: &Stated) -> Vec<Fault> {
    run_noting(n, stated).0
}

/// The findings, and what each rule found to judge, as the item a finding on it would carry (`decoupling U1 V5`,
/// `feedback U1 VSENSE`). A rule reads names, so a part named otherwise is passed over in silence; this list is
/// how `pcb check` shows what was read (0.12.0: a TPS54331's `VSENSE` and `VIN` were not, and nothing said so).
pub fn run_noting(n: &Netlist, stated: &Stated) -> (Vec<Fault>, Vec<String>) {
    let read = std::cell::RefCell::new(Vec::<String>::new());
    let note = |s: String| read.borrow_mut().push(s);
    let comp: BTreeMap<&str, &Comp> = n.comps.iter().map(|c| (c.reference.as_str(), c)).collect();
    // the pins of each part, as (pin, function, pintype, net); a net with one pin connects nothing
    let mut pins: BTreeMap<&str, Vec<(&str, &str, &str, &str)>> = BTreeMap::new();
    let mut members: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for net in &n.nets {
        for x in &net.nodes {
            pins.entry(x.reference.as_str()).or_default().push((&x.pin, &x.function, &x.pintype, &net.name));
            members.entry(net.name.as_str()).or_default().push((&x.reference, &x.pin));
        }
    }
    let empty = vec![];
    let on = |net: &str| members.get(net).unwrap_or(&empty);
    // the nets at the other pins of a two-pin part, seen from one net
    let other_nets = |reference: &str, net: &str| -> Vec<&str> { pins.get(reference).map(|v| v.iter().filter(|q| q.3 != net).map(|q| q.3).collect()).unwrap_or_default() };
    let is_rail = |net: &str| rail_name(net) || on(net).iter().any(|(r, p)| pins.get(r).is_some_and(|v| v.iter().any(|q| q.0 == *p && (q.2 == "power_in" || q.2 == "power_out"))));
    // parts of a kind on a net whose other pin is on a net the test takes
    let bridged = |net: &str, kinds: &[&str], to: &dyn Fn(&str) -> bool| -> Vec<&str> {
        let mut v: Vec<&str> = on(net).iter().filter(|(r, _)| is(r, kinds) && other_nets(r, net).iter().any(|o| to(o))).map(|(r, _)| *r).collect();
        v.sort();
        v.dedup();
        v
    };
    let single = |net: &str| on(net).len() <= 1;
    let volts = |net: &str| stated.volts.get(net).copied().or_else(|| name_volts(net));
    // a two-pin resistor's ohms and the net at its other pin, seen from one net
    let resistor = |r: &str, net: &str| -> Option<(f64, &str)> {
        let ps = pins.get(r)?;
        // a resistor marked DNP is an option left off the board: its value is not in the circuit (review 25, 3)
        if !is(r, &["R"]) || ps.len() != 2 || comp.get(r)?.flags().contains(&"dnp") {
            return None;
        }
        Some((ohms(&comp.get(r)?.value)?, ps.iter().find(|q| q.3 != net)?.3))
    };
    let show_ohms = |o: f64| if o >= 1e6 { format!("{} MΩ", o / 1e6) } else if o >= 1e3 { format!("{} kΩ", o / 1e3) } else { format!("{o} Ω") };
    // the nets one series part away: through a ferrite bead, an inductor, or a resistor (any, or only a link of
    // 1 Ω or less)
    let through = |net: &str, any_resistor: bool| -> Vec<&str> {
        on(net)
            .iter()
            .filter(|(r, _)| pins.get(r).is_some_and(|v| v.len() == 2) && (is(r, &["FB", "L"]) || is(r, &["R"]) && (any_resistor || comp.get(r).and_then(|c| ohms(&c.value)).is_some_and(|o| o <= 1.0))))
            .flat_map(|(r, _)| other_nets(r, net))
            .collect()
    };
    let mut out = vec![];
    let mut add = |kind: &str, reference: &str, rest: &str, message: String| {
        out.push(Fault { item: format!("{kind} {reference}{}{rest}", if rest.is_empty() { "" } else { " " }), message })
    };

    for c in &n.comps {
        let r = c.reference.as_str();
        let Some(ps) = pins.get(r) else { continue };

        // decoupling
        if is(r, &["U", "IC"]) {
            let nets: BTreeSet<&str> = ps.iter().filter(|q| (q.2 == "power_in" || (q.2.is_empty() || q.2 == "passive") && supply_pin(q.1)) && !is_ground(q.3) && !single(q.3)).map(|q| q.3).collect();
            for net in nets {
                note(format!("decoupling {r} {net}"));
                // the capacitor may sit on the far side of a bead or a 0 Ω link
                if bridged(net, &["C"], &is_ground).is_empty() && !through(net, false).iter().any(|far| !bridged(far, &["C"], &is_ground).is_empty()) {
                    add("decoupling", r, net, format!("{r} is supplied from {net}, which has no capacitor to ground; add a decoupling capacitor at its supply pin"));
                }
            }
        }

        // a USB-C receptacle's configuration pins
        if is(r, &["J", "P", "CN", "USB", "USBC", "X"]) {
            // the pin's name, or its first word: a schematic made from JLCPCB's symbols names pins `CC1_A5`
            // `CC2_EN` and `CC1101_GDO` are not configuration pins: the other words may only be pin numbers
            let cc_name = |f: &str| {
                let t = tokens(f);
                let pin_number = |x: &str| x.len() >= 2 && x.starts_with(['A', 'B']) && x[1..].chars().all(|c| c.is_ascii_digit());
                let cc: Vec<&String> = t.iter().filter(|x| *x == "CC1" || *x == "CC2").collect();
                (cc.len() == 1 && t.iter().all(|x| x == cc[0] || pin_number(x))).then(|| cc[0].clone())
            };
            let cc: Vec<(String, &str)> = ps.iter().filter_map(|q| Some((cc_name(q.1)?, q.3))).collect();
            let names: BTreeSet<String> = cc.iter().map(|q| q.0.clone()).collect();
            if names.len() == 2 {
                let nets: BTreeSet<&str> = cc.iter().map(|q| q.1).collect();
                for name in &names {
                    note(format!("usb-cc {r} {name}"));
                }
                if nets.len() == 1 && !single(nets.iter().next().unwrap()) {
                    add("usb-cc", r, "", format!("{r}'s CC1 and CC2 are tied together on {}; each needs its own 5.1 kΩ to ground, or a cable with an e-marker pulls both low and the source supplies nothing", nets.iter().next().unwrap()));
                } else {
                    for (name, net) in nets.iter().map(|net| (cc.iter().find(|q| q.1 == *net).unwrap().0.as_str(), *net)) {
                        // a controller on the net, or behind one series resistor
                        let has_ic = |x: &str| on(x).iter().any(|(o, _)| is(o, &["U", "IC", "Q"]));
                        let controller = has_ic(net) || through(net, true).iter().any(|far| !is_ground(far) && has_ic(far));
                        let down = bridged(net, &["R"], &is_ground);
                        let up = bridged(net, &["R"], &is_rail);
                        if controller || !up.is_empty() {
                            continue;
                        }
                        if down.is_empty() {
                            add("usb-cc", r, name, format!("{r}'s {name} has no 5.1 kΩ to ground and no controller on it; a USB-C source supplies no power to a device that does not pull CC down"));
                        } else if let Some(bad) = down.iter().find(|d| comp.get(*d).and_then(|x| ohms(&x.value)).is_some_and(|o| (o - 5100.0).abs() > 5100.0 * 0.06)) {
                            add("usb-cc", r, name, format!("{r}'s {name} is pulled down by {bad} ({}); a device's pull-down is 5.1 kΩ", comp[bad].value));
                        }
                    }
                }
            }
        }

        // a crystal's load capacitors
        if is(r, &["Y"]) {
            let powered = ps.iter().any(|q| q.2 == "power_in" || q.2 == "output" || q.2 == "power_out" || is_rail(q.3) && !is_ground(q.3));
            let nets: BTreeSet<&str> = ps.iter().filter(|q| !is_ground(q.3) && !single(q.3)).map(|q| q.3).collect();
            if !powered && nets.len() == 2 {
                note(format!("crystal-load {r}"));
                let bare: Vec<&str> = nets.into_iter().filter(|net| bridged(net, &["C"], &is_ground).is_empty()).collect();
                if !bare.is_empty() {
                    add("crystal-load", r, "", format!("crystal {r} has no load capacitor to ground on {}; without both it starts off frequency or not at all, unless the IC has them inside", bare.join(" and ")));
                }
            }
        }

        // an LED's series resistor: on a terminal that is neither ground nor a supply, where a resistor there is
        // in the LED's path. A resistor elsewhere on ground or the rail says nothing.
        let led = is(r, &["LED"]) || is(r, &["D"]) && (tokens(&c.value).iter().any(|t| t == "LED") || tokens(&c.footprint).iter().any(|t| t.starts_with("LED")));
        if led && ps.len() == 2 && ps.iter().all(|q| !single(q.3)) {
            // a resistor on a terminal, or further along a string of LEDs and diodes in series with it: one
            // resistor limits them all (0.10.0; the second and third LED of a string were reported). In series
            // means the net between two of them holds their two pins and nothing else: a second LED or a diode
            // branching off the terminal is another path, and its resistor is not this LED's (review 26, 4)
            let mut seen: BTreeSet<&str> = BTreeSet::new();
            let mut todo: Vec<&str> = ps.iter().map(|q| q.3).filter(|x| !is_ground(x) && !is_rail(x)).collect();
            let mut limited = false;
            while let Some(net) = todo.pop() {
                if !seen.insert(net) {
                    continue;
                }
                if on(net).iter().any(|(o, _)| is(o, &["R", "RN"])) {
                    limited = true;
                    break;
                }
                if on(net).len() == 2 {
                    for (o, _) in on(net).iter().filter(|(o, _)| !ps.iter().any(|q| q.3 == net) || *o != r).filter(|(o, _)| is(o, &["D", "LED"]) && pins.get(o).is_some_and(|v| v.len() == 2)) {
                        todo.extend(other_nets(o, net).into_iter().filter(|x| !is_ground(x) && !is_rail(x)));
                    }
                }
            }
            note(format!("led-resistor {r}"));
            if !limited {
                add("led-resistor", r, "", format!("LED {r} has no resistor in series on either terminal ({} and {}); add one, or waive it if a constant-current driver feeds it", ps[0].3, ps[1].3));
            }
        }
    }

    for c in &n.comps {
        let r = c.reference.as_str();
        let Some(ps) = pins.get(r) else { continue };

        // an LED's current through its resistor, where one end of the path is a rail of known voltage. The LED is
        // taken to drop 1.8 V, the least any visible one does, so the current is the most it can be. An infrared
        // LED is pulsed at more and is not judged.
        let led = is(r, &["LED"]) || is(r, &["D"]) && (tokens(&c.value).iter().any(|t| t == "LED") || tokens(&c.footprint).iter().any(|t| t.starts_with("LED")));
        let infrared = tokens(&c.value).iter().any(|t| matches!(t.as_str(), "IR" | "INFRARED" | "940NM" | "850NM") || t.strip_prefix("IR").is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())));
        let fitted = |o: &str| !comp.get(o).is_some_and(|x| x.flags().contains(&"dnp"));
        if led && !infrared && ps.len() == 2 && ps.iter().all(|q| !single(q.3)) {
            // the one resistor on a terminal that is neither ground nor a supply
            let series: Vec<(&str, f64, &str, &str)> = ps
                .iter()
                .filter(|q| !is_ground(q.3) && !is_rail(q.3))
                .flat_map(|q| on(q.3).iter().filter(|(o, _)| is(o, &["R"]) && fitted(o)).map(move |(o, _)| (*o, q.3)))
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|(o, net)| resistor(o, net).map(|(ohm, far)| (o, ohm, far, net)))
                .collect();
            // every fitted resistor on those terminals must read, or the one found is not the whole path
            let all_read = ps.iter().filter(|q| !is_ground(q.3) && !is_rail(q.3)).flat_map(|q| on(q.3).iter()).filter(|(o, _)| is(o, &["R", "RN"]) && fitted(o)).count() == series.len();
            if let ([(res, ohm, far, mid)], true) = (&series[..], all_read) {
                let (res, ohm, far, mid) = (*res, *ohm, *far, *mid);
                // the two ends of the path: the LED's other terminal and the resistor's far net. Ground is 0 V. An
                // end with no voltage must be one nothing else drops voltage into: a net with another diode or LED
                // on it is a string, or an optocoupler's input in series (review 25, 2)
                let other = ps.iter().find(|q| q.3 != mid).map(|q| q.3).unwrap_or("");
                let end = |x: &str| if is_ground(x) { Some(0.0) } else { volts(x) };
                let plain = |x: &str| !on(x).iter().any(|(o, _)| *o != r && *o != res && (is(o, &["D", "LED"]) || pins.get(o).is_some_and(|v| v.iter().any(|p| p.3 == x && tokens(p.1).iter().any(|t| matches!(t.as_str(), "A" | "K" | "ANODE" | "CATHODE"))))));
                let across = match (end(other), end(far)) {
                    (Some(a), Some(b)) => Some(((a - b).abs(), if a > b { other } else { far })),
                    (Some(a), None) if a > 0.0 && plain(far) => Some((a, other)),
                    (None, Some(b)) if b > 0.0 && plain(other) => Some((b, far)),
                    _ => None,
                };
                if let Some((v, rail)) = across
                    && ohm > 0.0 {
                    note(format!("led-current {r}"));
                    let amps = (v - LED_DROP_V) / ohm;
                    if amps > LED_MAX_A + 1e-9 {
                        add("led-current", r, "", format!("LED {r} gets about {:.1} mA from {rail} ({v} V across the path) through {res} ({}), taking {LED_DROP_V} V across the LED; an indicator LED is rated {:.0} mA. Raise {res}, or waive it with the LED's forward voltage and rating", amps * 1e3, show_ohms(ohm), LED_MAX_A * 1e3));
                    }
                }
            }
        }

        if !is(r, &["U", "IC"]) {
            continue;
        }
        for q in ps.iter().filter(|q| !q.2.contains("output") && !q.2.starts_with("power")) {
            let w = pin_words(q.1);
            let name = if q.1.is_empty() { q.0 } else { q.1 };
            // an enable left to float: nothing on its net, or only capacitors and test points
            // `ON/OFF` is one name for an enable; `SYNC` and `RT` share a pin with one on some regulators
            const ENABLES: [&str; 12] = ["EN", "NEN", "ENB", "ENA", "ENABLE", "SHDN", "NSHDN", "SHUTDOWN", "CE", "STBY", "NSTBY", "STANDBY"];
            let enable = !w.is_empty()
                && ((w.iter().any(|x| ENABLES.contains(&x.as_str())) && w.iter().all(|x| ENABLES.contains(&x.as_str()) || matches!(x.as_str(), "CHIP" | "UVLO" | "N" | "B" | "SYNC" | "RT")))
                    || w.iter().filter(|x| x.as_str() != "N").map(|x| x.as_str()).collect::<Vec<_>>() == ["ON", "OFF"]);
            // a part marked DNP is not on the board: a pull-up left unfitted holds nothing (review 25, 7)
            let unfitted = |o: &str| comp.get(o).is_some_and(|x| x.flags().contains(&"dnp"));
            if enable && !is_ground(q.3) && !is_rail(q.3) {
                note(format!("enable-floating {r} {name}"));
            }
            if enable && !is_ground(q.3) && !is_rail(q.3) && on(q.3).iter().all(|(o, p)| (*o == r && *p == q.0) || is(o, &["C", "TP"]) || unfitted(o)) {
                let dnp: Vec<&str> = on(q.3).iter().filter(|(o, _)| *o != r && !is(o, &["C", "TP"]) && unfitted(o)).map(|(o, _)| *o).collect();
                let what = if single(q.3) { "is connected to nothing".to_string() } else if dnp.is_empty() { format!("has only capacitors and test points on {}", q.3) } else { format!("has nothing fitted on {} to hold it ({} not fitted)", q.3, dnp.join(", ")) };
                add("enable-floating", r, name, format!("{r}'s enable pin {name} {what}; tie it to its supply or to ground, through a resistor if something drives it later, or waive it with the datasheet's pull-up or pull-down"));
            }

            // a regulator's feedback divider
            // VSENSE whole, with at most a pin number after it: `VSENSE+`, `VSENSE-` and `VSENSE1` are a current
            // sense amplifier's (review 28, 9)
            let tk = tokens(q.1);
            let vsense = tk.first().is_some_and(|x| x == "VSENSE") && tk[1..].iter().all(|x| x.chars().all(|c| c.is_ascii_digit())) && !q.1.to_ascii_uppercase().contains("VSENSE+") && !q.1.to_ascii_uppercase().contains("VSENSE-");
            if !(w.len() == 1 && matches!(w[0].as_str(), "FB" | "VFB") || vsense) || is_ground(q.3) || is_rail(q.3) {
                continue;
            }
            if single(q.3) {
                note(format!("feedback {r} {name}"));
                add("feedback", r, name, format!("{r}'s feedback pin {name} is connected to nothing; the regulator has no measure of its output"));
                continue;
            }
            // only resistors and capacitors beside the pin: anything else on the net drives or reads it
            if !on(q.3).iter().all(|(o, p)| (*o == r && *p == q.0) || is(o, &["R", "C", "TP"])) {
                continue;
            }
            let fitted = |o: &str| !comp.get(o).is_some_and(|x| x.flags().contains(&"dnp"));
            let rs: Vec<(&str, f64, &str)> = on(q.3).iter().filter_map(|(o, _)| resistor(o, q.3).map(|(ohm, far)| (*o, ohm, far))).collect();
            // a fitted resistor on the net with a value that does not read: nothing can be worked out
            if on(q.3).iter().filter(|(o, _)| is(o, &["R"]) && fitted(o)).count() != rs.len() || rs.iter().any(|x| x.1 <= 0.0) {
                continue;
            }
            type Leg<'a> = (&'a str, f64, &'a str);
            let (low, high): (Vec<&Leg>, Vec<&Leg>) = rs.iter().partition(|x| is_ground(x.2));
            let parallel = |v: &[&Leg]| 1.0 / v.iter().map(|x| 1.0 / x.1).sum::<f64>();
            let names = |v: &[&Leg]| v.iter().map(|x| format!("{} ({})", x.0, show_ohms(x.1))).collect::<Vec<_>>().join(" and ");
            let tops: BTreeSet<&str> = high.iter().map(|x| x.2).collect();
            if high.is_empty() {
                if !low.is_empty() {
                    note(format!("feedback {r} {name}"));
                    add("feedback", r, name, format!("{r}'s feedback pin {name} has {} to ground and no resistor from the output; it reads 0 V and the regulator drives its output as high as it can", names(&low)));
                }
                continue;
            }
            // resistors from two nets sum two sources: not a plain divider
            if tops.len() != 1 {
                continue;
            }
            let out = *tops.iter().next().unwrap();
            let Some(want) = volts(out) else { continue };
            // listed only where the divider is held against something: a pin whose net the rule gives up on, or
            // whose output has no voltage, is not in the list (review 28, 4)
            note(format!("feedback {r} {name}"));
            let ratio = if low.is_empty() { 1.0 } else { 1.0 + parallel(&high) / parallel(&low) };
            let divider = if low.is_empty() { format!("{} and no resistor to ground", names(&high)) } else { format!("{} over {}", names(&high), names(&low)) };
            match c.lcsc().and_then(|code| stated.vref.iter().find(|(k, _)| k.eq_ignore_ascii_case(&code)).map(|(_, v)| *v)) {
                Some(vref) => {
                    let sets = vref * ratio;
                    if (sets - want).abs() > want * FEEDBACK_TOL {
                        add("feedback", r, name, format!("{r}'s divider ({divider}) sets {sets:.2} V from its {vref} V reference, and {out} is {want} V; change the resistors, or give the rail's voltage as [nets.{out:?}] voltage_v"));
                    }
                }
                None => {
                    let implied = want / ratio;
                    if implied < VREF_RANGE.0 || implied > VREF_RANGE.1 {
                        add("feedback", r, name, format!("{r}'s divider ({divider}) gives {out} = {want} V only from a {implied:.2} V reference, and regulators' references are 0.5 V to 1.25 V; check the two resistors are not swapped. State the part's reference as [parts.<LCSC>] vref_v and the rail's voltage as [nets.{out:?}] voltage_v to have the set point checked"));
                    }
                }
            }
        }
    }

    // I2C pull-ups, once per net
    let i2c = |name: &str| {
        let t = tokens(name);
        let line = |x: &str| x.starts_with("SDA") && x[3..].chars().all(|c| c.is_ascii_digit()) || x.starts_with("SCL") && x[3..].chars().all(|c| c.is_ascii_digit());
        let bus = |x: &str| x.starts_with("I2C") || x.starts_with("TWI") || x.chars().all(|c| c.is_ascii_digit());
        t.iter().any(|x| line(x)) && t.iter().all(|x| line(x) || bus(x))
    };
    for net in &n.nets {
        if net.nodes.len() < 2 || is_ground(&net.name) {
            continue;
        }
        let by_pin = net.nodes.iter().filter(|x| is(&x.reference, &["U", "IC", "J", "P", "CN"]) && i2c(&x.function)).count();
        // by its own name a net is I2C when any word of it is SDA or SCL (`SENSOR_SDA`, `/bus/SCL1`)
        let line_word = |x: &str| (x.starts_with("SDA") || x.starts_with("SCL")) && x[3..].chars().all(|c| c.is_ascii_digit());
        if by_pin == 0 && !tokens(leaf(&net.name)).iter().any(|x| line_word(x)) {
            continue;
        }
        note(format!("i2c-pullup {}", net.name));
        if bridged(&net.name, &["R", "RN"], &|o| is_rail(o) && !is_ground(o)).is_empty() {
            let at = net.nodes.iter().find(|x| is(&x.reference, &["U", "IC"])).unwrap_or(&net.nodes[0]);
            add("i2c-pullup", &at.reference, &net.name, format!("I2C net {} has no pull-up resistor to a supply; the bus idles low and no device answers, unless a module on it carries the pull-ups", net.name));
        }
    }

    // One-character net-label typos (0.20.0): a named single-pin net within Damerau-Levenshtein distance 1 (or
    // confusable/case-folded match) of a multi-pin net is usually a silent open circuit that ERC misses.
    let is_auto_net = |name: &str| {
        let l = leaf(name);
        l.is_empty()
            || l.starts_with("Net-(")
            || l.starts_with("unconnected-(")
            || l.starts_with("NC")
            || l.eq_ignore_ascii_case("GND")
    };
    let multi_nets: Vec<(&str, &str)> = n
        .nets
        .iter()
        .filter(|net| net.nodes.len() >= 2 && !is_auto_net(&net.name))
        .map(|net| (net.name.as_str(), leaf(&net.name)))
        .collect();
    for net in &n.nets {
        if net.nodes.len() != 1 || is_auto_net(&net.name) {
            continue;
        }
        let lone = &net.nodes[0];
        if is(&lone.reference, &["TP", "NT", "H", "MH"]) {
            continue;
        }
        let l = leaf(&net.name);
        let l_norm = norm_net_key(l);
        let mut best: Option<(usize, &str)> = None;
        for &(full, other) in &multi_nets {
            if other == l || differs_only_in_digits(l, other) {
                continue;
            }
            let d = damerau_levenshtein(&l.to_ascii_uppercase(), &other.to_ascii_uppercase());
            let confusable_eq = !l_norm.is_empty() && l_norm == norm_net_key(other);
            let hit = confusable_eq || (l.len() >= 4 && other.len() >= 4 && d == 1);
            if hit && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, full));
            }
        }
        if let Some((_, target)) = best {
            note(format!("net-typo {}", net.name));
            add(
                "net-typo",
                &lone.reference,
                &net.name,
                format!(
                    "net {} has only one pin ({}.{}) and looks like a typo for multi-pin net {}; check the schematic label",
                    net.name, lone.reference, lone.pin, target
                ),
            );
        }
    }
    out.sort_by(|a, b| a.item.cmp(&b.item));
    out.dedup_by(|a, b| a.item == b.item);
    let mut read = read.into_inner();
    read.sort();
    read.dedup();
    (out, read)
}

/// Normalised net key for catching case, separator, and visually confusable typos (`0`/`O`, `1`/`I`/`L`).
fn norm_net_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            '0' => 'O',
            '1' | 'I' => 'L',
            x => x,
        })
        .collect()
}

/// True when two equal-length names differ only by replacing ASCII digits with other ASCII digits
/// (for example `GPIO1` vs `GPIO2`, `D0` vs `D1`), so numbered bus siblings are not flagged as typos.
fn differs_only_in_digits(a: &str, b: &str) -> bool {
    let ab: Vec<char> = a.to_ascii_uppercase().chars().collect();
    let bb: Vec<char> = b.to_ascii_uppercase().chars().collect();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diffs = 0;
    for (x, y) in ab.iter().zip(&bb) {
        if x != y {
            if !(x.is_ascii_digit() && y.is_ascii_digit()) {
                return false;
            }
            diffs += 1;
        }
    }
    diffs > 0
}

/// Optimal string alignment (Damerau-Levenshtein) edit distance.
fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (m, n) = (a.len(), b.len());
    let mut d = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in d.iter_mut().enumerate().take(m + 1) {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate().take(n + 1) {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[m][n]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A netlist from `(ref, value)` parts and `net: [(ref, pin, function, pintype)]`.
    fn nl(comps: &[(&str, &str)], nets: &[(&str, &[(&str, &str, &str, &str)])]) -> Netlist {
        let q = |s: &str| format!("{s:?}");
        let mut t = String::from("(export (components");
        for (r, v) in comps {
            t += &format!(" (comp (ref {}) (value {}) (footprint \"x:y\"))", q(r), q(v));
        }
        t += ") (nets";
        for (name, nodes) in nets {
            t += &format!(" (net (name {})", q(name));
            for (r, p, f, k) in *nodes {
                t += &format!(" (node (ref {}) (pin {}) (pinfunction {}) (pintype {}))", q(r), q(p), q(f), q(k));
            }
            t += ")";
        }
        t += "))";
        crate::netlist::parse(&t).unwrap()
    }

    fn items(n: &Netlist) -> Vec<String> {
        run(n, &Stated::default()).into_iter().map(|f| f.item).collect()
    }

    #[test]
    fn resistor_values() {
        assert_eq!(ohms("5.1k"), Some(5100.0));
        assert_eq!(ohms("5k1"), Some(5100.0));
        assert_eq!(ohms("5.1kΩ"), Some(5100.0));
        assert_eq!(ohms("4R7"), Some(4.7));
        assert_eq!(ohms("330"), Some(330.0));
        assert_eq!(ohms("10K 1%"), Some(10000.0));
        assert_eq!(ohms("DNP"), None);
        // review 22, 2
        assert_eq!(ohms("5.1 kΩ"), Some(5100.0));
        assert_eq!(ohms("5.1 k"), Some(5100.0));
        assert_eq!(ohms("0R"), Some(0.0));
        assert_eq!(ohms("2m"), Some(0.002));
        assert_eq!(ohms("100 ohm"), Some(100.0));
        assert_eq!(ohms(""), None);
    }

    #[test]
    fn names() {
        assert!(is_ground("GND") && is_ground("/AGND") && is_ground("VSS") && !is_ground("VSENSE"));
        assert!(rail_name("+3V3") && rail_name("VBUS") && rail_name("3V3") && rail_name("/5V") && !rail_name("SDA") && !rail_name("V"));
        // review 22, 6: a sheet's name is not the net's, and an enable or a detect line is not a supply
        assert!(!rail_name("/pwr/LED_K") && !rail_name("PWR_EN") && !rail_name("VBUS_DET") && rail_name("/pwr/VBUS") && is_ground("/pwr/GND") && !is_ground("/gnd_sense/X"));
    }

    #[test]
    fn decoupling_needs_a_capacitor_to_ground() {
        let bad = nl(&[("U1", "MCU"), ("R1", "10k")], &[("+3V3", &[("U1", "1", "VDD", "power_in"), ("R1", "1", "", "passive")]), ("GND", &[("U1", "2", "VSS", "power_in"), ("R1", "2", "", "passive")])]);
        assert_eq!(items(&bad), ["decoupling U1 +3V3"]);
        let good = nl(&[("U1", "MCU"), ("C1", "100n")], &[("+3V3", &[("U1", "1", "VDD", "power_in"), ("C1", "1", "", "passive")]), ("GND", &[("U1", "2", "VSS", "power_in"), ("C1", "2", "", "passive")])]);
        assert!(items(&good).is_empty());
        // no pin type: the pin's name says supply
        let named = nl(&[("U1", "MCU"), ("R1", "10k")], &[("N1", &[("U1", "1", "VDD", "passive"), ("R1", "1", "", "passive")]), ("GND", &[("U1", "2", "GND", "passive"), ("R1", "2", "", "passive")])]);
        assert_eq!(items(&named), ["decoupling U1 N1"]);
    }

    #[test]
    fn usb_c_configuration_pins() {
        let gnd: (&str, &[(&str, &str, &str, &str)]) = ("GND", &[("J1", "A1", "GND", "passive"), ("R1", "2", "", "passive"), ("R2", "2", "", "passive")]);
        let good = nl(&[("J1", "USB-C"), ("R1", "5.1k"), ("R2", "5k1")], &[("CC1", &[("J1", "A5", "CC1", "passive"), ("R1", "1", "", "passive")]), ("CC2", &[("J1", "B5", "CC2", "passive"), ("R2", "1", "", "passive")]), gnd]);
        assert!(items(&good).is_empty(), "{:?}", items(&good));
        let open = nl(&[("J1", "USB-C"), ("R1", "5.1k"), ("R2", "5.1k"), ("R3", "1k")], &[("CC1", &[("J1", "A5", "CC1", "passive"), ("R1", "1", "", "passive")]), ("CC2", &[("J1", "B5", "CC2", "passive"), ("R3", "1", "", "passive")]), ("X", &[("R3", "2", "", "passive"), ("R2", "1", "", "passive")]), gnd]);
        assert_eq!(items(&open), ["usb-cc J1 CC2"]);
        let tied = nl(&[("J1", "USB-C"), ("R1", "5.1k")], &[("CC", &[("J1", "A5", "CC1", "passive"), ("J1", "B5", "CC2", "passive"), ("R1", "1", "", "passive")]), gnd]);
        assert_eq!(items(&tied), ["usb-cc J1"]);
        let wrong = nl(&[("J1", "USB-C"), ("R1", "10k"), ("R2", "5.1k")], &[("CC1", &[("J1", "A5", "CC1", "passive"), ("R1", "1", "", "passive")]), ("CC2", &[("J1", "B5", "CC2", "passive"), ("R2", "1", "", "passive")]), gnd]);
        assert_eq!(items(&wrong), ["usb-cc J1 CC1"]);
        // pin names with the pin number after them, as a schematic from JLCPCB's symbols has
        let suffixed = nl(&[("J1", "USB-C"), ("R1", "10k"), ("R2", "5.1k")], &[("CC1", &[("J1", "A5", "CC1_A5", "passive"), ("R1", "1", "", "passive")]), ("CC2", &[("J1", "B5", "CC2_B5", "passive"), ("R2", "1", "", "passive")]), gnd]);
        assert_eq!(items(&suffixed), ["usb-cc J1 CC1"]);
        // review 23, 13: an enable named after a CC line is not one
        let enables = nl(&[("J1", "hdr"), ("R1", "10k"), ("R2", "10k")], &[("A", &[("J1", "1", "CC1_EN", "passive"), ("R1", "1", "", "passive")]), ("B", &[("J1", "2", "CC2_EN", "passive"), ("R2", "1", "", "passive")]), gnd]);
        assert!(items(&enables).is_empty(), "{:?}", items(&enables));
        let controller = nl(&[("J1", "USB-C"), ("U1", "PD")], &[("CC1", &[("J1", "A5", "CC1", "passive"), ("U1", "1", "CC1", "bidirectional")]), ("CC2", &[("J1", "B5", "CC2", "passive"), ("U1", "2", "CC2", "bidirectional")])]);
        assert!(items(&controller).is_empty());
    }

    #[test]
    fn i2c_needs_a_pull_up() {
        let rail: (&str, &[(&str, &str, &str, &str)]) = ("+3V3", &[("R1", "2", "", "passive"), ("C1", "1", "", "passive"), ("U1", "9", "VDD", "power_in")]);
        let gnd: (&str, &[(&str, &str, &str, &str)]) = ("GND", &[("C1", "2", "", "passive"), ("U1", "8", "GND", "power_in")]);
        let bad = nl(&[("U1", "MCU"), ("U2", "sensor"), ("R1", "10k"), ("C1", "100n")], &[("SDA", &[("U1", "1", "PB7", "bidirectional"), ("U2", "1", "SDA", "bidirectional")]), rail, gnd]);
        assert_eq!(items(&bad), ["i2c-pullup U1 SDA"]);
        let good = nl(&[("U1", "MCU"), ("U2", "sensor"), ("R1", "4.7k"), ("C1", "100n")], &[("SDA", &[("U1", "1", "PB7", "bidirectional"), ("U2", "1", "SDA", "bidirectional"), ("R1", "1", "", "passive")]), rail, gnd]);
        assert!(items(&good).is_empty(), "{:?}", items(&good));
        // a pin that can be SDA among other things is not an I2C net by that alone
        let gpio = nl(&[("U1", "MCU"), ("U2", "x"), ("R1", "1k"), ("C1", "100n")], &[("LED_EN", &[("U1", "1", "GPIO4/I2C0_SDA/UART1_TX", "bidirectional"), ("U2", "1", "EN", "input")]), rail, gnd]);
        assert!(items(&gpio).is_empty(), "{:?}", items(&gpio));
    }

    #[test]
    fn crystal_and_led() {
        let gnd: (&str, &[(&str, &str, &str, &str)]) = ("GND", &[("C1", "2", "", "passive"), ("U1", "8", "GND", "power_in"), ("D1", "1", "K", "passive")]);
        let n = nl(
            &[("Y1", "12MHz"), ("C1", "15p"), ("U1", "MCU"), ("D1", "LED red")],
            &[("XI", &[("Y1", "1", "", "passive"), ("C1", "1", "", "passive"), ("U1", "1", "XI", "input")]), ("XO", &[("Y1", "2", "", "passive"), ("U1", "2", "XO", "output")]), ("IO", &[("D1", "2", "A", "passive"), ("U1", "3", "PA1", "bidirectional")]), gnd],
        );
        assert_eq!(items(&n), ["crystal-load Y1", "led-resistor D1"]);
    }

    // review 22, 1: a resistor elsewhere on ground does not stand in for the LED's own
    #[test]
    fn led_resistor_must_be_in_its_path() {
        let rail: (&str, &[(&str, &str, &str, &str)]) = ("+3V3", &[("U1", "9", "VDD", "power_in"), ("C1", "1", "", "passive"), ("D2", "2", "A", "passive")]);
        let n = nl(
            &[("U1", "MCU"), ("C1", "100n"), ("D1", "LED"), ("D2", "LED"), ("R1", "5.1k"), ("R2", "330")],
            &[
                ("IO", &[("D1", "2", "A", "passive"), ("U1", "3", "PA1", "bidirectional")]),
                ("GND", &[("D1", "1", "K", "passive"), ("R1", "2", "", "passive"), ("C1", "2", "", "passive"), ("U1", "8", "GND", "power_in"), ("R2", "2", "", "passive")]),
                ("CC", &[("R1", "1", "", "passive"), ("U1", "4", "PA2", "bidirectional")]),
                ("D2K", &[("D2", "1", "K", "passive"), ("R2", "1", "", "passive")]),
                rail,
            ],
        );
        assert_eq!(items(&n), ["led-resistor D1"]);
    }

    // review 22, 4 and 5: a controller behind a series resistor; an amplifier's VIN+; a capacitor behind a bead
    #[test]
    fn series_parts_and_input_pins() {
        let n = nl(
            &[("J1", "USB-C"), ("R1", "22"), ("R2", "22"), ("U1", "PD"), ("U2", "amp"), ("FB1", "600R"), ("C1", "100n"), ("R3", "0.01")],
            &[
                ("CC1", &[("J1", "A5", "CC1", "passive"), ("R1", "1", "", "passive")]),
                ("CC2", &[("J1", "B5", "CC2", "passive"), ("R2", "1", "", "passive")]),
                ("C1U", &[("R1", "2", "", "passive"), ("U1", "1", "CC1", "passive")]),
                ("C2U", &[("R2", "2", "", "passive"), ("U1", "2", "CC2", "passive")]),
                ("SHUNT_P", &[("U2", "1", "VIN+", "passive"), ("R3", "1", "", "passive")]),
                ("SHUNT_N", &[("U2", "2", "VIN-", "passive"), ("R3", "2", "", "passive")]),
                ("VA", &[("U2", "3", "VDD", "passive"), ("FB1", "2", "", "passive")]),
                ("+3V3", &[("FB1", "1", "", "passive"), ("C1", "1", "", "passive")]),
                ("GND", &[("C1", "2", "", "passive"), ("U2", "4", "GND", "passive"), ("U1", "3", "GND", "passive")]),
            ],
        );
        assert!(items(&n).is_empty(), "{:?}", items(&n));
    }

    fn nl_lcsc(comps: &[(&str, &str, &str)], nets: &[(&str, &[(&str, &str, &str, &str)])]) -> Netlist {
        let mut n = nl(&comps.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(), nets);
        for (c, src) in n.comps.iter_mut().zip(comps) {
            if !src.2.is_empty() {
                c.fields.insert("LCSC".into(), src.2.into());
            }
        }
        n
    }

    #[test]
    fn rail_voltages_from_names() {
        for (name, v) in [("+3V3", 3.3), ("3V3", 3.3), ("+3.3V", 3.3), ("V3V3", 3.3), ("5V", 5.0), ("+5V", 5.0), ("V5", 5.0), ("VBUS", 5.0), ("+1V8", 1.8), ("/pwr/+12V", 12.0), ("LYRA_3V3", 3.3), ("VREF_2V5", 2.5), ("V5_LED", 5.0)] {
            assert_eq!(name_volts(name), Some(v), "{name}");
        }
        // review 25, 4
        for name in ["VBAT", "VCC", "SDA", "V33", "5V_EN", "GPIO5", "V7", "V12", "V15", "V1", "V3", "V3_3", "3_3V", "-5V", "-12V", "V5_0"] {
            assert_eq!(name_volts(name), None, "{name}");
        }
    }

    #[test]
    fn led_current_from_a_known_rail() {
        let board = |ohm: &'static str, value: &'static str| {
            nl(
                &[("D1", value), ("R1", ohm), ("U1", "MCU"), ("C1", "100n")],
                &[
                    ("+5V", &[("R1", "1", "", "passive"), ("U1", "9", "VDD", "power_in"), ("C1", "1", "", "passive")]),
                    ("A", &[("R1", "2", "", "passive"), ("D1", "2", "A", "passive")]),
                    ("GND", &[("D1", "1", "K", "passive"), ("U1", "8", "GND", "power_in"), ("C1", "2", "", "passive")]),
                ],
            )
        };
        // (5 - 1.8) / 100 = 32 mA; / 160 = 20 mA; / 330 = 9.7 mA
        assert_eq!(items(&board("100", "LED red")), ["led-current D1"]);
        assert!(items(&board("160", "LED red")).is_empty());
        assert!(items(&board("330", "LED red")).is_empty());
        assert!(items(&board("100", "LED IR 940nm")).is_empty());
        // the rail's stated voltage takes the place of its name
        let stated = Stated { volts: [("+5V".to_string(), 3.3)].into(), ..Default::default() };
        assert!(run(&board("100", "LED red"), &stated).is_empty());
        // the LED on the rail and the resistor to a pin that sinks it
        let sink = nl(
            &[("D1", "LED"), ("R1", "47"), ("U1", "MCU"), ("C1", "100n")],
            &[
                ("V3V3", &[("D1", "2", "A", "passive"), ("U1", "9", "VDD", "power_in"), ("C1", "1", "", "passive")]),
                ("K", &[("D1", "1", "K", "passive"), ("R1", "1", "", "passive")]),
                ("IO", &[("R1", "2", "", "passive"), ("U1", "3", "PA1", "bidirectional")]),
                ("GND", &[("U1", "8", "GND", "power_in"), ("C1", "2", "", "passive")]),
            ],
        );
        assert_eq!(items(&sink), ["led-current D1"]);
        // review 25, 2: three LEDs in a string from 12 V; an LED between two rails 1.7 V apart
        let string = nl(
            &[("D1", "LED"), ("D2", "LED"), ("D3", "LED"), ("R1", "390")],
            &[("+12V", &[("R1", "1", "", "passive")]), ("A", &[("R1", "2", "", "passive"), ("D1", "2", "A", "passive")]), ("B", &[("D1", "1", "K", "passive"), ("D2", "2", "A", "passive")]), ("C", &[("D2", "1", "K", "passive"), ("D3", "2", "A", "passive")]), ("GND", &[("D3", "1", "K", "passive")])],
        );
        // one resistor limits the whole string: neither rule reports it (0.10.0: led-resistor reported D2 and D3)
        assert!(items(&string).is_empty(), "{:?}", items(&string));
        // a string with no resistor anywhere: every LED of it is reported
        let bare = nl(&[("D1", "LED"), ("D2", "LED"), ("U1", "DRV")], &[("IO", &[("U1", "1", "OUT", "output"), ("D1", "2", "A", "passive")]), ("B", &[("D1", "1", "K", "passive"), ("D2", "2", "A", "passive")]), ("GND", &[("D2", "1", "K", "passive"), ("U1", "2", "GND", "passive")])]);
        assert_eq!(items(&bare), ["led-resistor D1", "led-resistor D2"]);
        // review 26, 4: D1 from a pin to ground with no resistor; D2 beside it has its own, which is not D1's
        let branch = nl(&[("D1", "LED"), ("D2", "LED"), ("R1", "330"), ("U1", "MCU")], &[("IO", &[("U1", "1", "PA1", "bidirectional"), ("D1", "2", "A", "passive"), ("D2", "2", "A", "passive")]), ("M", &[("D2", "1", "K", "passive"), ("R1", "1", "", "passive")]), ("GND", &[("D1", "1", "K", "passive"), ("R1", "2", "", "passive"), ("U1", "2", "GND", "passive")])]);
        assert_eq!(items(&branch), ["led-resistor D1"]);
        let between = nl(&[("D1", "LED"), ("R1", "47"), ("C1", "1u"), ("C2", "1u")], &[("+5V", &[("R1", "1", "", "passive"), ("C1", "1", "", "passive")]), ("A", &[("R1", "2", "", "passive"), ("D1", "2", "A", "passive")]), ("+3V3", &[("D1", "1", "K", "passive"), ("C2", "1", "", "passive")]), ("GND", &[("C1", "2", "", "passive"), ("C2", "2", "", "passive")])]);
        assert!(items(&between).is_empty(), "{:?}", items(&between));
        // no rail with a voltage in the path: not judged
        let unknown = nl(&[("D1", "LED"), ("R1", "10"), ("U1", "MCU")], &[("IO", &[("R1", "1", "", "passive"), ("U1", "3", "PA1", "bidirectional")]), ("A", &[("R1", "2", "", "passive"), ("D1", "2", "A", "passive")]), ("GND", &[("D1", "1", "K", "passive"), ("U1", "8", "GND", "passive")])]);
        assert!(items(&unknown).is_empty(), "{:?}", items(&unknown));
    }

    #[test]
    fn enable_pins_left_floating() {
        let rail: (&str, &[(&str, &str, &str, &str)]) = ("+3V3", &[("U1", "5", "VOUT", "power_out"), ("C1", "1", "", "passive"), ("R1", "1", "", "passive")]);
        let gnd: (&str, &[(&str, &str, &str, &str)]) = ("GND", &[("U1", "2", "GND", "passive"), ("C1", "2", "", "passive"), ("C2", "2", "", "passive")]);
        let alone = nl(&[("U1", "LDO"), ("C1", "1u"), ("C2", "1u"), ("R1", "10k")], &[("unconnected-(U1-EN-Pad3)", &[("U1", "3", "EN_3", "passive+no_connect")]), rail, gnd]);
        assert_eq!(items(&alone), ["enable-floating U1 EN_3"]);
        let cap_only = nl(&[("U1", "LDO"), ("C1", "1u"), ("C2", "1u"), ("R1", "10k"), ("TP1", "tp")], &[("EN", &[("U1", "3", "~{SHDN}", "input"), ("C2", "1", "", "passive"), ("TP1", "1", "", "passive")]), rail, gnd]);
        assert_eq!(items(&cap_only), ["enable-floating U1 ~{SHDN}"]);
        // review 25, 7: active-low spellings
        // and, at 0.10.0, the names review 25 left open
        for name in ["nEN", "EN_N", "SHDN_N", "ENB", "~{EN}", "EN/UVLO", "CHIP_EN", "CE#", "ENA", "ON/OFF", "~{ON/OFF}", "STBY", "EN/SYNC", "SHDN/RT", "EN1"] {
            let n = nl(&[("U1", "LDO"), ("C1", "1u"), ("C2", "1u"), ("R1", "10k")], &[("unconnected-(U1-Pad3)", &[("U1", "3", name, "input+no_connect")]), rail, gnd]);
            assert_eq!(items(&n).len(), 1, "{name}");
        }
        for name in ["LED_EN", "SCEN", "PWR_EN", "XSHUT", "ON", "OFF", "ENABLE_LED", "SYNC", "RT"] {
            let n = nl(&[("U1", "LDO"), ("C1", "1u"), ("C2", "1u"), ("R1", "10k")], &[("unconnected-(U1-Pad3)", &[("U1", "3", name, "input+no_connect")]), rail, gnd]);
            assert!(items(&n).is_empty(), "{name}");
        }
        let pulled = nl(&[("U1", "LDO"), ("C1", "1u"), ("C2", "1u"), ("R1", "10k")], &[("EN", &[("U1", "3", "EN", "input"), ("R1", "2", "", "passive")]), rail, gnd]);
        assert!(items(&pulled).is_empty(), "{:?}", items(&pulled));
        // the pull-up marked DNP is not on the board (review 25, 7)
        let mut option = pulled.clone();
        option.comps.iter_mut().find(|c| c.reference == "R1").unwrap().fields.insert("dnp".into(), String::new());
        assert_eq!(items(&option), ["enable-floating U1 EN"]);
        // tied to the rail; a pin that is an enable among other things; an output named EN
        let tied = nl(&[("U1", "LDO"), ("U2", "MCU"), ("C1", "1u"), ("C2", "1u"), ("R1", "10k")], &[("+3V3", &[("U1", "5", "VOUT", "power_out"), ("U1", "3", "EN", "input"), ("C1", "1", "", "passive"), ("R1", "1", "", "passive")]), ("unconnected-(U2-Pad1)", &[("U2", "1", "GPIO4/EN", "bidirectional+no_connect")]), ("unconnected-(U2-Pad2)", &[("U2", "2", "EN", "output+no_connect")]), ("unconnected-(U2-Pad3)", &[("U2", "3", "RUN_26", "passive")]), gnd]);
        assert!(items(&tied).is_empty(), "{:?}", items(&tied));
    }

    #[test]
    fn a_regulators_input_is_a_supply_pin() {
        // source: examples/usb-buck, 16 Nov 2026
        for name in ["VIN", "VIN_2", "PVIN", "AVIN", "VIN1", "VDD", "VCC_3"] {
            assert!(supply_pin(name), "{name}");
        }
        for name in ["VIN+", "VIN-", "VINP", "VINN", "VIN+_3", "VSENSE", "EN", "VOUT", "VIN1+", "VIN1-", "VIN(+)", "VIN\u{2212}", "VIN_P", "VIN_N", "VIN_SNS", "VIN1+_3"] {
            assert!(!supply_pin(name), "{name}");
        }
        let bare = nl(&[("U1", "buck"), ("R1", "10k")], &[("V5", &[("U1", "2", "VIN", "passive"), ("R1", "1", "", "passive")]), ("GND", &[("U1", "7", "GND", "passive"), ("R1", "2", "", "passive")])]);
        assert_eq!(run(&bare, &Stated::default()).into_iter().map(|f| f.item).collect::<Vec<_>>(), ["decoupling U1 V5"]);
        // what was read is listed whether or not it was found wanting
        let fine = nl(&[("U1", "buck"), ("C1", "10u")], &[("V5", &[("U1", "2", "VIN", "passive"), ("C1", "1", "", "passive")]), ("GND", &[("U1", "7", "GND", "passive"), ("C1", "2", "", "passive")])]);
        let (faults, read) = run_noting(&fine, &Stated::default());
        assert!(faults.is_empty());
        assert_eq!(read, ["decoupling U1 V5"]);
    }

    // review 28, 4, 5 and 10: what each rule notes, and that it notes a thing only where it judged it
    #[test]
    fn what_was_read_is_what_was_judged() {
        let n = nl(
            &[("J1", "USB-C"), ("R1", "5.1k"), ("R2", "5.1k"), ("Y1", "12MHz"), ("C1", "15p"), ("C2", "15p"), ("LED1", "red"), ("R3", "1k"), ("U1", "buck"), ("R4", "100k"), ("R5", "4.7k"), ("C3", "10u"), ("R6", "22k"), ("R7", "150k")],
            &[
                ("CC1", &[("J1", "A5", "CC1", "passive"), ("R1", "1", "", "passive")]),
                ("CC2", &[("J1", "B5", "CC2", "passive"), ("R2", "1", "", "passive")]),
                ("XA", &[("Y1", "1", "", "passive"), ("C1", "1", "", "passive"), ("U1", "8", "XIN", "passive")]),
                ("XB", &[("Y1", "2", "", "passive"), ("C2", "1", "", "passive"), ("U1", "9", "XOUT", "passive")]),
                ("+3V3", &[("R3", "1", "", "passive"), ("U1", "1", "VIN", "passive"), ("C3", "1", "", "passive"), ("R4", "1", "", "passive"), ("R5", "1", "", "passive")]),
                ("LA", &[("R3", "2", "", "passive"), ("LED1", "1", "A", "passive")]),
                ("EN", &[("U1", "2", "EN", "passive"), ("R4", "2", "", "passive")]),
                ("SDA", &[("U1", "3", "SDA", "passive"), ("R5", "2", "", "passive")]),
                ("VOUT", &[("R6", "1", "", "passive"), ("U1", "5", "SW", "passive")]),
                ("FB", &[("U1", "4", "FB", "passive"), ("R6", "2", "", "passive"), ("R7", "1", "", "passive")]),
                ("GND", &[("J1", "A1", "GND", "passive"), ("R1", "2", "", "passive"), ("R2", "2", "", "passive"), ("C1", "2", "", "passive"), ("C2", "2", "", "passive"), ("LED1", "2", "K", "passive"), ("U1", "7", "GND", "passive"), ("C3", "2", "", "passive"), ("R7", "2", "", "passive")]),
            ],
        );
        let (faults, read) = run_noting(&n, &Stated::default());
        assert!(faults.is_empty(), "{:?}", faults.iter().map(|f| &f.item).collect::<Vec<_>>());
        // the divider is on VOUT, a net with no voltage: found, not judged, so not listed
        assert_eq!(read, ["crystal-load Y1", "decoupling U1 +3V3", "enable-floating U1 EN", "i2c-pullup SDA", "led-current LED1", "led-resistor LED1", "usb-cc J1 CC1", "usb-cc J1 CC2"]);
        // with the output's voltage stated the divider is held against it, and listed
        let stated = Stated { volts: [("VOUT".to_string(), 5.0)].into(), ..Default::default() };
        let (faults, read) = run_noting(&n, &stated);
        assert_eq!(faults.iter().map(|f| f.item.as_str()).collect::<Vec<_>>(), ["feedback U1 FB"]);
        assert!(read.contains(&"feedback U1 FB".to_string()));
        // a current-sense amplifier's VSENSE+ and VSENSE- are no feedback pins (review 28, 9)
        let amp = nl(&[("U1", "amp"), ("R1", "22k"), ("R2", "150k")], &[("V5", &[("R1", "1", "", "passive")]), ("S", &[("U1", "1", "VSENSE+", "passive"), ("R1", "2", "", "passive"), ("R2", "1", "", "passive")]), ("GND", &[("U1", "2", "GND", "passive"), ("R2", "2", "", "passive")])]);
        assert!(run_noting(&amp, &Stated::default()).0.is_empty());
    }

    #[test]
    fn feedback_dividers() {
        // the badge carrier's converter: 150 k over 22 k from a 0.5 V reference is 3.91 V, on a net named V5
        let board = |top: &'static str, bottom: &'static str, out: &'static str| {
            nl_lcsc(
                &[("U1", "TPS63802", "C1"), ("R1", top, ""), ("R2", bottom, ""), ("C1", "22u", "")],
                &[(out, &[("U1", "6", "VOUT_6", "passive"), ("R1", "1", "", "passive"), ("C1", "1", "", "passive")]), ("FB", &[("U1", "4", "FB_4", "passive"), ("R1", "2", "", "passive"), ("R2", "1", "", "passive")]), ("GND", &[("U1", "8", "GND_8", "passive"), ("R2", "2", "", "passive"), ("C1", "2", "", "passive")])],
            )
        };
        let none = Stated::default();
        let of = |n: &Netlist, s: &Stated| run(n, s).into_iter().map(|f| f.item).collect::<Vec<_>>();
        // by name alone: 5 V would need a 0.64 V reference, which a regulator may have
        assert!(of(&board("150k", "22k", "V5"), &none).is_empty());
        // swapped: 5 V would need a 4.36 V reference
        assert_eq!(of(&board("22k", "150k", "V5"), &none), ["feedback U1 FB_4"]);
        // the reference stated: 3.91 V is not 5 V, and is the 3.91 V the project says the rail is
        let vref = Stated { vref: [("C1".to_string(), 0.5)].into(), ..Default::default() };
        assert_eq!(of(&board("150k", "22k", "V5"), &vref), ["feedback U1 FB_4"]);
        // the code as pcb.toml writes it, whatever its case (review 25, 9)
        assert_eq!(of(&board("150k", "22k", "V5"), &Stated { vref: [("c1".to_string(), 0.5)].into(), ..Default::default() }), ["feedback U1 FB_4"]);
        let both = Stated { vref: [("C1".to_string(), 0.5)].into(), volts: [("V5".to_string(), 3.91)].into() };
        assert!(of(&board("150k", "22k", "V5"), &both).is_empty());
        assert!(of(&board("180k", "20k", "V5"), &vref).is_empty());
        // a net with no voltage: nothing to compare
        assert!(of(&board("22k", "150k", "VOUT"), &vref).is_empty());
        // the TPS54331 calls its feedback pin VSENSE (examples/usb-buck, 16 Nov 2026)
        let vsense = nl(&[("U1", "buck"), ("R2", "22k"), ("C1", "22u")], &[("V5", &[("U1", "6", "PH", "passive"), ("C1", "1", "", "passive")]), ("FB", &[("U1", "5", "VSENSE", "passive"), ("R2", "1", "", "passive")]), ("GND", &[("U1", "7", "GND", "passive"), ("R2", "2", "", "passive"), ("C1", "2", "", "passive")])]);
        assert_eq!(of(&vsense, &none), ["feedback U1 VSENSE"]);
        // the top resistor missing
        let open = nl(&[("U1", "buck"), ("R2", "22k"), ("C1", "22u")], &[("V5", &[("U1", "6", "VOUT", "passive"), ("C1", "1", "", "passive")]), ("FB", &[("U1", "4", "FB", "input"), ("R2", "1", "", "passive")]), ("GND", &[("U1", "8", "GND", "passive"), ("R2", "2", "", "passive"), ("C1", "2", "", "passive")])]);
        assert_eq!(of(&open, &none), ["feedback U1 FB"]);
        // review 25, 3: an option resistor marked DNP beside the upper leg is not in the divider
        let mut option = nl_lcsc(
            &[("U1", "buck", "C1"), ("R1", "45.3k", ""), ("R3", "73.2k", ""), ("R2", "10k", ""), ("C1", "22u", "")],
            &[("+3V3", &[("U1", "6", "VOUT", "passive"), ("R1", "1", "", "passive"), ("R3", "1", "", "passive"), ("C1", "1", "", "passive")]), ("FB", &[("U1", "4", "FB", "passive"), ("R1", "2", "", "passive"), ("R3", "2", "", "passive"), ("R2", "1", "", "passive")]), ("GND", &[("U1", "8", "GND", "passive"), ("R2", "2", "", "passive"), ("C1", "2", "", "passive")])],
        );
        let v06 = Stated { vref: [("C1".to_string(), 0.6)].into(), ..Default::default() };
        assert_eq!(of(&option, &v06), ["feedback U1 FB"]);
        option.comps.iter_mut().find(|c| c.reference == "R3").unwrap().fields.insert("dnp".into(), String::new());
        assert!(of(&option, &v06).is_empty(), "{:?}", of(&option, &v06));
        // feedback tied to the output (a fixed-output part), and a net something else drives
        let fixed = nl(&[("U1", "buck"), ("U2", "dac"), ("R2", "22k"), ("C1", "22u")], &[("V5", &[("U1", "6", "VOUT", "passive"), ("U1", "4", "FB", "input"), ("C1", "1", "", "passive")]), ("TRIM", &[("U1", "5", "FB2", "input"), ("R2", "1", "", "passive"), ("U2", "1", "OUT", "output")]), ("GND", &[("U1", "8", "GND", "passive"), ("U2", "2", "GND", "passive"), ("R2", "2", "", "passive"), ("C1", "2", "", "passive")])]);
        assert!(of(&fixed, &none).is_empty(), "{:?}", of(&fixed, &none));
    }

    // review 22, 6
    #[test]
    fn i2c_by_net_name() {
        let n = nl(&[("U1", "MCU"), ("J1", "hdr"), ("R1", "10k")], &[("/sensors/SENSOR_SDA", &[("U1", "1", "PB7", "bidirectional"), ("J1", "1", "1", "passive")]), ("GND", &[("U1", "2", "GND", "passive"), ("R1", "1", "", "passive")]), ("X", &[("R1", "2", "", "passive"), ("J1", "2", "2", "passive")])]);
        assert_eq!(items(&n), ["i2c-pullup U1 /sensors/SENSOR_SDA"]);
    }

    // review 27, 3: an enable pin tied to the rail is not a supply pin, so it has no decoupling loop of its own
    #[test]
    fn a_decoupling_pair_holds_the_supply_pins_only() {
        let n = nl(&[("U1", "ic"), ("C1", "100n")], &[("+3V3", &[("U1", "1", "VDD", "power_in"), ("U1", "3", "EN", "input"), ("U1", "5", "VDDIO", "passive"), ("C1", "1", "", "passive")]), ("GND", &[("U1", "2", "GND", "power_in"), ("C1", "2", "", "passive")])]);
        let d = decoupling_pairs(&n);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].ic_pins, ["1", "5"]);
    }

    #[test]
    fn net_label_typos() {
        let n = nl(
            &[("U1", "MCU"), ("U2", "FLASH")],
            &[
                ("SPI_MISO", &[("U1", "1", "IO1", "bidirectional"), ("U2", "1", "DO", "output")]),
                ("SPI_MIS0", &[("U1", "2", "IO2", "bidirectional")]),
                ("GPIO1", &[("U1", "3", "P1", "bidirectional"), ("U2", "2", "CS", "input")]),
                ("GPIO2", &[("U1", "4", "P2", "bidirectional")]),
            ],
        );
        let got = items(&n);
        assert!(got.iter().any(|i| i == "net-typo U1 SPI_MIS0"), "expected typo hit, got {got:?}");
        assert!(!got.iter().any(|i| i.contains("GPIO2")), "bus sibling GPIO2 must not trigger typo");
    }
}
