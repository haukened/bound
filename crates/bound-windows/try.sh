#!/bin/bash
# Has two copies of Bound on one computer find each other, become one owner's devices, and send a file and a folder.
# A third one is somebody else's. The two add each other, and send files that one takes or declines. In the end, the
# owner's two devices change twice and settle it, and the identity is deleted.
# The argument is the program.
set -euo pipefail
program=$(realpath "$1"); folder=$(mktemp -d); cd "$folder"
# Keeps it apart from any other Bound nearby that adds a device.
export BOUND_MARK="${BOUND_MARK:-try-$$-}"
stop() {
  trap '' INT TERM HUP
  # Also the one that the script waits for, which is no job.
  kill $(jobs -p) $(ps -ef | awk -v script=$$ '$3 == script { print $2 }') 2>/dev/null || true
  wait
  for log in *.log */debug-log/*.txt; do if [ -f "$log" ]; then echo "== $log"; cat "$log"; fi; done
  # Windows deletes nothing that a program still has open, or that is somebody's current folder.
  cd /; for _ in {1..50}; do rm -rf "$folder" 2>/dev/null && break; sleep 0.2; done
}
trap stop EXIT

"$program" one setup "First PC" words > one-setup.log
"$program" two join "Second PC" > two-join.log & joining=$!
digits_in() {
  for _ in {1..50}; do digits=$(sed -n 's/^Digits: \([0-9]*\).*/\1/p' "$1"); [ -n "$digits" ] && break; sleep 0.2; done
}
digits_in two-join.log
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

# Both people add each other.
"$program" three setup "Third PC" > three-setup.log
"$program" one meet Kim > one-meet.log & meeting=$!
digits_in one-meet.log
"$program" three meet Sam "$digits" > three-meet.log
wait $meeting
grep -q "^Added Sam" one-meet.log; grep -q "^Added Kim" three-meet.log

give() { # from to whom what answer status
  "$program" "$2" "$5" > "$2-$5-$4.log" & answering=$!
  "$program" "$1" give "$3" "$4" > "$1-give-$4.log"
  wait $answering
  grep -q ": $6$" "$1-give-$4.log"
}
for name in "to Sam" "to Kim" "unwanted" "for any"; do head -c 3000000 /dev/urandom > "$name.bin"; done
give one three person "to Sam.bin" take "Delivered"
diff "to Sam.bin" "three/Received/to Sam.bin"
give three one person "to Kim.bin" take "Delivered"
diff "to Kim.bin" "one/Received/to Kim.bin"
give three one person "unwanted.bin" refuse "Not delivered, declined"
[ ! -e "one/Received/unwanted.bin" ]
"$program" one part > one-part.log
echo "People can send each other files."

# With three devices, a file can go to whichever takes it.
"$program" four join "Fourth PC" > four-join.log & joining=$!
digits_in four-join.log
"$program" one add "$digits" > one-add-four.log
wait $joining
# A file for any device only goes to those whose keys are here. After this one, they are.
send one four "to Sam.bin"
give one four any "for any.bin" take "Delivered"
diff "for any.bin" "four/Received/for any.bin"
echo "Any device can take a file."

# Each of the owner's devices changes the other while they're apart.
"$program" one limit > one-limit.log
"$program" two limit > two-limit.log
"$program" two settled > two-settled.log & settling=$!
"$program" one settle words > one-settle.log
wait $settling
"$program" one delete > one-delete.log
# Only what was saved is left.
[ -z "$(find one -type f -not -path "one/Received/*")" ]
echo "The conflict was settled, and the identity is deleted."
