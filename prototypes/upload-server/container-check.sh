#!/bin/bash
# Checks the image as it will be hosted: read-only, no capabilities, limited memory.
# Usage: container-check.sh <image>
set -u
image=$1 name=bound-upload-check port=18082 fail=0
ok() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; fail=1; fi; }
work=$(mktemp -d "${TMPDIR:-/tmp}/bound-container.XXXXXX") || exit 1
trap 'docker rm -f $name >/dev/null 2>&1; docker volume rm $name >/dev/null 2>&1; rm -rf "$work"' EXIT
token=$(openssl rand -hex 32)

ok "platform" "$(docker inspect --format '{{.Os}}/{{.Architecture}}' "$image")" linux/amd64
ok "runs as" "$(docker inspect --format '{{.Config.User}}' "$image")" 10001:10001
docker run -d --name $name --read-only --cap-drop ALL --security-opt no-new-privileges --memory 256m \
  -v $name:/data -p 127.0.0.1:$port:8080 -e BOUND_UPLOAD_TOKEN="$token" -e BOUND_TRUSTED_PROXIES=192.0.2.1/32 "$image" >/dev/null || exit 1
for _ in $(seq 45); do
  health=$(docker inspect --format '{{.State.Health.Status}}' $name)
  [ "$health" = healthy ] && break
  sleep 1
done
ok "health" "$health" healthy
ok "healthz" "$(curl -s -o /dev/null -w '%{http_code}' 127.0.0.1:$port/healthz)" 200
ok "metrics aren't on the public port" "$(curl -s -o /dev/null -w '%{http_code}' 127.0.0.1:$port/metrics)" 404

id=$(openssl rand -hex 16)
head -c 67108864 /dev/urandom >"$work/part"
hash=$(sha256sum "$work/part" | cut -d' ' -f1)
ok "stores a 64 MiB part" "$(curl -s -o /dev/null -w '%{http_code}' -T "$work/part" -H "Authorization: Bearer $token" \
  -H 'Bound-Parts: 1' -H 'Bound-Size: 67108864' -H "Bound-Part-SHA256: $hash" 127.0.0.1:$port/v1/transfers/$id/parts/1)" 201
docker cp -q "$name:/data/transfers/$id/1-$hash.part" "$work/stored"
ok "stored bytes match" "$(sha256sum "$work/stored" | cut -d' ' -f1)" "$hash"
docker restart $name >/dev/null
for _ in $(seq 20); do curl -sf 127.0.0.1:$port/healthz >/dev/null && break; sleep 0.5; done
ok "survives a restart" "$(curl -s -H "Authorization: Bearer $token" 127.0.0.1:$port/v1/transfers/$id | grep -c '"stored"')" 1
docker stop $name >/dev/null
ok "clean stop" "$(docker inspect --format '{{.State.ExitCode}} {{.State.OOMKilled}}' $name)" "0 false"
[ $fail = 0 ] || docker logs --tail 20 $name
exit $fail
