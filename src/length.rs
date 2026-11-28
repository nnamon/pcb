//! Routed length pad to pad, with the via barrels a path goes through (0.13.0), and the reference plane under a
//! signal's track.
//!
//! Source: am3356-sbc 0.2.0. Its DDR3 nets were matched on planar track length alone, which leaves out the barrel
//! of each via between the layers the signal uses; with the barrels counted, 21 nets were 1.1 to 2.0 mm from
//! their reference, against TI's ±0.635 mm window (am3356-sbc commit fe7216b, fixed in 872e3ab).
//!
//! A net's copper is a graph. Its nodes are track ends (ends within 5 µm of each other are one: a router writes
//! 54.2 and 54.200096 for one point), a node per pad per copper layer the pad is on, and a node per via per layer its
//! barrel reaches. A track joins its two ends and weighs its length (an arc its arc length); a track end joins a pad
//! it lies in and a via whose pad it lies in, at no cost; a via joins a pad it stands in (via in pad) on the layers
//! both reach; a via's or plated hole's nodes on neighbouring layers are joined by the distance between those layers'
//! copper, from the board's stackup. A fill joins what lies in it by the straight lines between them. A track is
//! cut where another track's end, a via or a pad meets its middle, so a path counts only the part it uses. The
//! length of a member is the shortest path from one of its start pads to one of its end pads.
//!
//! Nothing here flags two track ends that touch: on am3356-sbc a check for ends that only touch gave 313 findings,
//! every one the two ends of a real 0.1 mm segment.

use crate::board::Board;
use crate::route::{in_pad, pad_on_layer, point_in_poly, point_seg_dist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

pub type P = (f64, f64);

/// Track ends closer than this are one point (router rounding).
pub const JOIN_MM: f64 = 0.005;

/// `[[length]]` in pcb.toml: nets or paths whose routed lengths must agree.
#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// Nets measured from `from` to `to`; `*` and `?` match any run of characters and any one character.
    #[serde(default)]
    pub nets: Vec<String>,
    /// Where each net's length starts and ends: a reference (every pad of that part on the net) or `REF.PAD`.
    pub from: Option<String>,
    pub to: Option<String>,
    /// Paths through series parts, each `END NET END [NET END ...]`: `"J1.A6 USB0_DP_C D1 USB0_DP U1"` is J1's
    /// pad A6 to D1 on USB0_DP_C, then D1 to U1 on USB0_DP.
    #[serde(default)]
    pub paths: Vec<String>,
    /// The member every other is held to: a net of `nets` (or another net, measured `from` to `to`, which then
    /// joins the group) or one of `paths`.
    pub reference: Option<String>,
    /// Most a member may differ from the reference; with no reference, from every other member.
    pub max_delta_mm: Option<f64>,
    pub min_mm: Option<f64>,
    pub max_mm: Option<f64>,
    /// Most copper of a member's net off its path (a stub or a branch).
    pub max_stub_mm: Option<f64>,
    /// Nets that are one differential pair: `pcb tune` lengthens them together, by the same amount.
    #[serde(default)]
    pub pairs: Vec<[String; 2]>,
    /// How `pcb tune` may change this group's copper.
    pub tune: Option<TuneRule>,
    pub why: String,
}

/// `[length.tune]`: what `pcb tune` may do to a group.
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct TuneRule {
    /// Layers a local reroute may use (default: the layers the group's tracks are on).
    pub layers: Option<Vec<String>>,
    /// How far inside the window a tuned member must land, mm (default 0.08).
    pub margin_mm: Option<f64>,
    /// Copper of other nets kept this far from new tracks, mm (default: the board's own clearance plus 0.01).
    pub clearance_mm: Option<f64>,
    /// Serpentine bump height limit, mm (default 1.2).
    pub max_bump_mm: Option<f64>,
}

/// `[[return_path]]` in pcb.toml: nets whose track must have plane copper on the layers next to it.
#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ReturnPath {
    /// Nets, with `*` and `?` as in `[[length]]`.
    pub nets: Vec<String>,
    /// For each signal layer, the layers whose fill is its reference (default: the copper layers next to it in the
    /// stack). A layer not named is not judged.
    pub layers: Option<BTreeMap<String, Vec<String>>>,
    /// Track this close to a via's centre is not judged: the via's clearance hole in the plane (default 0.45 mm).
    pub antipad_mm: Option<f64>,
    /// Most track of one net on one layer with no fill on a reference layer, mm (default 0.05).
    pub max_bare_mm: Option<f64>,
    pub why: String,
}

/// Each copper layer's height through the board (the middle of its copper, mm from the top of F.Cu), in stack
/// order, and whether the board's stackup gave it.
#[derive(Debug, Clone)]
pub struct Stack {
    pub layers: Vec<String>,
    pub z: Vec<f64>,
    pub from_stackup: bool,
}

impl Stack {
    pub fn index(&self, layer: &str) -> Option<usize> {
        self.layers.iter().position(|l| l == layer)
    }
    pub fn gap(&self, a: usize, c: usize) -> f64 {
        (self.z[a] - self.z[c]).abs()
    }
}

/// The board's stack: copper heights from `(setup (stackup ...))`; without one, the board's thickness (`(general
/// (thickness ...))`, 1.6 mm when absent) shared evenly between the copper layers.
pub fn stack(b: &Board) -> Stack {
    let layers: Vec<String> = if b.copper_layers.is_empty() { vec!["F.Cu".into(), "B.Cu".into()] } else { b.copper_layers.clone() };
    let mut z: BTreeMap<String, f64> = BTreeMap::new();
    if let Some(st) = b.root.find("setup").and_then(|s| s.find("stackup")) {
        let mut at = 0.0;
        let mut started = false;
        for l in st.find_all("layer") {
            let name = l.arg(1).unwrap_or("");
            let t: f64 = l.find_all("thickness").filter_map(|t| t.num(1)).sum();
            if name.ends_with(".Cu") {
                started = true;
                z.insert(name.to_string(), at + t / 2.0);
            }
            if started {
                at += t;
            }
        }
    }
    if layers.iter().all(|l| z.contains_key(l)) && layers.len() >= 2 {
        let zs = layers.iter().map(|l| z[l]).collect();
        return Stack { layers, z: zs, from_stackup: true };
    }
    let t = b.root.find("general").and_then(|g| g.find("thickness")).and_then(|t| t.num(1)).unwrap_or(1.6);
    let n = layers.len().max(2) - 1;
    let zs = (0..layers.len()).map(|i| t * i as f64 / n as f64).collect();
    Stack { layers, z: zs, from_stackup: false }
}

/// Whether a name matches a pattern of `*` (any run) and `?` (any one character).
pub fn glob(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

/// The board's nets a list of names and patterns names, sorted, each once; and the entries that matched nothing.
pub fn expand(b: &Board, pats: &[String]) -> (Vec<String>, Vec<String>) {
    let mut out = BTreeSet::new();
    let mut none = vec![];
    for p in pats {
        let hits: Vec<&String> = if p.contains('*') || p.contains('?') { b.nets.iter().filter(|n| glob(p, n)).collect() } else { b.nets.get(p).into_iter().collect() };
        if hits.is_empty() {
            none.push(p.clone());
        }
        out.extend(hits.into_iter().cloned());
    }
    (out.into_iter().collect(), none)
}

/// One straight piece of copper of the net being measured or tuned.
#[derive(Debug, Clone)]
pub struct Seg {
    pub a: P,
    pub b: P,
    pub layer: String,
    pub width: f64,
    /// An arc: its points (the length is theirs), and it is never cut or changed.
    pub arc: Option<Vec<P>>,
    /// The board's track or arc it is, by index into `Board::tracks` (or `arcs`); None for new copper.
    pub track: Option<usize>,
    pub locked: bool,
}

impl Seg {
    pub fn len(&self) -> f64 {
        match &self.arc {
            Some(p) => arc_len(p),
            None => dist(self.a, self.b),
        }
    }
}

/// An arc's length from its radius and angle, through its first, middle and last points (review 30, 7: its 16
/// chords read a 2 mm half circle 0.010 mm short). The inscribed angle at the middle point, t, gives the radius
/// |AB| / (2 sin t) and the arc through it 2(pi - t).
fn arc_len(p: &[P]) -> f64 {
    let chords: f64 = p.windows(2).map(|w| dist(w[0], w[1])).sum();
    if p.len() < 3 {
        return chords;
    }
    let (a, m, b) = (p[0], p[p.len() / 2], p[p.len() - 1]);
    let (u, v) = ((a.0 - m.0, a.1 - m.1), (b.0 - m.0, b.1 - m.1));
    let (nu, nv) = (u.0.hypot(u.1), v.0.hypot(v.1));
    if nu < 1e-9 || nv < 1e-9 {
        return chords;
    }
    let t = ((u.0 * v.0 + u.1 * v.1) / (nu * nv)).clamp(-1.0, 1.0).acos();
    let st = t.sin();
    if st < 1e-6 {
        return chords;
    }
    dist(a, b) / (2.0 * st) * 2.0 * (std::f64::consts::PI - t)
}

#[derive(Debug, Clone)]
pub struct ViaC {
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub drill: f64,
    /// The first and last stack index its barrel reaches.
    pub lo: usize,
    pub hi: usize,
    pub via: Option<usize>,
    pub locked: bool,
}

#[derive(Debug, Clone)]
pub struct PadC {
    pub fp: usize,
    pub pad: usize,
    pub reference: String,
    pub number: String,
    /// Stack indexes of the copper layers it is on.
    pub on: Vec<usize>,
    /// A plated hole: its layers are joined through the barrel.
    pub plated: bool,
}

/// One net's copper, as `pcb length` measures it and `pcb tune` changes it.
#[derive(Debug, Clone)]
pub struct Copper {
    pub net: String,
    pub segs: Vec<Seg>,
    pub vias: Vec<ViaC>,
    pub pads: Vec<PadC>,
    pub fills: Vec<(String, Vec<P>)>,
}

pub fn dist(a: P, c: P) -> f64 {
    (a.0 - c.0).hypot(a.1 - c.1)
}

impl Copper {
    pub fn of(b: &Board, st: &Stack, net: &str) -> Copper {
        let mut segs = vec![];
        for (i, t) in b.tracks.iter().enumerate().filter(|(_, t)| t.net == net) {
            segs.push(Seg { a: (t.x0, t.y0), b: (t.x1, t.y1), layer: t.layer.clone(), width: t.width, arc: None, track: Some(i), locked: t.locked });
        }
        for (i, a) in b.arcs.iter().enumerate().filter(|(_, a)| a.net == net) {
            segs.push(Seg { a: a.start, b: a.end, layer: a.layer.clone(), width: a.width, arc: Some(a.pts.clone()), track: Some(usize::MAX - i), locked: a.locked });
        }
        let mut vias = vec![];
        for (i, v) in b.vias.iter().enumerate().filter(|(_, v)| v.net == net) {
            let ends: Vec<usize> = v.layers.iter().filter_map(|l| st.index(l)).collect();
            let (lo, hi) = (ends.iter().copied().min().unwrap_or(0), ends.iter().copied().max().unwrap_or(st.layers.len() - 1));
            vias.push(ViaC { x: v.x, y: v.y, size: v.size, drill: v.drill, lo, hi, via: Some(i), locked: v.locked });
        }
        let mut pads = vec![];
        for (fi, f) in b.footprints.iter().enumerate() {
            for (pi, p) in f.pads.iter().enumerate().filter(|(_, p)| p.net == net) {
                let on: Vec<usize> = (0..st.layers.len()).filter(|&k| pad_on_layer(p, &st.layers[k])).collect();
                pads.push(PadC { fp: fi, pad: pi, reference: f.reference.clone(), number: p.number.clone(), on, plated: p.kind == "thru_hole" });
            }
        }
        let fills = b.zones.iter().filter(|z| z.net == net).flat_map(|z| z.filled.iter().cloned()).collect();
        Copper { net: net.to_string(), segs, vias, pads, fills }
    }

    /// Planar length of every track and arc of the net.
    pub fn planar(&self) -> f64 {
        self.segs.iter().map(|s| s.len()).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Edge {
    /// A piece of a track, by index into `Graph::pieces`.
    Piece(usize),
    Barrel,
    Zero,
    Fill,
}

/// A track, or the part of one between two cuts.
#[derive(Debug, Clone)]
pub struct Piece {
    pub seg: usize,
    pub a: P,
    pub b: P,
    /// It is its whole track.
    pub whole: bool,
}

pub struct Graph {
    adj: Vec<Vec<(usize, f64, Edge)>>,
    /// Each pad's node on each layer it is on: (pad index into `Copper::pads`, stack index) to node.
    pad_node: BTreeMap<(usize, usize), usize>,
    pub pieces: Vec<Piece>,
    /// Each node's (layer, point), for a node that is a track end or a via on a layer.
    pub at: Vec<Option<(usize, P)>>,
    /// The via a node belongs to, if any.
    pub via_of: Vec<Option<usize>>,
}

/// A path through the copper and what it is made of.
#[derive(Debug, Clone, Serialize)]
pub struct Path {
    pub mm: f64,
    pub planar_mm: f64,
    pub barrel_mm: f64,
    pub vias: usize,
    /// The pads it runs between, as REF.PAD.
    pub from: String,
    pub to: String,
    /// The pieces it uses, in order, each with whether it is walked from `a` to `b`.
    #[serde(skip)]
    pub pieces: Vec<(usize, bool)>,
}

impl Graph {
    pub fn build(c: &Copper, st: &Stack, b: &Board) -> Graph {
        let li = |l: &str| st.index(l);
        let pads: Vec<&crate::board::Pad> = c.pads.iter().map(|p| &b.footprints[p.fp].pads[p.pad]).collect();
        // cut each straight track where another's end, a via or a pad meets its middle
        let mut pieces: Vec<Piece> = vec![];
        for (i, s) in c.segs.iter().enumerate() {
            if s.arc.is_some() {
                pieces.push(Piece { seg: i, a: s.a, b: s.b, whole: true });
                continue;
            }
            let (dx, dy) = (s.b.0 - s.a.0, s.b.1 - s.a.1);
            let len2 = dx * dx + dy * dy;
            if len2 < 1e-12 {
                pieces.push(Piece { seg: i, a: s.a, b: s.b, whole: true });
                continue;
            }
            let along = |q: P| ((q.0 - s.a.0) * dx + (q.1 - s.a.1) * dy) / len2;
            let on = |t: f64| (s.a.0 + dx * t, s.a.1 + dy * t);
            let mut cuts: Vec<f64> = vec![];
            for (j, o) in c.segs.iter().enumerate() {
                if j != i && o.layer == s.layer {
                    cuts.extend([o.a, o.b].into_iter().filter(|q| point_seg_dist(*q, s.a, s.b) <= JOIN_MM).map(along));
                }
            }
            let sl = li(&s.layer);
            for v in &c.vias {
                // only a via on the centre line: a track that passes beside a via is not joined to it, and one
                // whose end lies in it joins it at that end
                if sl.is_some_and(|k| v.lo <= k && k <= v.hi) && point_seg_dist((v.x, v.y), s.a, s.b) <= JOIN_MM {
                    cuts.push(along((v.x, v.y)));
                }
            }
            for p in &pads {
                let t = along((p.x, p.y));
                if pad_on_layer(p, &s.layer) && (0.0..=1.0).contains(&t) && in_pad(p, on(t)) {
                    cuts.push(t);
                }
            }
            let eps = JOIN_MM / len2.sqrt();
            cuts.retain(|t| *t > eps && *t < 1.0 - eps);
            cuts.sort_by(|a, c| a.total_cmp(c));
            cuts.dedup_by(|a, c| (*a - *c).abs() < eps);
            let whole = cuts.is_empty();
            let mut from = s.a;
            for t in cuts {
                pieces.push(Piece { seg: i, a: from, b: on(t), whole: false });
                from = on(t);
            }
            pieces.push(Piece { seg: i, a: from, b: s.b, whole });
        }
        // track ends: two per piece, joined when within JOIN_MM on one layer
        let ne = 2 * pieces.len();
        let mut parent: Vec<usize> = (0..ne).collect();
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        let end_pt = |k: usize| if k.is_multiple_of(2) { pieces[k / 2].a } else { pieces[k / 2].b };
        let end_layer = |k: usize| &c.segs[pieces[k / 2].seg].layer;
        // sort ends by x to join neighbours only
        let mut order: Vec<usize> = (0..ne).collect();
        order.sort_by(|a, c| end_pt(*a).0.total_cmp(&end_pt(*c).0));
        for (oi, &a) in order.iter().enumerate() {
            for &c2 in &order[oi + 1..] {
                if end_pt(c2).0 - end_pt(a).0 > JOIN_MM {
                    break;
                }
                if end_layer(a) == end_layer(c2) && dist(end_pt(a), end_pt(c2)) <= JOIN_MM {
                    let (x, y) = (root(&mut parent, a), root(&mut parent, c2));
                    parent[x] = y;
                }
            }
        }
        let mut node_of_end = vec![usize::MAX; ne];
        let mut at: Vec<Option<(usize, P)>> = vec![];
        let mut via_of: Vec<Option<usize>> = vec![];
        let mut root_node: BTreeMap<usize, usize> = BTreeMap::new();
        for (k, slot) in node_of_end.iter_mut().enumerate() {
            let r = root(&mut parent, k);
            *slot = *root_node.entry(r).or_insert_with(|| {
                at.push(Some((li(end_layer(k)).unwrap_or(usize::MAX), end_pt(k))));
                via_of.push(None);
                at.len() - 1
            });
        }
        let mut adj: Vec<Vec<(usize, f64, Edge)>> = vec![vec![]; at.len()];
        let new_node = |at: &mut Vec<Option<(usize, P)>>, via_of: &mut Vec<Option<usize>>, adj: &mut Vec<Vec<(usize, f64, Edge)>>, a: Option<(usize, P)>, v: Option<usize>| {
            at.push(a);
            via_of.push(v);
            adj.push(vec![]);
            at.len() - 1
        };
        fn join(adj: &mut [Vec<(usize, f64, Edge)>], a: usize, c: usize, w: f64, e: Edge) {
            if a != c {
                adj[a].push((c, w, e));
                adj[c].push((a, w, e));
            }
        }
        for (k, p) in pieces.iter().enumerate() {
            let w = if p.whole { c.segs[p.seg].len() } else { dist(p.a, p.b) };
            join(&mut adj, node_of_end[2 * k], node_of_end[2 * k + 1], w, Edge::Piece(k));
        }
        // pads, a node per layer
        let mut pad_node = BTreeMap::new();
        for (k, p) in c.pads.iter().enumerate() {
            let mut prev: Option<(usize, usize)> = None;
            for &l in &p.on {
                let n = new_node(&mut at, &mut via_of, &mut adj, None, None);
                pad_node.insert((k, l), n);
                if p.plated
                    && let Some((pl, pn)) = prev {
                    join(&mut adj, pn, n, st.gap(pl, l), Edge::Barrel);
                }
                prev = Some((l, n));
            }
        }
        // vias, a node per layer of the barrel
        let mut via_node: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for (k, v) in c.vias.iter().enumerate() {
            for l in v.lo..=v.hi {
                let n = new_node(&mut at, &mut via_of, &mut adj, Some((l, (v.x, v.y))), Some(k));
                via_node.insert((k, l), n);
                if l > v.lo {
                    join(&mut adj, via_node[&(k, l - 1)], n, st.gap(l - 1, l), Edge::Barrel);
                }
            }
        }
        // track ends in pads and vias
        let ends: BTreeSet<usize> = node_of_end.iter().copied().collect();
        for &n in &ends {
            let Some((l, q)) = at[n] else { continue };
            for (k, p) in pads.iter().enumerate() {
                if let Some(&pn) = pad_node.get(&(k, l))
                    && in_pad(p, q) {
                    join(&mut adj, n, pn, 0.0, Edge::Zero);
                }
            }
            for (k, v) in c.vias.iter().enumerate() {
                if v.lo <= l && l <= v.hi && dist(q, (v.x, v.y)) <= v.size / 2.0 + 1e-3 {
                    join(&mut adj, n, via_node[&(k, l)], 0.0, Edge::Zero);
                }
            }
        }
        // a via in a pad
        for (k, v) in c.vias.iter().enumerate() {
            for (m, p) in pads.iter().enumerate() {
                if in_pad(p, (v.x, v.y)) {
                    for l in v.lo..=v.hi {
                        if let Some(&pn) = pad_node.get(&(m, l)) {
                            join(&mut adj, via_node[&(k, l)], pn, 0.0, Edge::Zero);
                        }
                    }
                }
            }
        }
        // fills: everything in one, joined by straight lines
        for (layer, poly) in &c.fills {
            let Some(l) = li(layer) else { continue };
            let mut touch: Vec<(usize, P)> = vec![];
            for (m, p) in pads.iter().enumerate() {
                let probes = [(0.0, 0.0), (p.w / 2.0, 0.0), (-p.w / 2.0, 0.0), (0.0, p.h / 2.0), (0.0, -p.h / 2.0)];
                if let Some(&pn) = pad_node.get(&(m, l))
                    && probes.iter().any(|d| {
                        let (dx, dy) = crate::board::rotate(d.0, d.1, p.rot);
                        point_in_poly((p.x + dx, p.y + dy), poly)
                    }) {
                    touch.push((pn, (p.x, p.y)));
                }
            }
            for &n in &ends {
                if let Some((nl, q)) = at[n]
                    && nl == l && point_in_poly(q, poly) {
                    touch.push((n, q));
                }
            }
            for (k, v) in c.vias.iter().enumerate() {
                if v.lo <= l && l <= v.hi && point_in_poly((v.x, v.y), poly) {
                    touch.push((via_node[&(k, l)], (v.x, v.y)));
                }
            }
            for (i, a) in touch.iter().enumerate() {
                for t in &touch[i + 1..] {
                    join(&mut adj, a.0, t.0, dist(a.1, t.1), Edge::Fill);
                }
            }
        }
        Graph { adj, pad_node, pieces, at, via_of }
    }

    /// The pad's nodes, on every layer it is on.
    fn pad_nodes(&self, k: usize) -> Vec<usize> {
        self.pad_node.range((k, 0)..(k + 1, 0)).map(|(_, n)| *n).collect()
    }

    /// The shortest path from any of the pads `from` to any of `to` (indexes into `Copper::pads`).
    pub fn shortest(&self, c: &Copper, from: &[usize], to: &[usize]) -> Option<Path> {
        let n = self.adj.len();
        let mut d = vec![f64::INFINITY; n];
        let mut prev: Vec<Option<(usize, Edge, f64)>> = vec![None; n];
        let mut heap = BinaryHeap::new();
        let mut src_pad: BTreeMap<usize, usize> = BTreeMap::new();
        for &k in from {
            for s in self.pad_nodes(k) {
                d[s] = 0.0;
                src_pad.insert(s, k);
                heap.push(std::cmp::Reverse((0u64, s)));
            }
        }
        let goal: BTreeMap<usize, usize> = to.iter().flat_map(|&k| self.pad_nodes(k).into_iter().map(move |g| (g, k))).collect();
        let mut hit = None;
        while let Some(std::cmp::Reverse((bits, u))) = heap.pop() {
            let du = f64::from_bits(bits);
            if du > d[u] {
                continue;
            }
            if goal.contains_key(&u) {
                hit = Some(u);
                break;
            }
            for &(v, w, e) in &self.adj[u] {
                let nd = du + w;
                if nd < d[v] {
                    d[v] = nd;
                    prev[v] = Some((u, e, w));
                    heap.push(std::cmp::Reverse((nd.to_bits(), v)));
                }
            }
        }
        let g = hit?;
        let (mut planar, mut barrel, mut pieces, mut via_list) = (0.0, 0.0, vec![], vec![]);
        let mut u = g;
        while let Some((p, e, w)) = prev[u] {
            match e {
                Edge::Piece(k) => {
                    planar += w;
                    // walked from p to u: forward when u is the piece's b end
                    let fwd = self.at[u].is_some_and(|(_, q)| dist(q, self.pieces[k].b) <= dist(q, self.pieces[k].a));
                    pieces.push((k, fwd));
                }
                Edge::Barrel => {
                    barrel += w;
                    if let Some(v) = self.via_of[u]
                        && via_list.last() != Some(&v) {
                        via_list.push(v);
                    }
                }
                Edge::Fill => planar += w,
                Edge::Zero => {}
            }
            u = p;
        }
        pieces.reverse();
        via_list.reverse();
        via_list.dedup();
        let start = src_pad.get(&u).copied()?;
        let name = |k: usize| format!("{}.{}", c.pads[k].reference, c.pads[k].number);
        Some(Path { mm: d[g], planar_mm: planar, barrel_mm: barrel, vias: via_list.len(), from: name(start), to: name(goal[&g]), pieces })
    }
}

/// The pads of a net an end names: `REF` (every pad of the part on the net) or `REF.PAD`.
pub fn end_pads(c: &Copper, end: &str) -> Vec<usize> {
    let (r, num) = match end.split_once('.') {
        Some((r, n)) => (r, Some(n)),
        None => (end, None),
    };
    c.pads.iter().enumerate().filter(|(_, p)| p.reference == r && num.is_none_or(|n| p.number == n)).map(|(k, _)| k).collect()
}

/// One stretch of a member: a net from one end to another.
#[derive(Debug, Clone, Serialize)]
pub struct Hop {
    pub net: String,
    pub from: String,
    pub to: String,
}

/// A member as written: a net between the group's ends, or a path through parts.
pub fn hops(g: &Group, member: &str) -> Result<Vec<Hop>, String> {
    let w: Vec<&str> = member.split_whitespace().collect();
    if w.len() == 1 {
        return match (&g.from, &g.to) {
            (Some(f), Some(t)) => Ok(vec![Hop { net: w[0].to_string(), from: f.clone(), to: t.clone() }]),
            _ => Err(format!("[[length]] {}: net {} needs from and to", g.name, w[0])),
        };
    }
    if w.len() < 3 || w.len().is_multiple_of(2) {
        return Err(format!("[[length]] {}: path {member:?} must be END NET END [NET END ...]", g.name));
    }
    Ok((0..w.len() / 2).map(|i| Hop { net: w[2 * i + 1].to_string(), from: w[2 * i].to_string(), to: w[2 * i + 2].to_string() }).collect())
}

/// A member's measured length.
#[derive(Debug, Clone, Serialize)]
pub struct Measured {
    pub member: String,
    /// None when no copper joins its ends.
    pub mm: Option<f64>,
    pub planar_mm: f64,
    pub barrel_mm: f64,
    pub vias: usize,
    /// Copper of its nets not on its path, mm.
    pub stub_mm: f64,
    /// Each hop's path, as REF.PAD to REF.PAD.
    pub through: Vec<String>,
    /// Against the reference; None without one.
    pub delta_mm: Option<f64>,
    /// What is wrong, if anything.
    pub problems: Vec<String>,
}

pub fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Measures one member: every hop's shortest path, summed.
pub fn measure(b: &Board, st: &Stack, g: &Group, member: &str) -> Measured {
    let mut m = Measured { member: member.to_string(), mm: Some(0.0), planar_mm: 0.0, barrel_mm: 0.0, vias: 0, stub_mm: 0.0, through: vec![], delta_mm: None, problems: vec![] };
    let hs = match hops(g, member) {
        Ok(h) => h,
        Err(e) => {
            m.mm = None;
            m.problems.push(e);
            return m;
        }
    };
    for h in hs {
        let c = Copper::of(b, st, &h.net);
        let (from, to) = (end_pads(&c, &h.from), end_pads(&c, &h.to));
        if from.is_empty() || to.is_empty() {
            m.mm = None;
            m.problems.push(format!("{} has no pad on {}", if from.is_empty() { &h.from } else { &h.to }, h.net));
            continue;
        }
        match Graph::build(&c, st, b).shortest(&c, &from, &to) {
            Some(p) => {
                m.mm = m.mm.map(|x| x + p.mm);
                m.planar_mm += p.planar_mm;
                m.barrel_mm += p.barrel_mm;
                m.vias += p.vias;
                m.stub_mm += (c.planar() - p.planar_mm).max(0.0);
                m.through.push(format!("{} {} to {}", h.net, p.from, p.to));
            }
            None => {
                m.mm = None;
                m.problems.push(format!("no copper joins {} and {} on {}", h.from, h.to, h.net));
            }
        }
    }
    m
}

fn round_measured(m: &mut Measured) {
    m.mm = m.mm.map(r3);
    m.planar_mm = r3(m.planar_mm);
    m.barrel_mm = r3(m.barrel_mm);
    m.stub_mm = r3(m.stub_mm);
}

/// A group's members, as written: its nets (patterns expanded), its paths, and its reference if it is neither.
pub fn members(b: &Board, g: &Group) -> Vec<String> {
    let (mut v, _) = expand(b, &g.nets);
    v.extend(g.paths.iter().cloned());
    if let Some(r) = &g.reference
        && !v.contains(r) {
        v.push(r.clone());
    }
    v
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupReport {
    pub name: String,
    pub reference: Option<String>,
    pub reference_mm: Option<f64>,
    pub max_delta_mm: Option<f64>,
    /// The window a member must land in, when the group has one: (low, high) mm.
    pub window_mm: Option<(f64, f64)>,
    pub members: Vec<Measured>,
    /// Members with a problem.
    pub failing: usize,
    /// The largest difference from the reference (or spread, without one).
    pub worst_mm: Option<f64>,
    pub worst: Option<String>,
}

/// The window a group holds its members to: the reference ± max_delta, narrowed by min and max.
pub fn window(g: &Group, ref_mm: Option<f64>) -> Option<(f64, f64)> {
    let mut lo = g.min_mm.unwrap_or(f64::NEG_INFINITY);
    let mut hi = g.max_mm.unwrap_or(f64::INFINITY);
    if let (Some(r), Some(d)) = (ref_mm, g.max_delta_mm) {
        lo = lo.max(r - d);
        hi = hi.min(r + d);
    }
    (lo.is_finite() || hi.is_finite()).then_some((lo, hi))
}

/// Measures and judges a group.
pub fn judge(b: &Board, st: &Stack, g: &Group) -> GroupReport {
    let names = members(b, g);
    let mut ms: Vec<Measured> = names.iter().map(|n| measure(b, st, g, n)).collect();
    let ref_mm = g.reference.as_ref().and_then(|r| ms.iter().find(|m| &m.member == r)).and_then(|m| m.mm);
    if g.reference.is_some() && ref_mm.is_none()
        && let Some(r) = &g.reference {
        for m in ms.iter_mut().filter(|m| &m.member != r) {
            m.problems.push(format!("the reference {r} has no length"));
        }
    }
    let win = window(g, ref_mm);
    let spread = if g.reference.is_none() { g.max_delta_mm } else { None };
    let lens: Vec<f64> = ms.iter().filter_map(|m| m.mm).collect();
    let (min_l, max_l) = (lens.iter().copied().fold(f64::INFINITY, f64::min), lens.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    let mut worst: Option<(f64, String)> = None;
    for m in ms.iter_mut() {
        let Some(l) = m.mm else { continue };
        if let Some(r) = ref_mm {
            let d = r3(l - r);
            m.delta_mm = Some(d);
            if worst.as_ref().is_none_or(|w| d.abs() > w.0) {
                worst = Some((d.abs(), m.member.clone()));
            }
        }
        if let Some((lo, hi)) = win
            && (l < lo - 1e-9 || l > hi + 1e-9) {
            let why = match (ref_mm, g.max_delta_mm) {
                (Some(r), Some(d)) if (l - r).abs() > d + 1e-9 => format!("{} mm from {} ({} mm), over ±{d} mm", r3(l - r), g.reference.as_deref().unwrap_or(""), r3(r)),
                _ => format!("outside {} to {} mm", r3(lo), r3(hi)),
            };
            m.problems.push(why);
        }
        if let Some(s) = spread
            && l - min_l > s + 1e-9 {
            m.problems.push(format!("{} mm longer than the shortest member, over {s} mm", r3(l - min_l)));
        }
        if let Some(s) = g.max_stub_mm
            && m.stub_mm > s + 1e-9 {
            m.problems.push(format!("{} mm of its copper is off its path, over {s} mm", r3(m.stub_mm)));
        }
    }
    if g.reference.is_none() && lens.len() >= 2 {
        worst = Some((r3(max_l - min_l), "spread".into()));
    }
    let failing = ms.iter().filter(|m| !m.problems.is_empty()).count();
    ms.iter_mut().for_each(round_measured);
    let ref_mm = ref_mm.map(r3);
    GroupReport { name: g.name.clone(), reference: g.reference.clone(), reference_mm: ref_mm, max_delta_mm: g.max_delta_mm, window_mm: win.map(|(a, c)| (r3(a), r3(c))), members: ms, failing, worst_mm: worst.as_ref().map(|w| w.0), worst: worst.map(|w| w.1) }
}

/// The `stackup-missing` warning's message, for `pcb length`, `pcb tune` and `pcb check`.
pub const STACKUP_MISSING: &str = "the board has no stackup giving every copper layer a thickness, so each via barrel is the board's thickness shared evenly between its layers; set the stackup in KiCad's Board Setup";

/// `length` findings for `pcb check`: (item, message), one per member with a problem.
pub fn findings(b: &Board, groups: &[Group]) -> Vec<(String, String)> {
    let st = stack(b);
    let mut out = vec![];
    // a length that rests on barrels nobody set says so in the finding too (review 30, 4)
    let guessed = if st.from_stackup { "" } else { ", barrels from the board's thickness shared evenly: no stackup" };
    for g in groups {
        let r = judge(b, &st, g);
        for m in r.members.iter().filter(|m| !m.problems.is_empty()) {
            let len = m.mm.map(|x| format!("{x} mm ({} planar, {} in {} via barrel(s){})", m.planar_mm, m.barrel_mm, m.vias, if m.vias > 0 { guessed } else { "" })).unwrap_or_else(|| "no length".into());
            out.push((format!("{} {}", g.name, m.member), format!("{} {}: {len}; {}", g.name, m.member, m.problems.join("; "))));
        }
    }
    out
}

// --- the reference plane under a track ---

/// A filled polygon with its edges bucketed by y, for point-in-polygon on large planes.
pub struct PolyIndex {
    pub net: String,
    bbox: (f64, f64, f64, f64),
    y0: f64,
    band: f64,
    buckets: Vec<Vec<(P, P)>>,
}

impl PolyIndex {
    pub fn new(net: &str, poly: &[P]) -> PolyIndex {
        let mut bb = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in poly {
            bb = (bb.0.min(p.0), bb.1.min(p.1), bb.2.max(p.0), bb.3.max(p.1));
        }
        let band = 0.5;
        let nb = (((bb.3 - bb.1) / band).ceil() as usize).max(1);
        let mut buckets = vec![vec![]; nb];
        for i in 0..poly.len() {
            let (a, c) = (poly[i], poly[(i + 1) % poly.len()]);
            let (ya, yc) = (a.1.min(c.1), a.1.max(c.1));
            let k0 = (((ya - bb.1) / band).floor().max(0.0) as usize).min(nb - 1);
            let k1 = (((yc - bb.1) / band).floor().max(0.0) as usize).min(nb - 1);
            for b in buckets.iter_mut().take(k1 + 1).skip(k0) {
                b.push((a, c));
            }
        }
        PolyIndex { net: net.to_string(), bbox: bb, y0: bb.1, band, buckets }
    }

    pub fn contains(&self, p: P) -> bool {
        if p.0 < self.bbox.0 || p.0 > self.bbox.2 || p.1 < self.bbox.1 || p.1 > self.bbox.3 {
            return false;
        }
        let k = (((p.1 - self.y0) / self.band).floor().max(0.0) as usize).min(self.buckets.len() - 1);
        let mut inside = false;
        for (a, c) in &self.buckets[k] {
            if (a.1 > p.1) != (c.1 > p.1) && p.0 < (c.0 - a.0) * (p.1 - a.1) / (c.1 - a.1) + a.0 {
                inside = !inside;
            }
        }
        inside
    }

    /// Whether some of the fill lies within `r` of `p`: `p` inside it, or an edge closer than `r`.
    pub fn near(&self, p: P, r: f64) -> bool {
        if p.0 < self.bbox.0 - r || p.0 > self.bbox.2 + r || p.1 < self.bbox.1 - r || p.1 > self.bbox.3 + r {
            return false;
        }
        if self.contains(p) {
            return true;
        }
        let at = |y: f64| (((y - self.y0) / self.band).floor().max(0.0) as usize).min(self.buckets.len() - 1);
        self.buckets[at(p.1 - r)..=at(p.1 + r)].iter().flatten().any(|&(a, c)| seg_dist(p, a, c) < r)
    }
}

/// Distance from `p` to the segment `a`-`c`.
fn seg_dist(p: P, a: P, c: P) -> f64 {
    let (dx, dy) = (c.0 - a.0, c.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) };
    dist(p, (a.0 + t * dx, a.1 + t * dy))
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaneGap {
    pub net: String,
    pub layer: String,
    pub reference: String,
    /// Track judged, mm.
    pub track_mm: f64,
    /// Of it, with no fill on the reference layer.
    pub bare_mm: f64,
    /// The nets of the fills it runs over; more than one is a crossing of a split.
    pub planes: Vec<String>,
}

/// For each `[[return_path]]` net, track and reference layer: the track with no fill beneath (sampled every
/// 0.05 mm, leaving out `antipad_mm` round each via with a clearance hole in that layer) and the plane nets it runs over.
pub fn return_paths(b: &Board, rules: &[ReturnPath]) -> Vec<(PlaneGap, f64)> {
    let st = stack(b);
    let mut fills: BTreeMap<String, Vec<PolyIndex>> = BTreeMap::new();
    let mut need: BTreeSet<String> = BTreeSet::new();
    // a layer with a filled zone of any net: a plane, so a reference by default
    let filled: BTreeSet<&str> = b.zones.iter().filter(|z| !z.net.is_empty()).flat_map(|z| z.filled.iter().filter(|(_, p)| p.len() >= 3).map(|(l, _)| l.as_str())).collect();
    let refs_of = |r: &ReturnPath, layer: &str| -> Vec<String> {
        match &r.layers {
            Some(m) => m.get(layer).cloned().unwrap_or_default(),
            None => {
                // the neighbours that hold a fill; a signal layer beside it is no reference (review 30, 11). With
                // neither holding one, both, so a track with no plane at all is still bare
                let Some(i) = st.index(layer) else { return vec![] };
                let next: Vec<String> = [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|k| st.layers.get(k).cloned()).collect();
                let planes: Vec<String> = next.iter().filter(|l| filled.contains(l.as_str())).cloned().collect();
                if planes.is_empty() { next } else { planes }
            }
        }
    };
    for r in rules {
        for l in &st.layers {
            need.extend(refs_of(r, l));
        }
    }
    for z in b.zones.iter().filter(|z| !z.net.is_empty()) {
        for (l, poly) in &z.filled {
            if need.contains(l) && poly.len() >= 3 {
                fills.entry(l.clone()).or_default().push(PolyIndex::new(&z.net, poly));
            }
        }
    }
    let vias: Vec<P> = b.vias.iter().map(|v| (v.x, v.y)).collect();
    let via_net: Vec<&str> = b.vias.iter().map(|v| v.net.as_str()).collect();
    // the copper layers a via spans: a blind or buried via has no hole in a layer it does not reach (review 32, 3)
    let reaches = |k: usize, l: &str| -> bool {
        let ends: Vec<usize> = b.vias[k].layers.iter().filter_map(|l| st.index(l)).collect();
        let (lo, hi) = (ends.iter().copied().min().unwrap_or(0), ends.iter().copied().max().unwrap_or(st.layers.len() - 1));
        st.index(l).is_some_and(|i| lo <= i && i <= hi)
    };
    let mut out = vec![];
    for r in rules {
        let (nets, _) = expand(b, &r.nets);
        let anti = r.antipad_mm.unwrap_or(0.45);
        let max_bare = r.max_bare_mm.unwrap_or(0.05);
        // a via excuses the samples round it on a layer only where it has a clearance hole there: it reaches the
        // layer (review 32, 3), some fill of another net lies within `anti` of its centre (review 32, 1: a via of
        // the plane's own net standing in a gap of that plane has no hole, and the gap is bare), and no fill of its
        // own net holds its centre (review 30, 9 and 31, 2: such a via is joined to that fill, whatever is round it)
        let holed: BTreeMap<&String, Vec<bool>> = fills.iter().map(|(l, fs)| (l, (0..vias.len()).map(|k| reaches(k, l) && fs.iter().any(|p| p.net != via_net[k] && p.near(vias[k], anti)) && !fs.iter().any(|p| p.net == via_net[k] && p.contains(vias[k]))).collect())).collect();
        let mut acc: BTreeMap<(String, String, String), (f64, f64, BTreeSet<String>)> = BTreeMap::new();
        let runs = b.tracks.iter().map(|t| (&t.net, &t.layer, vec![(t.x0, t.y0), (t.x1, t.y1)])).chain(b.arcs.iter().map(|a| (&a.net, &a.layer, a.pts.clone())));
        for (net, layer, pts) in runs {
            if !nets.contains(net) {
                continue;
            }
            let refs = refs_of(r, layer);
            for w in pts.windows(2) {
                let (a, c) = (w[0], w[1]);
                let len = dist(a, c);
                let k = ((len / 0.05).floor() as usize).max(1);
                for i in 0..k {
                    let f = (i as f64 + 0.5) / k as f64;
                    let q = (a.0 + (c.0 - a.0) * f, a.1 + (c.1 - a.1) * f);
                    let near: Vec<usize> = (0..vias.len()).filter(|&k| dist(vias[k], q) < anti).collect();
                    for rl in &refs {
                        if near.iter().any(|&k| holed.get(rl).is_some_and(|h| h[k])) {
                            continue;
                        }
                        let hit: Vec<&String> = fills.get(rl).map(|fs| fs.iter().filter(|p| p.contains(q)).map(|p| &p.net).collect()).unwrap_or_default();
                        let e = acc.entry((net.clone(), layer.clone(), rl.clone())).or_default();
                        e.0 += len / k as f64;
                        if hit.is_empty() {
                            e.1 += len / k as f64;
                        }
                        e.2.extend(hit.into_iter().cloned());
                    }
                }
            }
        }
        for ((net, layer, rl), (t, bare, planes)) in acc {
            out.push((PlaneGap { net, layer, reference: rl, track_mm: r3(t), bare_mm: r3(bare), planes: planes.into_iter().collect() }, max_bare));
        }
    }
    out
}

/// `return-path` findings for `pcb check`: (item, message).
pub fn plane_findings(b: &Board, rules: &[ReturnPath]) -> Vec<(String, String)> {
    let mut out = vec![];
    for (g, max_bare) in return_paths(b, rules) {
        if g.bare_mm > max_bare + 1e-9 {
            out.push((format!("{} {} bare {}", g.net, g.layer, g.reference), format!("{} on {}: {} mm of {} mm of track has no fill on {} beneath it (limit {max_bare} mm, via clearance holes left out); planes seen: {}", g.net, g.layer, g.bare_mm, g.track_mm, g.reference, if g.planes.is_empty() { "none".to_string() } else { g.planes.join(", ") })));
        }
        if g.planes.len() > 1 {
            out.push((format!("{} {} split {}", g.net, g.layer, g.reference), format!("{} on {} crosses a split in {}: it runs over {}", g.net, g.layer, g.reference, g.planes.join(" and "))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(items: &str) -> Board {
        Board::from_str(format!("(kicad_pcb (version 20260206) {items})")).unwrap()
    }

    const SIX: &str = "(layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal)) (setup (stackup (layer \"F.Mask\" (thickness 0.01)) (layer \"F.Cu\" (type \"copper\") (thickness 0.035)) (layer \"dielectric 1\" (thickness 0.2)) (layer \"In1.Cu\" (type \"copper\") (thickness 0.015)) (layer \"dielectric 2\" (thickness 1.0)) (layer \"In2.Cu\" (type \"copper\") (thickness 0.015)) (layer \"dielectric 3\" (thickness 0.2)) (layer \"B.Cu\" (type \"copper\") (thickness 0.035))))";

    fn part(r: &str, x: f64, y: f64, pads: &[(&str, &str, &str)]) -> String {
        let p: String = pads.iter().map(|(n, net, layer)| format!("(pad \"{n}\" smd circle (at 0 0) (size 0.3 0.3) (layers \"{layer}\") (net \"{net}\"))")).collect();
        format!("(footprint \"x\" (layer \"F.Cu\") (at {x} {y}) (property \"Reference\" \"{r}\") {p})")
    }

    fn seg(x0: f64, y0: f64, x1: f64, y1: f64, layer: &str, net: &str) -> String {
        format!("(segment (start {x0} {y0}) (end {x1} {y1}) (width 0.1) (layer \"{layer}\") (net \"{net}\"))")
    }

    fn via(x: f64, y: f64, net: &str) -> String {
        format!("(via (at {x} {y}) (size 0.4) (drill 0.2) (layers \"F.Cu\" \"B.Cu\") (net \"{net}\"))")
    }

    #[test]
    fn heights_come_from_the_stackup() {
        let b = board(SIX);
        let s = stack(&b);
        assert!(s.from_stackup);
        let want = [0.0175, 0.035 + 0.2 + 0.0075, 0.035 + 0.2 + 0.015 + 1.0 + 0.0075, 0.035 + 0.2 + 0.015 + 1.0 + 0.015 + 0.2 + 0.0175];
        for (z, w) in s.z.iter().zip(want) {
            assert!((z - w).abs() < 1e-9, "{:?}", s.z);
        }
        // no stackup: the thickness shared evenly
        let plain = stack(&board("(general (thickness 1.2)) (layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal))"));
        assert!(!plain.from_stackup);
        assert!((plain.gap(0, 3) - 1.2).abs() < 1e-9 && (plain.gap(1, 2) - 0.4).abs() < 1e-9);
    }

    // the barrel counted is the part between the layers the path uses, not the board's thickness
    #[test]
    fn a_path_counts_the_barrel_between_its_layers() {
        let net = "S";
        let items = [SIX.to_string(), part("U1", 0.0, 0.0, &[("1", net, "F.Cu")]), part("U2", 10.0, 0.0, &[("1", net, "F.Cu")]),
            seg(0.0, 0.0, 3.0, 0.0, "F.Cu", net), via(3.0, 0.0, net), seg(3.0, 0.0, 7.0, 0.0, "In1.Cu", net), via(7.0, 0.0, net), seg(7.0, 0.0, 10.0, 0.0, "F.Cu", net)].concat();
        let b = board(&items);
        let g = Group { name: "g".into(), nets: vec![net.into()], from: Some("U1".into()), to: Some("U2".into()), paths: vec![], reference: None, max_delta_mm: None, min_mm: None, max_mm: None, max_stub_mm: None, pairs: vec![], tune: None, why: String::new() };
        let m = measure(&b, &stack(&b), &g, net);
        let z = 0.2 + 0.035 / 2.0 + 0.015 / 2.0;
        assert_eq!(m.vias, 2);
        assert!((m.mm.unwrap() - (10.0 + 2.0 * z)).abs() < 1e-3, "{m:?}");
        assert!((m.barrel_mm - 2.0 * z).abs() < 1e-3);
        // the same run on In2 crosses more of the board
        let deep = board(&items.replace("(layer \"In1.Cu\") (net", "(layer \"In2.Cu\") (net"));
        let m2 = measure(&deep, &stack(&deep), &g, net);
        assert!(m2.mm.unwrap() > m.mm.unwrap() + 1.5, "{m2:?}");
    }

    // am3356-sbc: the router wrote a track's end at 54.200096 and the next one's start at 54.2
    #[test]
    fn ends_within_5_um_are_one_point() {
        let b = board(&[part("U1", 0.0, 0.0, &[("1", "S", "F.Cu")]), part("U2", 10.0, 0.0, &[("1", "S", "F.Cu")]), seg(0.0, 0.0, 5.000096, 0.0, "F.Cu", "S"), seg(5.0, 0.0, 10.0, 0.0, "F.Cu", "S")].concat());
        let c = Copper::of(&b, &stack(&b), "S");
        let p = Graph::build(&c, &stack(&b), &b).shortest(&c, &end_pads(&c, "U1"), &end_pads(&c, "U2")).unwrap();
        assert!((p.mm - 10.000096).abs() < 1e-6, "{p:?}");
        // 6 um apart is a gap
        let gap = board(&[part("U1", 0.0, 0.0, &[("1", "S", "F.Cu")]), part("U2", 10.0, 0.0, &[("1", "S", "F.Cu")]), seg(0.0, 0.0, 4.994, 0.0, "F.Cu", "S"), seg(5.0, 0.0, 10.0, 0.0, "F.Cu", "S")].concat());
        let c = Copper::of(&gap, &stack(&gap), "S");
        assert!(Graph::build(&c, &stack(&gap), &gap).shortest(&c, &end_pads(&c, "U1"), &end_pads(&c, "U2")).is_none());
    }

    // am3356-sbc: a via in a BGA ball's pad, with no track on the ball's layer
    #[test]
    fn a_via_in_a_pad_joins_it() {
        let b = board(&[part("U1", 0.0, 0.0, &[("1", "S", "F.Cu")]), part("U2", 10.0, 0.0, &[("1", "S", "F.Cu")]), via(0.0, 0.0, "S"), seg(0.0, 0.0, 10.0, 0.0, "B.Cu", "S"), via(10.0, 0.0, "S")].concat());
        let st = stack(&b);
        let c = Copper::of(&b, &st, "S");
        let p = Graph::build(&c, &st, &b).shortest(&c, &end_pads(&c, "U1"), &end_pads(&c, "U2")).unwrap();
        assert_eq!(p.vias, 2);
        assert!((p.mm - (10.0 + 2.0 * 1.6)).abs() < 1e-6, "{p:?}");
    }

    #[test]
    fn a_path_through_a_series_part_and_a_stub() {
        let items = [part("J1", 0.0, 0.0, &[("A6", "P_C", "F.Cu"), ("B6", "P_C", "F.Cu")]).replace("(at 0 0) (size 0.3 0.3) (layers \"F.Cu\") (net \"P_C\"))(pad \"B6\" smd circle (at 0 0)", "(at 0 0) (size 0.3 0.3) (layers \"F.Cu\") (net \"P_C\"))(pad \"B6\" smd circle (at 0 2)"),
            part("D1", 5.0, 0.0, &[("1", "P_C", "F.Cu")]), part("D1b", 5.0, 0.0, &[]), part("D2", 6.0, 0.0, &[("6", "P", "F.Cu")]), part("U1", 16.0, 0.0, &[("1", "P", "F.Cu")]),
            seg(0.0, 0.0, 5.0, 0.0, "F.Cu", "P_C"), seg(0.0, 2.0, 5.0, 0.0, "F.Cu", "P_C"), seg(6.0, 0.0, 16.0, 0.0, "F.Cu", "P"), seg(10.0, 0.0, 10.0, 2.0, "F.Cu", "P")].concat();
        let b = board(&items.replace("\"D2\"", "\"D1\""));
        let g = Group { name: "usb".into(), nets: vec![], from: None, to: None, paths: vec!["J1.A6 P_C D1 P U1".into(), "J1.B6 P_C D1 P U1".into()], reference: None, max_delta_mm: Some(0.15), min_mm: None, max_mm: None, max_stub_mm: Some(1.0), pairs: vec![], tune: None, why: String::new() };
        let r = judge(&b, &stack(&b), &g);
        assert_eq!(r.members[0].mm, Some(15.0));
        assert_eq!(r.members[1].mm, Some(r3(5.0f64.hypot(2.0) + 10.0)));
        // the other orientation's track is a stub of the first path's net, and the T on P is a 2 mm stub
        assert!(r.members[0].problems.iter().any(|p| p.contains("off its path")), "{:?}", r.members[0]);
        assert!(r.members[1].problems.iter().any(|p| p.contains("longer than the shortest")), "{:?}", r.members[1]);
        assert_eq!(r.worst_mm, Some(r3(5.0f64.hypot(2.0) - 5.0)));
    }

    #[test]
    fn patterns() {
        assert!(glob("DDR_D*", "DDR_D10") && glob("DDR_A?", "DDR_A1") && !glob("DDR_A?", "DDR_A10") && glob("*", "") && !glob("A", "B"));
    }

    #[test]
    fn a_track_off_its_plane() {
        let zone = |net: &str, x0: f64, x1: f64| format!("(zone (net \"{net}\") (layer \"In1.Cu\") (polygon (pts (xy {x0} -2) (xy {x1} -2) (xy {x1} 2) (xy {x0} 2))) (filled_polygon (layer \"In1.Cu\") (pts (xy {x0} -2) (xy {x1} -2) (xy {x1} 2) (xy {x0} 2))))");
        let b = board(&[SIX.to_string(), seg(0.0, 0.0, 10.0, 0.0, "F.Cu", "S"), zone("GND", -1.0, 6.0), zone("V1", 6.5, 12.0)].concat());
        let r = ReturnPath { nets: vec!["S".into()], layers: None, antipad_mm: None, max_bare_mm: None, why: String::new() };
        let f = plane_findings(&b, &[r]);
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(f[0].0 == "S F.Cu bare In1.Cu" && f[0].1.contains("0.5 mm of 10 mm"), "{f:?}");
        assert_eq!(f[1].0, "S F.Cu split In1.Cu");
    }
}
