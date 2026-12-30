#!/bin/bash
# Checks this setup on a computer with Docker, with a certificate that only Caddy trusts. Expects the
# image bound-relay, or builds it.
set -u
cd "$(dirname "$0")"
export BOUND_HOST=localhost BOUND_MIN_FREE_DISK=100MB
fail=0
# Only this computer needs to reach it. GitHub's runners use port 443 of another local address.
own=$(mktemp) || exit 1
cat > "$own" <<'END'
services:
  caddy:
    ports: !override ["127.0.0.1:80:80", "[::1]:80:80", "127.0.0.1:443:443", "[::1]:443:443"]
END
compose() { docker compose -p bound-check -f compose.yaml -f "$own" "$@"; }
ok() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; fail=1; fi; }
get() { curl -sk --max-time 20 -o /dev/null -w '%{http_code}' "$@"; }
trap 'compose down -v >/dev/null 2>&1; rm -f "$own"' EXIT

# Something else on a build server can hold a port for a moment. Say what, and wait a little for it.
for try in 1 2 3 4 5 6; do
  compose up -d --quiet-pull && break
  [ $try != 6 ] || { echo "FAIL  starts"; exit 1; }
  command -v ss >/dev/null && sudo -n ss -tunap '( sport = :80 or sport = :443 )'
  compose down >/dev/null 2>&1
  sleep 5
done
for _ in $(seq 60); do [ "$(get https://localhost/healthz)" = 200 ] && break; sleep 1; done
ok "answers over HTTPS" "$(get https://localhost/healthz)" 200
ok "HTTP leads to HTTPS" "$(get http://localhost/healthz)" 308
ok "metrics stay private" "$(get https://localhost/metrics)" 404
ok "strangers get nothing" "$(get -H 'X-Forwarded-For: 203.0.113.7' https://localhost/v1/inbox)" 401
log=$(compose logs --no-log-prefix relay 2>/dev/null | grep '"category":"security"')
ok "sees who asks" "$(grep -c '"client_ip"' <<< "$log")" 1
ok "doesn't believe what clients say" "$(grep -c 203.0.113.7 <<< "$log")" 0
ok "doesn't take Caddy for the client" "$(grep -c '"172.30.30.2"' <<< "$log")" 0
head -c 80000000 /dev/zero > "${TMPDIR:-/tmp}/large.$$"
code=$(get -T "${TMPDIR:-/tmp}/large.$$" "https://localhost/v1/transfers/00000000000000000000000000000000/parts/1")
rm -f "${TMPDIR:-/tmp}/large.$$"
ok "refuses large uploads from strangers" "$([[ $code =~ ^4 ]] && echo yes || echo "$code")" yes
ok "makes invites" "$(compose exec -T relay /bound-relay invite | grep -c '^BOUND1R:')" 1
[ $fail = 0 ] || compose logs --tail 30
exit $fail
