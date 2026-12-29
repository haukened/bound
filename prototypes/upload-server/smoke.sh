#!/bin/bash
# End-to-end check of the real binary over TCP. Usage: smoke.sh <binary>
set -u
BIN=$1; W=$(mktemp -d "${TMPDIR:-/tmp}/bound-smoke.XXXXXX") || exit 1; PORT=18080; INT=19090; FAIL=0
export BOUND_UPLOAD_TOKEN=$(openssl rand -hex 32) BOUND_TRUSTED_PROXIES=127.0.0.1 BOUND_DATA_DIR=$W/data \
  BOUND_LISTEN=127.0.0.1:$PORT BOUND_INTERNAL_LISTEN=127.0.0.1:$INT BOUND_MIN_FREE_DISK=1000000
ok() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; FAIL=1; fi; }
trap 'kill $PID 2>/dev/null; rm -rf "$W"' EXIT
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
put() { # id part parts size file [curl args]
  local f=$5 id=$1 n=$2 parts=$3 size=$4; shift 5
  curl -s -o /dev/null -w '%{http_code}' -T "$f" -H "Authorization: Bearer $BOUND_UPLOAD_TOKEN" -H "Bound-Parts: $parts" \
    -H "Bound-Size: $size" -H "Bound-Part-SHA256: $(sha "$f")" "$@" "http://127.0.0.1:$PORT/v1/transfers/$id/parts/$n"
}
(unset BOUND_TRUSTED_PROXIES; "$BIN" >"$W/bad.out" 2>"$W/bad.err"); ok "refuses to start without trusted proxies" $? 1
ok "start failure goes to stderr only" "$(wc -c <"$W/bad.out" | tr -d ' ')/$(grep -c start_failed "$W/bad.err")" 0/1

"$BIN" >"$W/out" 2>"$W/err" & PID=$!
for _ in $(seq 50); do curl -sf 127.0.0.1:$INT/readyz >/dev/null && break; sleep 0.1; done
"$BIN" healthcheck; ok "container health check" $? 0

MB=1048576; A=$(openssl rand -hex 16)
for i in 1 2 3; do head -c $((64*MB)) /dev/urandom >"$W/p$i"; done; head -c 12345 /dev/urandom >"$W/p4"
SIZE=$((3*64*MB+12345))
for i in 4 2 1; do put $A $i 4 $SIZE "$W/p$i" >"$W/c$i" & J="${J:-} $!"; done; wait $J
ok "parallel parts accepted" "$(cat "$W"/c{1,2,4} | tr '\n' ' ')" "202202202"
ok "last part completes it" "$(put $A 3 4 $SIZE "$W/p3")" 201
ok "stored bytes match" "$(cat "$W"/data/transfers/$A/{1,2,3,4}-*.part | shasum -a 256)" "$(cat "$W"/p{1,2,3,4} | shasum -a 256)"

B=$(openssl rand -hex 16)
put $B 1 1 $((64*MB)) "$W/p1" --limit-rate 20M --max-time 1 >/dev/null; sleep 0.5
ok "interrupted part leaves no partial file" "$(ls "$W/data/transfers/$B")" meta.json
ok "retry after interruption" "$(put $B 1 1 $((64*MB)) "$W/p1")" 201
ok "wrong token" "$(curl -s -o /dev/null -w '%{http_code}' -H 'X-Forwarded-For: 203.0.113.7' -T "$W/p1" -H 'Authorization: Bearer no' 127.0.0.1:$PORT/v1/transfers/$B/parts/1)" 401
ok "ban event names the client" "$(grep auth_failed "$W/out" | grep -c '"client_ip":"203.0.113.7"')" 1
ok "every log line is JSON" "$(python3 -I -c "import json,sys
for l in open(sys.argv[1]): json.loads(l)
print('yes')" "$W/out" 2>&1 | tail -1)" yes
ok "token never logged" "$(cat "$W/out" "$W/err" | grep -c "$BOUND_UPLOAD_TOKEN")" 0

C=$(openssl rand -hex 16)
put $C 1 1 $((64*MB)) "$W/p2" --limit-rate 32M >"$W/slow" & J=$!; sleep 0.7
kill -TERM $PID; sleep 0.3
ok "readyz while draining" "$(curl -s -w '%{http_code}' 127.0.0.1:$INT/readyz | tr '\n' ' ')" "draining 503"
wait $J; wait $PID; ok "clean exit on SIGTERM" $? 0
ok "upload in progress finished" "$(cat "$W/slow")" 201
echo "server memory and stderr: $(wc -c <"$W/err" | tr -d ' ') bytes on stderr"
exit $FAIL
