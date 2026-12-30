# Bound plan

Status: draft for review

v0.2 has [its own section](#v02). Everything before it is about v0.1.

## Goal

Take a photo on a walk, share it to your Mac, and put your phone away. The Mac is asleep at home. When it wakes, it retrieves, verifies and saves the original. The relay in between can't read it.

## Scope

**In:** iPhone share extension and app, Mac receiving app, self-hosted relay, adding devices by QR or typed code over Wi-Fi or Bluetooth, recovery key, LAN and relay delivery, expiry, receipts, device removal, basic policy.

**Out:** sending to other people, Android and Windows apps, offline radio transfer of files, NFC, sending from Mac, push gateway, branding, managed hosting, clipboard sync, admin console.

## Documents

| Document | Contents |
|---|---|
| [brief.md](brief.md) | Original product brief |
| [identity.md](identity.md) | People, devices, removal, recovery |
| [delivery.md](delivery.md) | Encryption approach, inbox, states, limits |
| [protocol.md](protocol.md) | Formats, enrollment, LAN, relay API |
| [architecture.md](architecture.md) | Components and platform constraints |
| [decisions/](decisions/0001-effects-for-slow-work.md) | Reasons behind larger design choices |
| [transports.md](transports.md) | Route selection, future offline paths |
| [relay.md](relay.md) | How the relay works, its settings, logs and metrics |
| [running-a-relay.md](running-a-relay.md) | Setting up a relay, step by step |
| [ux.md](ux.md) | Screens and wording. Follows the Bound design system |
| [help.md](help.md) | Longer explanations for users |
| [threat-model.md](threat-model.md) | Adversaries, controls, limits |
| [licensing-and-release.md](licensing-and-release.md) | License exception, contributions, distribution |
| [stories/](stories/README.md) | User stories |

## Milestones

| Milestone | Done when |
|---|---|
| **M0 Prototypes** | The questions below are answered on real devices and `protocol.md` is updated |
| **M1 Identity** | An iPhone and Mac join one identity over Wi-Fi, and over Bluetooth with no network, and either can remove the other. A conflict can be resolved and the recovery key replaced |
| **M2 LAN** | A photo arrives byte for byte with internet off and no relay |
| **M3 Relay** | The walk-home scenario passes; recovery after losing every device works |
| **M4 Hardening** | Every acceptance test below passes and review findings are resolved |

## M0 prototypes

Throwaway code in `prototypes/`. Each ends with a short written result.

| # | Question | Pass | If it fails |
|---|---|---|---|
| P1 | Does a background upload started in the share extension finish after the sheet closes and the phone locks? | 20 of 20 uploads of 100 MB finish on Wi-Fi and cellular, including one network drop each. An upload scheduled 2 minutes ahead also starts, and can be cancelled | Ask the user to keep the app open for uploads |
| P2 | How should uploads be split? Compare 32 MiB parts, 64 MiB parts and one large request, and queuing all parts at once against sending each after the last | 1 GB finishes with the phone locked, 20 of 20, repeating no more than one part per connection after an interruption | Use the most reliable size and order; ask the user to keep the app open for larger files |
| P3 | What happens when the phone is powered off, or the app force-quit, midway? | The app shows the true state afterwards and can resume or restart | Change the messages to match what happens |
| P4 | Can the share extension encrypt a 4 GB video? | Finishes within memory limits | Hand large files to the app and set the size threshold from the measurement |
| P5 | Can Secure Enclave keys be used on a locked iPhone and Mac after first unlock? | Sign and unwrap succeed while locked | Fetch while locked, then unwrap at next unlock |
| P6 | How soon after wake does the Mac fetch a file? | Within 30 seconds of having network, 20 of 20 | Adjust the promise in the UI |
| P7 | Does the share sheet hand over the original photo? | Hash matches the unmodified original in Photos for HEIC, Live Photo and ProRAW | Add an in-app picker that reads originals with photo permission |
| P8 | Can a Rust HPKE library use a Secure Enclave key? | Matches CryptoKit test vectors | Do wrapping in Swift |
| P9 | Can iPhone and Android exchange a file with no shared network? | 100 MB over Wi-Fi Aware or an Android-hosted network | Doesn't block v0.1; record results for a later release |
| P10 | Do local network records expose the device's hostname, and can we require proof of the discovery key before TLS? | A stranger's capture shows no name or lasting identifier | Use a different discovery or handshake design; otherwise document the exposure |
| P11 | Can iPhone and Mac exchange the enrollment messages over Bluetooth after a QR scan, with no network, whichever one shows the code? | 20 of 20 in under 15 seconds | Try the opposite Bluetooth roles, then reconsider Bluetooth for v0.1 |

**Test equipment:** an iPhone on iOS 26 and a **physical** Mac on macOS 26. A virtual machine is fine for building, but not for Secure Enclave, sleep, Bluetooth or local network results. P1 to P3 also need a public HTTPS server.

**Order:** P1 to P3 and P11 are postponed to the first TestFlight build of the real app. Uploading in the background (E4-01) and adding devices over Bluetooth (E1-11) are built before that, and count as **unproven** until these tests pass. If they fail, the last column applies. P9 can run at any time.

**Results so far:** the upload code works in a simulator against the hosted test server's software: parts, order, resuming and uploading while the app is closed. A simulator doesn't lock, limit memory or manage power like an iPhone, so P1 to P3 stay open.

## Brief acceptance tests

| Test | Stories |
|---|---|
| Local transfer with internet off and no relay | E3-03 |
| Mac asleep, cellular upload, phone powered off, bytes match | E4-01, E4-02, E4-03, E2-04 |
| Interrupted upload and lost acknowledgment, no duplicate | E4-01, E4-06 |
| Mac offline past expiry; relay removes payload, sender informed | E4-05, E6-04 |
| Unknown peers can't prompt; removed devices get nothing new | E3-01, E5-02, E1-05, E7-02 |
| No plaintext, filenames, previews or keys on the relay | E9-05, E7-04 |
| Blocked transfer stays blocked on every path | E8-03 |

## Decisions

| Date | Decision |
|---|---|
| 2026-12-28 | Plain AGPL-3.0. The owner publishes in the App Store using rights from the CLA |
| 2026-12-28 | Files are encrypted once, with the key wrapped for each recipient device |
| 2026-12-28 | Offline recovery key; no server reset |
| 2026-12-28 | Relay delivery uses an outbox, inbox and expiry; upload happens before acceptance |
| 2026-12-28 | v0.1 covers the owner's own devices only |
| 2026-12-28 | Minimum iOS 26 and macOS 26 |
| 2026-12-28 | Shared Rust core and Rust relay; Swift and SwiftUI on Apple; Kotlin on Android; Windows undecided |
| 2026-12-28 | One repository for clients, relay and docs |
| 2026-12-28 | Ports and adapters, with slow or remote work returned as effects ([0001](decisions/0001-effects-for-slow-work.md)) |
| Proposed | SQLite for records and plain files for encrypted data, on clients and relay |
| Proposed | Dependencies point to the domain; storage sits behind ports and can be replaced ([0002](decisions/0002-dependencies-point-to-the-domain.md)) |
| Proposed | Typed codes use CPace, in a small module on the P-256 library ([0003](decisions/0003-cpace-for-typed-codes.md)) |
| Proposed | TLS for direct connections runs in the shared core, with plain keys instead of certificates ([0004](decisions/0004-tls-in-the-core.md)) |
| 2026-12-28 | Uploads are split into parts under 100 MB, so any proxy or host works. 64 MiB until P2 is measured |
| 2026-12-28 | The relay requires an explicit list of trusted proxies |
| 2026-12-28 | The relay logs JSON to stdout and stderr, with full client addresses only in security events, and has internal status and metrics endpoints |
| Proposed | One encrypted format shared by LAN and relay |
| 2026-12-28 | 24-word recovery key |
| 2026-12-28 | Defaults, all configurable: 7-day expiry, 5 GB per file and 20 GB per identity on a relay, 200 MB cellular threshold |
| 2026-12-29 | v0.1 adds devices by QR, or by typed code when nothing can scan, over Wi-Fi or Bluetooth. NFC waits. Replaces comparing codes on one local network (2026-12-28) |
| 2026-12-28 | CLA version 1.0 is in effect. Every contributor accepts it before their first merge |
| 2026-12-28 | Prototypes use throwaway bundle IDs under `us.hauken` |
| 2026-12-29 | The Bound design system decides how the apps look and sound, over any other document |
| 2026-12-29 | One moving QR design and scanner for adding devices, and later people. Each code is new and has one purpose. The system reads it; its secret changes every 5 seconds |
| 2026-12-29 | v0.1 builds the iPhone and Mac pages of the app designs. People and receiving on iPhone come later |
| 2026-12-29 | P1 to P3 wait for the first TestFlight build of the real app |
| 2026-12-29 | Background upload and Bluetooth are built before P1 to P3 and P11 have passed, so that the first TestFlight build can prove them. Until then they're unproven |

## v0.2

**Goal:** the owner's devices work in both directions. A file sent from the Mac reaches the iPhone in a pocket, and the Mac app keeps itself up to date.

**In:** sending from the Mac, receiving on the iPhone, downloads and notifications while Bound is closed, push from relays that have a key, updates of the Mac app.

**Out:** sending to other people, which is planned for v0.3. Android, Windows, NFC, sending folders, accepting on one of several devices.

| Milestone | Done when |
|---|---|
| **M5 Updates** | One signed Mac version replaces another by itself, and changed ones are refused |
| **M6 Sending from Mac** | A file from the Mac reaches another Mac directly and through the relay |
| **M7 Receiving on iPhone** | A photo from the Mac is in Photos byte for byte, with Bound open |
| **M8 In the pocket** | The Mac sends a video of over 1 GB while the iPhone is locked. The phone says so, and has it after one tap, or none with "Save automatically" |

### v0.2 prototypes

| # | Question | If it fails |
|---|---|---|
| P12 | Does the notification extension run on a locked iPhone, and after Bound was swiped away? | "A file is waiting" stays, and opening it shows the file |
| P13 | Can the extension start a download that finishes while the phone is locked? | The download starts after **Save** |
| P14 | Can Bound save to Photos while the phone is locked? | Keep the checked file, and save it at the next unlock |

### v0.2 decisions

| Date | Decision |
|---|---|
| 2026-12-29 | Sending to other people moves to v0.3 |
| 2026-12-29 | The relay sends pushes itself, if its operator has a key ([0005](decisions/0005-push-in-the-relay.md)). Replaces the push gateway |
| 2026-12-29 | On the iPhone, photos and videos are saved in Photos, and other files in Files |
| 2026-12-29 | The Mac app updates itself unless that's turned off. Updates are on GitHub |
| 2026-12-29 | If the key that signs updates is lost, everyone downloads the next version by hand. The alternative would let whoever takes over the GitHub account offer an unsigned list after 20 days |

## Risks

| Risk | Response |
|---|---|
| iOS limits background uploads more than documented | P1 to P3 in the first TestFlight build. If they fail, Bound has to stay open while it uploads |
| A design mistake in the custom parts of the protocol | Reviewed building blocks, test vectors, outside review (E9-06) |
| Users swipe the app away before "Sent" | Detect at next launch and offer Resume |
| Home users can't make a relay reachable | Say so early; provide a hosted-server guide |
| App Store rejects the license or design | Early TestFlight submission; legal review if one becomes available |
| Name conflict | Check before public TestFlight |

## Open questions

1. Who will do the outside security review, and is there a budget?
2. Is the name final enough to register a bundle ID?
3. Should the Mac app also go to the App Store?
