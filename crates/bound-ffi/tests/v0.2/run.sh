#!/bin/sh
# Runs this version against the released v0.2: devices and relays of both, over bytes in memory. With "0.3"
# first, it runs typed codes against the released v0.3 instead. It builds the old version from its tag, which
# takes about a minute, so CI doesn't run it. Run it both ways before every release.
set -eu
cd "$(dirname "$0")/../.."
case ${1:-} in
  0.3) shift; tag=apple-v0.3.0-beta.3 program=tests/v0.3/program.rs tests=old::typed ;;
  *) tag=apple-v0.2.0-beta.2 program=tests/v0.2/program.rs tests=old:: ;;
esac
old=$(mktemp -d)
trap 'rm -rf "$old"' EXIT
git -C ../.. archive "$tag" Cargo.toml Cargo.lock crates | tar -x -C "$old"
mkdir -p "$old/crates/bound-ffi/examples"
cp tests/v0.2/peer.rs "$old/crates/bound-ffi/tests/peer.rs"
cp "$program" "$old/crates/bound-ffi/examples/peer.rs"
CARGO_TARGET_DIR="$old/target" cargo build --locked --manifest-path "$old/Cargo.toml" -p bound-ffi --example peer
BOUND_OLD_PEER="$old/target/debug/examples/peer" cargo test --locked -p bound-ffi --test people_nearby -- --ignored "$tests" "$@"
