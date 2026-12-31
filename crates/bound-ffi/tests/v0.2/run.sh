#!/bin/sh
# Runs this version against the released v0.2 and v0.3: devices and relays of both, over bytes in memory. It
# builds each from its tag, which takes about a minute, so CI doesn't run it. Run it before every release.
set -eu
cd "$(dirname "$0")/../.."
old=$(mktemp -d)
trap 'rm -rf "$old"' EXIT
# The tag, and the file with what that version calls differently.
build() {
    source="$old/source-$2"
    mkdir -p "$source"
    git -C ../.. archive "$1" Cargo.toml Cargo.lock crates | tar -x -C "$source"
    mkdir -p "$source/crates/bound-ffi/examples"
    cp tests/v0.2/peer.rs "$source/crates/bound-ffi/tests/peer.rs"
    cp "tests/v0.2/$2.rs" "$source/crates/bound-ffi/tests/version.rs"
    cp tests/v0.2/program.rs "$source/crates/bound-ffi/examples/peer.rs"
    CARGO_TARGET_DIR="$old/target" cargo build --locked --manifest-path "$source/Cargo.toml" -p bound-ffi --example peer
    cp "$old/target/debug/examples/peer" "$old/$2"
}
build apple-v0.2.0-beta.2 v02
build apple-v0.3.0-beta.5 v03
BOUND_OLD_PEER="$old/v02" cargo test --locked -p bound-ffi --test people_nearby -- --ignored old:: "$@"
# What the owner's devices do among themselves, and typed codes. The others are about people, whom v0.3 knows.
BOUND_OLD_PEER="$old/v03" BOUND_OLD_KNOWS_PEOPLE=1 cargo test --locked -p bound-ffi --test people_nearby -- --ignored old::own_ old::typed "$@"
