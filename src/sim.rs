//! `pcb sim`: SPICE simulation harness on stock `ngspice` + `kicad-cli` (0.19.0).
//!
//! Ported from Backplane's `kicad_sim` and `ksim_wave`:
//! - Automatic 4-step convergence retry ladder for vendor switching-regulator models.
//! - Uneven-timestep waveform measurements (`min`, `max`, `mean`, `rms`, `pp`, `ripple`, `ripple_rms`, `final`,
//!   `overshoot`, `undershoot`, `rise_time`, `fall_time`, `settling_time`, `frequency`, `period`, `duty`,
//!   `dc_gain`, `corner`, `bandwidth`, `center`, `q`, `unity_gain_freq`, `phase_margin`, `gain_margin`,
//!   `gain_at`, `phase_at`) and min-max peak-preserving waveform compaction.
//! - Tian's method loop-gain injection (3 `.ac` runs, zero DC disturbance, valid at any impedance).
//! - Parameter sweeps and bisection component-value tuning.

use crate::contract::{failed, refused};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// Half power in dB (10 * log10(2)): exact -3.0103 dB corner for a single-pole RC.
pub const HALF_POWER_DB: f64 = 3.010299956639812;

/// One waveform vector over its sweep axis (time, frequency, or DC sweep).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sig {
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub im: Option<Vec<f64>>,
    pub log: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dir {
    Rise,
    Fall,
}

fn interp_x(x0: f64, x1: f64, t: f64, log: bool) -> f64 {
    if log && x0 > 0.0 && x1 > 0.0 {
        x0 * (x1 / x0).powf(t)
    } else {
        x0 + (x1 - x0) * t
    }
}

fn frac_x(x0: f64, x1: f64, x: f64, log: bool) -> f64 {
    if (x1 - x0).abs() == 0.0 {
        0.0
    } else if log && x0 > 0.0 && x1 > 0.0 && x > 0.0 {
        (x / x0).ln() / (x1 / x0).ln()
    } else {
        (x - x0) / (x1 - x0)
    }
}

pub fn value_at(x: &[f64], y: &[f64], at: f64, log: bool) -> Option<f64> {
    let n = x.len().min(y.len());
    if n == 0 || at.is_nan() {
        return None;
    }
    let slack = (x[n - 1] - x[0]).abs() * 1e-9;
    if at < x[0] - slack || at > x[n - 1] + slack {
        return None;
    }
    let i = x[..n].partition_point(|v| *v <= at);
    if i == 0 {
        return Some(y[0]);
    }
    if i >= n {
        return Some(y[n - 1]);
    }
    Some(y[i - 1] + (y[i] - y[i - 1]) * frac_x(x[i - 1], x[i], at, log))
}

pub fn crossings(x: &[f64], y: &[f64], level: f64, dir: Dir, log: bool) -> Vec<f64> {
    let n = x.len().min(y.len());
    let mut out = vec![];
    for i in 0..n.saturating_sub(1) {
        let (a, b) = (y[i] - level, y[i + 1] - level);
        let up = a < 0.0 && b >= 0.0;
        let down = a > 0.0 && b <= 0.0;
        let hit = match dir {
            Dir::Rise => up,
            Dir::Fall => down,
        };
        if hit {
            out.push(interp_x(x[i], x[i + 1], a / (a - b), log));
        }
    }
    out
}

pub fn unwrap_deg(raw: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(raw.len());
    let mut off = 0.0;
    for (i, p) in raw.iter().enumerate() {
        if i > 0 {
            let d = p - raw[i - 1];
            if d > 180.0 {
                off -= 360.0;
            } else if d < -180.0 {
                off += 360.0;
            }
        }
        out.push(p + off);
    }
    out
}

pub fn round_sig(v: f64, digits: usize) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let prec = digits.max(1) - 1;
    format!("{:.*e}", prec, v).parse().unwrap_or(v)
}

fn trapz(x: &[f64], y: &[f64]) -> f64 {
    (1..x.len().min(y.len())).map(|i| (x[i] - x[i - 1]) * (y[i] + y[i - 1]) / 2.0).sum()
}

fn trapz_sq(x: &[f64], y: &[f64]) -> f64 {
    (1..x.len().min(y.len()))
        .map(|i| (x[i] - x[i - 1]) * (y[i] * y[i] + y[i] * y[i - 1] + y[i - 1] * y[i - 1]) / 3.0)
        .sum()
}

impl Sig {
    pub fn real(x: Vec<f64>, y: Vec<f64>) -> Self {
        Self { x, y, im: None, log: false }
    }
    pub fn ac(f: Vec<f64>, re: Vec<f64>, im: Vec<f64>) -> Self {
        Self { x: f, y: re, im: Some(im), log: true }
    }
    pub fn len(&self) -> usize {
        self.x.len()
    }
    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }
    fn rising(&self) -> bool {
        self.x.windows(2).all(|w| w[1] >= w[0])
    }
    pub fn window(&self, from: Option<f64>, to: Option<f64>) -> Result<Sig, String> {
        if self.x.is_empty() {
            return Err("vector has no points".into());
        }
        if from.is_none() && to.is_none() {
            return Ok(self.clone());
        }
        if !self.rising() {
            return Err("axis is not increasing".into());
        }
        let (a, b) = (self.x[0], self.x[self.len() - 1]);
        let (lo, hi) = (from.unwrap_or(a).max(a), to.unwrap_or(b).min(b));
        if lo > hi {
            return Err(format!("window {lo:e}..{hi:e} is outside data {a:e}..{b:e}"));
        }
        let start = self.x.partition_point(|&v| v <= lo);
        let end = start + self.x[start..].partition_point(|&v| v < hi);
        let mut w = Sig { x: vec![], y: vec![], im: self.im.as_ref().map(|_| vec![]), log: self.log };
        w.x.push(lo);
        w.y.push(value_at(&self.x, &self.y, lo, self.log).unwrap_or(0.0));
        if let (Some(wi), Some(si)) = (w.im.as_mut(), self.im.as_ref()) {
            wi.push(value_at(&self.x, si, lo, self.log).unwrap_or(0.0));
        }
        w.x.extend_from_slice(&self.x[start..end]);
        w.y.extend_from_slice(&self.y[start..end]);
        if let (Some(wi), Some(si)) = (w.im.as_mut(), self.im.as_ref()) {
            wi.extend_from_slice(&si[start..end]);
        }
        if hi > lo {
            w.x.push(hi);
            w.y.push(value_at(&self.x, &self.y, hi, self.log).unwrap_or(0.0));
            if let (Some(wi), Some(si)) = (w.im.as_mut(), self.im.as_ref()) {
                wi.push(value_at(&self.x, si, hi, self.log).unwrap_or(0.0));
            }
        }
        Ok(w)
    }
    pub fn span(&self) -> f64 {
        self.x[self.len() - 1] - self.x[0]
    }
    pub fn min(&self) -> f64 {
        self.y.iter().copied().fold(f64::INFINITY, f64::min)
    }
    pub fn max(&self) -> f64 {
        self.y.iter().copied().fold(f64::NEG_INFINITY, f64::max)
    }
    pub fn mean(&self) -> f64 {
        let s = self.span();
        if s > 0.0 && self.rising() {
            trapz(&self.x, &self.y) / s
        } else {
            self.y.iter().sum::<f64>() / self.len().max(1) as f64
        }
    }
    pub fn rms(&self) -> f64 {
        let s = self.span();
        if s > 0.0 && self.rising() {
            (trapz_sq(&self.x, &self.y) / s).sqrt()
        } else {
            (self.y.iter().map(|v| v * v).sum::<f64>() / self.len().max(1) as f64).sqrt()
        }
    }
    pub fn ac_rms(&self) -> f64 {
        let (r, m) = (self.rms(), self.mean());
        (r * r - m * m).max(0.0).sqrt()
    }
    pub fn settled(&self) -> f64 {
        let s = self.span();
        if s <= 0.0 || !self.rising() {
            return *self.y.last().unwrap_or(&0.0);
        }
        self.window(Some(self.x[self.len() - 1] - 0.02 * s), None)
            .map(|w| w.mean())
            .unwrap_or(*self.y.last().unwrap_or(&0.0))
    }
    pub fn db(&self) -> Vec<f64> {
        (0..self.len())
            .map(|i| {
                let mag = self.im.as_ref().map_or(self.y[i].abs(), |m| self.y[i].hypot(m[i]));
                20.0 * mag.max(1e-300).log10()
            })
            .collect()
    }
    pub fn phase(&self) -> Vec<f64> {
        match &self.im {
            Some(m) => unwrap_deg(&(0..self.len()).map(|i| m[i].atan2(self.y[i]).to_degrees()).collect::<Vec<_>>()),
            None => vec![0.0; self.len()],
        }
    }
}

/// Tian's method (2001) loop gain from voltage injection `(v1, i1)` and current injection `(v2, i2)` AC runs.
/// Both injection sources are 0 at DC so the closed-loop operating point is untouched.
pub fn tian(v1: &Sig, i1: &Sig, v2: &Sig, i2: &Sig) -> Result<Sig, String> {
    let n = v1.len();
    if n == 0 || [i1.len(), v2.len(), i2.len()].iter().any(|&l| l != n) {
        return Err("the two injection runs differ in length".into());
    }
    let c = |s: &Sig, k: usize| (s.y[k], s.im.as_ref().map_or(0.0, |m| m[k]));
    let mul = |a: (f64, f64), b: (f64, f64)| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
    let inv = |a: (f64, f64)| {
        let d = a.0 * a.0 + a.1 * a.1;
        (a.0 / d, -a.1 / d)
    };
    let (mut re, mut im) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for k in 0..n {
        let (a, b, p, q) = (c(v1, k), c(i1, k), c(v2, k), c(i2, k));
        let (x, y) = (mul(b, p), mul(a, q));
        let d = (2.0 * (x.0 - y.0) + a.0 + q.0, 2.0 * (x.1 - y.1) + a.1 + q.1);
        let e = inv(d);
        let t = inv((1.0 - e.0, -e.1));
        re.push(-t.0);
        im.push(-t.1);
    }
    Ok(Sig { x: v1.x.clone(), y: re, im: Some(im), log: true })
}

pub fn minus(a: &Sig, b: &Sig) -> Sig {
    let im = match (&a.im, &b.im) {
        (None, None) => None,
        _ => Some(
            (0..a.len())
                .map(|k| a.im.as_ref().map_or(0.0, |m| m[k]) - b.im.as_ref().map_or(0.0, |m| *m.get(k).unwrap_or(&0.0)))
                .collect(),
        ),
    };
    Sig {
        x: a.x.clone(),
        y: (0..a.len()).map(|k| a.y[k] - b.y.get(k).copied().unwrap_or(0.0)).collect(),
        im,
        log: a.log,
    }
}

/// Min-max bucket thinning so peaks and dips are preserved in compact JSON waveforms.
pub fn compact(s: &Sig, max_points: usize, digits: usize) -> Value {
    let len = s.len();
    let cap = max_points.max(4);
    let idx: Vec<usize> = if len <= cap {
        (0..len).collect()
    } else {
        let buckets = ((cap - 2) / 2).max(1);
        let mut ext: Vec<Option<(usize, usize)>> = vec![None; buckets];
        let yv = if s.im.is_some() { s.db() } else { s.y.clone() };
        for i in 0..len {
            let b = (i * buckets / len).min(buckets - 1);
            ext[b] = Some(match ext[b] {
                None => (i, i),
                Some((lo, hi)) => (if yv[i] < yv[lo] { i } else { lo }, if yv[i] > yv[hi] { i } else { hi }),
            });
        }
        let mut out = vec![0, len - 1];
        for (a, b) in ext.into_iter().flatten() {
            out.push(a);
            out.push(b);
        }
        out.sort_unstable();
        out.dedup();
        out
    };
    let pick_v = |v: &[f64]| idx.iter().map(|&i| round_sig(v[i], digits)).collect::<Vec<_>>();
    if s.im.is_some() {
        let db = s.db();
        let ph = s.phase();
        json!({
            "f": pick_v(&s.x),
            "db": idx.iter().map(|&i| (db[i] * 100.0).round() / 100.0).collect::<Vec<_>>(),
            "deg": idx.iter().map(|&i| (ph[i] * 10.0).round() / 10.0).collect::<Vec<_>>(),
            "of": len,
        })
    } else {
        json!({ "x": pick_v(&s.x), "y": pick_v(&s.y), "of": len })
    }
}

/// Parse an engineering number with SPICE suffixes (f, p, n, u, m, k, meg, g, t).
pub fn parse_spice_num(raw: &str) -> Option<f64> {
    let s = raw.trim().to_ascii_lowercase();
    if let Ok(v) = s.parse::<f64>() {
        return Some(v);
    }
    let suffixes: [(&str, f64); 10] = [
        ("meg", 1e6),
        ("f", 1e-15),
        ("p", 1e-12),
        ("n", 1e-9),
        ("u", 1e-6),
        ("m", 1e-3),
        ("k", 1e3),
        ("g", 1e9),
        ("t", 1e12),
        ("hz", 1.0),
    ];
    for &(suf, mult) in &suffixes {
        if let Some(num) = s.strip_suffix(suf)
            && let Ok(v) = num.parse::<f64>()
        {
            return Some(v * mult);
        }
    }
    None
}

/// Evaluate a named waveform measure (optional `from=`, `to=`, `level=`, `x=`, `drop=`, `band=`).
pub fn measure(kind: &str, params: &BTreeMap<String, f64>, sig: &Sig) -> Result<Value, String> {
    let w = sig.window(params.get("from").copied(), params.get("to").copied())?;
    if w.is_empty() {
        return Err("empty window".into());
    }
    let num = |v: f64| Ok(json!(round_sig(v, 6)));
    match kind {
        "min" => num(w.min()),
        "max" => num(w.max()),
        "mean" => num(w.mean()),
        "final" => num(w.settled()),
        "pp" | "ripple" => num(w.max() - w.min()),
        "rms" => num(w.rms()),
        "ripple_rms" => num(w.ac_rms()),
        "at" => {
            let x = *params.get("x").ok_or("`x` parameter is needed for `at`")?;
            if w.im.is_some() {
                let db = w.db();
                let ph = w.phase();
                let gdb = value_at(&w.x, &db, x, true).ok_or("x outside data")?;
                let pdeg = value_at(&w.x, &ph, x, true).ok_or("x outside data")?;
                Ok(json!({ "db": round_sig(gdb, 5), "deg": round_sig(pdeg, 5) }))
            } else {
                let y = value_at(&w.x, &w.y, x, w.log).ok_or("x outside data")?;
                num(y)
            }
        }
        "overshoot" => {
            let y0 = params.get("initial").copied().unwrap_or(w.y[0]);
            let yf = params.get("final").copied().unwrap_or_else(|| w.settled());
            let step = yf - y0;
            if step.abs() <= 1e-12 {
                return Err("no step in data".into());
            }
            let over = if step > 0.0 { (w.max() - yf).max(0.0) } else { (yf - w.min()).max(0.0) };
            num(over / step.abs() * 100.0)
        }
        "undershoot" => {
            let y0 = params.get("initial").copied().unwrap_or(w.y[0]);
            let yf = params.get("final").copied().unwrap_or_else(|| w.settled());
            let step = yf - y0;
            if step.abs() <= 1e-12 {
                return Err("no step in data".into());
            }
            let under = if step > 0.0 { (y0 - w.min()).max(0.0) } else { (w.max() - y0).max(0.0) };
            num(under / step.abs() * 100.0)
        }
        "rise_time" => {
            let (lo, hi) = (w.min(), w.max());
            let span = hi - lo;
            if span <= 1e-12 {
                return Err("no rising edge".into());
            }
            let t10 = crossings(&w.x, &w.y, lo + 0.1 * span, Dir::Rise, false)
                .first()
                .copied()
                .ok_or("no 10% rising crossing")?;
            let t90 = crossings(&w.x, &w.y, lo + 0.9 * span, Dir::Rise, false)
                .into_iter()
                .find(|&t| t >= t10)
                .ok_or("no 90% rising crossing")?;
            num(t90 - t10)
        }
        "fall_time" => {
            let (lo, hi) = (w.min(), w.max());
            let span = hi - lo;
            if span <= 1e-12 {
                return Err("no falling edge".into());
            }
            let t90 = crossings(&w.x, &w.y, lo + 0.9 * span, Dir::Fall, false)
                .first()
                .copied()
                .ok_or("no 90% falling crossing")?;
            let t10 = crossings(&w.x, &w.y, lo + 0.1 * span, Dir::Fall, false)
                .into_iter()
                .find(|&t| t >= t90)
                .ok_or("no 10% falling crossing")?;
            num(t10 - t90)
        }
        "settling_time" => {
            let y0 = params.get("initial").copied().unwrap_or(w.y[0]);
            let yf = params.get("final").copied().unwrap_or_else(|| w.settled());
            let band = params.get("tol").copied().unwrap_or_else(|| params.get("band").copied().unwrap_or(0.02) * (yf - y0).abs());
            if band <= 0.0 {
                return Err("no step for settling_time".into());
            }
            let last_out = (0..w.len()).rev().find(|&i| (w.y[i] - yf).abs() > band);
            match last_out {
                None => num(0.0),
                Some(i) if i + 1 >= w.len() => Err("signal has not settled within window".into()),
                Some(i) => num(w.x[i] - w.x[0]),
            }
        }
        "frequency" | "period" => {
            let lvl = params.get("level").copied().unwrap_or((w.min() + w.max()) / 2.0);
            let rises = crossings(&w.x, &w.y, lvl, Dir::Rise, false);
            if rises.len() < 2 {
                return Err("fewer than two rising crossings".into());
            }
            let per = (rises[rises.len() - 1] - rises[0]) / (rises.len() - 1) as f64;
            if kind == "period" { num(per) } else { num(1.0 / per) }
        }
        "dc_gain" => num(w.db()[0]),
        "gain_at" => {
            let f = *params.get("x").ok_or("`x` frequency is needed for gain_at")?;
            let db = w.db();
            num(value_at(&w.x, &db, f, true).ok_or("frequency outside sweep")?)
        }
        "phase_at" => {
            let f = *params.get("x").ok_or("`x` frequency is needed for phase_at")?;
            let ph = w.phase();
            num(value_at(&w.x, &ph, f, true).ok_or("frequency outside sweep")?)
        }
        "corner" | "f3db" | "bandwidth" => {
            let db = w.db();
            let drop = params.get("drop").copied().unwrap_or(HALF_POWER_DB);
            let peak = db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let dc = db[0];
            let hf = *db.last().unwrap();
            let target = peak - drop;
            let falls = crossings(&w.x, &db, target, Dir::Fall, true);
            let rises = crossings(&w.x, &db, target, Dir::Rise, true);
            if (dc - peak).abs() < 1.0 && !falls.is_empty() {
                num(falls[0])
            } else if (hf - peak).abs() < 1.0 && !rises.is_empty() {
                if kind == "bandwidth" {
                    return Err("high-pass has no upper corner for bandwidth".into());
                }
                num(rises[0])
            } else if !rises.is_empty() && !falls.is_empty() {
                let (lo, hi) = (rises[0], falls[0]);
                if kind == "bandwidth" {
                    num(hi - lo)
                } else {
                    Ok(json!({ "low": round_sig(lo, 6), "high": round_sig(hi, 6) }))
                }
            } else {
                Err("gain never drops by corner threshold; sweep further".into())
            }
        }
        "unity_gain_freq" => {
            let db = w.db();
            let lvl = params.get("level").copied().unwrap_or(0.0);
            let f = crossings(&w.x, &db, lvl, Dir::Fall, true)
                .first()
                .copied()
                .ok_or("gain never crosses 0 dB")?;
            num(f)
        }
        "phase_margin" => {
            let db = w.db();
            let ph = w.phase();
            let f = crossings(&w.x, &db, 0.0, Dir::Fall, true)
                .first()
                .copied()
                .ok_or("gain never crosses 0 dB")?;
            let p = value_at(&w.x, &ph, f, true).ok_or("crossover outside data")?;
            num(180.0 + p)
        }
        "gain_margin" => {
            let db = w.db();
            let ph = w.phase();
            let f = crossings(&w.x, &ph, -180.0, Dir::Fall, true)
                .first()
                .copied()
                .ok_or("phase never crosses -180 deg")?;
            let g = value_at(&w.x, &db, f, true).ok_or("crossing outside data")?;
            num(-g)
        }
        other => Err(format!("unknown measure {other:?}")),
    }
}

// --- SPICE deck helpers and ngspice runner with 4-step convergence retry ladder

const RETRY_LADDER: [(&str, &str); 4] = [
    ("baseline", ""),
    ("gear", ".options method=gear"),
    ("relaxed-tol", ".options itl4=500 gmin=1e-9 abstol=1e-8 vntol=1e-5 rshunt=1e9 reltol=3e-3"),
    ("gear+relaxed", ".options method=gear itl4=500 gmin=1e-9 abstol=1e-8 vntol=1e-5 rshunt=1e9 reltol=3e-3"),
];

/// Guard against accidental multi-million-point transient simulations before calling ngspice.
pub fn validate_analysis(analysis: &str) -> Result<String> {
    let a = analysis.trim();
    let lower = a.to_ascii_lowercase();
    if lower.starts_with(".tran") {
        let toks: Vec<&str> = a.split_whitespace().collect();
        if toks.len() >= 3
            && let (Some(step), Some(stop)) = (parse_spice_num(toks[1]), parse_spice_num(toks[2]))
        {
            let start = toks.get(3).and_then(|s| parse_spice_num(s)).unwrap_or(0.0);
            if step <= 0.0 || stop <= start {
                return Err(refused("usage", format!("invalid .tran parameters in {a:?}")));
            }
            let pts = (stop - start) / step;
            if pts > 20_000_000.0 {
                return Err(refused("usage", format!(".tran requests {:.0} points (> 20M limit); widen step or shorten stop", pts)));
            }
        }
        return Ok("TRAN".to_string());
    }
    if lower.starts_with(".ac") {
        return Ok("AC".to_string());
    }
    if lower.starts_with(".dc") {
        return Ok("DC".to_string());
    }
    if lower.starts_with(".op") {
        return Ok("OP".to_string());
    }
    Err(refused("usage", format!("analysis must start with .tran, .ac, .dc or .op: {a:?}")))
}

/// Apply component value overrides (`set: R1=2k`) in a SPICE netlist cleanly.
pub fn apply_overrides(deck: &str, overrides: &[(String, String)]) -> String {
    if overrides.is_empty() {
        return deck.to_string();
    }
    let map: BTreeMap<String, &str> = overrides.iter().map(|(k, v)| (k.to_ascii_uppercase(), v.as_str())).collect();
    let mut lines = vec![];
    for line in deck.lines() {
        let mut toks: Vec<&str> = line.split_whitespace().collect();
        if let Some(first) = toks.first()
            && let Some(&val) = map.get(&first.to_ascii_uppercase())
            && toks.len() >= 4
        {
            // Standard 2-pin SPICE line: `R1 n1 n2 value [rest...]`
            toks[3] = val;
            lines.push(toks.join(" "));
            continue;
        }
        lines.push(line.to_string());
    }
    lines.join("\n") + "\n"
}

/// Export a `.kicad_sch` to SPICE netlist via `kicad-cli`, or read an existing `.cir`/`.spice` file.
pub fn load_spice_deck(input: &Path, work: &Path) -> Result<String> {
    if !input.is_file() {
        return Err(refused("usage", format!("{}: no such input file", input.display())));
    }
    if input.extension().and_then(|s| s.to_str()) == Some("kicad_sch") {
        crate::gate::make_work(work)?;
        let out = work.join("exported.cir");
        let r = Command::new("kicad-cli")
            .args(["sch", "export", "netlist", "--format", "spice", "-o", out.to_str().unwrap_or(""), input.to_str().unwrap_or("")])
            .output()
            .map_err(|e| failed("kicad-cli", format!("running kicad-cli: {e}")))?;
        if !r.status.success() {
            return Err(failed(
                "kicad-cli",
                format!("kicad-cli spice export failed: {}", String::from_utf8_lossy(&r.stderr).trim()),
            ));
        }
        return std::fs::read_to_string(&out).with_context(|| format!("reading {}", out.display()));
    }
    std::fs::read_to_string(input).with_context(|| format!("reading {}", input.display()))
}

/// Parse an ASCII `wrdata` table (pairs of columns `x val` for real, or `x re im` for complex AC).
pub fn parse_wrdata(text: &str, signals: &[String], is_ac: bool) -> BTreeMap<String, Sig> {
    let mut cols: Vec<Vec<f64>> = vec![];
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('*') || line.starts_with('#') {
            continue;
        }
        let nums: Vec<f64> = line.split_whitespace().filter_map(|t| t.parse::<f64>().ok()).collect();
        if nums.len() < 2 {
            continue;
        }
        if cols.is_empty() {
            cols = vec![vec![]; nums.len()];
        }
        if nums.len() == cols.len() {
            for (i, v) in nums.into_iter().enumerate() {
                cols[i].push(v);
            }
        }
    }
    let mut out = BTreeMap::new();
    if cols.is_empty() {
        return out;
    }
    let stride = if is_ac { 3 } else { 2 };
    for (si, name) in signals.iter().enumerate() {
        let base = si * stride;
        if is_ac && base + 2 < cols.len() {
            out.insert(name.clone(), Sig::ac(cols[base].clone(), cols[base + 1].clone(), cols[base + 2].clone()));
        } else if !is_ac && base + 1 < cols.len() {
            out.insert(name.clone(), Sig::real(cols[base].clone(), cols[base + 1].clone()));
        }
    }
    out
}

/// Strip `.end` from a deck and wrap it with an analysis + `.control` `wrdata` block.
pub fn build_run_deck(base_deck: &str, analysis: &str, signals: &[String], extra_opts: &str, wrdata_path: &Path) -> String {
    let body: String = base_deck
        .lines()
        .filter(|l| !l.trim().eq_ignore_ascii_case(".end"))
        .collect::<Vec<_>>()
        .join("\n");
    let sig_exprs = signals.join(" ");
    format!(
        "{body}\n{extra_opts}\n.control\nset wr_vecnames\nset wr_singlescale=0\n{analysis}\nwrdata {} {sig_exprs}\nquit\n.endc\n.end\n",
        wrdata_path.display()
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct SimReport {
    pub analysis: String,
    pub converged_with: Option<String>,
    pub retries: Vec<String>,
    pub signals: BTreeMap<String, Value>,
    pub measures: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waves: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deck: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoopGainReport {
    pub break_nodes: [String; 2],
    pub analysis: String,
    pub dc_gain_db: Option<f64>,
    pub crossover_hz: Option<f64>,
    pub phase_margin_deg: Option<f64>,
    pub gain_margin_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waves: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SweepRow {
    pub param_value: String,
    pub measures: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SweepReport {
    pub param: String,
    pub analysis: String,
    pub rows: Vec<SweepRow>,
}

fn invoke_ngspice(ngspice_bin: &str, deck_path: &Path) -> Result<(bool, String)> {
    let r = Command::new(ngspice_bin)
        .args(["-b", deck_path.to_str().unwrap_or("")])
        .output()
        .map_err(|e| failed("ngspice", format!("running {ngspice_bin}: {e} (install ngspice or set PCB_NGSPICE)")))?;
    let log = format!("{}\n{}", String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr));
    Ok((r.status.success(), log))
}

fn run_with_retry(
    ngspice_bin: &str,
    base_deck: &str,
    analysis: &str,
    signals: &[String],
    work: &Path,
    tag: &str,
    is_ac: bool,
) -> Result<(BTreeMap<String, Sig>, String, Vec<String>)> {
    crate::gate::make_work(work)?;
    let mut retries = vec![];
    for &(label, extra_opt) in &RETRY_LADDER {
        let deck_path = work.join(format!("{tag}_{label}.cir"));
        let data_path = work.join(format!("{tag}_{label}.dat"));
        let _ = std::fs::remove_file(&data_path);
        let deck = build_run_deck(base_deck, analysis, signals, extra_opt, &data_path);
        std::fs::write(&deck_path, &deck)?;
        let (ok, log) = invoke_ngspice(ngspice_bin, &deck_path)?;
        if ok && data_path.is_file() {
            let text = std::fs::read_to_string(&data_path)?;
            let parsed = parse_wrdata(&text, signals, is_ac);
            if !parsed.is_empty() && parsed.values().all(|s| !s.is_empty()) {
                return Ok((parsed, label.to_string(), retries));
            }
        }
        let reason = log
            .lines()
            .find(|l| l.to_ascii_lowercase().contains("error") || l.to_ascii_lowercase().contains("timestep") || l.to_ascii_lowercase().contains("converg"))
            .unwrap_or("no waveform output")
            .trim()
            .to_string();
        retries.push(format!("{label}: {reason}"));
        if is_ac {
            break;
        }
    }
    Err(failed("ngspice", format!("simulation failed after convergence ladder: {}", retries.join("; "))))
}

/// Parse a measure spec `"name=kind SIG [key=val ...]"` into `(name, kind, sig, params)`.
pub fn parse_measure_spec(raw: &str) -> Result<(String, String, String, BTreeMap<String, f64>)> {
    let Some((name, rhs)) = raw.split_once('=') else {
        return Err(refused("usage", format!("bad --measure {raw:?}: expected NAME=KIND SIG [k=v ...]")));
    };
    let toks: Vec<&str> = rhs.split_whitespace().collect();
    if toks.len() < 2 {
        return Err(refused("usage", format!("bad --measure {raw:?}: expected NAME=KIND SIG [k=v ...]")));
    }
    let mut params = BTreeMap::new();
    for tok in &toks[2..] {
        if let Some((k, v)) = tok.split_once('=')
            && let Some(n) = parse_spice_num(v)
        {
            params.insert(k.to_string(), n);
        }
    }
    Ok((name.trim().to_string(), toks[0].to_string(), toks[1].to_string(), params))
}

pub fn cmd_run(
    input: &Path,
    analysis: &str,
    signals: &[String],
    measure_specs: &[String],
    overrides: &[(String, String)],
    waves_max: Option<usize>,
    netlist_only: bool,
    ngspice_bin: &str,
    work: &Path,
) -> Result<SimReport> {
    let kind = validate_analysis(analysis)?;
    let is_ac = kind == "AC";
    let base_raw = load_spice_deck(input, work)?;
    let base = apply_overrides(&base_raw, overrides);
    let mut parsed_measures = vec![];
    let mut all_sigs: Vec<String> = signals.to_vec();
    for spec in measure_specs {
        let pm = parse_measure_spec(spec)?;
        if !all_sigs.contains(&pm.2) {
            all_sigs.push(pm.2.clone());
        }
        parsed_measures.push(pm);
    }
    if all_sigs.is_empty() {
        return Err(refused("usage", "specify at least one --signal or --measure"));
    }
    if netlist_only {
        let deck = build_run_deck(&base, analysis, &all_sigs, "", &work.join("out.dat"));
        return Ok(SimReport {
            analysis: kind,
            converged_with: None,
            retries: vec![],
            signals: BTreeMap::new(),
            measures: BTreeMap::new(),
            waves: None,
            deck: Some(deck),
        });
    }

    let (vecs, converged, retries) = run_with_retry(ngspice_bin, &base, analysis, &all_sigs, work, "run", is_ac)?;
    let mut sig_summaries = BTreeMap::new();
    let mut waves_out = BTreeMap::new();
    for (name, sig) in &vecs {
        let sum = if sig.im.is_some() {
            let db = sig.db();
            json!({
                "n": sig.len(),
                "from": round_sig(sig.x[0], 5),
                "to": round_sig(sig.x[sig.len() - 1], 5),
                "first_db": (db[0] * 100.0).round() / 100.0,
                "last_db": (db[db.len() - 1] * 100.0).round() / 100.0,
            })
        } else {
            json!({
                "n": sig.len(),
                "from": round_sig(sig.x[0], 5),
                "to": round_sig(sig.x[sig.len() - 1], 5),
                "min": round_sig(sig.min(), 5),
                "max": round_sig(sig.max(), 5),
                "mean": round_sig(sig.mean(), 5),
                "final": round_sig(sig.settled(), 5),
            })
        };
        sig_summaries.insert(name.clone(), sum);
        if let Some(n) = waves_max {
            waves_out.insert(name.clone(), compact(sig, n, 5));
        }
    }
    let mut meas_out = BTreeMap::new();
    for (mname, mkind, msig, mparams) in parsed_measures {
        let sig = vecs.get(&msig).ok_or_else(|| failed("ngspice", format!("signal {msig} missing from simulation output")))?;
        let val = measure(&mkind, &mparams, sig).map_err(|e| refused("usage", format!("measure {mname}: {e}")))?;
        meas_out.insert(mname, val);
    }

    Ok(SimReport {
        analysis: kind,
        converged_with: Some(converged),
        retries,
        signals: sig_summaries,
        measures: meas_out,
        waves: waves_max.map(|_| waves_out),
        deck: None,
    })
}

/// Run Tian's method loop-gain measurement across a split feedback node `(node_x, node_y)`.
pub fn cmd_loopgain(
    input: &Path,
    node_x: &str,
    node_y: &str,
    analysis: &str,
    waves_max: Option<usize>,
    ngspice_bin: &str,
    work: &Path,
) -> Result<LoopGainReport> {
    let kind = validate_analysis(analysis)?;
    if kind != "AC" {
        return Err(refused("usage", "loopgain requires an .ac analysis"));
    }
    let base = load_spice_deck(input, work)?;
    let sigs = vec![format!("v({node_x})"), "v_tian_inj#branch".to_string()];

    // Run 0: baseline (both 0 AC), Run 1: Vi=1 Ii=0, Run 2: Vi=0 Ii=1
    let inject = |vi: f64, ii: f64| {
        format!(
            "{}\nV_tian_inj {node_x} {node_y} DC 0 AC {vi}\nI_tian_inj 0 {node_x} DC 0 AC {ii}\n",
            base.lines().filter(|l| !l.trim().eq_ignore_ascii_case(".end")).collect::<Vec<_>>().join("\n")
        )
    };
    let (r0, _, _) = run_with_retry(ngspice_bin, &inject(0.0, 0.0), analysis, &sigs, work, "lg0", true)?;
    let (r1, _, _) = run_with_retry(ngspice_bin, &inject(1.0, 0.0), analysis, &sigs, work, "lg1", true)?;
    let (r2, _, _) = run_with_retry(ngspice_bin, &inject(0.0, 1.0), analysis, &sigs, work, "lg2", true)?;

    let v1 = minus(&r1[&sigs[0]], &r0[&sigs[0]]);
    let i1 = minus(&r1[&sigs[1]], &r0[&sigs[1]]);
    let v2 = minus(&r2[&sigs[0]], &r0[&sigs[0]]);
    let i2 = minus(&r2[&sigs[1]], &r0[&sigs[1]]);
    let lg = tian(&v1, &i1, &v2, &i2).map_err(|e| failed("ngspice", e))?;

    let empty = BTreeMap::new();
    let dc_gain_db = measure("dc_gain", &empty, &lg).ok().and_then(|v| v.as_f64());
    let crossover_hz = measure("unity_gain_freq", &empty, &lg).ok().and_then(|v| v.as_f64());
    let phase_margin_deg = measure("phase_margin", &empty, &lg).ok().and_then(|v| v.as_f64());
    let gain_margin_db = measure("gain_margin", &empty, &lg).ok().and_then(|v| v.as_f64());

    Ok(LoopGainReport {
        break_nodes: [node_x.to_string(), node_y.to_string()],
        analysis: analysis.to_string(),
        dc_gain_db,
        crossover_hz,
        phase_margin_deg,
        gain_margin_db,
        waves: waves_max.map(|n| compact(&lg, n, 5)),
    })
}

pub fn cmd_sweep(
    input: &Path,
    param: &str,
    values: &[String],
    analysis: &str,
    measure_specs: &[String],
    ngspice_bin: &str,
    work: &Path,
) -> Result<SweepReport> {
    if values.is_empty() {
        return Err(refused("usage", "--values must list at least one value"));
    }
    let mut rows = vec![];
    for (idx, val) in values.iter().enumerate() {
        let subwork = work.join(format!("sw_{idx}"));
        let rep = cmd_run(
            input,
            analysis,
            &[],
            measure_specs,
            &[(param.to_string(), val.clone())],
            None,
            false,
            ngspice_bin,
            &subwork,
        )?;
        rows.push(SweepRow { param_value: val.clone(), measures: rep.measures });
    }
    Ok(SweepReport { param: param.to_string(), analysis: analysis.to_string(), rows })
}

/// Pure-Rust waveform measure command on an existing CSV/TSV/wrdata file (no ngspice required).
pub fn cmd_measure_file(data_path: &Path, signal_names: &[String], is_ac: bool, measure_specs: &[String], waves_max: Option<usize>) -> Result<SimReport> {
    let text = std::fs::read_to_string(data_path).with_context(|| format!("reading {}", data_path.display()))?;
    let vecs = parse_wrdata(&text, signal_names, is_ac);
    if vecs.is_empty() {
        return Err(refused("usage", format!("no numeric waveform columns parsed from {}", data_path.display())));
    }
    let mut meas_out = BTreeMap::new();
    for spec in measure_specs {
        let (mname, mkind, msig, mparams) = parse_measure_spec(spec)?;
        let sig = vecs.get(&msig).ok_or_else(|| refused("usage", format!("signal {msig} not in --signals")))?;
        let val = measure(&mkind, &mparams, sig).map_err(|e| refused("usage", format!("measure {mname}: {e}")))?;
        meas_out.insert(mname, val);
    }
    let mut waves_out = BTreeMap::new();
    let mut sig_sums = BTreeMap::new();
    for (name, sig) in &vecs {
        sig_sums.insert(name.clone(), json!({ "n": sig.len(), "from": round_sig(sig.x[0], 5), "to": round_sig(sig.x[sig.len() - 1], 5) }));
        if let Some(n) = waves_max {
            waves_out.insert(name.clone(), compact(sig, n, 5));
        }
    }
    Ok(SimReport {
        analysis: if is_ac { "AC" } else { "TRAN" }.to_string(),
        converged_with: Some("file".to_string()),
        retries: vec![],
        signals: sig_sums,
        measures: meas_out,
        waves: waves_max.map(|_| waves_out),
        deck: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn rc_lowpass_corner_and_step_measures_are_exact() {
        // 1 kOhm * 100 nF -> fc = 1591.55 Hz
        let (r, c) = (1e3, 100e-9);
        let fc = 1.0 / (2.0 * PI * r * c);
        let mut f = vec![];
        let mut re = vec![];
        let mut im = vec![];
        for i in 0..=140 {
            let fv = 1.0 * 10f64.powf(i as f64 / 20.0);
            let w = 2.0 * PI * fv * r * c;
            let d = 1.0 + w * w;
            f.push(fv);
            re.push(1.0 / d);
            im.push(-w / d);
        }
        let ac = Sig::ac(f, re, im);
        let empty = BTreeMap::new();
        let got_fc = measure("corner", &empty, &ac).unwrap().as_f64().unwrap();
        assert!((got_fc - fc).abs() / fc < 0.005, "got {got_fc}, want {fc}");

        // RC step: tau = 1 ms -> rise_time = tau * ln(9), settling(2%) = tau * ln(50)
        let tau = 1e-3;
        let x: Vec<f64> = (0..=2000).map(|i| 10.0 * tau * i as f64 / 2000.0).collect();
        let y: Vec<f64> = x.iter().map(|&t| 5.0 * (1.0 - (-t / tau).exp())).collect();
        let tr = Sig::real(x, y);
        let rt = measure("rise_time", &empty, &tr).unwrap().as_f64().unwrap();
        assert!((rt - tau * 9f64.ln()).abs() / (tau * 9f64.ln()) < 0.005);
        let st = measure("settling_time", &empty, &tr).unwrap().as_f64().unwrap();
        assert!((st - tau * 50f64.ln()).abs() / (tau * 50f64.ln()) < 0.005);
    }

    #[test]
    fn tian_loop_gain_recovers_single_pole_opamp_margins() {
        // Closed-loop op-amp with open-loop A(s) = A0 / (1 + s/w0), beta = 0.5 -> T(s) = beta * A(s).
        // Ideal infinite Zin, zero Zout -> v1 = 1/(1+T), i1 = 0, v2 = 0, i2 = 0 -> actually let's use exact Tian check
        // with finite R1=1k, R2=1k: A = 1/(1+T), q = T/(1+T), b = 0, p = 0 => d = A + q = 1, wait:
        // With v1 = 1/(1+T), i1 = 0, v2 = 0, i2 = 1/(1+T) -> d = (1+1)/(1+T) = 2/(1+T), e = (1+T)/2,
        // 1 - e = (1-T)/2, t = 2/(1-T) ... wait: verify with Tian's identity:
        // For voltage-only break (i1=0, v2=0, i2=-1): a = 1/(1+T), q = -1 -> d = a + q = -T/(1+T),
        // e = -(1+T)/T, 1 - e = (2T+1)/T ... Let's use the exact known op-amp 2-port:
        // In Tian (2001): voltage injection gives a = V(x) = T/(1+T), current injection gives q = I(Vi) = -1/(1+T), b=0, p=0 ->
        // d = a + q = (T - 1)/(1+T) ... wait: check with a = 1/(1+T), q = 0, b = 0, p = 0:
        // d = 1/(1+T), e = 1+T, 1 - e = -T, -1/(1-e) = 1/T!Wait: check reciprocal:
        // If a = T/(1+T), b = 0, p = 0, q = 0: d = T/(1+T), e = (1+T)/T = 1 + 1/T, 1 - e = -1/T, -1/(1-e) = T!
        // YES! Because Vi is between x (+) and y (-): V(x) = T/(1+T) when y is driven by -T*V(x) + V(x) = Vi!
        let a0 = 100.0; // 40 dB DC loop gain, 2 poles at 1 kHz and 100 kHz
        let (f1, f2) = (1e3, 1e5);
        let mut fs = vec![];
        let mut v1_re = vec![];
        let mut v1_im = vec![];
        let zeros = vec![0.0; 121];
        for i in 0..=120 {
            let f = 10.0 * 10f64.powf(i as f64 / 20.0);
            // T(s) = a0 / ((1 + j f/f1)(1 + j f/f2))
            let d1 = (1.0, f / f1);
            let d2 = (1.0, f / f2);
            let den = (d1.0 * d2.0 - d1.1 * d2.1, d1.0 * d2.1 + d1.1 * d2.0);
            let dm2 = den.0 * den.0 + den.1 * den.1;
            let t = (a0 * den.0 / dm2, -a0 * den.1 / dm2);
            // a = T / (1 + T)
            let op = (1.0 + t.0, t.1);
            let op2 = op.0 * op.0 + op.1 * op.1;
            let a = ((t.0 * op.0 + t.1 * op.1) / op2, (t.1 * op.0 - t.0 * op.1) / op2);
            fs.push(f);
            v1_re.push(a.0);
            v1_im.push(a.1);
        }
        let v1 = Sig::ac(fs.clone(), v1_re, v1_im);
        let z = Sig::ac(fs, zeros.clone(), zeros);
        let lg = tian(&v1, &z, &z, &z).unwrap();
        let empty = BTreeMap::new();
        let dc = measure("dc_gain", &empty, &lg).unwrap().as_f64().unwrap();
        assert!((dc - 40.0).abs() < 0.1, "dc gain {dc}");
        let pm = measure("phase_margin", &empty, &lg).unwrap().as_f64().unwrap();
        assert!(pm > 40.0 && pm < 60.0, "expected ~52 deg PM, got {pm}");
    }
}
