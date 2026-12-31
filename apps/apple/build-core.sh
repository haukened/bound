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
phones=(aarch64-apple-ios aarch64-apple-ios-sim)
mac=aarch64-apple-darwin
rustup target add "${phones[@]}" "$mac" 2>/dev/null
# The Mac app is one program, so the core is part of it. On an iPhone, the app, the share sheet and
# notifications are three, and share one copy in a framework.
cargo build --locked -p bound-ffi --lib --profile "$profile" --target "$mac"
for target in "${phones[@]}"; do
  cargo rustc --locked -p bound-ffi --lib --crate-type cdylib --profile "$profile" --target "$target" -- \
    -C link-arg=-Wl,-install_name,@rpath/BoundCore.framework/BoundCore -C link-arg=-Wl,-application_extension
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
library=target/$mac/$folder/libbound_ffi.a
cargo run --locked -q -p bound-ffi --features bindgen --bin uniffi-bindgen -- generate --language swift --out-dir "$work" "$library"
mkdir "$work/headers"
mv "$work"/*.h "$work/headers/"
mv "$work"/*.modulemap "$work/headers/module.modulemap"

rm -rf "$out"
mkdir -p "$out/Swift"
mv "$work"/*.swift "$out/Swift/"
xcodebuild -create-xcframework -library "$library" -headers "$work/headers" -output "$out/BoundCore.xcframework"

frameworks=()
for target in "${phones[@]}"; do
  framework=$work/$target/BoundCore.framework
  mkdir -p "$framework/Headers" "$framework/Modules"
  cp "target/$target/$folder/libbound_ffi.dylib" "$framework/BoundCore"
  cp "$work/headers"/*.h "$framework/Headers/"
  sed 's/^module /framework module /' "$work/headers/module.modulemap" > "$framework/Modules/module.modulemap"
  # The core reads the times of files and how much space is left, as the app does.
  cp apps/apple/iPhone/PrivacyInfo.xcprivacy "$framework/"
  platform=$([ "$target" = aarch64-apple-ios ] && echo iPhoneOS || echo iPhoneSimulator)
  sed "s/PLATFORM/$platform/; s/OLDEST/$IPHONEOS_DEPLOYMENT_TARGET/" apps/apple/Config/BoundCore-Info.plist > "$framework/Info.plist"
  frameworks+=(-framework "$framework")
  if [ "$profile" != dev ]; then
    # Crash reports need the names of functions, and the app doesn't.
    xcrun dsymutil "$framework/BoundCore" -o "$work/$target/BoundCore.framework.dSYM"
    xcrun strip -x "$framework/BoundCore"
    frameworks+=(-debug-symbols "$work/$target/BoundCore.framework.dSYM")
  fi
done
xcodebuild -create-xcframework "${frameworks[@]}" -output "$out/BoundCorePhone.xcframework"
