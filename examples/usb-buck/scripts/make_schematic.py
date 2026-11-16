#!/usr/bin/env python3
"""Writes hw/usb-buck.kicad_sch from the part list below and hw/jlc.kicad_sym.

The part list is the readable source of the circuit: each part names its JLCPCB symbol, its value and the net on
every pin by pin number. The schematic it writes puts one symbol per part on a grid with a global label at the end
of each pin, so the nets are read from the labels and no wire is drawn. A pin given None gets a no-connect mark.

Run it from the project folder after `pcb symbol --live` has written hw/jlc.kicad_sym:

    python3 scripts/make_schematic.py
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
NAME = "usb-buck"
LIB = os.path.join(ROOT, "hw", "jlc.kicad_sym")
OUT = os.path.join(ROOT, "hw", NAME + ".kicad_sch")

# (reference, LCSC code, value, {pin number: net, or None for no connection})
PARTS = [
    # USB-C input: power only. The 5.1 k pull-downs ask the source for 5 V; data and sideband pins are unused
    ("J1", "C165948", "TYPE-C-31-M-12", {
        "A1B12": "GND", "B1A12": "GND", "A4B9": "VBUS", "B4A9": "VBUS", "A5": "CC1", "B5": "CC2",
        "A6": None, "A7": None, "B6": None, "B7": None, "A8": None, "B8": None,
        "1": "GND", "2": "GND", "3": "GND", "4": "GND"}),
    ("R1", "C23186", "5.1k", {"1": "CC1", "2": "GND"}),
    ("R2", "C23186", "5.1k", {"1": "CC2", "2": "GND"}),
    # input protection: fuse, then the TVS and the ESD array behind it
    ("F1", "C3105", "2A fast", {"1": "VBUS", "2": "V5"}),
    ("D1", "C19077497", "SMF5.0A", {"1": "V5", "2": "GND"}),
    ("D2", "C2827654", "USBLC6-2SC6", {"1": "CC1", "6": "CC1", "3": "CC2", "4": "CC2", "2": "GND", "5": "V5"}),
    # TPS54331 buck, 5 V to 3.3 V at 1.5 A (docs/design.md has the sums)
    ("U1", "C9865", "TPS54331DR", {"1": "BOOT", "2": "V5", "3": "EN", "4": "SS", "5": "FB", "6": "COMP", "7": "GND", "8": "PH"}),
    ("C1", "C15850", "10uF 25V", {"1": "V5", "2": "GND"}),
    ("C2", "C14663", "100nF", {"1": "V5", "2": "GND"}),
    ("C3", "C14663", "100nF", {"1": "BOOT", "2": "PH"}),
    ("D3", "C8678", "SS34", {"1": "PH", "2": "GND"}),
    ("L1", "C354631", "6.8uH", {"1": "PH", "2": "V3V3"}),
    ("C4", "C45783", "22uF 25V", {"1": "V3V3", "2": "GND"}),
    ("C5", "C45783", "22uF 25V", {"1": "V3V3", "2": "GND"}),
    ("R3", "C23162", "4.7k", {"1": "V3V3", "2": "FB"}),
    ("R4", "C22843", "1.5k", {"1": "FB", "2": "GND"}),
    ("R5", "C22790", "12k", {"1": "COMP", "2": "COMP_RC"}),
    ("C6", "C1604", "2.2nF", {"1": "COMP_RC", "2": "GND"}),
    ("C7", "C14858", "100pF", {"1": "COMP", "2": "GND"}),
    ("C8", "C57112", "10nF", {"1": "SS", "2": "GND"}),
    ("R6", "C25808", "120k", {"1": "V5", "2": "EN"}),
    ("R7", "C23196", "51k", {"1": "EN", "2": "GND"}),
    # CH32V003 supervisor on its own 3.3 V regulator from the 5 V side, so it runs with the output off. The MCU's
    # absolute maximum supply is 5.5 V, which VBUS may reach, so it is not fed from VBUS directly
    ("U2", "C5187096", "CH32V003F4P6", {
        "9": "V3V3_MCU", "7": "GND", "13": "EN", "20": "CC1_S", "19": "CC2_S", "14": "VOUT_S", "12": "LED_A", "11": "LED_B",
        "10": "BTN", "18": "SWIO", "4": "NRST", "2": "UTX",
        "1": None, "3": None, "5": None, "6": None, "8": None, "15": None, "16": None, "17": None}),
    ("R8", "C23345", "22R", {"1": "V5", "2": "V5_F"}),
    ("C9", "C15849", "1uF", {"1": "V5_F", "2": "GND"}),
    ("U3", "C5446", "XC6206P332MR", {"1": "GND", "2": "V3V3_MCU", "3": "V5_F"}),
    ("C11", "C15849", "1uF", {"1": "V3V3_MCU", "2": "GND"}),
    ("C10", "C14663", "100nF", {"1": "V3V3_MCU", "2": "GND"}),
    ("R9", "C23162", "4.7k", {"1": "CC1", "2": "CC1_S"}),
    ("R10", "C23162", "4.7k", {"1": "CC2", "2": "CC2_S"}),
    ("R11", "C25804", "10k", {"1": "V3V3", "2": "VOUT_S"}),
    ("R15", "C25804", "10k", {"1": "VOUT_S", "2": "GND"}),
    # indicators: D4 lights from the rail with no firmware; D5 and D6 are the MCU's
    ("R12", "C23228", "680R", {"1": "V3V3", "2": "LED_PWR"}),
    ("D4", "C84256", "red", {"2": "LED_PWR", "1": "GND"}),
    ("R13", "C23179", "470R", {"1": "LED_A", "2": "LED_A_A"}),
    ("D5", "C2296", "yellow", {"1": "LED_A_A", "2": "GND"}),
    ("R14", "C23179", "470R", {"1": "LED_B", "2": "LED_B_A"}),
    ("D6", "C84256", "red", {"2": "LED_B_A", "1": "GND"}),
    # pads 1 and 4 are diagonal, so they are on different contacts whichever pair the switch joins inside
    ("SW1", "C318884", "TS-1187A", {"1": "BTN", "4": "GND", "2": None, "3": None}),
    # hand-fitted connectors
    ("J2", "C474881", "KF301-5.0-2P", {"1": "V3V3", "2": "GND"}),
    ("J3", "C32713270", "1x4 2.54", {"1": "GND", "2": "SWIO", "3": "NRST", "4": "UTX"}),
]

# test pads: a footprint from footprints/, no LCSC code, never assembled
PADS = [("TP1", "V5"), ("TP2", "V3V3"), ("TP3", "GND"), ("TP4", "EN"), ("TP5", "V3V3_MCU")]
PAD_FOOTPRINT = "pads:TestPad_D1.5mm"


def sexp(text):
    """A minimal s-expression reader: lists of lists and strings; a quoted string keeps its quotes off."""
    out, stack, i, n = None, [], 0, len(text)
    while i < n:
        c = text[i]
        if c == "(":
            new = []
            if stack:
                stack[-1].append(new)
            stack.append(new)
            new.append(i)  # the opening offset, taken off again in close
            i += 1
        elif c == ")":
            done = stack.pop()
            start = done.pop(0)
            done.append(("span", start, i + 1))
            out = done
            i += 1
        elif c == '"':
            j = i + 1
            buf = []
            while text[j] != '"':
                if text[j] == "\\":
                    j += 1
                buf.append(text[j])
                j += 1
            stack[-1].append("".join(buf))
            i = j + 1
        elif c.isspace():
            i += 1
        else:
            j = i
            while j < n and not text[j].isspace() and text[j] not in "()":
                j += 1
            stack[-1].append(text[i:j])
            i = j
    return out


def kids(node, name):
    return [k for k in node if isinstance(k, list) and k and k[0] == name]


def span(node):
    return node[-1][1], node[-1][2]


def esc(x):
    return '"' + x.replace("\\", "\\\\").replace('"', '\\"') + '"'


def load_symbols():
    text = open(LIB).read()
    lib = sexp(text)
    syms = {}
    for s in kids(lib, "symbol"):
        name = s[1]
        code = name.rsplit("_", 1)[-1]
        pins = {}
        for unit in kids(s, "symbol"):
            for p in kids(unit, "pin"):
                at = kids(p, "at")[0]
                pins[kids(p, "number")[0][1]] = (float(at[1]), float(at[2]), int(float(at[3])) if len(at) > 4 else 0)
        a, b = span(s)
        fp = [k[2] for k in kids(s, "property") if k[1] == "Footprint"]
        syms[code] = {"name": name, "pins": pins, "text": text[a:b].replace(f'(symbol "{name}"', f'(symbol "jlc:{name}"', 1), "footprint": fp[0] if fp else ""}
    return syms


PAD_SYMBOL = '''(symbol "pads:TestPad" (pin_numbers (hide yes)) (pin_names (offset 0.254) (hide yes)) (exclude_from_sim no) (in_bom no) (on_board yes)
  (property "Reference" "TP" (at 0 3.2 0) (effects (font (size 1.27 1.27))))
  (property "Value" "TestPad" (at 0 -3.2 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "TestPad_0_1" (circle (center 0 0) (radius 1.27) (stroke (width 0.254) (type default)) (fill (type none))))
  (symbol "TestPad_1_1" (pin passive line (at -3.81 0 0) (length 2.54) (name "1" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27))))))
)'''

uid = [0]


def u():
    uid[0] += 1
    return f"00000000-0000-4000-8000-{uid[0]:012d}"


FONT = "(effects (font (size 1.27 1.27)))"


def grid(v):
    return round(v / 1.27) * 1.27


def instance(root, ref, lib_id, value, x, y, pins, nets, extra_props, in_bom=True):
    """One placed symbol, with a global label or a no-connect at the end of each pin."""
    out = []
    xs = [p[0] for p in pins.values()] or [0]
    ys = [p[1] for p in pins.values()] or [0]
    top = y - max(ys) - 3.81
    props = [f'(property "Reference" {esc(ref)} (at {x:.2f} {top - 2.54:.2f} 0) {FONT})', f'(property "Value" {esc(value)} (at {x:.2f} {top:.2f} 0) {FONT})']
    for k, v in extra_props:
        props.append(f'(property {esc(k)} {esc(v)} (at {x:.2f} {y:.2f} 0) (effects (font (size 1.27 1.27)) (hide yes)))')
    out.append(f'(symbol (lib_id {esc(lib_id)}) (at {x:.2f} {y:.2f} 0) (unit 1) (exclude_from_sim no) (in_bom {"yes" if in_bom else "no"}) (on_board yes) (dnp no) (uuid {u()})\n  '
               + "\n  ".join(props) + "\n  " + " ".join(f"(pin {esc(n)} (uuid {u()}))" for n in pins)
               + f'\n  (instances (project {esc(NAME)} (path "/{root}" (reference {esc(ref)}) (unit 1)))))')
    for n, (px, py, ang) in pins.items():
        ax, ay = x + px, y - py
        if n not in nets:
            sys.exit(f"{ref}: pin {n} has no net; give one, or None for no connection")
        net = nets[n]
        if net is None:
            out.append(f"(no_connect (at {ax:.2f} {ay:.2f}) (uuid {u()}))")
            continue
        # the label reads away from the symbol: a pin drawn rightwards (angle 0) has its end on the left
        lang, just = {0: (180, "right"), 180: (0, "left"), 90: (270, "right"), 270: (90, "left")}[ang % 360]
        out.append(f'(global_label {esc(net)} (shape passive) (at {ax:.2f} {ay:.2f} {lang}) (effects (font (size 1.27 1.27)) (justify {just})) (uuid {u()}))')
    extra = set(nets) - set(pins)
    if extra:
        sys.exit(f"{ref}: the symbol has no pin {sorted(extra)}")
    return out


def main():
    syms = load_symbols()
    root = u()
    items = []
    used = []
    # the grid: wide parts get a column to themselves; two-pin parts fill columns of rows
    big = [p for p in PARTS if len(p[3]) > 2]
    small = [p for p in PARTS if len(p[3]) <= 2]
    x, y, row_h = 25.0, 25.0, 0.0
    for ref, code, value, nets in big:
        s = syms.get(code) or sys.exit(f"{ref}: {code} is not in {LIB}; run pcb symbol --live {code}")
        xs = [p[0] for p in s["pins"].values()]
        ys = [p[1] for p in s["pins"].values()]
        w, h = max(xs) - min(xs) + 40, max(ys) - min(ys) + 22
        if x + w > 400:
            x, y, row_h = 25.0, y + row_h, 0.0
        items += instance(root, ref, "jlc:" + s["name"], value, grid(x + 20 - min(xs)), grid(y + 14 + max(ys)), s["pins"], nets, [("Footprint", s["footprint"]), ("LCSC", code)])
        used.append(code)
        x += w
        row_h = max(row_h, h)
    y0 = y + row_h + 12
    for i, (ref, code, value, nets) in enumerate(small):
        s = syms.get(code) or sys.exit(f"{ref}: {code} is not in {LIB}; run pcb symbol --live {code}")
        items += instance(root, ref, "jlc:" + s["name"], value, grid(45 + (i % 7) * 54), grid(y0 + (i // 7) * 20), s["pins"], nets, [("Footprint", s["footprint"]), ("LCSC", code)])
        used.append(code)
    y1 = y0 + ((len(small) + 6) // 7) * 20 + 4
    for i, (ref, net) in enumerate(PADS):
        items += instance(root, ref, "pads:TestPad", net, grid(45 + i * 54), grid(y1), {"1": (-3.81, 0.0, 0)}, {"1": net}, [("Footprint", PAD_FOOTPRINT)], in_bom=False)
    libs = "\n".join(syms[c]["text"] for c in sorted(set(used))) + "\n" + PAD_SYMBOL
    text = (f'(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid {root}) (paper "A3")\n'
            f'(title_block (title {esc(NAME)}) (comment 1 "written by scripts/make_schematic.py; edit the part list there"))\n'
            f"(lib_symbols\n{libs}\n)\n" + "\n".join(items) + '\n(sheet_instances (path "/" (page "1")))\n(embedded_fonts no)\n)\n')
    text = re.sub(r"[ \t]+\n", "\n", text)
    open(OUT, "w").write(text)
    print(f"wrote {os.path.relpath(OUT, ROOT)}: {len(PARTS) + len(PADS)} parts")


if __name__ == "__main__":
    main()
