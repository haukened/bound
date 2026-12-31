# E7: Relay operation

## E7-01 Deploy the relay
**As a** self-hoster **I want** one container and short instructions **so that** I can run it without being an expert.

M3 · Size M · Depends on: E9-04 · Spec: [deployment](../relay.md#deployment)

- Given a server with a domain, when I follow the guide, then a phone on cellular can reach the relay over HTTPS.
- Given the trusted-proxies setting is missing, invalid or covers every address, then the relay won't start and says why.
- Given a request from an untrusted address with forwarding headers, then the headers are ignored.
- Given a read-only filesystem and a non-root user, then the relay runs normally and exits cleanly on SIGTERM.
- Given a missing or non-HTTPS public URL, then the relay won't start and says why.
- Given the container is replaced, then all data in the volume remains.

## E7-02 Connect my identity
**As an** owner **I want** to connect by scanning an invite **so that** setup is quick and strangers can't use my relay.

M3 · Size M · Depends on: E1-02, E7-01 · Spec: [first-time setup](../relay.md#first-time-setup)

- Given a valid invite, when I scan it, then the identity is registered, my other devices learn about the relay, and I'm offered a printout of its address.
- Given a used or expired invite, then registration is refused.
- Given no invite, then a stranger can't register or upload.
- Given a removed device, then every request it makes is refused.

## E7-03 Stay within storage limits
**As an** operator **I want** quotas **so that** the relay can't fill my disk.

M3 · Size M · Depends on: E4-01 · Spec: [storage rules](../relay.md#storage-rules)

- Given I change the file, storage, expiry or free-disk limit and restart, then the new limits apply and apps show them.
- Given an upload that would exceed the quota or free-disk floor, then it's refused at the start and the sender sees why.
- Given a client sends more than it declared, then the upload is stopped and deleted.
- Given an unauthenticated upload, then it's refused before its body is read.
- Given several uploads at once, then their combined size can't exceed the limit.
- Given an upload is abandoned, then its space is released at expiry at the latest.

## E7-04 Log safely and usefully
**As an** operator **I want** structured logs without private content **so that** tools can ban attackers and I can diagnose problems.

M3 · Size M · Depends on: E7-01 · Spec: [logging](../relay.md#logging)

- Given any event, then it's one valid JSON line, on stdout or, for faults, on stderr.
- Given normal, failed and debug-level requests, then logs contain only the listed fields.
- Given repeated failed authentication through a trusted proxy, then the supplied CrowdSec scenario raises a ban decision for the client's address, not the proxy's.
- Given a full inbox, a conflict or a removed device, then the supplied scenario doesn't ban.
- Given line breaks or JSON in client input, then no extra log line can be forged.
- Given a malformed request, then its body isn't logged.
- Given any request, then its URL contains no secret, invite code or name.

## E7-05 Back up and restore
**As an** operator **I want** a simple backup **so that** a failed disk doesn't end recovery options.

M4 · Size M · Depends on: E7-02 · Spec: [maintenance](../relay.md#maintenance)

- Given a backup restored to a new server at the same address, then devices reconnect without setup.
- Given an older backup, then devices supply missing log entries.
- Given the default backup, then waiting transfers aren't included and I'm told so.
- Given transfers were lost, then senders see them as failed, not delivered.

## E7-06 Upgrade safely
**As an** operator **I want** upgrades that don't lose data **so that** I keep the relay current.

M4 · Size S · Depends on: E7-05 · Spec: [maintenance](../relay.md#maintenance)

- Given a new version, then the database is copied and updated at start, and waiting transfers survive.
- Given the update fails, then the relay stops and the copy is intact.

## E7-07 Remove an identity or relay
**As an** owner **I want** to stop using a relay cleanly **so that** nothing is left behind.

M4 · Size S · Depends on: E7-02 · Spec: [maintenance](../relay.md#maintenance)

- Given I disconnect, then I'm warned about waiting files and Bound continues on LAN only.
- Given the operator removes an identity, then its log, transfers and status records are deleted.

Owners can delete it themselves from v0.3 ([E14-08](e14-people.md)).

## E7-08 See the relay's state and storage
**As an** operator **I want** status and metrics endpoints **so that** I know what's stored and whether it's working.

M3 · Size M · Depends on: E7-01, E7-03 · Spec: [health, state and metrics](../relay.md#health-state-and-metrics)

- Given normal operation, then `/livez` and `/healthz` return `200`, `/readyz` reports `ready`, and `/metrics` can be read by Prometheus.
- Given transfers are stored, delivered or expired, then the counts and bytes match what's on disk.
- Given the storage limit is reached, then `/readyz?verbose` shows `degraded` with a reason, uploads are refused, downloads still work, and it recovers once space is free.
- Given start-up, shutdown or unusable storage, then `/readyz` returns `503` with the matching state, while `/livez` and `/healthz` still return `200`.
- Given the public port, then only `/healthz` answers; `/livez`, `/readyz` and `/metrics` return `404`.
- Given any metric, then it contains no identity, device or transfer ID, or client address.
