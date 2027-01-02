#!/bin/bash
# Checks on a computer with Docker and jq that CrowdSec bans the right addresses, with a real relay.
# Usage: crowdsec/check.sh <relay image>
set -u
cd "$(dirname "$0")"
image=$1 relay=deploy-relay-1 crowdsec=bound-crowdsec-check port=18084 fail=0 lines=$(mktemp)
ok() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; fail=1; fi; }
# ask <address> <times> <path>: requests as they'd come through a trusted proxy
ask() { for _ in $(seq "$2"); do curl -s -o /dev/null -H "X-Forwarded-For: $1" "127.0.0.1:$port$3"; done; }
banned() { docker exec $crowdsec cscli decisions list -o json 2>/dev/null | jq -r '.[]?.decisions[].value' | sort -u | tr '\n' ' '; }
if docker inspect $relay >/dev/null 2>&1; then echo "$relay already exists here"; exit 1; fi
trap 'docker rm -f $relay $crowdsec >/dev/null 2>&1; rm -f "$lines"' EXIT
chmod 644 "$lines"

proxy=$(docker network inspect bridge --format '{{(index .IPAM.Config 0).Gateway}}')
docker run -d --name $relay --tmpfs /data:uid=10001 -p 127.0.0.1:$port:8080 -e BOUND_PUBLIC_URL=https://relay.example \
  -e BOUND_TRUSTED_PROXIES="$proxy" -e BOUND_MIN_FREE_DISK=100MB "$image" >/dev/null || exit 1
docker run -d --name $crowdsec -e DISABLE_ONLINE_API=true -e CROWDSEC_BYPASS_DB_VOLUME_CHECK=true -v /var/run/docker.sock:/var/run/docker.sock:ro \
  -v "$PWD/acquis.yaml:/etc/crowdsec/acquis.d/bound-relay.yaml:ro" \
  -v "$PWD/parser.yaml:/etc/crowdsec/parsers/s01-parse/bound-relay.yaml:ro" \
  -v "$PWD/scenarios.yaml:/etc/crowdsec/scenarios/bound-relay.yaml:ro" \
  -v "$lines:/lines.log:ro" crowdsecurity/crowdsec:latest >/dev/null || exit 1
for _ in $(seq 60); do docker exec $crowdsec cscli lapi status >/dev/null 2>&1 && break; sleep 1; done
docker exec $crowdsec cscli lapi status >/dev/null 2>&1 || { echo "FAIL  CrowdSec started"; docker logs --tail 40 $crowdsec; exit 1; }
sleep 8

ask 203.0.113.7 15 /v2/inbox
ask 203.0.113.8 3 /v2/inbox
ask 203.0.113.10 15 /healthz
for _ in $(seq 30); do case "$(banned)" in *.7*) break;; esac; sleep 1; done
sleep 3
ok "bans the clients who keep failing, and not the proxy" "$(banned)" "203.0.113.7 "

# What strangers can't cause, from a real line: a removed device or person, a wrong clock, repeated requests and ordinary refusals.
line=$(docker logs $relay 2>/dev/null | grep '"client_ip":"203.0.113.8"' | tail -1)
ok "logs the client's address" "$([ -n "$line" ] && echo yes)" yes
for _ in $(seq 60); do
  jq -c '.client_ip="203.0.113.20" | .event="device_removed" | .reason="removed" | .status=403' <<< "$line"
  jq -c '.client_ip="203.0.113.24" | .event="device_removed" | .reason="removed" | .route="/v2/drops/{id}"' <<< "$line"
  jq -c '.client_ip="203.0.113.21" | .reason="wrong_time"' <<< "$line"
  jq -c '.client_ip="203.0.113.25" | .reason="replayed"' <<< "$line"
  jq -c 'del(.category) | .client_ip="203.0.113.22" | .event="request" | .level="info" | .status=409' <<< "$line"
done > "$lines"
# Proves that these lines were read at all.
for _ in $(seq 60); do jq -c '.client_ip="203.0.113.23"' <<< "$line"; done >> "$lines"
# Someone who guesses needs fewer tries. A real guess has to be signed, which curl can't do.
for _ in $(seq 6); do jq -c '.client_ip="203.0.113.9" | .event="recovery_lookup_failed" | .reason="unknown" | .status=404' <<< "$line"; done >> "$lines"
docker exec $crowdsec crowdsec -dsn file:///lines.log -type bound-relay -no-api > /dev/null 2>&1
sleep 3
ok "bans who guesses, and never the owner's own devices" "$(banned)" "203.0.113.23 203.0.113.7 203.0.113.9 "
[ $fail = 0 ] || { docker logs --tail 40 $crowdsec; docker exec $crowdsec cscli metrics; docker logs --tail 5 $relay; }
exit $fail
