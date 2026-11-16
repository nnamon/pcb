#!/usr/bin/env python3
"""Writes hw/rp2040-dev.kicad_sch from the part list below and hw/jlc.kicad_sym.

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
NAME = "rp2040-dev"
LIB = os.path.join(ROOT, "hw", "jlc.kicad_sym")
OUT = os.path.join(ROOT, "hw", NAME + ".kicad_sch")

# (reference, LCSC code, value, {pin number: net, or None for no connection})
PARTS = [
    # USB-C: power and USB 2.0 data. Both D+ pads and both D- pads are joined, so the plug works either way up
    ("J1", "C165948", "TYPE-C-31-M-12", {
        "A1B12": "GND", "B1A12": "GND", "A4B9": "VBUS", "B4A9": "VBUS", "A5": "CC1", "B5": "CC2",
        "A6": "USB_DP_C", "B6": "USB_DP_C", "A7": "USB_DM_C", "B7": "USB_DM_C", "A8": None, "B8": None,
        "1": "GND", "2": "GND", "3": "GND", "4": "GND"}),
    ("R1", "C25905", "5.1k", {"1": "CC1", "2": "GND"}),
    ("R2", "C25905", "5.1k", {"1": "CC2", "2": "GND"}),
    # the ESD array's rail pin is left open: its two lines then clamp through its own diode to ground, and the
    # gap between its pad rows has room for one via, which its ground pad needs
    ("D1", "C2827654", "USBLC6-2SC6", {"1": "USB_DP_C", "6": "USB_DP_C", "3": "USB_DM_C", "4": "USB_DM_C", "2": "GND", "5": None}),
    ("R3", "C25092", "22R", {"1": "USB_DP_C", "2": "USB_DP"}),
    ("R4", "C25092", "22R", {"1": "USB_DM_C", "2": "USB_DM"}),
    # 5 V behind a resettable fuse and a Schottky diode, so a supply on the V5 header pin cannot feed the USB host;
    # 3.3 V from an XC6206
    ("F1", "C7542945", "0.5A PTC", {"1": "VBUS", "2": "VBUS_F"}),
    ("D4", "C8598", "B5819W", {"2": "VBUS_F", "1": "V5"}),
    ("U3", "C5446", "XC6206P332MR", {"1": "GND", "2": "V3V3", "3": "V5"}),
    ("C2", "C52923", "1uF", {"1": "V5", "2": "GND"}),
    ("C3", "C52923", "1uF", {"1": "V3V3", "2": "GND"}),
    ("C4", "C19702", "10uF", {"1": "V3V3", "2": "GND"}),
    # RP2040: pin 57 is the pad under the package
    ("U1", "C2040", "RP2040", {
        "1": "V3V3", "10": "V3V3", "22": "V3V3", "33": "V3V3", "42": "V3V3", "49": "V3V3", "48": "V3V3", "43": "V3V3",
        "44": "V3V3", "45": "V1V1", "23": "V1V1", "50": "V1V1", "57": "GND", "19": "GND",
        "20": "XIN", "21": "XOUT", "24": "SWCLK", "25": "SWDIO", "26": "RUN",
        "46": "USB_DM", "47": "USB_DP",
        "51": "QSPI_SD3", "52": "QSPI_SCLK", "53": "QSPI_SD0", "54": "QSPI_SD2", "55": "QSPI_SD1", "56": "QSPI_SS",
        "2": "GP0", "3": "GP1", "4": "GP2", "5": "GP3", "6": "I2C_SDA", "7": "I2C_SCL", "8": "GP6", "9": "GP7",
        "11": "GP8", "12": "GP9", "27": "GP16", "28": "GP17", "29": "GP18", "30": "GP19", "31": "GP20", "32": "GP21",
        "37": "LED", "38": "GP26", "39": "GP27", "40": "GP28",
        "13": None, "14": None, "15": None, "16": None, "17": None, "18": None, "34": None, "35": None, "36": None, "41": None}),
    # one 100 nF per IOVDD pin, and at USB_VDD and ADC_AVDD; 1 uF at the core regulator's input and output; 100 nF
    # per DVDD pin
    ("C5", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C6", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C7", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C8", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C9", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C10", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C11", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C12", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("C13", "C52923", "1uF", {"1": "V3V3", "2": "GND"}),
    ("C14", "C52923", "1uF", {"1": "V1V1", "2": "GND"}),
    ("C15", "C1525", "100nF", {"1": "V1V1", "2": "GND"}),
    ("C16", "C1525", "100nF", {"1": "V1V1", "2": "GND"}),
    # 12 MHz crystal, the reference design's ABM8-272-T3 (10 pF load, 50 ohm): 15 pF each side, 1 k in series with XOUT
    ("Y1", "C20625731", "12MHz", {"1": "XIN", "3": "XOUT_R", "2": "GND", "4": "GND"}),
    ("C17", "C1548", "15pF", {"1": "XIN", "2": "GND"}),
    ("C18", "C1548", "15pF", {"1": "XOUT_R", "2": "GND"}),
    ("R5", "C11702", "1k", {"1": "XOUT", "2": "XOUT_R"}),
    # 16 MB flash; BOOTSEL pulls its chip select low through 1 k
    ("U2", "C97521", "W25Q128JVSIQ", {"1": "QSPI_SS", "2": "QSPI_SD1", "3": "QSPI_SD2", "4": "GND", "5": "QSPI_SD0", "6": "QSPI_SCLK", "7": "QSPI_SD3", "8": "V3V3"}),
    ("C19", "C1525", "100nF", {"1": "V3V3", "2": "GND"}),
    ("R6", "C25744", "10k", {"1": "V3V3", "2": "QSPI_SS"}),
    ("R7", "C11702", "1k", {"1": "QSPI_SS", "2": "BOOTSEL"}),
    ("SW1", "C720477", "BOOTSEL", {"1": "BOOTSEL", "2": "GND"}),
    ("R8", "C25744", "10k", {"1": "V3V3", "2": "RUN"}),
    ("SW2", "C720477", "RESET", {"1": "RUN", "2": "GND"}),
    # the LED on GPIO25 and the power LED
    ("R9", "C11702", "1k", {"1": "LED", "2": "LED_A"}),
    ("D2", "C2286", "red", {"1": "LED_A", "2": "GND"}),
    ("R10", "C11702", "1k", {"1": "V3V3", "2": "PWR_A"}),
    ("D3", "C2286", "red", {"1": "PWR_A", "2": "GND"}),
    # I2C on a four-way JST-SH, in the Qwiic order: GND, 3.3 V, SDA, SCL. Pads 5 and 6 are its mounting tabs
    ("J2", "C160404", "SM04B-SRSS-TB", {"1": "GND", "2": "V3V3", "3": "I2C_SDA", "4": "I2C_SCL", "5": "GND", "6": "GND"}),
    ("R11", "C25879", "2.2k", {"1": "V3V3", "2": "I2C_SDA"}),
    ("R12", "C25879", "2.2k", {"1": "V3V3", "2": "I2C_SCL"}),
]

# hand-fitted pin headers: (reference, footprint in footprints/, value, nets by pin, pin 1 first)
HEADERS = [
    ("J3", "PinHeader_1x12_P2.54mm", "1x12", ["V5", "GND", "V3V3", "GP0", "GP1", "GP2", "GP3", "GP6", "GP7", "GP8", "GP9", "GND"]),
    ("J4", "PinHeader_1x12_P2.54mm", "1x12", ["RUN", "GND", "GP26", "GP27", "GP28", "GP16", "GP17", "GP18", "GP19", "GP20", "GP21", "GND"]),
    ("J5", "PinHeader_1x03_P2.54mm", "SWD", ["SWCLK", "GND", "SWDIO"]),
]

# test pads: a footprint from footprints/, no LCSC code, never assembled
PADS = [("TP1", "V5"), ("TP2", "V3V3"), ("TP3", "GND"), ("TP4", "V1V1")]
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

def header_symbol(n):
    pins = "\n".join(f'    (pin passive line (at -5.08 {(n - 1) * 1.27 - i * 2.54:.2f} 0) (length 2.54) (name "{i + 1}" (effects (font (size 1.27 1.27)))) (number "{i + 1}" (effects (font (size 1.27 1.27)))))' for i in range(n))
    h = (n - 1) * 1.27 + 1.27
    return (f'(symbol "conn:Header_1x{n:02d}" (pin_names (offset 0.254) (hide yes)) (exclude_from_sim no) (in_bom no) (on_board yes)\n'
            f'  (property "Reference" "J" (at 0 {h + 2.54:.2f} 0) (effects (font (size 1.27 1.27))))\n  (property "Value" "Header" (at 0 {-h - 2.54:.2f} 0) (effects (font (size 1.27 1.27))))\n'
            '  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))\n'
            f'  (symbol "Header_1x{n:02d}_0_1" (rectangle (start -2.54 {h:.2f}) (end 2.54 {-h:.2f}) (stroke (width 0.254) (type default)) (fill (type background))))\n'
            f'  (symbol "Header_1x{n:02d}_1_1"\n{pins}\n  )\n)')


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
        items += instance(root, ref, "jlc:" + s["name"], value, grid(40 + (i % 9) * 42), grid(y0 + (i // 9) * 18), s["pins"], nets, [("Footprint", s["footprint"]), ("LCSC", code)])
        used.append(code)
    y1 = y0 + ((len(small) + 8) // 9) * 18 + 4
    for i, (ref, net) in enumerate(PADS):
        items += instance(root, ref, "pads:TestPad", net, grid(45 + i * 54), grid(y1), {"1": (-3.81, 0.0, 0)}, {"1": net}, [("Footprint", PAD_FOOTPRINT)], in_bom=False)
    hx = 45 + len(PADS) * 54
    for i, (ref, fpn, value, nets) in enumerate(HEADERS):
        n = len(nets)
        pins = {str(k + 1): (-5.08, (n - 1) * 1.27 - k * 2.54, 0) for k in range(n)}
        items += instance(root, ref, f"conn:Header_1x{n:02d}", value, grid(hx + i * 40), grid(y1 + 16), pins, {str(k + 1): net for k, net in enumerate(nets)}, [("Footprint", "pads:" + fpn)], in_bom=False)
    libs = "\n".join(syms[c]["text"] for c in sorted(set(used))) + "\n" + PAD_SYMBOL + "\n" + "\n".join(header_symbol(n) for n in sorted({len(h[3]) for h in HEADERS}))
    text = (f'(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid {root}) (paper "A2")\n'
            f'(title_block (title {esc(NAME)}) (comment 1 "written by scripts/make_schematic.py; edit the part list there"))\n'
            f"(lib_symbols\n{libs}\n)\n" + "\n".join(items) + '\n(sheet_instances (path "/" (page "1")))\n(embedded_fonts no)\n)\n')
    text = re.sub(r"[ \t]+\n", "\n", text)
    open(OUT, "w").write(text)
    print(f"wrote {os.path.relpath(OUT, ROOT)}: {len(PARTS) + len(PADS) + len(HEADERS)} parts")


if __name__ == "__main__":
    main()
