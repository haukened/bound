#!/bin/bash
# Captures every screen into a folder. Run sim-check.sh first: it makes the build this uses.
# Usage: ./screenshots.sh <path to bound-upload-test> <booted simulator ID> <output folder>
set -u
server=$(cd "$(dirname "$1")" && pwd)/$(basename "$1") device=$2 out=$3
cd "$(dirname "$0")" || exit 1
work=$(mktemp -d "${TMPDIR:-/tmp}/bound-shots.XXXXXX") || exit 1
trap 'kill $pid 2>/dev/null; rm -rf "$work"' EXIT
token=$(openssl rand -hex 32)
BOUND_UPLOAD_TOKEN=$token BOUND_TRUSTED_PROXIES=127.0.0.1/32 BOUND_LISTEN=127.0.0.1:18081 \
  BOUND_INTERNAL_LISTEN=127.0.0.1:19091 BOUND_DATA_DIR="$work/data" "$server" > "$work/server.log" 2>&1 &
pid=$!
xcrun simctl uninstall "$device" us.hauken.boundproto
xcrun simctl keychain "$device" reset # a saved token outlives the app
export TEST_RUNNER_SELFTEST_SERVER=http://127.0.0.1:18081 TEST_RUNNER_SELFTEST_TOKEN=$token
result=0
mkdir -p "$out" "$work/files"
capture() { # capture <test> <light|dark>
  xcrun simctl ui "$device" appearance "$2"
  xcodebuild -project BoundUpload.xcodeproj -scheme BoundUpload -destination "id=$device" \
    -derivedDataPath "${TMPDIR:-/tmp}/bound-ios-build" -only-testing:"BoundUITests/ScreenshotTests/$1" \
    -resultBundlePath "$work/$2.xcresult" test-without-building > "$work/$2.log" 2>&1 || result=1
  grep "error:" "$work/$2.log"
  xcrun xcresulttool export attachments --path "$work/$2.xcresult" --output-path "$work/files/$2" > /dev/null
  python3 - "$work/files/$2" "$out" <<'P'
import json, shutil, sys
for test in json.load(open(sys.argv[1] + "/manifest.json")):
    for a in test["attachments"]:
        name = a["suggestedHumanReadableName"]
        if name[:2].isdigit() and name.endswith(".png"):
            shutil.copy(f"{sys.argv[1]}/{a['exportedFileName']}", f"{sys.argv[2]}/{name.split('_')[0]}.png")
P
}
capture testScreens light
# Changing the appearance only takes effect after a restart (seen with the iOS 27.2 simulator).
xcrun simctl shutdown "$device"; xcrun simctl boot "$device"; xcrun simctl bootstatus "$device" > /dev/null
capture testDarkScreens dark
xcrun simctl ui "$device" appearance light
ls "$out"
exit $result
