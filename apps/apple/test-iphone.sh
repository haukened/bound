#!/bin/bash
# Runs the iPhone app's tests, split between two simulators. Without arguments it does everything.
# Usage: ./with-relay.sh ./test-iphone.sh [boot]
# "boot" only starts the simulators, so that something else can go on while they do.
# DERIVED_DATA sets where Xcode builds.
set -euo pipefail
cd "$(dirname "$0")"
runtime=com.apple.CoreSimulator.SimRuntime.iOS-27-2
type=com.apple.CoreSimulator.SimDeviceType.iPhone-17
# The first simulator takes these, and the second whatever is left, so no test can be forgotten.
# Keep the two about equally long.
first=(ReceivingTests SetupTests SendingTests PeopleNearbyTests)

simulators=()
for name in "Bound Tests 1" "Bound Tests 2"; do
  id=$(xcrun simctl list devices available -j | jq -r --arg runtime "$runtime" --arg name "$name" '.devices[$runtime][]? | select(.name == $name) | .udid' | head -1)
  simulators+=("${id:-$(xcrun simctl create "$name" "$type" "$runtime")}")
done
for id in "${simulators[@]}"; do xcrun simctl boot "$id" 2>/dev/null || xcrun simctl list devices booted | grep -q "$id"; done
[ "${1:-}" != boot ] || exit 0

build=${DERIVED_DATA:-$(mktemp -d)}
work=$(mktemp -d)
# Even an idle simulator keeps more than half a core busy.
finish() {
  for id in "${simulators[@]}"; do xcrun simctl shutdown "$id" 2>/dev/null || true; done
  rm -rf "$work"
  [ -n "${DERIVED_DATA:-}" ] || rm -rf "$build"
}
trap finish EXIT
run() { xcodebuild -project Bound.xcodeproj -scheme Bound -derivedDataPath "$build" "$@"; }
shown='error:|^Stack dump|^[0-9]+\.\s|Test Case .* (passed|failed)|\*\* TEST'

run -quiet -destination "id=${simulators[0]}" build-for-testing
for id in "${simulators[@]}"; do xcrun simctl bootstatus "$id" >/dev/null; done

only=() others=()
for class in "${first[@]}"; do
  only+=("-only-testing:BoundUITests/$class")
  others+=("-skip-testing:BoundUITests/$class")
done
test_on() { run -destination "id=$1" -resultBundlePath "$work/$2" "${@:3}" test-without-building 2>&1 | grep --line-buffered -E "$shown"; }
status=0
test_on "${simulators[0]}" first "${only[@]}" & one=$!
test_on "${simulators[1]}" second "${others[@]}" || status=1
wait $one || status=1

# A test that never started doesn't fail, so count them.
written=$(cat UITests/*.swift | grep -cE '^ +func test[A-Za-z0-9_]*\(')
ran=0
for part in first second; do
  passed=$(xcrun xcresulttool get test-results summary --path "$work/$part" | jq .passedTests)
  ran=$((ran + passed))
done
echo "$ran of $written tests passed"
[ "$status" = 0 ] && [ "$ran" = "$written" ]
