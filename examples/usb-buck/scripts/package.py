#!/usr/bin/env python3
"""Writes the package files pcb release does not: the full BOM (docs/<name>_v<version>_BOM_full.csv, from
order/'s BOM and JLCPCB's data in parts/) and the project's CHECKSUMS.txt (order/CHECKSUMS.txt with an order/
prefix). Run it from the project folder after pcb release: python3 scripts/package.py
"""
import csv
import glob
import json
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
bom = glob.glob(os.path.join(ROOT, "order", "*_BOM.csv"))[0]
stem = os.path.basename(bom)[:-len("_BOM.csv")]
rows = list(csv.DictReader(open(bom, newline="")))
out = os.path.join(ROOT, "docs", stem + "_BOM_full.csv")
with open(out, "w", newline="") as f:
    w = csv.writer(f)
    w.writerow(["Designators", "Quantity", "Value", "Package", "Manufacturer", "MPN", "LCSC", "Library", "Fitted by", "Stock when fetched", "Fetched"])
    for r in rows:
        code = r["LCSC Part #"]
        j = json.load(open(os.path.join(ROOT, "parts", code + ".jlc.json")))
        p = j["part"]
        lib = "Basic" if p.get("componentLibraryType") == "base" else ("Preferred Extended" if p.get("preferredComponentFlag") else "Extended")
        refs = r["Designator"].split(",")
        w.writerow([" ".join(refs), len(refs), r["Comment"], p.get("componentSpecificationEn", ""), p.get("componentBrandEn", ""), p.get("componentModelEn", ""), code, lib, "JLCPCB", p.get("stockCount", ""), j.get("fetched", "")])
    # the parts fitted by hand and the test pads, from pcb.toml and the schematic's part list
    toml = open(os.path.join(ROOT, "pcb.toml")).read()
    hand = re.search(r"hand_fit = \[([^\]]*)\]", toml)
    for ref in re.findall(r'"([^"]+)"', hand.group(1)) if hand else []:
        w.writerow([ref, 1, "see scripts/make_schematic.py", "through-hole", "", "", "", "", "by hand", "", ""])
lines = open(os.path.join(ROOT, "order", "CHECKSUMS.txt")).read().splitlines()
open(os.path.join(ROOT, "CHECKSUMS.txt"), "w").write("".join(re.sub(r"^(\S+\s+)", r"\1order/", x) + "\n" for x in lines if x.strip()))
print(f"wrote docs/{os.path.basename(out)} ({len(rows)} lines) and CHECKSUMS.txt")
