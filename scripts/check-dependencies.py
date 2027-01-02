#!/usr/bin/env python3
"""Fails if a crate depends on something docs/architecture.md doesn't allow."""
import json
import subprocess
import sys

# Crates not listed here are refused until they're added on purpose.
ALLOWED = {
    "bound-domain": {"ml-dsa", "p256", "sha2"},
    "bound-wire": {"bound-domain", "minicbor"},
    "bound-client": {"bound-domain", "bound-wire", "aes-gcm", "bip39", "hkdf", "hmac", "hpke", "ml-dsa", "p256", "rand_core", "sha2", "sha3"},
    "bound-lan": {"bound-client", "bound-domain", "bound-wire", "getrandom", "rand_core", "rustls", "rustls-webpki"},
    "bound-store": {"bound-client", "bound-domain", "rusqlite", "sha2"},
    "bound-relay-core": {"bound-domain", "bound-wire", "sha2"},
    "bound-relay": {"axum", "bound-domain", "bound-relay-core", "bound-wire", "futures-util", "getrandom", "h2", "ipnet", "jiff", "qrcode", "ring", "rusqlite", "rustix", "rustls", "serde", "serde_json", "sha2", "tokio", "tokio-rustls", "webpki-roots"},
    "bound-ffi": {"bound-client", "bound-domain", "bound-lan", "bound-store", "getrandom", "rand_core", "uniffi"},
    "bound-engine": {"bound-ffi", "getrandom", "hmac", "if-addrs", "mdns-sd", "qrcode", "sha2", "uniffi"},
    "bound-stand-ins": {"bound-engine", "getrandom", "hpke", "ml-dsa", "p256"},
    "bound-android": {"bound-engine", "getrandom", "hpke", "ml-dsa", "ml-kem", "rustix", "uniffi", "zeroize"},
    "bound-windows": {"bound-engine", "bound-stand-ins", "uniffi", "windows", "windows-sys"},
}
# The stand-ins keep keys in a plain file, so an app must never have them. Features add up over a build, so this is a
# crate of its own, and only builds for these systems may have it.
STAND_INS = {"bound-windows": "cfg(not(windows))"}

metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]))
problems = []
for package in metadata["packages"]:
    name = package["name"]
    if name not in ALLOWED:
        problems.append(f"{name}: not listed in scripts/check-dependencies.py")
        continue
    # Test-only dependencies don't ship.
    used = {d["name"] for d in package["dependencies"] if d["kind"] != "dev"}
    problems += [f"{name} may not depend on {d}" for d in sorted(used - ALLOWED[name])]
    for one in package["dependencies"]:
        if one["name"] == "bound-stand-ins" and one["kind"] != "dev" and (not one["target"] or one["target"] != STAND_INS.get(name)):
            problems.append(f"{name} may only depend on bound-stand-ins for {STAND_INS.get(name, 'tests')}")
print("\n".join(problems) or "Dependencies point the right way.")
sys.exit(bool(problems))
