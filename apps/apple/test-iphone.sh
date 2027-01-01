#!/bin/bash
# Runs the iPhone app's tests, split between four simulators. Without arguments it does everything.
# Usage: ./with-relay.sh ./test-iphone.sh [boot]
# "boot" only starts the simulators afresh, so that something else can go on while they do.
# DERIVED_DATA sets where Xcode builds. If a test fails, its recordings stay in ~/Library/Caches/bound-failed-tests.
set -euo pipefail
cd "$(dirname "$0")"
runtime=com.apple.CoreSimulator.SimRuntime.iOS-27-2
type=com.apple.CoreSimulator.SimDeviceType.iPhone-17
# What each simulator takes, but the last, which takes whatever is left, so no test can be forgotten.
# Keep them about equally long. What comes after a semicolon waits for what's before it: in NoticeTests, iOS
# starts Bound in the background. Such a process gets next to no time while the simulators are still
# settling in and the Mac's tests run, and iOS stops it after a minute.
groups=(
  "ReceivingTests; NoticeTests"
  "AccessibilityTests SendingTests/testSendAPhoto"
  "PeopleTests PairingTests RelayTests"
)

simulators=()
for number in $(seq $((${#groups[@]} + 1))); do
  name="Bound Tests $number"
  id=$(xcrun simctl list devices available -j | jq -r --arg runtime "$runtime" --arg name "$name" '.devices[$runtime][]? | select(.name == $name) | .udid' | head -1)
  simulators+=("${id:-$(xcrun simctl create "$name" "$type" "$runtime")}")
done
# A cancelled run can go on by itself with its next tests, and would take a simulator away from this one.
if [ "${1:-}" = boot ]; then
  left='test-iphone\.sh$|xcodebuild .*test-without-building'
  pkill -f "$left" || true
  for _ in {1..30}; do pgrep -f "$left" >/dev/null || break; sleep 1; done
  pkill -KILL -f "$left" || true
fi
# A cancelled run leaves its simulators on, with the test it was in the middle of.
for id in "${simulators[@]}"; do
  [ "${1:-}" != boot ] || xcrun simctl shutdown "$id" 2>/dev/null || true
  xcrun simctl boot "$id" 2>/dev/null || xcrun simctl list devices booted | grep -q "$id"
done
[ "${1:-}" != boot ] || exit 0

build=${DERIVED_DATA:-$(mktemp -d)}
work=$(mktemp -d)
# They take memory while they run.
finish() {
  for id in "${simulators[@]}"; do xcrun simctl shutdown "$id" 2>/dev/null || true; done
  rm -rf "$work"
  [ -n "${DERIVED_DATA:-}" ] || rm -rf "$build"
}
trap finish EXIT
run() { xcodebuild -project Bound.xcodeproj -scheme Bound -derivedDataPath "$build" "$@"; }
shown='error:|^Stack dump|^[0-9]+\.\s|Test Case .* (passed|failed)|\*\* TEST'

run -quiet -destination "id=${simulators[0]}" build-for-testing
for id in "${simulators[@]}"; do
  xcrun simctl bootstatus "$id" >/dev/null
  # Apple's push service can't connect from here. It tries many times a second, which keeps a core busy.
  # A simulator remembers that it's off. Remove this if a test ever needs push.
  for action in disable bootout; do xcrun simctl spawn "$id" launchctl $action user/foreground/com.apple.apsd 2>/dev/null || true; done
done

test_on() { run -destination "id=${simulators[$1]}" -resultBundlePath "$work/$1${2:+-$2}" "${@:3}" test-without-building 2>&1 | grep --line-buffered -E "$shown"; }
test_group() {
  local steps step class only failed=0
  IFS=';' read -ra steps <<< "${groups[$1]}"
  for step in "${!steps[@]}"; do
    only=()
    for class in ${steps[$step]}; do only+=("-only-testing:BoundUITests/$class"); done
    test_on "$1" "${step#0}" "${only[@]}" || failed=1
  done
  return $failed
}
status=0 others=() running=()
for part in "${!groups[@]}"; do
  for class in ${groups[$part]//;/}; do others+=("-skip-testing:BoundUITests/$class"); done
  test_group "$part" & running+=($!)
done
test_on "${#groups[@]}" "" "${others[@]}" || status=1
for one in "${running[@]}"; do wait "$one" || status=1; done

# A test that never started doesn't fail, so count them.
written=$(cat UITests/*.swift | grep -cE '^ +func test[A-Za-z0-9_]*\(')
ran=0
# Xcode adds a link without the ending.
for result in "$work"/*.xcresult; do
  passed=$(xcrun xcresulttool get test-results summary --path "$result" | jq .passedTests)
  ran=$((ran + passed))
done
echo "$ran of $written tests passed"
[ "$status" = 0 ] && [ "$ran" = "$written" ] && exit
kept=$HOME/Library/Caches/bound-failed-tests
rm -rf "$kept" && mkdir -p "$kept" && cp -R "$work"/*.xcresult "$kept" && echo "The recordings are in $kept."
exit 1
