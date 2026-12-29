#!/usr/bin/env python3
"""Writes the relay's software bill of materials (SPDX 2.3, JSON): every crate that's compiled into
the program, for both kinds of CPU. SQLite's C code is part of the crate libsqlite3-sys. Rust's
standard library and musl come with the build image, and aren't listed."""
import json
import re
import subprocess
import tomllib
from datetime import datetime, timezone

TREE = [
    "cargo", "tree", "--locked", "--package", "bound-relay", "--edges", "normal,no-proc-macro", "--prefix", "none",
    "--no-dedupe", "--target", "x86_64-unknown-linux-musl", "--target", "aarch64-unknown-linux-musl", "--format", "{p}|{l}",
]
with open("Cargo.lock", "rb") as file:
    locked = {(p["name"], p["version"]): p for p in tomllib.load(file)["package"]}
commit = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()

packages = {}
for line in filter(None, subprocess.check_output(TREE, text=True).splitlines()):
    name, version, licence = re.fullmatch(r"(\S+) v(\S+)[^|]*\|(.*)", line).groups()
    lock = locked[name, version]
    source = lock.get("source")
    if source not in (None, "registry+https://github.com/rust-lang/crates.io-index"):
        raise SystemExit(f"{name} comes from {source}, which this script doesn't know")
    package = {
        "SPDXID": f"SPDXRef-{re.sub('[^A-Za-z0-9.-]', '-', f'{name}-{version}')}",
        "name": name,
        "versionInfo": version,
        "licenseDeclared": licence.replace("/", " OR ") or "NOASSERTION",
        "licenseConcluded": "NOASSERTION",
        "copyrightText": "NOASSERTION",
        "filesAnalyzed": False,
        "downloadLocation": f"git+https://github.com/haukened/bound.git@{commit}",
    }
    if source:
        package["downloadLocation"] = f"https://static.crates.io/crates/{name}/{name}-{version}.crate"
        package["checksums"] = [{"algorithm": "SHA256", "checksumValue": lock["checksum"]}]
        package["externalRefs"] = [
            {"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl", "referenceLocator": f"pkg:cargo/{name}@{version}"}
        ]
    packages[package["SPDXID"]] = package

relay = next(p for p in packages.values() if p["name"] == "bound-relay")
others = sorted(id for id in packages if id != relay["SPDXID"])
created = datetime.now(timezone.utc)
print(json.dumps({
    "spdxVersion": "SPDX-2.3",
    "dataLicense": "CC0-1.0",
    "SPDXID": "SPDXRef-DOCUMENT",
    "name": f"bound-relay-{relay['versionInfo']}",
    "documentNamespace": f"https://github.com/haukened/bound/sbom/bound-relay-{relay['versionInfo']}-{commit}",
    "creationInfo": {"created": created.strftime("%Y-%m-%dT%H:%M:%SZ"), "creators": ["Tool: bound-relay-sbom"]},
    "packages": [packages[id] for id in sorted(packages)],
    "relationships": [
        {"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": relay["SPDXID"]},
        *({"spdxElementId": relay["SPDXID"], "relationshipType": "CONTAINS", "relatedSpdxElement": id} for id in others),
    ],
}, indent=1))
