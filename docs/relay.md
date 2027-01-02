# Relay

Status: draft

`bound-relay` holds encrypted transfers for devices that are asleep or away. It can't read them. It also stores identity logs so devices can sync and recover.

## Deployment

One container, one data volume, SQLite for records and plain files for transfers. The volume is the only state. Both sit behind ports and [can be replaced](architecture.md#the-relay).

| Setting | Default |
|---|---|
| `BOUND_PUBLIC_URL` | Required; must be `https://` |
| `BOUND_TRUSTED_PROXIES` | Required; list of IP addresses or CIDR ranges |
| `BOUND_LISTEN` | `0.0.0.0:8080`, plain HTTP |
| `BOUND_INTERNAL_LISTEN` | `0.0.0.0:9090`, status and metrics; never public |
| `BOUND_LOG_LEVEL` | `warn`; `info` also logs every request, for [finding faults](#logging) |
| `BOUND_DATA_DIR` | `/data` |
| `BOUND_MAX_FILE_SIZE` | 5 GB |
| `BOUND_IDENTITY_QUOTA` | 20 GB |
| `BOUND_MAX_LIFETIME_DAYS` | 30, which is also the most |
| `BOUND_MIN_FREE_DISK` | 5 GB |
| `BOUND_MAX_STORAGE` | None; total for all identities |
| `BOUND_MAX_UNFINISHED` | 20 unfinished uploads per identity |
| `BOUND_APNS_KEY_FILE`, `BOUND_APNS_KEY_ID`, `BOUND_APNS_TEAM_ID`, `BOUND_APNS_TOPIC` | None: no [push](#push) to iPhones (from v0.2) |
| `BOUND_FCM_KEY_FILE` | None: no [push](#push) to phones with Android |
| `BOUND_MAX_CONCURRENT` | 32 file parts arriving at once, half of them for one identity |

**TLS:** the relay sits behind a reverse proxy that provides a certificate the phone already trusts. [Running a relay](running-a-relay.md) has a complete example with automatic certificates. Proxies must also limit how long a client may take to send its headers, and how many connections it may have, because the relay doesn't. Proxies must allow 64 MiB request bodies, slow uploads and 60-second waiting requests. No proxy login page may sit in front, because iOS can't complete one in the background.

**Trusted proxies:** the relay won't start if `BOUND_TRUSTED_PROXIES` is missing, invalid, or covers every address. It believes `X-Forwarded-For` only when the direct connection comes from a listed address. It then reads `X-Forwarded-For` from right to left and uses the first address that isn't a listed proxy. Otherwise it ignores the header. The proxy must overwrite, not append to, values sent by clients. The result is used for rate limits and security events.

**Builds:** one image with separate native builds for `linux/amd64` and `linux/arm64`. Each is a single static binary (musl) in an otherwise empty image. Builds target any 64-bit CPU of that type; encryption and hashing detect faster CPU instructions when they run, so there is no build per CPU model. Releases are signed, and [operators can verify them](running-a-relay.md#use-a-released-image).

**Container:** runs as non-root user `10001` with a read-only root filesystem, no added capabilities, the data volume, and a small `/tmp`. On `SIGTERM` it stops accepting work, finishes or drops requests within 10 seconds, and exits. Interrupted parts are sent again.

**Reachability:** the phone must reach the relay from cellular for the walk-home scenario. Home users need a public address or a hosted server. The docs must say this before the install steps.

## First-time setup

1. The operator starts the container and runs `bound-relay invite`.
2. The command prints a QR code, and the same as text, containing the relay address and a single-use code, valid for 24 hours.
3. The owner scans or pastes it in the app. The app registers the identity.

There is no open registration. Without an invite, the relay answers only a health check, the log lookup for recovery, and valid new entries for identities it already holds. Whoever knows an identity's ID or recovery public key, such as a person the owner added, can tell from its answers whether the identity is at this relay.

## Storage rules

- An upload becomes visible only when every part is present and flushed to disk. Only then does the relay answer **Stored**.
- Space for the declared size is reserved when the first part of an upload arrives, against the identity quota, total storage and free disk.
- **An upload that stops** keeps that space for 2 hours after a part last arrived or began to. Then only the parts that are here take room, and the next one is accepted if the rest still fits. An upload without any part is forgotten at that time, and any other after 7 days without a new one. It isn't over then: its sender gets `404` for its status and can start again. A restart of the relay starts these times again.
- Every minute the relay deletes expired transfers, abandoned uploads and lapsed leases. It also checks expiry before every new download, so a late cleanup never delivers an expired file. A download already running may finish within its current lease.
- On delivery, decline, cancel, failure reported by the receiver, or expiry, the file and wrapped keys are deleted. A status record remains for 30 days: the transfer's ID, size, sending and receiving devices, times, result and receipt. For a person's file it has the drop instead of a sending device, and for one that any of the owner's devices could take it says so. The relay needs it to answer the sender and to refuse the same transfer a second time.
- Deleted data may remain in filesystem snapshots or backups. Excluding transfers from backups avoids this.

## What the relay learns

IP addresses, device and identity IDs, file sizes, timing, lifetimes, the number of devices, and results. It doesn't learn filenames, types, previews or contents.

Device names in the log are encrypted for the owner's devices, so the relay sees only opaque IDs.

**A file for any of the owner's devices** (from v0.4) is stored once, with a wrapped key for each device that can take it. So the relay sees that the owner left the choice open, which devices could take the file, and which one did.

### What the relay learns about people

> **From v0.3.** It changes nothing for v0.1 and v0.2.

A relay keeps a **drop** for each person its owner receives from ([decision 0007](decisions/0007-the-relay-knows-a-drop-not-a-sender.md)). Its operator is often the owner, or somebody the owner trusts, but doesn't have to be.

| | The recipient's relay | The sender's relay |
|---|---|---|
| That a file was sent | Yes: size, times, result, and which of the owner's devices took it | No |
| Who sent it | Only that it came through the same drop as others | - |
| Roughly how many people the owner has | Yes: the number of drops, and in steps the size of the list | The same, for its own owner |
| Network addresses | The sender's and the recipient's | Its own owner's |
| How many devices the sender has | Roughly, from the notes left at the drop | - |
| Names, device lists and identities of other people | No | No |
| File names, types, previews, contents | No | No |

- If both people use the same relay, its operator can compare addresses and times, and so work out who knows whom. Bound can't prevent that. Hiding addresses would take a second operator in between, as with Oblivious HTTP ([RFC 9458](https://www.rfc-editor.org/rfc/rfc9458)).
- Logs and metrics never have a drop's ID. Requests with one count as `POST /v2/drops/{id}` and so on, like today's.
- The sender's address is in the same places as every other client's: in full in security events, and otherwise only with `BOUND_LOG_LEVEL=info`, shortened.

### Settings for people

| Setting | Default |
|---|---|
| `BOUND_PEOPLE` | `on`. With `off`, nobody can make a drop, and only owners' devices can upload: `403 forbidden`. Files that are here can still be fetched, and drops deleted |
| `BOUND_PERSON_QUOTA` | 5 GB, plus what encryption adds and 128 MiB for that person's notes. Never less than one file of the largest size needs |
| `BOUND_PEOPLE_QUOTA` | Half of `BOUND_IDENTITY_QUOTA`, of which it's a part |

- An upload through a drop is refused from its headers, before the body is read, if the signature is wrong, a limit is reached or the drop is gone.
- Own devices can use what people don't, but not the other way round. Space that's only reserved for files from people never stops own devices or notes. If they use it, the next part from a person is refused with `507`. The owner's own notes aren't limited by the share of people.
- One person can have 50 files here (`507` beyond that) and 5 unfinished uploads (`429`), and these don't count for own devices.
- Of the parts that may arrive at once, people get at most half, and one person at most a quarter.
- Requests are limited for each drop as they are for each device: 5,000 in the up to 10 minutes that they're remembered. All drops of one identity together have 100,000. Nothing is shared between devices or identities.
- A deleted drop answers `removed` for 30 days, with the event `device_removed`, which bans nobody. After that it's like any unknown one. It can't be made again meanwhile (`410`).
- Requests through a drop are logged without a device, as the relay knows none.
- `bound-relay backup` includes the lists of people, because recovery needs them, and drops, but no notes. `bound-relay remove` deletes all of them.
- A push goes to each of the owner's phones that a file from a person is for, still saying only "A file is waiting". So now other people can cause pushes, for up to 10 files an hour each. Beyond that, their files wait without one. This changes a rule of [decision 0005](decisions/0005-push-in-the-relay.md).
- New [metrics](#metrics): `bound_drops`, and `source` on `bound_transfers` and `bound_stored_bytes`. Totals only. A dashboard that names only `state` has to add up both sources.

## Slow and busy clients

A signature covers the whole body of a request, so the relay can check it only after reading that. Parts are the exception, as their header has a signature of its own. For other requests:

- **Before reading,** the relay looks whether the identity, device or drop in the header is known here, and otherwise refuses. Only a registration may name a new one. Log entries for an unknown identity get `404`.
- **Places** for bodies are separate for owners' devices, for people, for log entries and for everyone else, such as new identities. One address can have 4 of each sort, and one identity or drop a quarter of them. Beyond 160 KiB, which is more than a batch of prekeys, a body needs one of a few large places, but only once that much has arrived. For logs that's 64 KiB, which is more than one with three devices, and the app sends longer ones in pieces that fit. An address can have 2 of the large ones, and an identity or drop three quarters. A body keeps its place until its request is answered.
- **Memory:** if all places are full of the largest bodies there can be, they take about 175 MB. Checking and merging two of the longest logs at once takes some 60 MB more. So plan for 256 MB of memory for the relay, besides its cache of logs: it keeps up to 100 that it has checked, usually of 50 to 100 KB each, and at most 64 MB of them. The one that nobody needed for longest makes room. Everyday use takes far less.
- **A body that stands still** for 20 seconds is given up with `429`. So is one that takes longer than 30 seconds plus what it needs at 1 KiB a second, or at 8 KiB a second beyond a small place.
- **An address** that makes 20 bad requests in a minute has to wait until the minute is over, and each body that stopped counts as 3. A wrong clock and a removed device don't count. Requests with a good signature still work from there, also for log entries, as others can share the address.
- **Logs** take the longest to check, as every entry has up to three signatures. The relay checks at most two at once and answers other requests meanwhile. Only a log that it reads from its disk, because it isn't in its cache, is checked while others wait. It skips signatures that it has checked before. An address can have logs with about 1,000 signatures checked in a minute that bring nothing new, and all addresses together 4,000 for one identity. Entries that branch off count with everything that the relay has of that log, also if they're refused with `409`, and known ones for an eighth. After that, a signed request counts for its device instead, with 1,000 for each, whatever the others did. Others get `429` until the minute is over, and a wrong signature counts as a bad request. Entries that are known, or that the recovery key signed, are taken in small bodies even then, so a device that it brought back is always heard. A log that brings something new counts for nothing, so a device that works as it should never notices. For a new identity, the invite counts instead of the address.

A part may stand still for 2 minutes, and take a minute plus what it needs at 16 KiB a second.

## Logging

The relay writes one JSON object per line and never writes log files itself. The example keeps at most 50 MB of each container's log.

- **stdout:** start and stop, state changes, security events, and failed pushes. With `BOUND_LOG_LEVEL=info`, also every request.
- **Requests that aren't security events leave no line** unless the level is `info`. Use that only while you look for a fault. [Metrics](#health-state-and-metrics) count all requests at either level.
- **stderr:** faults that need the operator, including the reason for a failed start.

Common fields: `time` (UTC), `level`, `event`. At `info`, requests add `request_id`, `method`, `route` (the pattern, such as `/v2/transfers/{id}`), `status`, `bytes`, `duration_ms`, a shortened address in `client_net` (/24 for IPv4, /48 for IPv6), and a device pseudonym that changes at each restart.

Logs never contain filenames, keys, tokens, request bodies, invite codes or raw URLs. Text from clients is length-limited and JSON-escaped, so it can't forge a log line. Debug logging follows the same rules.

### Security events

Tools such as CrowdSec can ban abusive addresses by reading these events, which are logged at either level. They have `"level":"warn"`, `"category":"security"` and the **full** `client_ip`:

```json
{"time":"2026-12-28T21:04:11Z","level":"warn","category":"security","event":"auth_failed","reason":"bad_signature","client_ip":"203.0.113.7","route":"/v2/inbox","status":401,"request_id":"c1f0"}
```

| Event | Meaning | Suggested use |
|---|---|---|
| `auth_failed` | Missing, invalid or replayed signature or token | Ban after repeats, except with the reasons `wrong_time` and `replayed`: may be the owner's own device |
| `invite_failed` | Wrong, used or expired invite | Ban after a few |
| `recovery_lookup_failed` | Unknown recovery hash | Ban after a few |
| `request_malformed` | Not a valid Bound request | Ban after repeats |
| `rate_limited` | Limit exceeded | Ban only if sustained |
| `device_removed` | A removed device tried to connect | Don't ban: may be the owner's own address |

The reason `bad_signature` also stands for a device that the relay doesn't know yet. Every new device causes one, when it asks before it has told the relay about itself. `replayed` means that a request with a good signature came again. Some systems, such as Android, repeat a request by themselves when a connection breaks. Nothing happens twice, and the relay doesn't make the address wait for it.

Ordinary results such as a full inbox, a conflict or an expired transfer aren't security events. Apps stop retrying after `401` or `403`, so a misconfigured device doesn't get its owner's address banned.

`client_ip` follows the trusted-proxy rules above. If those are wrong, a tool could ban the proxy and block everyone, so the relay warns at start-up and in its status when a private address that isn't a trusted proxy sends forwarding headers.

No other event has a full address. The deployment guide includes [a tested CrowdSec parser and scenarios](running-a-relay.md#ban-attackers).

**The reverse proxy has its own logs**, which usually include full client addresses and URLs. Bound never puts secrets, invite codes or names in URLs, but transfer and device IDs do appear. The deployment guide tells operators how to shorten or turn off these logs.

## Health, state and metrics

The relay uses the endpoint names that [Kubernetes](https://kubernetes.io/docs/reference/using-api/health-checks/) and Prometheus tools expect.

| Endpoint | Port | Question it answers | Response |
|---|---|---|---|
| `GET /livez` | Internal | Is the process running? | `200 ok` |
| `GET /healthz` | Public and internal | Same as `/livez`, for tools that expect this name | `200 ok` |
| `GET /readyz` | Internal | Can it serve requests? | `200` or `503`, with the state |
| `GET /metrics` | Internal | What is stored, and how is it doing? | Prometheus text format |

`/livez`, `/healthz` and `/readyz` answer in plain text. On the internal port, adding `?verbose` lists each check: database, data volume, free disk, storage limit, cleanup job and, if the relay has them, the keys for [push](#push).

The internal port is `BOUND_INTERNAL_LISTEN`, default `0.0.0.0:9090`. It has no authentication, so it must **not** be published or routed by the proxy.

| State | Meaning | `/readyz` |
|---|---|---|
| `starting` | Opening or upgrading the database | `503` |
| `ready` | Working normally | `200` |
| `degraded` | Downloads work, uploads are refused; for example, the disk or total storage is full | `200` |
| `draining` | Shutting down | `503` |
| `failed` | Storage can't be used | `503` |

- `degraded` stays ready so that proxies keep sending downloads, which is how space gets freed. Alert on the state itself, through `bound_state`.
- Restart the container only when `/livez` or `/healthz` fails. They don't check storage, so a full or broken disk doesn't cause a restart loop.
- Each change of state is logged once, with its reason.

### Metrics

| Metric | Type | Labels |
|---|---|---|
| `bound_transfers` | Gauge | `state`: uploading, stored, claimed. `source`: own, person (from v0.3) |
| `bound_stored_bytes` | Gauge | `state`, `source` |
| `bound_reserved_bytes`, `bound_storage_limit_bytes`, `bound_disk_free_bytes` | Gauge | - |
| `bound_next_expiry_seconds` | Gauge | - |
| `bound_identities`, `bound_devices`, `bound_drops` | Gauge | - |
| `bound_transfers_finished_total` | Counter | `result`: delivered, declined, expired, cancelled, failed |
| `bound_parts_received_total`, `bound_received_bytes_total`, `bound_sent_bytes_total` | Counter | - |
| `bound_pushes_total` | Counter | `service`: apple, google; `result`: sent, refused, failed |
| `bound_requests_total`, `bound_request_duration_seconds` | Counter, histogram | `route`, `status` |
| `bound_security_events_total` | Counter | `event` |
| `bound_state` | Gauge | `state` |
| `bound_build_info` | Gauge | `version`, `protocol` |

Metrics are totals only. They never carry identity, device or transfer IDs, or client addresses.

## Maintenance

- **Backup:** `bound-relay backup > relay-backup.sqlite` writes the identity logs, also while the relay runs. Waiting files, prekeys, push tokens and unused invites are left out. The apps send new push tokens within 30 days. Settings are in the container's environment, so keep those too.
- **Restore:** `bound-relay restore < relay-backup.sqlite` checks a backup and puts it into an empty data folder. Start the relay afterwards, at the same address. Devices push any log entries the backup is missing on next contact. Transfers whose files are missing are forgotten at start-up, with the log event `transfers_lost`, and their senders learn that they aren't there.
- **Upgrade:** replace the container. Database changes run at start, after a copy to `before-upgrade.sqlite` in the data folder. If one fails, the relay stops and nothing has changed. An unsupported downgrade stops with an explanation.
- **Upgrade to v0.5:** everyone starts anew, because all keys are of another kind. The first start deletes every identity, file, list and invite, and keeps the settings. Apps before v0.5 no longer work with the relay, and apps from v0.5 on don't work with an older one. So update the relay and the apps together, then invite everyone again with `bound-relay invite`. A backup from before can't be restored. To go back, stop the relay, delete `relay.sqlite` and the files whose names begin with that, rename `before-upgrade.sqlite` to `relay.sqlite`, and start the older version. The files that waited are gone.
- **Remove an identity:** `bound-relay identities` lists who may use the relay. `bound-relay remove <ID>` deletes an identity's log, transfers and status records, and the copy from before the last upgrade. It works at once, also while the relay runs. Your own backups still have the log.
- **Owners can do the same** from Bound, from v0.3, with **Delete my identity** ([request](protocol.md#deleting-the-identity)). Nothing is left that says so, not even for you: the log has at most a line at `info`, without a device.
- **After restoring a backup,** identities that were deleted since are back. Delete them again with `bound-relay remove <ID>`. The relay can't know which ones they are, so keep backups only as long as you need them.
- **Moving relays:** an owner registers with the new relay and adds a "change inbox relay" entry. Waiting transfers aren't moved.

## Push

Push tells a phone about a file while Bound is closed: an iPhone through Apple (from v0.2), and a phone with Android through Google's Firebase Cloud Messaging. **It's optional, and most relays won't have it.** Both accept pushes only with a key that belongs to the app's publisher, so an operator needs an account there and an app of their own ([decision 0005](decisions/0005-push-in-the-relay.md), [0015](decisions/0015-push-to-android-through-firebase.md)).

**Settings.** Each service has its own, and a relay can have both, one or none.

- **Apple:** all four `BOUND_APNS_` settings: the path of the key file that Apple provides, its ID, the team ID, and the app's bundle ID as the topic.
- **Google:** `BOUND_FCM_KEY_FILE`, the path of a service account's key file in JSON. The project's ID is in it.
- With only some of Apple's, or a key that can't be used, the relay doesn't start and says why. An empty setting counts as missing.
- **With none, the relay makes no outgoing connections.** With a key, it connects to that service and nowhere else, and only once there's something to send.

**What causes a push.** A transfer became **Stored**, and the device it's for saved a push token for a service that the relay has a key for. Nothing else does, and no request asks for one.

- There's one push for each transfer and device. If the device has an inbox request open, the relay first gives it 10 seconds, and sends nothing if the device reads the offer in that time.
- A file for any of the owner's devices (from v0.4) causes one for each device that can take it.
- A device gets at most 60 in an hour. Beyond that, files wait without one. For files from people there's [another limit](#settings-for-people).
- The queue is in the database, so a restart loses nothing. If a service can't be reached or says to slow down, the relay tries again after longer and longer pauses, until the transfer ends: from 30 seconds up to an hour. It waits longer if the service asks for that: 15 minutes after an error on Apple's side, and as long as Google says. Trouble with one service doesn't hold up the other, and uploads never wait for either.
- If the service says that the token isn't valid, the relay deletes it. It keeps one that came within the last minute, as Google may not know it everywhere yet. It also deletes the token of a removed device, and one that the app hasn't renewed for 90 days.

**What Apple gets.** The device's token, "A file is waiting", the transfer's random ID, and when to give up. No name, size, sender or relay address in words, but Apple sees the address that the relay connects from.

**What Google gets.** The phone's Firebase installation ID, a word that's the same in every push, and when to give up. Not even the transfer's ID: the phone asks the relay what's new. Google also knows that it's for Bound, when it was sent, and the address that the relay connects from. So it can tell which phone gets how many files from which relay, and when.

**How they know the relay.** Everything goes to port 443, with the service's certificate checked, and redirects aren't followed.

- **Apple:** each request to `api.push.apple.com` has a token signed with the key (ES256), which the relay renews every 40 minutes.
- **Google:** the relay signs a request with the key (RS256), and gets an access token for it from `oauth2.googleapis.com`. That's good for an hour and only for messages, which go to `fcm.googleapis.com`.

**Logs and metrics.** `push_failed` has the service and its word for the problem. `bound_pushes_total` counts by `service` and `result`: sent, refused, failed. Neither has tokens, a key or transfer IDs. If Apple refuses the key itself, `/readyz?verbose` has `[-] Apple push key`, or `[-] Google push key` if Google does, and the relay goes on without that push. It tries again after an hour, and at the next start. The state stays `ready`.
