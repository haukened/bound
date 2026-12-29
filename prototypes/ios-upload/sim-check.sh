#!/bin/bash
# Uploads from the app in a simulator to a local test server and checks the result.
# Usage: ./sim-check.sh <path to bound-upload-test>
# Set SIM_DEVICE to a booted simulator's ID to reuse it; the test app in it is replaced.
set -u
server=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
cd "$(dirname "$0")" || exit 1
work=$(mktemp -d "${TMPDIR:-/tmp}/bound-sim.XXXXXX") || exit 1
app=us.hauken.boundproto
failed=0
check() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FAIL  $1"; failed=1; fi; }

built="${TMPDIR:-/tmp}/bound-ios-build" # kept between runs, so later builds are quick
# A simulator of its own, so nobody's existing one is touched. It starts while the app builds.
device=${SIM_DEVICE:-$(xcrun simctl create bound-check "iPhone 17" 2>/dev/null)}
[ -n "$device" ] || exit 1
pid=
trap 'kill $pid 2>/dev/null; [ -n "${SIM_DEVICE:-}" ] || { xcrun simctl shutdown $device; xcrun simctl delete $device; } 2>/dev/null; [ $failed = 0 ] && rm -rf "$work"' EXIT
[ -n "${SIM_DEVICE:-}" ] || xcrun simctl boot "$device"
xcodebuild -project BoundUpload.xcodeproj -scheme BoundUpload -destination "id=$device" -configuration Debug \
  -derivedDataPath "$built" ARCHS=arm64 build-for-testing > "$work/build.log" 2>&1 || {
  grep -E "error:|error " "$work/build.log"; exit 1; }
xcrun simctl bootstatus "$device" > /dev/null
xcrun simctl uninstall "$device" $app 2>/dev/null
xcrun simctl install "$device" "$built/Build/Products/Debug-iphonesimulator/Bound Upload Test.app" || exit 1

token=$(openssl rand -hex 32)
BOUND_UPLOAD_TOKEN=$token BOUND_TRUSTED_PROXIES=127.0.0.1/32 BOUND_LISTEN=127.0.0.1:18080 \
  BOUND_INTERNAL_LISTEN=127.0.0.1:19090 BOUND_DATA_DIR="$work/data" "$server" > "$work/server.log" 2>&1 &
pid=$!

launch() { # launch [order] [delay]; without an order the app starts as a person would start it
  if [ $# = 0 ]; then xcrun simctl launch "$device" $app > /dev/null; return; fi
  SIMCTL_CHILD_SELFTEST_SERVER=http://127.0.0.1:18080 SIMCTL_CHILD_SELFTEST_TOKEN=$token \
    SIMCTL_CHILD_SELFTEST_ORDER="$1" SIMCTL_CHILD_SELFTEST_DELAY="${2:-0}" xcrun simctl launch "$device" $app > /dev/null
}
launch "All at once"
group=$(xcrun simctl get_app_container "$device" $app group.us.hauken.boundproto)
events="$group/prototype/events.jsonl"
count() { grep -c "\"event\":\"$1\"" "$events" 2>/dev/null; }
await() { for _ in $(seq 150); do [ "$(count "$1")" -ge "$2" ] 2>/dev/null && return 0; sleep 0.2; done; return 1; }

await stored 1; check "all parts at once" $?
xcrun simctl terminate "$device" $app
launch "One after another"
await stored 2; check "one part after another" $?
xcrun simctl terminate "$device" $app
# Scheduled ahead, so the app is certainly gone before anything is sent.
launch "All at once" 12
await queued 3; xcrun simctl terminate "$device" $app
[ "$(count stored)" = 2 ]; check "app killed before the upload started" $?
for _ in $(seq 60); do [ "$(grep -c '"state":"stored"' "$work/server.log")" = 3 ] && break; sleep 0.5; done
[ "$(grep -c '"state":"stored"' "$work/server.log")" = 3 ]; check "uploads while the app isn't open" $?
launch
await stored 3; check "the reopened app knows it is stored" $?
xcrun simctl terminate "$device" $app

TEST_RUNNER_SELFTEST_SERVER=http://127.0.0.1:18080 TEST_RUNNER_SELFTEST_TOKEN=$token \
  xcodebuild -project BoundUpload.xcodeproj -scheme BoundUpload -destination "id=$device" -derivedDataPath "$built" \
  -only-testing:BoundUITests/ShareTests -resultBundlePath "$work/ui.xcresult" test-without-building > "$work/ui.log" 2>&1
check "shares through the share sheet; stopped, resumed and deleted uploads show correctly" $?
shared=$(grep '"event":"queued".*"process":"extension"' "$events" | sed 's/.*"id":"\([0-9a-f]*\)".*/\1/')
[ -n "$shared" ]; check "the extension queued it" $?
for _ in $(seq 50); do [ "$(ls "$work/data/transfers/$shared" 2>/dev/null | grep -c part)" = 3 ] && break; sleep 0.2; done
[ -n "$shared" ] && [ "$(ls "$work/data/transfers/$shared" | grep -c part)" = 3 ]; check "the shared file is stored" $?
[ "$(count part_measured)" -gt 0 ]; check "network and times are recorded" $?
python3 - "$events" <<'P'; check "no part was queued twice" $?
import collections, json, sys
ok = collections.Counter((e["id"], e["part"]) for e in map(json.loads, open(sys.argv[1]))
                         if e["event"] == "part_finished" and e["result"] in ("200", "201", "202"))
sys.exit(not ok or max(ok.values()) > 1)
P

for dir in "$work"/data/transfers/*/; do
  id=$(basename "$dir")
  want=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["sha256"])' "$group/prototype/transfers/$id/record.json")
  # Test files have three parts, so name order is part order.
  got=$(cat "$dir"[0-9]-*.part | shasum -a 256 | cut -d' ' -f1)
  [ "$want" = "$got" ]; check "bytes match for $id" $?
done
[ "$(ls "$work/data/transfers" | wc -l)" -eq 4 ]; check "four transfers on the server" $?
[ $failed = 0 ] || { echo "Kept: $work"; tail -20 "$events"; tail -5 "$work/server.log"; }
exit $failed
