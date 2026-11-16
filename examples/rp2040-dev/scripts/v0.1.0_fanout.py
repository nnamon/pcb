#!/usr/bin/env python3
"""Writes scripts/v0.1.0_power.json: the 3.3 V and 1.1 V copper laid before the router runs.

The second inner layer is a 3.3 V plane, so each surface pad on V3V3 needs a via to it. This script reads the placed
board (after the USB and crystal tracks are in), lays the short tracks from the RP2040's supply pins to their
capacitors, and puts one via beside each V3V3 pad or group of joined pads, and one beside each capacitor's ground pad: the nearest place, of eight directions
at five distances, that keeps 0.2 mm from other nets' copper, 0.15 mm from every pad and 0.5 mm between
holes.

Run it from the project folder: python3 scripts/v0.1.0_fanout.py
"""
import json
import math
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BOARD = os.path.join(ROOT, "hw", "rp2040-dev.kicad_pcb")
OUT = os.path.join(ROOT, "scripts", "v0.1.0_power.json")
VIA, DRILL, GAP, HOLES = 0.6, 0.3, 0.2, 0.5

# RP2040 supply pin to the capacitor pad that serves it: straight out of the pin past its neighbours' pads, then
# to the capacitor, 0.2 mm wide
PIN_TO_CAP = [("U1.1", "C5.1"), ("U1.10", "C6.1"), ("U1.33", "C8.1"), ("U1.42", "C9.1"), ("U1.43", "C12.1"),
              ("U1.44", "C13.1"), ("U1.48", "C11.1"), ("U1.49", "C11.1"), ("U1.45", "C14.1"), ("U1.23", "C15.1")]
# pin 50 runs up between C11 and the QSPI pins to C16
EXTRA = [("V1V1", [[32.5, 41.575], [32.5, 40.9], [32.35, 40.6], [32.35, 39.1], [32.1, 38.5]]),
         # pins 45 and 23 joined under the package, round the right of the ground pad; the router joins pin 50's
         ("V1V1", [[34.5, 41.575], [34.5, 42.5], [35.0, 42.5], [35.0, 47.55], [33.3, 47.55], [33.3, 48.425]])]
# pin 22 sits between XOUT's resistor and pin 23's capacitor, with no room for a track out: its via is under the
# package, between the pin row and the ground pad, and C7 has its own via beside pin 23's capacitor
# pins 48 and 49 and their capacitor C11 sit between the USB pair and pin 50's track, likewise
INNER = [("U1.22", [32.9, 47.8], [32.6, 47.2]), ("U1.48", [33.3, 42.2], [33.1, 42.75]), ("U1.49", [32.9, 42.2], [33.1, 42.75])]
SERVED = ["C11.1"]


def atoms(text, i):
    """One s-expression starting at text[i] == '(' as nested lists; returns (list, end)."""
    out, i = [], i + 1
    while True:
        while text[i].isspace():
            i += 1
        c = text[i]
        if c == ")":
            return out, i + 1
        if c == "(":
            sub, i = atoms(text, i)
            out.append(sub)
        elif c == '"':
            j = i + 1
            while text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            out.append(text[i + 1:j])
            i = j + 1
        else:
            j = i
            while not text[j].isspace() and text[j] not in "()":
                j += 1
            out.append(text[i:j])
            i = j


def kid(node, name):
    return next((k for k in node if isinstance(k, list) and k and k[0] == name), None)


def kids(node, name):
    return [k for k in node if isinstance(k, list) and k and k[0] == name]


def load():
    text = open(BOARD).read()
    root, _ = atoms(text, text.index("("))
    pads, tracks, vias = {}, [], []
    for f in kids(root, "footprint"):
        ref = next(p[2] for p in kids(f, "property") if p[1] == "Reference")
        at = [float(v) for v in kid(f, "at")[1:]]
        a = math.radians(at[2] if len(at) > 2 else 0)
        for p in kids(f, "pad"):
            pa = [float(v) for v in kid(p, "at")[1:]]
            x, y = at[0] + pa[0] * math.cos(a) + pa[1] * math.sin(a), at[1] - pa[0] * math.sin(a) + pa[1] * math.cos(a)
            w, h = [float(v) for v in kid(p, "size")[1:3]]
            if round((pa[2] if len(pa) > 2 else 0) / 90) % 2 == 1:
                w, h = h, w
            net = kid(p, "net")
            drill = kid(p, "drill")
            hole = max(float(v) for v in drill[1:] if re.fullmatch(r"[\d.]+", v)) if drill else 0.0
            pads[f"{ref}.{p[1]}"] = {"x": x, "y": y, "w": max(w, 0.2), "h": max(h, 0.2), "net": net[1] if net else "", "hole": hole, "smd": p[2] == "smd"}
    for t in kids(root, "segment"):
        s, e = [float(v) for v in kid(t, "start")[1:]], [float(v) for v in kid(t, "end")[1:]]
        tracks.append((s, e, float(kid(t, "width")[1]), kid(t, "net")[1], kid(t, "layer")[1]))
    for v in kids(root, "via"):
        vias.append(([float(q) for q in kid(v, "at")[1:]], kid(v, "net")[1]))
    xs = [float(q) for g in kids(root, "gr_line") + kids(root, "gr_rect") if kid(g, "layer")[1] == "Edge.Cuts" for q in (kid(g, "start")[1], kid(g, "end")[1])]
    ys = [float(q) for g in kids(root, "gr_line") + kids(root, "gr_rect") if kid(g, "layer")[1] == "Edge.Cuts" for q in (kid(g, "start")[2], kid(g, "end")[2])]
    return pads, tracks, vias, (min(xs), min(ys), max(xs), max(ys))


def to_rect(px, py, r):
    """Distance from a point to a pad's rectangle (0 inside)."""
    dx, dy = max(abs(px - r["x"]) - r["w"] / 2, 0), max(abs(py - r["y"]) - r["h"] / 2, 0)
    return math.hypot(dx, dy)


def to_seg(px, py, s, e):
    dx, dy = e[0] - s[0], e[1] - s[1]
    n = dx * dx + dy * dy
    t = 0 if n == 0 else max(0, min(1, ((px - s[0]) * dx + (py - s[1]) * dy) / n))
    return math.hypot(px - s[0] - t * dx, py - s[1] - t * dy)


def main():
    pads, tracks, vias, edge = load()
    ops = []
    new_tracks, new_vias = [], []

    def track(net, pts, width=0.2):
        ops.append({"op": "add_track", "net": net, "layer": "F.Cu", "width": width, "points": [[round(x, 3), round(y, 3)] for x, y in pts]})
        for a, b in zip(pts, pts[1:]):
            new_tracks.append((a, b, width, net, "F.Cu"))

    u1 = pads["U1.57"]
    for pin, cap in PIN_TO_CAP:
        p, c = pads[pin], pads[cap]
        if p["w"] > p["h"]:
            out = [p["x"] + math.copysign(0.55, p["x"] - u1["x"]), p["y"]]
        else:
            out = [p["x"], p["y"] + math.copysign(0.55, p["y"] - u1["y"])]
        track(p["net"], [[p["x"], p["y"]], out, [c["x"], c["y"]]])
    for net, pts in EXTRA:
        track(net, pts)

    def clear(x, y, net, own):
        if not (edge[0] + 0.3 + VIA / 2 <= x <= edge[2] - 0.3 - VIA / 2 and edge[1] + 0.3 + VIA / 2 <= y <= edge[3] - 0.3 - VIA / 2):
            return False
        for name, q in pads.items():
            d = to_rect(x, y, q)
            if d < VIA / 2 + 0.15 and q["smd"]:           # 0.15 mm from every pad, its own included (Gate 2, 5)
                return False
            if q["net"] != net and d < VIA / 2 + GAP:
                return False
            if q["hole"] and math.hypot(x - q["x"], y - q["y"]) < DRILL / 2 + q["hole"] / 2 + HOLES:
                return False
        for s, e, w, n, layer in tracks + new_tracks:
            if n != net and to_seg(x, y, s, e) < VIA / 2 + w / 2 + GAP:
                return False
        for at, n in vias + new_vias:
            if math.hypot(x - at[0], y - at[1]) < DRILL + HOLES:
                return False
        return True

    def stub_clear(a, b, net):
        for name, q in pads.items():
            if q["net"] != net and min(to_rect(a[0] + (b[0] - a[0]) * k / 8, a[1] + (b[1] - a[1]) * k / 8, q) for k in range(9)) < 0.1 + GAP:
                return False
        for s, e, w, n, layer in tracks + new_tracks:
            if n != net and layer == "F.Cu" and min(to_seg(a[0] + (b[0] - a[0]) * k / 8, a[1] + (b[1] - a[1]) * k / 8, s, e) for k in range(9)) < 0.1 + w / 2 + GAP:
                return False
        return True

    # one via per V3V3 pad the tracks above have not already joined to a pad with one
    served = {}
    joined = {pin: cap for pin, cap in PIN_TO_CAP}
    for pin, bend, at in INNER:
        track("V3V3", [[pads[pin]["x"], pads[pin]["y"]], bend, at])
        ops[-1]["free_end"] = True
        if (at, "V3V3") not in new_vias:
            ops.append({"op": "add_via", "net": "V3V3", "at": at, "size": VIA, "drill": DRILL, "free": True})
            new_vias.append((at, "V3V3"))
        joined[pin] = pin
    for cap in SERVED:
        joined[cap] = cap
    todo = [n for n, q in sorted(pads.items()) if q["net"] == "V3V3" and q["smd"] and n not in joined]
    missing = []
    for name in todo:
        q = pads[name]
        best = None
        for dist in (0.75, 0.9, 1.1, 1.3, 1.6, 2.0):
            for k in range(16):
                ang = k * math.pi / 8
                x, y = q["x"] + dist * math.cos(ang), q["y"] + dist * math.sin(ang)
                if clear(x, y, "V3V3", name) and stub_clear((q["x"], q["y"]), (x, y), "V3V3"):
                    best = (x, y)
                    break
            if best:
                break
        if not best:
            missing.append(name)
            continue
        track("V3V3", [[q["x"], q["y"]], list(best)], 0.2)
        ops[-1]["free_end"] = True
        ops.append({"op": "add_via", "net": "V3V3", "at": [round(best[0], 3), round(best[1], 3)], "size": VIA, "drill": DRILL, "free": True})
        new_vias.append((list(best), "V3V3"))
        served[name] = best
    # and a ground via beside every capacitor's ground pad, to the plane on the first inner layer: the front pour
    # reaches some of them only as islands
    grounds = 0
    for name in [n for n, q in sorted(pads.items()) if q["net"] == "GND" and q["smd"] and n.startswith("C")]:
        q = pads[name]
        best = None
        for dist in (0.75, 0.9, 1.1, 1.3, 1.6, 2.0):
            for k in range(16):
                ang = k * math.pi / 8
                x, y = q["x"] + dist * math.cos(ang), q["y"] + dist * math.sin(ang)
                if clear(x, y, "GND", name) and stub_clear((q["x"], q["y"]), (x, y), "GND"):
                    best = (x, y)
                    break
            if best:
                break
        if not best:
            missing.append(name)
            continue
        track("GND", [[q["x"], q["y"]], list(best)], 0.2)
        ops[-1]["free_end"] = True
        ops.append({"op": "add_via", "net": "GND", "at": [round(best[0], 3), round(best[1], 3)], "size": VIA, "drill": DRILL, "free": True})
        new_vias.append((list(best), "GND"))
        grounds += 1
    json.dump({"ops": ops}, open(OUT, "w"), indent=1)
    print(f"wrote {os.path.relpath(OUT, ROOT)}: {len(PIN_TO_CAP) + len(EXTRA)} tracks, {len(served)} 3.3 V vias, {grounds} ground vias" + (f"; no place found for {missing}" if missing else ""))
    sys.exit(1 if missing else 0)


if __name__ == "__main__":
    main()
