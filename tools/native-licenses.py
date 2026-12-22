#!/usr/bin/env python3
"""Licence texts of every Rust library inside the app. Usage: native-licenses.py OUTPUT [folder, default native]"""
import json, subprocess, sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version=1", "--offline", "--filter-platform=x86_64-unknown-linux-gnu"],
                                 cwd=root / (sys.argv[2] if len(sys.argv) > 2 else "native"), check=True, capture_output=True).stdout)
used = {n["id"] for n in meta["resolve"]["nodes"]}
texts, missing = {}, []
for p in sorted(meta["packages"], key=lambda p: p["name"]):
    if p["id"] not in used or not p["source"]:
        continue
    title = f'{p["name"]} {p["version"]} ({p["license"] or "see file"})'
    files = sorted(f for f in Path(p["manifest_path"]).parent.iterdir() if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")))
    if not files:
        missing.append(f'{title} {p["repository"] or ""}')
    for f in files:
        texts.setdefault(f.read_text(errors="replace").strip(), []).append(title)
out = ["[MEPHEDRONE] is built with these Rust libraries." + ("" if len(sys.argv) > 2 else " Chromium's own list: chrome://credits"), ""]
for text, titles in texts.items():
    out += ["=" * 80, *dict.fromkeys(titles), "-" * 80, text, ""]
out += ["=" * 80, "Without a licence file of their own:", *missing, ""]
Path(sys.argv[1]).write_text("\n".join(out))
print(len(used) - 1, "libraries,", len(missing), "without a file")
