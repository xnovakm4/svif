#!/usr/bin/env python3
"""Prints the licenses of all libraries that become a part of the program."""
import json
import pathlib
import subprocess
import sys

TARGET = "aarch64-apple-darwin"
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


tree = run("cargo", "tree", "-p", "svif", "-e", "normal", "--target", TARGET, "--prefix", "none", "--format", "{p}")
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
packages = json.loads(run("cargo", "metadata", "--format-version", "1", "--locked"))["packages"]

print("Svif contains these libraries. Thank you to their authors.\n")
texts = {}
for p in sorted(packages, key=lambda p: p["name"]):
    if p["source"] is None or (p["name"], "v" + p["version"]) not in used:
        continue
    print(f"{p['name']} {p['version']}  {p['license']}  {p['repository'] or ''}")
    folder = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in sorted(folder.iterdir()) if f.is_file()
             and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE"))]
    if not files:
        # Some packages only name their license. All of them so far offer MIT.
        if "MIT" not in p["license"]:
            sys.exit(f"{p['name']} has no license file, add its text by hand")
        authors = ", ".join(p["authors"]) or f"the authors of {p['repository']}"
        texts.setdefault(f"Copyright (c) {authors}\n\n{MIT}", []).append(f"{p['name']} {p['version']}")
    for f in files:
        texts.setdefault(f.read_text(errors="replace").strip(), []).append(f"{p['name']} {p['version']}")
for text, names in texts.items():
    print("\n" + "=" * 80 + "\n" + ", ".join(names) + "\n" + "-" * 80 + "\n" + text)
