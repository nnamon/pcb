"""Independent oracle for `pcb length` and `pcb tune` (0.13.0): pad-to-pad routed length per net, read with pcbnew.

The method is am3356-sbc's v0.2.0_pathlen.py, the script that found and then confirmed that board's DDR3 lengths:
a graph of track ends (ends within 5 um joined), pads and vias, each via a node per copper layer joined by the
distance between the layers' copper heights; Dijkstra from the start part's pads to the end part's. The heights come
from the board's stackup block, read with the tests' own reader, not pcb's.

Limits (review 30, 15): 0.13.0's author wrote it, on the same method as the script `src/length.rs` was made from,
so the two share blind spots. Two track ends overlapping by 0.02 mm give no length here and 30.0 mm, correct, in pcb;
a track end on another track's copper off its centre line is joined by neither. Review 30 is its review. It does not
measure stubs (`max_stub_mm`) or return paths, and nothing independent checks those.

Usage: python3 verify_length.py BOARD SPEC.json
  SPEC: {"members": [{"net": "S", "from": "U1", "to": "U2"}, ...]}
Prints JSON {"z": {layer: mm}, "lengths": {net: mm or null}, "planar": {net: mm}}.
"""
import heapq
import json
import math
import os
import sys
from collections import defaultdict

import pcbnew

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import kisexp  # noqa: E402

MM = 1e6


def heights(path):
    """Each copper layer's middle, mm from the top of F.Cu, from the board's stackup block. KiCad 10's Python does not
    wrap the stackup descriptor, so the block is read with the tests' own reader (lib/kisexp.py), not pcb's."""
    root = kisexp.parse(open(path).read())
    st = root.find("setup").find("stackup")
    z, at, started = {}, 0.0, False
    for it in st.find_all("layer"):
        t = sum(float(c.items[1]) for c in it.find_all("thickness"))
        if it.arg(1).endswith(".Cu"):
            started = True
            z[it.arg(1)] = at + t / 2
        if started:
            at += t
    return z


def build(b, net, Z):
    adj = defaultdict(list)

    def edge(a, c, w):
        adj[a].append((c, w))
        adj[c].append((a, w))

    tracks = [t for t in b.GetTracks() if t.GetNetname() == net]
    vias = [t for t in tracks if t.GetClass() == "PCB_VIA"]
    segs = [t for t in tracks if t.GetClass() != "PCB_VIA"]
    pads = [(f.GetReference(), p) for f in b.GetFootprints() for p in f.Pads() if p.GetNetname() == net]
    layers = [L for L in Z]

    def attach(pt, layer, node):
        for i, v in enumerate(vias):
            if v.HitTest(pt):
                edge(node, ("VL", i, layer), 0.0)
        for ref, p in pads:
            if p.IsOnLayer(b.GetLayerID(layer)) and p.HitTest(pt):
                edge(node, ("P", ref, p.GetNumber()), 0.0)

    ends = []
    for s in segs:
        L = s.GetLayerName()
        a = ("E", s.GetStart().x, s.GetStart().y, L)
        c = ("E", s.GetEnd().x, s.GetEnd().y, L)
        edge(a, c, s.GetLength() / MM)
        attach(s.GetStart(), L, a)
        attach(s.GetEnd(), L, c)
        ends += [a, c]
    for i in range(len(ends)):
        u = ends[i]
        for j in range(i + 1, len(ends)):
            v = ends[j]
            if u[3] != v[3] or u == v:
                continue
            d = math.hypot(u[1] - v[1], u[2] - v[2])
            if d <= 5000:
                edge(u, v, d / MM)
    for i, v in enumerate(vias):
        top, bot = v.TopLayer(), v.BottomLayer()
        span = [L for L in layers if b.GetLayerID(L) in (top, bot) or (Z[b.GetLayerName(top)] <= Z[L] <= Z[b.GetLayerName(bot)])]
        for ref, p in pads:
            for la in span:
                if p.IsOnLayer(b.GetLayerID(la)) and p.HitTest(v.GetPosition()):
                    edge(("VL", i, la), ("P", ref, p.GetNumber()), 0.0)
        for la in span:
            for lb in span:
                if Z[la] < Z[lb]:
                    edge(("VL", i, la), ("VL", i, lb), Z[lb] - Z[la])
    return adj, pads, segs


def length(b, net, ra, rb, Z):
    adj, pads, segs = build(b, net, Z)
    src = [("P", r, p.GetNumber()) for r, p in pads if r == ra]
    dst = {("P", r, p.GetNumber()) for r, p in pads if r == rb}
    d = {s: 0.0 for s in src}
    pq = [(0.0, s) for s in src]
    heapq.heapify(pq)
    while pq:
        du, u = heapq.heappop(pq)
        if du > d.get(u, 1e18):
            continue
        if u in dst:
            return du, sum(s.GetLength() for s in segs) / MM
        for v, w in adj[u]:
            if du + w < d.get(v, 1e18):
                d[v] = du + w
                heapq.heappush(pq, (d[v], v))
    return None, sum(s.GetLength() for s in segs) / MM


if __name__ == "__main__":
    b = pcbnew.LoadBoard(sys.argv[1])
    spec = json.load(open(sys.argv[2]))
    Z = heights(sys.argv[1])
    out = {"z": Z, "lengths": {}, "planar": {}}
    for m in spec["members"]:
        L, planar = length(b, m["net"], m["from"], m["to"], Z)
        out["lengths"][m["net"]] = L
        out["planar"][m["net"]] = planar
    print(json.dumps(out))
