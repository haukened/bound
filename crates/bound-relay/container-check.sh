#!/bin/bash
# Checks the image as it will be hosted: read-only, no capabilities, limited memory.
# Usage: container-check.sh <image>
set -u
image=$1 name=bound-relay-check port=18083 fail=0
ok() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; fail=1; fi; }
status() { curl -s -o /dev/null -w '%{http_code}' "127.0.0.1:$port$1"; }
healthy() { for _ in $(seq 45); do health=$(docker inspect --format '{{.State.Health.Status}}' $name); [ "$health" = healthy ] && return; sleep 1; done; }
trap 'docker rm -f $name >/dev/null 2>&1; docker volume rm $name $name-large >/dev/null 2>&1; rm -rf "${key:-}"' EXIT

ok "runs as" "$(docker inspect --format '{{.Config.User}}' "$image")" 10001:10001
docker run --rm "$image" >/dev/null 2>&1
ok "doesn't start without settings" $? 1
only_some=$(docker run --rm -e BOUND_PUBLIC_URL=https://relay.example -e BOUND_TRUSTED_PROXIES=192.0.2.1 -e BOUND_APNS_KEY_ID=ABC123DEFG "$image" 2>&1)
ok "doesn't start with only some of the push settings" "$(grep -c 'BOUND_APNS_KEY_FILE' <<< "$only_some")" 1
# Any key of the right kind will do, as nothing is sent.
key=$(mktemp -d)
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$key/key.p8" 2>/dev/null && chmod -R a+rX "$key"
docker run -d --name $name --read-only --cap-drop ALL --security-opt no-new-privileges --memory 256m \
  -v $name:/data -p 127.0.0.1:$port:8080 \
  -e BOUND_PUBLIC_URL=https://relay.example -e BOUND_TRUSTED_PROXIES=192.0.2.1 -e BOUND_MIN_FREE_DISK=100MB \
  -v "$key:/key:ro" -e BOUND_APNS_KEY_FILE=/key/key.p8 -e BOUND_APNS_KEY_ID=ABC123DEFG -e BOUND_APNS_TEAM_ID=DEF123GHIJ \
  -e BOUND_APNS_TOPIC=com.example.app "$image" >/dev/null || exit 1
healthy
ok "health" "$health" healthy
ok "healthz" "$(status /healthz)" 200
ok "takes a push key" "$(docker logs $name 2>&1 | grep -c '"push":{"apple":true,"google":false}')" 1
ok "strangers get nothing" "$(status /v2/inbox)" 401
ok "metrics aren't on the public port" "$(status /metrics)" 404
ok "makes an invite while running" "$(docker exec $name /bound-relay invite | grep -c '^BOUND2R:')" 1
backup=$(mktemp)
docker exec $name /bound-relay backup > "$backup" 2>/dev/null
ok "backs up while running" "$? $(head -c 13 "$backup")" "0 SQLite format"
docker run --rm -i --read-only --tmpfs /data:uid=10001 "$image" restore < "$backup" >/dev/null 2>&1
ok "restores that elsewhere" $? 0
docker run --rm -i --read-only -v $name:/data "$image" restore < "$backup" >/dev/null 2>&1
ok "doesn't restore over a relay" $? 1
# Too large for SQLite to clean up in memory.
python3 - "$backup" <<'END'
import sqlite3, sys
records = sqlite3.connect(sys.argv[1])
for _ in range(4):
    records.execute("INSERT INTO people (identity, hash, list) VALUES (randomblob(32), randomblob(32), randomblob(7000000))")
records.commit()
END
docker run --rm -i --read-only -v $name-large:/data "$image" restore < "$backup" >/dev/null 2>&1
ok "restores a large database" $? 0
docker run --rm --read-only -v $name-large:/data "$image" backup 2>/dev/null | head -c 20000001 | wc -c | tr -d ' ' > "$backup"
ok "backs up a large database" "$(cat "$backup")" 20000001
rm -f "$backup"
docker restart $name >/dev/null
healthy
ok "opens its data again" "$(status /healthz) $health" "200 healthy"
docker stop $name >/dev/null
ok "clean stop" "$(docker inspect --format '{{.State.ExitCode}} {{.State.OOMKilled}}' $name)" "0 false"
[ $fail = 0 ] || docker logs --tail 20 $name
exit $fail
