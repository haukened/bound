#!/bin/bash
# Runs a command while a relay for tests runs on this computer, and tells the tests where it is.
# Usage: ./with-relay.sh xcodebuild ... test
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
relay=$root/target/debug/bound-relay
(cd "$root" && cargo build --locked -q -p bound-relay)
work=$(mktemp -d)
export BOUND_DATA_DIR=$work BOUND_PUBLIC_URL=https://relay.example BOUND_TRUSTED_PROXIES=192.0.2.1 BOUND_MIN_FREE_DISK=1GB
export BOUND_LISTEN=127.0.0.1:18080 BOUND_INTERNAL_LISTEN=127.0.0.1:19090
"$relay" > "$work/log" 2>&1 &
trap 'kill $! 2>/dev/null; wait $! 2>/dev/null || true; [ "${status:-1}" = 0 ] || tail -20 "$work/log"; rm -rf "$work"' EXIT
for _ in $(seq 50); do "$relay" healthcheck 2>/dev/null && break; sleep 0.2; done
"$relay" healthcheck

# Typing two spaces on an iPhone makes a period.
while code=$("$relay" invite | grep '^BOUND1R:') && [[ $code == *'  '* ]]; do :; done
export TEST_RUNNER_BOUND_TEST_RELAY=http://localhost:18080 TEST_RUNNER_RELAY_CODE=$code
status=0
"$@" || status=$?
exit $status
