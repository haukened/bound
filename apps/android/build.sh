#!/bin/bash
# Builds the engine, its Kotlin side and the app.
#   build.sh phone            for a phone, as people get it
#   build.sh emulator         the same for the emulator
#   build.sh emulator debug   for the emulator, with what the tests need
#   build.sh emulator shrunk  the same, but shrunk as for people, which can break what debug builds do
# What people get isn't signed yet. test-signed.sh makes a copy for a phone that's only for tests.
# Needs Rust with both Android targets, NDK 30, the Android SDK 37.2 and JDK 21. It gets Gradle by itself.
# PUSH=plain leaves out Google's push service, and with it everything of Google's.
# FIREBASE=file takes the values of a Firebase project from there, and not from firebase.properties, which has none.
# APP=only leaves the engine as it was built last.
set -euo pipefail
firebase=$(realpath "${FIREBASE:-$(dirname "$0")/firebase.properties}")
cd "$(dirname "$0")"; here=$PWD
kind=${2:-release} push=${PUSH:-google} more=() crate=bound-android
case ${1:-} in
  phone) target=aarch64-linux-android abi=arm64-v8a ;;
  emulator) target=x86_64-linux-android abi=x86_64 ;;
  *) sed -n 2,11p "$0"; exit 1 ;;
esac
# All four or none.
values=$(grep -cE '^(PROJECT_ID|PROJECT_NUMBER|APP_ID|API_KEY)=.' "$firebase" || true)
case $values in 0|4) ;; *) echo "$firebase has $values of 4 values"; exit 1 ;; esac
[ $kind = shrunk ] && { kind=debug; more=(-Pshrunk); }

if [ "${APP:-}" != only ]; then
  tools=$ANDROID_HOME/ndk/30.0.16248370/toolchains/llvm/prebuilt/linux-x86_64/bin
  upper=$(tr a-z- A-Z_ <<< $target); lower=$(tr - _ <<< $target); file=lib$(tr - _ <<< $crate).so
  export "CARGO_TARGET_${upper}_LINKER=$tools/${target}31-clang" "CC_$lower=$tools/${target}31-clang" "AR_$lower=$tools/llvm-ar"
  cd ../..
  features=(); [ "$kind" = debug ] && features=(--features testing)
  cargo rustc --locked --release -p $crate --lib --crate-type cdylib --target $target "${features[@]}"
  # What an older engine left. Git ignores both folders, and this deletes nothing else.
  (cd "$here" && git clean -fdXq src/generated src/main/jniLibs)
  library=${CARGO_TARGET_DIR:-$PWD/target}/$target/release/$file
  cargo run --locked -q -p bound-ffi --features bindgen --bin uniffi-bindgen -- \
    generate "$library" --language kotlin --no-format --config "$here/uniffi.toml" --out-dir "$here/src/generated"
  mkdir -p "$here/src/main/jniLibs/$abi"
  "$tools/llvm-strip" -o "$here/src/main/jniLibs/$abi/$file" "$library"
  cd "$here"
fi
# A copy without all commits can't count them, so what it builds is for nobody.
build=$(git rev-list --count HEAD); [ "$(git rev-parse --is-shallow-repository)" = false ] || { build=1; echo "Not all commits are here, so this is build 1."; }
./gradlew -q -Pabi=$abi -Pnumber=$build "-Pfirebase=$firebase" "${more[@]}" "assemble${push^}${kind^}"
# Nothing for tests, and nothing that stands in for the phone, may get to people. Shrinking renames classes, so this looks for
# what they say. It also has to find that in a debug build, or it would prove nothing.
apk=build/outputs/apk/$push/$kind/Bound-$push-$kind.apk; [ $kind = debug ] || apk=${apk%.apk}-unsigned.apk
for said in BOUND_TEST_RELAY BOUND_TEST_APART bound-try; do
  has=no; for part in $(unzip -Z1 "$apk" 'lib/*' '*.dex'); do [ "$(unzip -p "$apk" "$part" | grep -acF "$said")" = 0 ] || has=yes; done
  case $kind-$has in release-no|debug-yes) ;; *) echo "\"$said\" in the $kind build: $has"; exit 1 ;; esac
done
# Without Google means without any of it.
google=$(unzip -p "$apk" '*.dex' | grep -acE 'com/google/(firebase|android/gms)' || true)
case $push-$google in plain-0|google-[1-9]*) ;; *) echo "Google's libraries in the $push build: $google"; exit 1 ;; esac
ls -l "$apk"
if [ $push-$values = google-4 ]; then
  id=$(sed -n 's/^APP_ID=//p' "$firebase" | tr -d '[:space:]')
  [ "$(unzip -p "$apk" '*.dex' | grep -acF "$id")" != 0 ] || { echo "The values of the Firebase project aren't in it"; exit 1; }
  echo "With push, through the Firebase project in $firebase"
elif [ $push = google ]; then echo "WITHOUT PUSH: $firebase has no values"
else echo "Without push, and without anything of Google's"; fi
