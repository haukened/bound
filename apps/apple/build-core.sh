#!/bin/bash
# Builds the Rust core and its Swift bindings into Generated/. Run it before opening the project,
# and again whenever the core changes. Usage: ./build-core.sh [release]
set -euo pipefail
cd "$(dirname "$0")/../.."
profile=${1:-dev}
folder=$([ "$profile" = dev ] && echo debug || echo "$profile")
out=apps/apple/Generated
# What's released is compiled here and now, never taken from a cache.
[ "$profile" = dev ] || export RUSTC_WRAPPER=
export IPHONEOS_DEPLOYMENT_TARGET=26.0 MACOSX_DEPLOYMENT_TARGET=26.0

command -v rustup cargo >/dev/null || { echo "Install Rust first: https://rustup.rs" >&2; exit 1; }
targets=(aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin)
rustup target add "${targets[@]}" 2>/dev/null
for target in "${targets[@]}"; do
  cargo build --locked -p bound-ffi --lib --profile "$profile" --target "$target"
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
library=target/aarch64-apple-darwin/$folder/libbound_ffi.a
cargo run --locked -q -p bound-ffi --features bindgen --bin uniffi-bindgen -- generate --language swift --out-dir "$work" "$library"
mkdir "$work/headers"
mv "$work"/*.h "$work/headers/"
mv "$work"/*.modulemap "$work/headers/module.modulemap"

rm -rf "$out"
mkdir -p "$out/Swift"
mv "$work"/*.swift "$out/Swift/"
libraries=()
for target in "${targets[@]}"; do
  libraries+=(-library "target/$target/$folder/libbound_ffi.a" -headers "$work/headers")
done
xcodebuild -create-xcframework "${libraries[@]}" -output "$out/BoundCore.xcframework"
