#!/bin/bash
# Makes a copy of the release build that a phone for tests takes: build/Bound-test.apk. It's signed with a key that's
# made for this copy and deleted at once, so no other build can ever take its place. Never give it to anybody.
set -euo pipefail
cd "$(dirname "$0")"
tools=$ANDROID_HOME/build-tools/37.0.0; work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
keytool -genkeypair -keystore "$work/key" -storepass throwaway -alias test -dname CN=Test -keyalg EC -groupname secp256r1 -validity 30 2> /dev/null
"$tools/apksigner" sign --ks "$work/key" --ks-pass pass:throwaway --out build/Bound-test.apk build/outputs/apk/${PUSH:-google}/release/Bound-${PUSH:-google}-release-unsigned.apk
rm -f build/Bound-test.apk.idsig
ls -l build/Bound-test.apk
