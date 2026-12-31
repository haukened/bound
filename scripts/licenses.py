#!/usr/bin/env python3
"""Writes the licenses of everything in the apps to apps/apple/Shared/Licenses.txt, which they show.

With --check, only says whether that file is up to date. The part about Sparkle is kept as it is,
because Xcode gets that, not Cargo.
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
FILE = ROOT / "apps/apple/Shared/Licenses.txt"
LINE = "\n" + "-" * 40 + "\n\n"
# What the App Store and AGPL-3.0 both allow. Anything else needs a look first.
ALLOWED = {"MIT", "MIT-0", "Apache-2.0", "ISC", "BSD-2-Clause", "BSD-3-Clause", "CC0-1.0", "Zlib", "Unlicense", "BlueOak-1.0.0", "Unicode-3.0", "0BSD", "MPL-2.0"}


def packages():
    """Everything that Cargo links into the core, for either system."""
    names = set()
    for target in ["aarch64-apple-ios", "aarch64-apple-darwin"]:
        tree = ["cargo", "tree", "--locked", "-p", "bound-ffi", "-e", "normal,no-proc-macro", "--target", target, "--prefix", "none", "-f", "{p}"]
        names |= {tuple(line.split()[:2]) for line in subprocess.check_output(tree, text=True, cwd=ROOT).splitlines()}
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1"], cwd=ROOT))
    found = [p for p in metadata["packages"] if (p["name"], "v" + p["version"]) in names and p["source"]]
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def texts(package):
    """Its license files. Where there's a choice with MIT, only that one, as it names the authors."""
    folder = pathlib.Path(package["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and re.match(r"(?i)(licen[cs]e|copying|copyright|notice|unlicense)", f.name))
    if re.search(r"(?i)\bOR\b|/", package["license"] or "") and " AND " not in package["license"]:
        files = [f for f in files if "mit" in f.name.lower()] or files
    return [f.read_text(errors="replace").replace("\r\n", "\n").strip() for f in files]


def made(sparkle):
    problems, groups, without = [], {}, []
    for package in packages():
        name, terms = f"{package['name']} {package['version']}", package["license"] or ""
        unknown = set(re.findall(r"[A-Za-z0-9.+-]+", re.sub(r"\b(OR|AND|WITH)\b", " ", terms))) - ALLOWED
        # One allowed choice is enough.
        if unknown and not (" AND " not in terms and set(re.split(r"\s+OR\s+|/", terms)) & ALLOWED):
            problems.append(f"{name}: {terms or 'no license'}")
        found = texts(package)
        if not found:
            without.append(f"{name} ({terms})")
        for text in found:
            key = " ".join(text.split())
            groups.setdefault(key, (text, []))[1].append(name)
    if problems:
        sys.exit("Not allowed in the apps yet:\n" + "\n".join(problems))
    parts = [", ".join(names) + "\n\n" + text for text, names in sorted(groups.values(), key=lambda group: group[1][0])]
    if any("MPL" in (p["license"] or "") for p in packages()):
        parts.append("Source\n\nThe source of everything here is at https://crates.io, under its name and version, and unchanged.")
    if without:
        parts.append("Without a text of their own\n\n MPL-2.0 is at https://www.mozilla.org/MPL/2.0/ and CC0-1.0 at"
                     " https://creativecommons.org/publicdomain/zero/1.0/legalcode.\n\n" + "\n".join(without))
    return LINE.join([sparkle, *parts]) + "\n"


before = FILE.read_text() if FILE.exists() else ""
after = made(before.split(LINE)[0].strip() if before else "")
if "--check" in sys.argv:
    if before != after:
        sys.exit("apps/apple/Shared/Licenses.txt is out of date. Run scripts/licenses.py.")
    print("The licenses in the apps are up to date.")
else:
    FILE.write_text(after)
    print(f"{after.count(LINE)} texts, {len(after) // 1024} KB")
