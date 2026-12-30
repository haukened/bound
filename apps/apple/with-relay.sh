#!/bin/bash
# Runs a command while a relay for tests runs on this computer, and tells the tests where it is.
# Usage: ./with-relay.sh xcodebuild ... test
# RELAY_PORT sets the port, so that two can run at once. The next one is used too.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
relay=$root/target/debug/bound-relay
(cd "$root" && cargo build --locked -q -p bound-relay)
work=$(mktemp -d)
export BOUND_DATA_DIR=$work BOUND_PUBLIC_URL=https://relay.example BOUND_TRUSTED_PROXIES=192.0.2.1 BOUND_MIN_FREE_DISK=1GB
port=${RELAY_PORT:-18080}
export BOUND_LISTEN=127.0.0.1:$port BOUND_INTERNAL_LISTEN=127.0.0.1:$((port + 1))
"$relay" > "$work/log" 2>&1 &
trap 'kill $! 2>/dev/null; wait $! 2>/dev/null || true; [ "${status:-1}" = 0 ] || tail -20 "$work/log"; rm -rf "$work"' EXIT
for _ in $(seq 50); do "$relay" healthcheck 2>/dev/null && break; sleep 0.2; done
"$relay" healthcheck

# Typing two spaces on an iPhone makes a period.
invite() {
  local code
  while code=$("$relay" invite | grep '^BOUND1R:') && [[ $code == *'  '* ]]; do :; done
  echo "$code"
}
# Each lets one owner in, so every test that needs a relay has its own.
TEST_RUNNER_RELAY_CODE=$(invite)
TEST_RUNNER_RECOVERY_RELAY_CODE=$(invite)
TEST_RUNNER_SENDING_RELAY_CODE=$(invite)
TEST_RUNNER_RECEIVING_RELAY_CODE=$(invite)
TEST_RUNNER_CLOSED_RELAY_CODE=$(invite)
TEST_RUNNER_TROUBLE_RELAY_CODE=$(invite)
# The Mac app's tests run inside its sandbox, which can't read this folder.
TEST_RUNNER_TRANSFER_VECTORS=$(cat "$root/test-vectors/transfer.json")
TEST_RUNNER_SECRET_VECTORS=$(cat "$root/test-vectors/identity-secrets.json")
export TEST_RUNNER_TRANSFER_VECTORS TEST_RUNNER_SECRET_VECTORS
export TEST_RUNNER_BOUND_TEST_RELAY=http://localhost:$port TEST_RUNNER_RELAY_CODE TEST_RUNNER_RECOVERY_RELAY_CODE
export TEST_RUNNER_SENDING_RELAY_CODE TEST_RUNNER_RECEIVING_RELAY_CODE
export TEST_RUNNER_CLOSED_RELAY_CODE TEST_RUNNER_TROUBLE_RELAY_CODE
status=0
"$@" || status=$?
exit $status
