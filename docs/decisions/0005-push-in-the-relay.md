# 0005: The relay sends push notifications itself

Date: 2026-12-29 · Status: accepted. [0015](0015-push-to-android-through-firebase.md) adds Google for Android

## Context

iOS wakes a closed app reliably only through Apple's push service. Apple accepts pushes only when they're signed with a key of the app's publisher. A relay that somebody else runs doesn't have that key.

The first plan was a small service run by the publisher, which every relay could ask to wake a phone. It would need its own address, a way to tell genuine relays from others, and protection against misuse.

## Decision

`bound-relay` sends pushes itself if its operator gives it a key. Without one it works as before, and makes no outgoing connections.

- The publisher's relay has the key. Other relays don't offer push, unless their operators build and publish an app of their own.
- Nothing asks for a push. The relay sends one because a file for that device is completely stored, and only an active device of the same owner can bring that about. From v0.3, people the owner added can as well, [for a few files an hour](../relay.md#settings-for-people).
- The notification is visible and says only "A file is waiting". It carries the transfer's random ID, so that the app can ask the relay about it and show more. Silent notifications aren't reliable enough: Apple [doesn't guarantee them](https://developer.apple.com/documentation/usernotifications/pushing-background-updates-to-your-app).

## Consequences

- There's no second service and no second public address.
- The key is on a server that the internet can reach. It can't decrypt files or act as a device. Someone who stole it could send notifications to phones whose tokens they also had, until it's revoked at Apple.
- The relay learns each phone's push token. Apple learns when Bound gets a notification.
- The relay needs an HTTP/2 client and TLS, with the root certificates built in, because its image has nothing else. It uses `h2` and `rustls` with `ring`, which builds with only a C compiler. That has no post-quantum key exchange, but a push has nothing that must stay secret for years. If Apple moves to a new root, the relay needs an update.
- People who run their own relay get files on their iPhone when they open Bound. The app says so.

## Alternatives

- **A service for all relays:** more to run and to secure, for relays that don't need to have push. It can still be added, because the app's side would hardly change.
- **Asking the relay now and then:** iOS decides when an app may run in the background, and it can be hours.
