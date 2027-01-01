#!/usr/bin/env python3
"""Writes the licenses of everything in the apps, which they show: apps/apple/Shared/Licenses.txt,
apps/windows/Licenses.txt and apps/android/src/main/assets/Licenses.txt.

With --check, only says whether those files are up to date. What doesn't come from Cargo is kept as it is.
With --nuget and the folder that has NuGet's packages, only the Windows app's file is looked at, and the
parts from there are written or checked too. Only a build of the app gets those packages.
"""
import argparse
import difflib
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
APPLE = ROOT / "apps/apple/Shared/Licenses.txt"
WINDOWS = ROOT / "apps/windows/Licenses.txt"
ANDROID = ROOT / "apps/android/src/main/assets/Licenses.txt"
PROJECT = ROOT / "apps/windows/Bound.csproj"
LINE = "\n" + "-" * 40 + "\n\n"
# What the App Store and AGPL-3.0 both allow. Anything else needs a look first.
ALLOWED = {"MIT", "MIT-0", "Apache-2.0", "ISC", "BSD-2-Clause", "BSD-3-Clause", "CC0-1.0", "Zlib", "Unlicense", "BlueOak-1.0.0", "Unicode-3.0", "0BSD", "MPL-2.0"}


MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def packages(crate, targets):
    """Everything that Cargo links into this crate, for any of the systems."""
    names = set()
    for target in targets:
        tree = ["cargo", "tree", "--locked", "-p", crate, "-e", "normal,no-proc-macro", "--target", target, "--prefix", "none", "-f", "{p}"]
        names |= {tuple(line.split()[:2]) for line in subprocess.check_output(tree, text=True, cwd=ROOT).splitlines()}
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1"], cwd=ROOT))
    found = [p for p in metadata["packages"] if (p["name"], "v" + p["version"]) in names and p["source"]]
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def texts(package):
    """Its license files. Where there's a choice with MIT, only that one, as it names the authors."""
    folder = pathlib.Path(package["manifest_path"]).parent
    files = sorted((f for f in folder.iterdir() if f.is_file() and re.match(r"(?i)(licen[cs]e|copying|copyright|notice|unlicense)", f.name)), key=by_name)
    if re.search(r"(?i)\bOR\b|/", package["license"] or "") and " AND " not in package["license"]:
        files = [f for f in files if "mit" in f.name.lower()] or files
    return [read(f) for f in files]


def by_name(file):
    """Windows would sort paths without regard to case."""
    return file.name


def read(file):
    return file.read_text("utf-8-sig", errors="replace").replace("\r\n", "\n").strip()


def nuget(folder):
    """What the Windows app has from NuGet, as the last build got it."""
    assets = json.loads((PROJECT.parent / "obj/project.assets.json").read_text("utf-8-sig"))
    versions = dict(name.split("/") for name in assets["libraries"])
    for framework in assets["project"]["frameworks"].values():
        # Such as "[10.0.16, 10.0.16]".
        versions |= {one["name"]: one["version"].strip("[]").split(",")[0] for one in framework.get("downloadDependencies", [])}
    # Only builds need these, or the Store brings them.
    versions = {name: version for name, version in versions.items() if not re.search(r"BuildTools|ILLink|SDK\.Runtime$|\.Ref$|^runtime\.|App\.Runtime", name)}
    parts, groups = [], {}
    for name, version in sorted(versions.items()):
        place = folder / name.lower() / version
        if name == "Microsoft.DotNet.ILCompiler":
            # It comes with the SDK, whose version can differ between builds.
            notices = read(place / "THIRD-PARTY-NOTICES.TXT")
            parts = [".NET\n\nThe MIT License (MIT)\n\nCopyright (c) .NET Foundation and Contributors\n\nAll rights reserved.\n\n" + MIT + "\n\n" + notices]
            continue
        found = [f for f in sorted(place.iterdir(), key=by_name) if f.name.lower() in ("license.txt", "notice.txt")]
        if not found:
            sys.exit(f"{name} {version} has no license. Look at what it is, and add it to scripts/licenses.py.")
        for file in found:
            groups.setdefault(read(file), []).append(f"{name} {version}")
    return parts + [", ".join(names) + "\n\n" + text for text, names in groups.items()]


def others():
    """What's in the Windows app without a license of its own in NuGet or Cargo."""
    sdk = re.search(r"<WindowsSdkPackageVersion>(.*?)<", PROJECT.read_text("utf-8"))[1]
    bindgen = re.search(r"--tag v(\S+) uniffi-bindgen-cs", (ROOT / ".github/workflows/windows.yml").read_text("utf-8"))[1]
    return [
        f"Microsoft.Windows.SDK.NET.Ref {sdk}\n\nIts terms are at https://aka.ms/WinSDKLicenseURL. C#/WinRT, which is part of it:\n\nMIT License\n\nCopyright (c) Microsoft Corporation.\n\n{MIT}",
        f"uniffi-bindgen-cs {bindgen}\n\nIt's under MPL-2.0, which is at https://www.mozilla.org/MPL/2.0/. Its source is at https://github.com/NordSecurity/uniffi-bindgen-cs.",
    ]


def joined(parts):
    """A text may have a line like those between the parts."""
    return LINE.join(part.replace(LINE, "\n" + "-" * 39 + "\n\n") for part in parts) + "\n"


def crates(chosen):
    problems, groups, without = [], {}, []
    for package in chosen:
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
    if any("MPL" in (p["license"] or "") for p in chosen):
        parts.append("Source\n\nThe source of everything here is at https://crates.io, under its name and version, and unchanged.")
    if without:
        parts.append("Without a text of their own\n\n MPL-2.0 is at https://www.mozilla.org/MPL/2.0/ and CC0-1.0 at"
                     " https://creativecommons.org/publicdomain/zero/1.0/legalcode.\n\n" + "\n".join(without))
    return parts


def apple():
    sparkle = APPLE.read_text("utf-8").split(LINE)[0].strip()
    return joined([sparkle, *crates(packages("bound-ffi", ["aarch64-apple-ios", "aarch64-apple-darwin"]))])


def windows(folder):
    before = WINDOWS.read_text("utf-8").split(LINE) if WINDOWS.exists() else []
    parts = nuget(folder) if folder else [part for part in before if re.match(r"\.NET\n|Microsoft\.W(eb|indowsAppSDK)", part)]
    for name, version in re.findall(r'PackageReference Include="(.*?)" Version="(.*?)"', PROJECT.read_text("utf-8")):
        if not name.endswith(".Runtime") and not any(f"{name} {version}" in part.split("\n\n")[0] for part in parts):
            sys.exit(f"{name} {version} isn't in apps/windows/Licenses.txt. Build the app, then run scripts/licenses.py --nuget.")
    return joined([*parts, *others(), *crates(packages("bound-windows", ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"]))])


def android():
    chosen = packages("bound-android-try", ["aarch64-linux-android"])
    # What Gradle brings, all under the same license. Its text is the same wherever it comes from.
    apache = next(read(file) for package in chosen for file in [pathlib.Path(package["manifest_path"]).parent / "LICENSE-APACHE"] if file.exists())
    known = {"com.google.zxing:core": "ZXing", "net.java.dev.jna:jna": "JNA"}
    found = re.findall(r'implementation\("(.*?):([0-9.]+)(?:@aar)?"\)', (ROOT / "apps/android/build.gradle.kts").read_text("utf-8"))
    if unknown := {name for name, _ in found} - known.keys():
        sys.exit(f"Look at the licenses of {', '.join(unknown)}, and add them to scripts/licenses.py.")
    names = ", ".join(["Kotlin's standard library", *(f"{known[name]} {version}" for name, version in found)])
    ffi = f"libffi, which is part of JNA\n\nCopyright (c) 1996-2025 Anthony Green, Red Hat, Inc and others.\n\n{MIT}"
    return joined([f"{names}\n\n{apache}", ffi, *crates(chosen)])


options = argparse.ArgumentParser()
options.add_argument("--check", action="store_true")
options.add_argument("--nuget", type=pathlib.Path)
options = options.parse_args()
for file, made in [(WINDOWS, windows(options.nuget))] + ([] if options.nuget else [(APPLE, apple()), (ANDROID, android())]):
    name = file.relative_to(ROOT).as_posix()
    if not options.check:
        file.write_text(made, "utf-8", newline="\n")
        print(f"{name}: {made.count(LINE)} texts, {len(made) // 1024} KB")
    elif not file.exists() or file.read_text("utf-8") != made:
        before = file.read_text("utf-8") if file.exists() else ""
        for line in list(difflib.unified_diff(before.splitlines(), made.splitlines(), "now", "should be", n=1, lineterm=""))[:40]:
            print(ascii(line[:200]))
        sys.exit(f"{name} is out of date. Run scripts/licenses.py.")
    else:
        print(f"{name} is up to date.")
