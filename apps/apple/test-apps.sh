#!/bin/bash
# Runs the tests of both apps, at the same time. Run ./build-core.sh first.
# It needs about 8 cores. With fewer, run the two one after the other.
set -euo pipefail
cd "$(dirname "$0")"
mac() {
  RELAY_PORT=18090 ./with-relay.sh xcodebuild -project Bound.xcodeproj -scheme BoundMac \
    ${DERIVED_DATA:+-derivedDataPath "$DERIVED_DATA/mac"} -destination 'platform=macOS,arch=arm64' CODE_SIGN_IDENTITY=- test 2>&1 \
    | grep --line-buffered -E 'error:|^Stack dump|^[0-9]+\.\s|Test Case .* (passed|failed)|\*\* TEST'
}
status=0
mac & mac=$!
DERIVED_DATA=${DERIVED_DATA:+$DERIVED_DATA/iphone} ./with-relay.sh ./test-iphone.sh || status=1
wait $mac || status=1
exit $status
