#!/bin/bash
# Has two copies of Bound on one computer find each other, become one owner's devices, and send a file and a folder.
# The argument is the program.
set -euo pipefail
program=$(realpath "$1"); folder=$(mktemp -d); cd "$folder"
stop() {
  kill $(jobs -p) 2>/dev/null || true
  for log in *.log */log; do if [ -f "$log" ]; then echo "== $log"; cat "$log"; fi; done
}
trap stop EXIT

"$program" one setup "First PC" > one-setup.log
"$program" two join "Second PC" > two-join.log & joining=$!
for _ in {1..50}; do digits=$(sed -n 's/^Digits: \([0-9]*\).*/\1/p' two-join.log); [ -n "$digits" ] && break; sleep 0.2; done
"$program" one add "$digits" > one-add.log
wait $joining

send() { # from to what
  "$program" "$2" receive > "$2-receive.log" & receiving=$!
  "$program" "$1" send "$3" > "$1-send.log"
  wait $receiving
  diff -r "$3" "$2/Received/$3"
}
head -c "${BYTES:-200000000}" /dev/urandom > "Übung 1.bin"
mkdir -p "A folder/Inside"; head -c 1000 /dev/urandom > "A folder/Inside/small.bin"; echo hi > "A folder/hi.txt"
send one two "Übung 1.bin"
send two one "A folder"
# Nothing is left of what was put together on the way.
[ -z "$(find . -name '.bound-folder-*')" ]
echo "Everything arrived as it was."
