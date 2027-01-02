# 0015: Push to Android goes through Firebase

Date: 2027-01-02 · Status: accepted

## Context

Android stops apps that run in the background, so a closed Bound doesn't hear of a file. There were three ways around that:

- **Bound never closes.** That needs a permanent notification and costs battery, and Bound does it on no other phone.
- **Firebase Cloud Messaging,** Google's push service as it's documented for apps. It accepts messages only with a key of the app's publisher.
- **Web Push,** which Google's servers also take. It needs no key from Google, so every relay could push. But Google documents it for browsers and not for apps, and could stop it or refuse the app.

## Decision

Bound uses Firebase, as [0005](0005-push-in-the-relay.md) does with Apple. `bound-relay` sends the pushes itself if its operator gives it a key. Without one it makes no outgoing connections.

- A push says only that there's something, and not which transfer. The phone asks the relay.
- A phone is known by its [Firebase installation ID](https://firebase.google.com/docs/cloud-messaging/migrate/tokens-to-fids). Google is retiring the registration tokens that came before, so Bound never uses them.
- The key belongs to a service account that may send messages and nothing else.
- Phones register at a path of their own. An older relay, or one with only Apple's key, answers that there's no such thing.

## Consequences

- People who run their own relay get files on their phone when they open Bound, on Android as on the iPhone. The app says so.
- Google learns which phone gets a push for Bound, when, and from which address the relay sends it. Nothing about the file or the sender.
- A relay with this key connects to `fcm.googleapis.com`, and to `oauth2.googleapis.com` for the token that Google wants with every message.
- The app needs Google's library, and some of it is closed. So there's also a build without it.
