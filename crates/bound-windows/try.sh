#!/bin/bash
# Has two copies of the prototype on one computer find each other, become one owner's devices, and send a file
# each way. The argument is the program.
set -euo pipefail
program=$(realpath "$1"); folder=$(mktemp -d); cd "$folder"
stop() { kill $(jobs -p) 2>/dev/null || true; for log in *.log; do echo "== $log"; cat "$log"; done; }
trap stop EXIT

"$program" one setup "First PC" > one-setup.log
"$program" two join "Second PC" > two-join.log & joining=$!
for _ in {1..50}; do digits=$(sed -n 's/^Digits: \([0-9]*\).*/\1/p' two-join.log); [ -n "$digits" ] && break; sleep 0.2; done
"$program" one add "$digits" > one-add.log
wait $joining

send() { # from to file
  "$program" "$2" receive > "$2-receive.log" & receiving=$!
  "$program" "$1" send "$3" > "$1-send.log"
  wait $receiving
  cmp "$3" "$2/Received/$3"
}
head -c "${BYTES:-200000000}" /dev/urandom > "Übung 1.bin"
head -c 1000 /dev/urandom > "small.bin"
send one two "Übung 1.bin"
send two one "small.bin"
echo "Both files arrived as they were."
# The logs are still shown at the end.
rm -f "Übung 1.bin" "one/Received/Übung 1.bin" "two/Received/Übung 1.bin"
