"""Cases for pcb 0.12.1, on copies of the projects under examples/. Each closes a limit 0.12.0 listed, after
reading how Backplane (github.com/BackplaneWorks/Backplane and its KiStack skills, 18 Nov 2026) handles the same
thing: `pcb place --suggest` puts decoupling capacitors at their IC's supply pads first, `pcb route` names the pad
an open net is too wide for, and `pcb check --fab` says when the fab's figures are old.

Usage: python3 v0121_cases.py pcb-binary workdir [freerouting.jar]: with the jar, the route case alone
"""
import datetime
import glob
import math
import os
import re
import shutil
import subprocess
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "..", "lib"))
from contract_check import check  # noqa: E402

pcb, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
jar = os.path.abspath(sys.argv[3]) if len(sys.argv) > 3 else None
shutil.rmtree(work, ignore_errors=True)
os.makedirs(work)
fails = []
EXAMPLES = os.path.join(here, "..", "..", "examples")


def run(*args, env=None):
    r = subprocess.run([pcb, "--json", *[str(a) for a in args]], capture_output=True, text=True, env=dict(os.environ, **(env or {})))
    d, problems = check(r.stdout, r.returncode)
    if problems:
        fails.append(f"contract {args[:1]}: {problems}")
    return d or {"outcome": "?", "data": {}}


def want(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f": {str(detail)[:1200]}"))
    if not ok:
        fails.append(name)


def copy(example, name):
    d = os.path.join(work, name)
    shutil.copytree(os.path.join(EXAMPLES, example), d, ignore=shutil.ignore_patterns("pcb_work", "order", "*.rejected.*"))
    return d, glob.glob(os.path.join(d, "hw", "*.kicad_pcb"))[0]


def footprints(text):
    """Each footprint of a board pcb wrote, as (start, end, reference)."""
    out, i = [], 0
    while True:
        j = text.find("\n  (footprint ", i)
        if j < 0:
            return out
        depth, k = 0, j + 1
        while True:
            c = text[k]
            if c == '"':
                k = text.index('"', k + 1)
            elif c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    break
            k += 1
        out.append((j + 1, k + 1, re.search(r'\(property "Reference" "([^"]+)"', text[j:k + 1]).group(1)))
        i = k + 1


def loosen(d, board, keep):
    """Put every part whose reference starts with none of `keep` beside the board, without its [[place]] entry, and
    take the tracks and vias up: the board as it is before the small parts are placed."""
    s = open(board).read()
    moved, parts, last = [], [], 0
    for a, e, ref in footprints(s):
        parts.append(s[last:a])
        blk = s[a:e]
        if not any(ref.startswith(p) for p in keep):
            n = len(moved)
            blk = re.sub(r"\(at [-\d.]+ [-\d.]+( [-\d.]+)?\)", lambda m: f"(at {300 + 4 * (n % 10)} {20 + 4 * (n // 10)}{m.group(1) or ''})", blk, count=1)
            moved.append(ref)
        parts.append(blk)
        last = e
    parts.append(s[last:])
    s = "".join(parts)
    s = "".join(ln for ln in s.splitlines(keepends=True) if not ln.startswith("  (segment ") and not ln.startswith("  (via "))
    open(board, "w").write(s)
    toml = open(os.path.join(d, "pcb.toml")).read()
    kept = []
    for p in re.split(r"(?m)^(?=\[)", toml):
        m = re.match(r'\[\[place\]\][^\n]*\n(?:[^\[\n][^\n]*\n|\n)*', p)
        ref = re.search(r'(?m)^ref = "([^"]+)"', p)
        if not (m and ref and ref.group(1) in moved):
            kept.append(p)
    open(os.path.join(d, "pcb.toml"), "w").write("".join(kept))
    return moved


def cap_distances(board):
    """For each capacitor pad on a net that is not ground: the distance to the nearest pad of an IC on that net."""
    s = open(board).read()
    fps = []
    for a, e, ref in footprints(s):
        blk = s[a:e]
        m = re.match(r'\s*\(footprint "[^"]*"\s+\(layer "[^"]+"\) \(at ([-\d.]+) ([-\d.]+)(?: ([-\d.]+))?\)', blk)
        x, y, t = float(m.group(1)), float(m.group(2)), math.radians(float(m.group(3) or 0))
        pads = []
        for p in re.finditer(r'\(pad "([^"]*)" \w+ \w+ \(at ([-\d.]+) ([-\d.]+)[^)]*\).*?\(net (?:\d+ )?"([^"]*)"\)', blk):
            px, py = float(p.group(2)), float(p.group(3))
            pads.append((p.group(1), x + px * math.cos(t) + py * math.sin(t), y - px * math.sin(t) + py * math.cos(t), p.group(4)))
        fps.append((ref, pads))
    out = {}
    for ref, pads in fps:
        if not re.match(r"C\d", ref):
            continue
        for _, x, y, net in pads:
            if net and net not in ("GND", "AGND"):
                near = [math.hypot(x - qx, y - qy) for r, qp in fps if r.startswith("U") for _, qx, qy, qnet in qp if qnet == net]
                if near:
                    out[(ref, net)] = min(near)
    return out


def suggested(d):
    s = run("place", "--project", d, "--suggest", "--work", os.path.join(d, "pcb_work", "suggest"))
    sd = s.get("data") or {}
    return s, {x["reference"]: x["basis"] for x in sd.get("suggested") or []}, sd


def place_cases():
    # 1. Decoupling capacitors first, at their IC's supply pads. Source: README's known limit in 0.12.0 ("pcb place
    # --suggest gives a supply pin to whichever part of the net it places first, a pull-up or a test pad as readily as
    # a capacitor"), and rp2040-dev, where the 3.3 V net is a plane: 0.12.0 gave twelve of its capacitors no place at
    # all ("nothing placed connects to it but ground and poured nets").
    d, board = copy("rp2040-dev", "suggest_rp2040")
    moved = loosen(d, board, ("J", "U", "Y", "SW", "H"))
    want("rp2040-dev: the small parts are beside the board", len(moved) >= 30 and "C3" in moved and "R1" in moved, moved)
    s, basis, sd = suggested(d)
    caps_3v3 = ["C3", "C4", "C5", "C6", "C7", "C8", "C9", "C10", "C11", "C12", "C13", "C19"]
    want("suggest: a capacitor on a poured supply net gets a place at a supply pad", s["outcome"] == "done" and all(basis.get(c, "").startswith("decouples U") for c in caps_3v3), (s.get("error"), {c: basis.get(c) for c in caps_3v3}, sd.get("unsuggested")))
    # the pads pcb reads on 3.3 V: the RP2040's IOVDD 1, 10, 22, 33, 42 and 49, ADC_AVDD 43 and USB_VDD 48, the
    # flash's VCC (U2.8), and the regulator's output (U3.2; review 29, 3: without it the regulator's own capacitor
    # went to a load 5.7 mm away). (Pin 44 is VREG_IN in JLCPCB's symbol, a name `supply_pin` does not take.) Each
    # pad a capacitor says it decouples is one of them, and no pad is given a second capacitor while another has none
    served = [basis[c].split()[1].rstrip(";") for c in caps_3v3 if basis.get(c, "").startswith("decouples")]
    supply = {"U1.1", "U1.10", "U1.22", "U1.33", "U1.42", "U1.49", "U1.43", "U1.48", "U2.8", "U3.2"}
    want("suggest: each is an IC supply pad or a regulator's output", set(served) <= supply, served)
    want("suggest: ten such pads, twelve capacitors: every pad has one before any has two", set(served) == supply, sorted(supply - set(served)))
    want("suggest: the three 1.1 V capacitors go to the two core supply pads and the regulator's output", {basis.get("C14"), basis.get("C15"), basis.get("C16")} == {"decouples U1.23", "decouples U1.50", "decouples U1.45"}, (basis.get("C14"), basis.get("C15"), basis.get("C16")))
    want("suggest: a part that is no decoupling capacitor is placed as before", basis.get("R1", "").startswith("near J1."), basis.get("R1"))
    # place them and measure
    open(os.path.join(d, "pcb.toml"), "a").write("\n" + sd.get("toml", ""))
    p = run("place", "--project", d, "--work", os.path.join(d, "pcb_work", "place"))
    placed = p.get("written")
    dist = cap_distances(placed) if placed and os.path.exists(placed) else {}
    far = {k: round(v, 2) for k, v in dist.items() if k[0] in caps_3v3 + ["C2", "C14", "C15"] and v > 3.0}
    want("suggest: placed, every decoupling capacitor's supply pad is within 3 mm of an IC pad of its net", len(dist) >= 15 and not far, (p["outcome"], placed, far, len(dist)))

    # review 29, 2: a capacitor whose netlist pins are no pads of its footprint, on a poured supply net, made
    # --suggest panic. It is placed as any other part, or named as having no place
    d, board = copy("rp2040-dev", "suggest_pads")
    loosen(d, board, ("J", "U", "Y", "SW", "H"))
    text = open(board).read()
    a, e, _ = next(f for f in footprints(text) if f[2] == "C3")
    open(board, "w").write(text[:a] + text[a:e].replace('(pad "1" ', '(pad "A" ').replace('(pad "2" ', '(pad "B" ') + text[e:])
    s, basis, sd = suggested(d)
    want("suggest: a capacitor whose pins are not its footprint's pads does not stop the run", s["outcome"] == "done" and basis.get("C4", "").startswith("decouples ") and not basis.get("C3", "").startswith("decouples"), (s["outcome"], s.get("error"), basis.get("C3"), basis.get("C4")))

    # usb-buck: the regulator's input capacitors go to VIN (U1.2), where 0.12.0 put them beside R6, the divider's
    # resistor on the same net
    d, board = copy("usb-buck", "suggest_buck")
    loosen(d, board, ("J", "U", "L", "SW", "H", "TP"))
    s, basis, sd = suggested(d)
    want("suggest: a regulator's input capacitors go to its VIN pad, not to another part of the net", basis.get("C1") == "decouples U1.2" and basis.get("C2") == "decouples U1.2", (basis.get("C1"), basis.get("C2")))
    want("suggest: nothing is left without a place", s["outcome"] == "done" and not sd.get("unsuggested"), sd.get("unsuggested"))
    want("suggest: an LDO's output and its load's supply pad get a capacitor each", {basis.get("C10"), basis.get("C11")} == {"decouples U3.2", "decouples U2.9"}, (basis.get("C10"), basis.get("C11")))
    # review 29, 6: a netlist that is not there costs the order, not the suggestions
    toml = os.path.join(d, "pcb.toml")
    kept = open(toml).read()
    open(toml, "w").write(kept.replace('netlist = "hw/usb-buck.kicad_sch"', 'netlist = "hw/gone.net"'))
    s2, basis2, sd2 = suggested(d)
    want("suggest: an unreadable netlist is a warning, and the parts are placed as any other", s2["outcome"] == "done" and "decoupling-unread" in [w["code"] for w in s2.get("warnings") or []] and basis2.get("C1", "").startswith("near ") and len(basis2) == len(basis), (s2["outcome"], s2.get("error"), [w["code"] for w in s2.get("warnings") or []], basis2.get("C1")))
    open(toml, "w").write(kept)
    # with its IC beside the board too, a capacitor waits for the IC and is not put beside whatever else is on the net
    d, board = copy("usb-buck", "suggest_buck_ic")
    loosen(d, board, ("J", "L", "SW", "H", "TP", "U1", "U2"))
    s, basis, sd = suggested(d)
    want("suggest: a capacitor whose IC is not placed yet waits for it", basis.get("U3", "").startswith("near ") and basis.get("C9") == "decouples U3.3", (basis.get("U3"), basis.get("C9"), sd.get("unsuggested")))


def route_cases():
    # 2. An open net wider than a pad it must enter. Source: README's known limit in 0.12.0 ("a net whose width_mm is
    # wider than the narrowest pad it has to enter is left wholly unrouted by pcb route, with only still-open to say
    # so"), found on rp2040-dev's 1.1 V net.
    d, board = copy("rp2040-dev", "wide")


    def route(tag, *more):
        out = os.path.join(d, f"out_{tag}.kicad_pcb")
        return run("route", board, "--region", "20,20,45.4,68", "--project", d, "--freerouting", jar, "--nets", "V1V1", "--rip", "V1V1", "--width", "V1V1=0.3", "--work", os.path.join(d, "pcb_work", tag), "-o", out, *more)


    plain = route("plain")
    codes = [w["code"] for w in plain.get("warnings") or []]
    msg = next((w["message"] for w in plain.get("warnings") or [] if w["code"] == "width-over-pad"), "")
    want("route: a net left open at a width wider than its pad is told which pad", "V1V1" in ((plain.get("data") or {}).get("still_open") or []) and "width-over-pad" in codes and "0.3 mm" in msg and re.search(r"U1\.(23|45|50) \(0\.2 mm across\)", msg) is not None and "--width V1V1=0.2" in msg, (plain["outcome"], codes, msg))
    # (a net no wider than its pads gives no such warning: unit test an_open_net_wider_than_its_narrowest_pad_is_named)
    # review 29, 4: a net laid at the board's default width, when that is wider than the pad, is told too
    import json
    pro = board[: -len("kicad_pcb")] + "kicad_pro"
    j = json.load(open(pro))
    j["net_settings"]["classes"][0]["track_width"] = 0.3
    json.dump(j, open(pro, "w"), indent=2)
    dflt = route("default")
    msg = next((w["message"] for w in dflt.get("warnings") or [] if w["code"] == "width-over-pad"), "")
    want("route: a net open at the board's default width, wider than its pad, is told which pad", "V1V1" in ((dflt.get("data") or {}).get("still_open") or []) and "0.3 mm" in msg and "(0.2 mm across)" in msg, (dflt["outcome"], dflt.get("error"), [w["code"] for w in dflt.get("warnings") or []], msg))


def fab_cases():
    # 3. The fab's figures, old. Source: fab/jlcpcb-2layer-1.6mm.toml, whose track and gap minimum JLCPCB changed
    # from 0.127 to 0.10 mm between two reads in November 2026.
    d, board = copy("usb-buck", "stale")
    checked = re.search(r'(?m)^checked = "(\d{4})-(\d\d)-(\d\d)"', open(os.path.join(here, "..", "..", "fab", "jlcpcb-2layer-1.6mm.toml")).read())

    read_on = datetime.date(*[int(x) for x in checked.groups()])


    def stale(days, *more):
        c = run("check", "--project", d, "--work", os.path.join(d, "pcb_work", f"check{days}"), *more, env={"PCB_TODAY": (read_on + datetime.timedelta(days=days)).isoformat()})
        return [w["message"] for w in c.get("warnings") or [] if w["code"] == "fab-stale"], c


    m, c = stale(121, "--fab")
    want("check --fab: figures read 121 days ago are said to be old, with the date", len(m) == 1 and read_on.isoformat() in m[0] and "121 days" in m[0] and c["outcome"] == "done", (c["outcome"], m))
    m, c = stale(120, "--fab")
    want("check --fab: at 120 days nothing is said", not m and c["outcome"] == "done", m)
    m, c = stale(400)
    want("check without --fab: nothing is said", not m, m)


if jar:
    route_cases()
else:
    place_cases()
    fab_cases()

print(f"{len(fails)} failed" if fails else "all ok")
sys.exit(1 if fails else 0)
