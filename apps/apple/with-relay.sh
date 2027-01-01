#!/bin/bash
# Runs a command while two relays for tests run on this computer, and tells the tests where they are.
# Usage: ./with-relay.sh xcodebuild ... test
# RELAY_PORT sets the port, so that this can run twice at once. The next three are used too.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
relay=$root/target/debug/bound-relay
(cd "$root" && cargo build --locked -q -p bound-relay)
work=$(mktemp -d)
export BOUND_TRUSTED_PROXIES=192.0.2.1 BOUND_MIN_FREE_DISK=1GB
port=${RELAY_PORT:-18080}
# The owner's, and one of another person, where little fits.
ours=(env BOUND_DATA_DIR="$work/ours" BOUND_PUBLIC_URL=https://relay.example
  BOUND_LISTEN=127.0.0.1:$port BOUND_INTERNAL_LISTEN=127.0.0.1:$((port + 1)) "$relay")
theirs=(env BOUND_DATA_DIR="$work/theirs" BOUND_PUBLIC_URL=https://theirs.example BOUND_MAX_FILE_SIZE=60MB BOUND_PERSON_QUOTA=60MB
  BOUND_LISTEN=127.0.0.1:$((port + 2)) BOUND_INTERNAL_LISTEN=127.0.0.1:$((port + 3)) "$relay")
mkdir "$work/ours" "$work/theirs"
running=()
finish() {
  kill "${running[@]}" 2>/dev/null || true
  wait "${running[@]}" 2>/dev/null || true
  [ "${status:-1}" = 0 ] || tail -20 "$work"/*.log
  rm -rf "$work"
}
trap finish EXIT
"${ours[@]}" > "$work/ours.log" 2>&1 & running+=($!)
"${theirs[@]}" > "$work/theirs.log" 2>&1 & running+=($!)
for _ in $(seq 50); do "${ours[@]}" healthcheck 2>/dev/null && "${theirs[@]}" healthcheck 2>/dev/null && break; sleep 0.2; done
"${ours[@]}" healthcheck
"${theirs[@]}" healthcheck

# Typing two spaces on an iPhone makes a period.
invite() {
  local code
  while code=$("$@" invite | grep '^BOUND2R:') && [[ $code == *'  '* ]]; do :; done
  echo "$code"
}
# Several, with a character between them that no code has.
invites() {
  local codes=
  for _ in $(seq "$1"); do codes+="$(invite "${@:2}")|"; done
  echo "$codes"
}
# Each lets one owner in, so every test that needs a relay has its own.
TEST_RUNNER_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_RECOVERY_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_SENDING_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_RECEIVING_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_CLOSED_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_TROUBLE_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_NOTICE_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_ANY_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_OLDER_RELAY_CODE=$(invite "${ours[@]}")
TEST_RUNNER_PEOPLE_RELAY_CODES=$(invites 12 "${ours[@]}")
TEST_RUNNER_THEIR_RELAY_CODES=$(invites 16 "${theirs[@]}")
export TEST_RUNNER_ANY_RELAY_CODE TEST_RUNNER_OLDER_RELAY_CODE TEST_RUNNER_PEOPLE_RELAY_CODES TEST_RUNNER_THEIR_RELAY_CODES TEST_RUNNER_BOUND_TEST_THEIR_RELAY=http://localhost:$((port + 2))
# Real pushes come from Apple. For a simulator, a test leaves one here in a file that starts with the
# simulator's ID, and this passes it on.
export TEST_RUNNER_PUSHES=$work/pushes
mkdir "$TEST_RUNNER_PUSHES"
while sleep 0.5; do
  for push in "$TEST_RUNNER_PUSHES"/*.apns; do
    [ -f "$push" ] || continue
    name=$(basename "$push")
    xcrun simctl push "${name%%_*}" us.hauken.bound "$push" >&2 || true
    rm -f "$push"
  done
done & running+=($!)
# The Mac app's tests run inside its sandbox, which can't read this folder.
# macOS takes at most 1 MB of variables, so they only get what VectorTests reads.
vectors() {
  jq -c '{cases: [.cases[] | select(.valid != false)
    | {valid, agreement_ml_kem_seed, agreement_p256_private_key, preamble, wrapped_key, inner, sealed, secret}] | unique}' "$root/test-vectors/$1"
}
TEST_RUNNER_TRANSFER_VECTORS=$(vectors transfer.json)
TEST_RUNNER_SECRET_VECTORS=$(vectors identity-secrets.json)
TEST_RUNNER_PIECE_VECTORS=$(jq -c . "$root/test-vectors/bluetooth-pieces.json")
export TEST_RUNNER_TRANSFER_VECTORS TEST_RUNNER_SECRET_VECTORS TEST_RUNNER_PIECE_VECTORS
export TEST_RUNNER_BOUND_TEST_RELAY=http://localhost:$port TEST_RUNNER_RELAY_CODE TEST_RUNNER_RECOVERY_RELAY_CODE
export TEST_RUNNER_SENDING_RELAY_CODE TEST_RUNNER_RECEIVING_RELAY_CODE
export TEST_RUNNER_CLOSED_RELAY_CODE TEST_RUNNER_TROUBLE_RELAY_CODE TEST_RUNNER_NOTICE_RELAY_CODE
status=0
"$@" || status=$?
exit $status
