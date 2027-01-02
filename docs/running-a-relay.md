# Running a relay

> Bound isn't released yet. The relay works, but its data may not survive updates before the first release.

A relay keeps encrypted files until your devices are awake to get them. It can't read them. You don't need one if your devices share a network when you send.

## Before you start

You need:

- **A computer that's always on** and that your phone can reach from anywhere. A small rented server is the easiest. At home, your router must forward ports 80 and 443 to it, and your provider must give you a public address. Many don't.
- **A domain name** that points to that computer, such as `relay.example.com`.
- **Docker** with Compose.
- **Disk space** for files that wait. The relay uses up to 20 GB for you, and always leaves 5 GB free.

## Start it

```sh
git clone https://github.com/haukened/bound.git
cd bound/deploy
echo "BOUND_HOST=relay.example.com" > .env
docker compose up -d --build
```

This starts two containers: the relay, and [Caddy](https://caddyserver.com), which gets a certificate and renews it. Check from your phone, with Wi-Fi off, that `https://relay.example.com/healthz` says `ok`.

If the relay doesn't start, `docker compose logs relay` says why.

## Connect your devices

```sh
docker compose exec relay /bound-relay invite
```

In Bound on your iPhone, open **You**, then **Add a relay**, and scan the code. Your other devices learn about the relay by themselves. A code works once, for 24 hours. Nobody can use your relay without one.

Write down the relay's address and keep it with your recovery key. You need both if you lose all your devices.

## Use a released image

The steps above build the relay from source. From the first release you can use the published image instead, after checking that GitHub built it from this repository. You need the [GitHub CLI](https://cli.github.com), signed in with `gh auth login`.

```sh
version=0.1.0
gh attestation verify oci://ghcr.io/haukened/bound-relay:$version \
  --repo haukened/bound \
  --signer-workflow haukened/bound/.github/workflows/relay-release.yml \
  --source-ref refs/tags/relay-v$version \
  --deny-self-hosted-runners
```

It must say that verification succeeded. An image that was changed, or built from anything but that release's tag, fails. Don't use one that fails.

The answer includes the image's digest, `sha256:` and 64 characters. Add it to `.env`, so that Docker accepts only the image you checked:

```sh
BOUND_IMAGE=ghcr.io/haukened/bound-relay:0.1.0@sha256:...
```

Then run `git checkout relay-v0.1.0`, so that the rest of the setup matches, and start it without building:

```sh
docker compose pull relay && docker compose up -d --no-build
```

To update, do the same with the next version. To see what's in the image, run the check with these options added. The list names every Rust library, but not Rust's own or the C library.

```sh
  --predicate-type https://spdx.dev/Document/v2.3 --format json --jq '.[0].verificationResult.statement.predicate'
```

## Look after it

Run these in `bound/deploy`.

| To | Run |
|---|---|
| Update, if you build it yourself | `git pull && docker compose up -d --build` |
| Back up | `docker compose exec -T relay /bound-relay backup > relay-backup.sqlite` |
| Restore on a new server, before the first start | `docker compose run --rm -T relay restore < relay-backup.sqlite` |
| See who may use it | `docker compose exec relay /bound-relay identities` |
| Remove someone and their files | `docker compose exec relay /bound-relay remove <ID>` |
| Delete everything | `docker compose down -v` |

A backup has your devices and their keys' public halves, but no files. Keep `.env` with it. The new server must have the same domain name.

## Files from other people

From v0.3 you can add people in the app, and they can send you files through your relay. They need no invite and can't see who else uses it. All of them together get at most half of your 20 GB. Files that they only announced never take room from your own devices, but on a small disk, files that have arrived do. [What the relay learns about people](relay.md#what-the-relay-learns-about-people) says what you can see as its operator.

If you don't want that, add `BOUND_PEOPLE=off` to `.env` and run `docker compose up -d`. Files that are waiting can still be fetched.

## Use another proxy

The relay speaks plain HTTP on port 8080 and needs a proxy in front of it for HTTPS. The proxy must:

- **Have a certificate that phones trust**, such as one from [Let's Encrypt](https://letsencrypt.org). One that you signed yourself doesn't work on Android, even if you install its issuer on the phone.
- **Set `X-Forwarded-For`** to the client's address, and discard what the client sent. List the proxy's own address in `BOUND_TRUSTED_PROXIES`.
- **Allow** request bodies of 64 MiB, uploads that take minutes, and answers that take 60 seconds to begin.
- **Allow** a header of 5 KB. Every request has one with a signature. The usual limit is 8 KB.
- **Limit** how long a client may take to send its headers, because the relay doesn't. Also limit connections, if it can.
- **Not ask for a login.** Phones can't answer that in the background.
- **Keep port 9090 private.** It has [status and metrics](relay.md#health-state-and-metrics) without a password.

Proxies usually log addresses and paths. Bound puts no names or secrets in paths, but they contain device, transfer and drop IDs, so turn that log off or keep it short. The example doesn't write one.

The relay itself logs a client's address only when it refuses a request as a [security event](relay.md#security-events). To find a fault, set `BOUND_LOG_LEVEL: info` for the relay for a while. It then logs every request, with a shortened address.

All settings are in [relay.md](relay.md#deployment).

## Push

Without this, your phone gets files when you open Bound. That's normal, and most relays stay that way. Apple and Google accept pushes only from the publisher of an app, so you need an account there and your own build of Bound. Without a key, the relay connects to nothing. With one, it connects to Apple or Google, which then [learn when a phone gets a file](relay.md#push).

### iPhone

1. In your developer account, make a key for the Apple Push Notification service, for production and only for your app. Download it as `apns-key.p8` into `bound/deploy`. Apple lets you do that once.
2. Let only the relay read it: `sudo chown 10001 apns-key.p8 && sudo chmod 400 apns-key.p8`
3. Make a file `compose.override.yaml` next to `compose.yaml`, with your own values:

   ```yaml
   services:
     relay:
       environment:
         BOUND_APNS_KEY_FILE: /run/apns-key.p8
         BOUND_APNS_KEY_ID: ABC123DEFG
         BOUND_APNS_TEAM_ID: DEF123GHIJ
         BOUND_APNS_TOPIC: com.example.app
       volumes: ["./apns-key.p8:/run/apns-key.p8:ro"]
   ```

4. Run `docker compose up -d`. The log then has `"apple":true` in the line `started`.

The relay must be able to reach `api.push.apple.com` on port 443. Whoever has the key can send notifications in your app's name, so keep it out of backups that others can read. If it gets out, revoke it in your developer account.

### Android

1. In your Firebase project, turn off Google Analytics, and turn on the Firebase Cloud Messaging API. The app has to be built with this project.
2. In the Google Cloud console, make a service account for the relay. Give it a role of your own with only the permission `cloudmessaging.messages.create`, so that it can send messages and nothing else.
3. Make a JSON key for it, and put it on the server as `fcm-key.json` in `bound/deploy`. Google shows it only once.
4. Let only the relay read it: `sudo chown 10001 fcm-key.json && sudo chmod 400 fcm-key.json`
5. Add to `compose.override.yaml`, next to Apple's lines if there are any:

   ```yaml
   services:
     relay:
       environment:
         BOUND_FCM_KEY_FILE: /run/fcm-key.json
       volumes: ["./fcm-key.json:/run/fcm-key.json:ro"]
   ```

6. Run `docker compose up -d`. The log then has `"google":true` in the line `started`.

The relay must be able to reach `oauth2.googleapis.com` and `fcm.googleapis.com` on port 443. Its clock has to be right, as Google refuses requests from another time. Keep this key as safe as Apple's. If it gets out, delete it in the Google Cloud console.

## Ban attackers

The relay slows down an address that keeps failing, but still lets your own devices through. If you use [CrowdSec](https://docs.crowdsec.net) on the server, it can ban such addresses completely. In `bound/deploy/crowdsec`:

```sh
sudo cp acquis.yaml /etc/crowdsec/acquis.d/bound-relay.yaml
sudo cp parser.yaml /etc/crowdsec/parsers/s01-parse/bound-relay.yaml
sudo cp scenarios.yaml /etc/crowdsec/scenarios/bound-relay.yaml
sudo systemctl restart crowdsec
```

- `acquis.yaml` reads the log of the container `deploy-relay-1`. Change the name if `docker compose ps` shows another.
- CrowdSec only decides. A bouncer enforces it, and it must also cover traffic to containers, which skips the usual firewall rules (`DOCKER-USER` with iptables).
- Removed devices and devices with a wrong clock are never banned, as they're probably yours. Nor is somebody you removed from your people, whose app may still ask for a while.
- With your own proxy, check `BOUND_TRUSTED_PROXIES` first. If it's wrong, CrowdSec could ban the proxy, and with it everyone.

## If something is wrong

| You see | Try |
|---|---|
| "Not added, relay offline" | Open the `/healthz` address on the phone. If that fails too, check the domain, ports 80 and 443, and `docker compose logs caddy` |
| "Not added, clock is wrong" | Set the date and time automatically on both the phone and the server |
| "Not sent, relay full" | Free some disk space, or raise `BOUND_IDENTITY_QUOTA` in `.env` and run `docker compose up -d` |
| No notifications | Look for `push_failed` in `docker compose logs relay`. `InvalidProviderToken` means that the key, its ID or the team ID is wrong, and `BadDeviceToken` or `DeviceTokenNotForTopic` that the app is another one or a development build. From Google, `invalid_grant` means that the key was deleted or the clock is wrong, `PERMISSION_DENIED` that the account may not send messages or the API is off, and `SENDER_ID_MISMATCH` that the app was built with another project |
| The log says that a proxy isn't trusted | `BOUND_TRUSTED_PROXIES` doesn't have your proxy's address |
