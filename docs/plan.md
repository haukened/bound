# Bound plan

Status: draft for review

[v0.2](#v02), [v0.3](#v03), [v0.3.1](#v031) and [v0.4.0](#v040) have their own sections. Everything before them is about v0.1.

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
| [privacy.md](privacy.md) | Privacy policy |
| [threat-model.md](threat-model.md) | Adversaries, controls, limits |
| [licensing-and-release.md](licensing-and-release.md) | License, contributions, distribution |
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
| P11 | Can iPhone and Mac exchange the enrollment messages over Bluetooth after a QR scan, with no network, whichever one shows the code? With a PC as well, once there's an app for it. A PC always connects, and two PCs need a network. The stream is [in pieces](protocol.md#a-stream-in-pieces) | 20 of 20 in under 15 seconds | Try the opposite Bluetooth roles, then reconsider Bluetooth for v0.1 |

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

Only a real iPhone can answer these, with a build from TestFlight and a relay with push. The simulator doesn't start the extension, enforces no memory limit, and isn't locked. What to try:

- **P12:** Send a file to the locked iPhone: with Bound open before, after it was swiped away, after a restart before the first unlock (then "A file is waiting" is right), and with previews hidden. The memory of `BoundNotice` stays well below 24 MB, also with hundreds of files in the history. **Save** and **Decline** ask to unlock.
- **P13:** With "Save automatically", send a small file and one of over 1 GB to the locked iPhone, on Wi-Fi and on cellular, and see when iOS starts the download and whether it wakes Bound at the end. Open Bound right after a notification appears: the file comes once, and there's one notification for it.
- **P14:** Do the same with a photo and a video, with the iPhone locked until the end.
- **P18 (v0.3):** Do P12's steps with files from another person. Then with 100 people in the list.

### v0.2 decisions

| Date | Decision |
|---|---|
| 2026-12-29 | Sending to other people moves to v0.3 |
| 2026-12-29 | The relay sends pushes itself, if its operator has a key ([0005](decisions/0005-push-in-the-relay.md)). Replaces the push gateway |
| 2026-12-29 | On the iPhone, photos and videos are saved in Photos, and other files in Files |
| 2026-12-29 | The Mac app updates itself unless that's turned off. Updates are on GitHub |
| 2026-12-29 | If the key that signs updates is lost, everyone downloads the next version by hand. The alternative would let whoever takes over the GitHub account offer an unsigned list after 20 days |

## v0.3

> **Built, and not tried on real devices yet.** The owner decided the six questions below on 2026-12-30.

**Goal:** two people who know each other can send each other files. They add each other once, in person. From then on it works next to each other without internet, or from anywhere through the recipient's own relay.

**In:** adding a person by QR or typed code over Wi-Fi or Bluetooth, the same people on all of an owner's devices, seeing people nearby, sending directly and through the recipient's relay, approval on any one device, following changes to somebody's devices, removing somebody, limits for each person at the relay.

**Out:** adding somebody from afar, sending to several people at once, groups, "Save automatically" for files from people, fetching from the sender's relay, relays that talk to each other, sending to one chosen device of a person, a policy for whom a device may send to, Android, Windows and NFC.

### What the owner decided

| # | Question | Options | Decided | What it costs |
|---|---|---|---|---|
| 1 | Where does a file for somebody else wait, and is it all right that it's uploaded, encrypted, before they approve? ([0006](decisions/0006-files-wait-at-the-recipients-relay.md)) | **a)** At the recipient's relay, from their storage. **b)** Also at the sender's. **c)** Nothing is uploaded before approval | **a** | People without a relay receive only from people nearby. **b** adds a large story and more to test. With **c** the sender has to stay online |
| 2 | Can somebody be added from afar? ([0010](decisions/0010-add-people-in-person-only.md)) | **a)** Not in v0.3. **b)** With a code compared over a call | **a** | People who live apart have to meet once. **b** adds one or two large stories, and shouldn't ship without outside review |
| 3 | May the relay's operator know who sends? ([0007](decisions/0007-the-relay-knows-a-drop-not-a-sender.md)) | **a)** Only "the same person as before". **b)** Everybody's identity. **c)** Not even that | **a** | About one story more than **b**. **c** would be the largest part of v0.3 |
| 4 | Can files from chosen people be saved without asking? | **a)** No. **b)** A switch for each person, off at first | **a** | A tap for each file, also between partners. **b** is a small story and can come later |
| 5 | Is somebody told that they were removed? | **a)** No, their files just stop with "no longer available". **b)** Yes | **a** | They may wonder or guess. **b** needs a message that a removed person's app has to be allowed to fetch |
| 6 | Who may get v0.3 before somebody outside the project has reviewed it? | **a)** Testers, labelled experimental. **b)** Everybody, labelled experimental. **c)** Nobody | **b** | Other people's files depend on designs that nobody else has checked. The recommendation was **a**. The review goes on being wanted, but the release doesn't wait for it |

Everything else in the proposal follows from the documents, or is a detail that can change later without breaking anything.

### v0.3 milestones

| Milestone | Done when |
|---|---|
| **M9 People** | Two people add each other without internet, both see each other on all their devices, and removing works |
| **M10 Nearby** | Two people see each other, and a file goes from one iPhone to the other with internet off. A stranger's recording shows nothing |
| **M11 Through relays** | Ana sends from a walk and turns her phone off. Sam, who has another relay, accepts on one of his two devices, and only that one gets it |
| **M12 Changes and proof** | New, lost and stolen devices, two histories and older versions are handled. The relay is shown not to know the sender |

### Order of work

1. **P15 to P17 first,** with throwaway code. P15 and P16 can change the protocol.
2. **The formats and their test vectors** ([E20-02](stories/e20-people-release.md)), because everything else builds on them.
3. **Three parts next to each other.** The columns say when each part works on a story. The relay runs a milestone ahead, because it can be tested with the vectors alone:

| Part | M9 | M10 | M11 |
|---|---|---|---|
| Core | E14-01, E14-05 | E15-01, E15-03 | E16-02, E17-02, E17-03 |
| Relay | E19-01 | E19-03, E19-02 | E17-04 |
| Apps | E14-02 to E14-04, E14-07 | E15-02, E16-01, E17-01 | E14-06, E16-03, E16-04, E17-05 |

4. **M12** after that. Within it, E18-02, E18-03, E18-05 and E19-04 can go next to each other. E20-03, our own check and the label, comes last. The outside review ([E20-04](stories/e20-people-release.md)) can start after step 2, and the release doesn't wait for it.

In M10 and M11 the core and the apps change the same files of the iPhone and Mac app, so there they take turns. v0.3 starts after v0.2's M8, because it uses receiving on the iPhone, background downloads and push.

### v0.3 prototypes

| # | Question | Pass | If it fails |
|---|---|---|---|
| P15 | Do iPhones and Macs find each other by tags in a TXT record of up to 1 KB, on Wi-Fi and without it, next to a v0.2 device? | Within 2 seconds, 19 of 20, and nothing in a recording lasts | One advertised name for each person, filled up to a fixed number |
| P16 | Do two iPhones that share no Wi-Fi exchange a file, with Bound open on both? | 100 MB, 20 of 20 | People need a shared network or a relay. The app says so |
| P17 | Do two iPhones add each other over Bluetooth, whichever shows the code? | 20 of 20 in under 15 seconds. P11 is the same for an iPhone and a Mac | Wi-Fi alone |
| P18 | Can the notification extension open the list with 100 people and show "From Sam" on a locked iPhone, in its time and memory? | 20 of 20 | "A file is waiting" stays. Can run once M9's list exists |

**Test equipment:** what v0.1 needs, and **a second iPhone** with its own Bound identity. P15 to P17 can't be answered without it. M11 also needs a second relay with an address of its own.

### How v0.3 is verified

- **Automated:** every criterion a machine can check, including the failures. Two owners with two devices each and two relays run in one test, without a network. The merging of lists is tested with random changes in random order, and must always end the same.
- **Old against new:** the released v0.2 app core and relay run against v0.3 ([E20-01](stories/e20-people-release.md)).
- **Search for traces:** the test that searches the relay for marked names gets marked people and devices too ([E19-04](stories/e19-relay-for-people.md)).
- **On real devices:** adding, nearby, without shared Wi-Fi, notifications, and M11's walk, with two people. A recording of the network by a third device is checked for anything that lasts.
- **From outside:** the [new uses of cryptography](protocol.md#new-uses-of-cryptography) that need it. The release doesn't wait for this, and says so.

### v0.3 decisions

| Date | Decision |
|---|---|
| 2026-12-30 | Files wait at the recipient's relay, from their storage ([0006](decisions/0006-files-wait-at-the-recipients-relay.md)) |
| 2026-12-30 | The relay knows a key for each pair of people, not the sender ([0007](decisions/0007-the-relay-knows-a-drop-not-a-sender.md)) |
| 2026-12-30 | People nearby recognize each other by tags that change every 15 minutes ([0008](decisions/0008-recognizing-people-nearby.md)) |
| 2026-12-30 | The list of people is separate from the identity log ([0009](decisions/0009-people-list-outside-the-identity-log.md)) |
| 2026-12-30 | People are added in person only ([0010](decisions/0010-add-people-in-person-only.md)) |
| 2026-12-30 | One device takes a file, and two may if they're apart ([0011](decisions/0011-one-device-takes-a-persons-file.md)) |
| 2026-12-30 | Files from people are never saved without asking, and nobody is told that they were removed |
| 2026-12-30 | v0.3 goes to everyone before an outside review, labelled experimental |
| 2026-12-31 | The screens for adding a person don't say "Experimental" any more. The documents still say that nobody outside has reviewed it |

## v0.3.1

A small version that closes what v0.3.0 left open, and allows more people. Its stories are in [E21](stories/e21-loose-ends.md).

| Milestone | Done when |
|---|---|
| **M13 Loose ends** | People follow a new relay whatever a clock says, the owner looks through their people after a recovery, and 500 people fit |

## v0.4.0

> **Built, and not tried on real devices yet.** It goes to testers only. The first public release is [v0.5.0](#v050).

**Goal:** you drop a project folder on Bound, and it's on your other Mac as it was, links and programs included. You send a document to "Any of my devices", and save it on the one you use next. Two people in one room add a device each, and both work.

**In:** folders from the Mac and the iPhone to own devices. A file or folder for any of your own devices. Typed codes that find the right device.

**Out:** folders for people, who can get a ZIP. Keeping folders in sync, choosing single files from a folder, compression, dates of files, and saving a file for any device automatically. Sending to several people. iPad, Android and Windows, which come after v0.4.

### v0.4.0 milestones

| Milestone | Done when |
|---|---|
| **M14 Folders** | A project folder with links, tools and 20,000 files goes from one Mac to another. Every file, link and permission to run is the same. A folder with 500 photos goes to an iPhone and back. A folder made to do harm leaves nothing behind |
| **M15 Any of my devices** | One file, the sending phone off, "Save automatically" on everywhere. A Mac and another iPhone both ask. Saved on one, it's gone from the other's waiting files, which says where it is |
| **M16 Typed codes, and ready** | Two pairs of devices, codes with the same first digits, at once: both are added. v0.2 and v0.3 work with v0.4, and the documents are true |

### v0.4.0 prototypes

| # | Question | Pass | If it fails |
|---|---|---|---|
| P19 | Do Finder, the iPhone's Files and one other program open a folder as Bound packs it, also with 100,000 files and over 4 GB? | Every file has the same bytes. Finder also keeps links and programs. [Mostly answered](protocol.md#what-other-programs-do-with-it) | What only an older version can't open is listed in the help |
| P20 | On an iPhone, does the picker give Bound a whole folder? Does Files keep links and programs when Bound saves a folder, and when it's copied or sent on? | 1,000 files complete, 20 of 20. A folder that went Mac, iPhone, Mac is the same | The help says what's lost |
| P21 | Two pairs of real devices add each other at once with the same first digits, on Wi-Fi and Bluetooth. How long does the right device take to answer? | Both added, 20 of 20. Answers within half of the 5 and 10 seconds | Longer times |
| P22 | What do Macs do with programs that arrived in a folder: a notarized app with frameworks, one built at home, a script, and a tool like `awk`? | The notarized app opens after the usual question, on a second Mac. The others behave as if a browser had downloaded them | Find what changed, and carry it, or say in the help that such apps have to be compressed first |

P22 takes a second Mac, and P21 four devices. The simulator can't answer them.

### v0.4.0 decisions

| Date | Decision |
|---|---|
| 2026-12-31 | Apple features come first, then iPad and Android |
| 2026-12-31 | Adding people in person only is for good, and so is that files from people always ask |
| 2026-12-31 | No sending to several people for now, because of spam and abuse |
| 2026-12-31 | Folders go to own devices only, as one file ([0012](decisions/0012-a-folder-travels-as-one-file.md)) |
| 2026-12-31 | Bound delivers what's sent and doesn't filter it |
| 2026-12-31 | A file for any of the owner's devices is never saved by itself. All ask, one saves it, and **Decline** ends it on all ([0013](decisions/0013-files-for-any-device-have-a-version-of-their-own.md)) |
| 2026-12-31 | Such files don't show on devices with v0.2 or v0.3 until they're updated |
| 2026-12-31 | A single program file isn't marked as one on arrival. In a folder it is |

## v0.5.0

> **Approved on 2026-12-31, and being built.** The core and the relay have the new keys, the apps don't yet. The first public release waits for it.

**Goal:** nothing Bound protects depends on P-256 alone. What somebody records today stays secret when P-256 is broken.

**Builds on:** 0.4.0.

### v0.5.0: why

US agencies asked on December 30, 2026 for a quick move away from P-256 and Ed25519 ([statement](https://www.cisa.gov/news-events/news/usg-follow-joint-statement-post-quantum-cryptography)). NIST calls P-256 deprecated now and disallows it after 2027. P-384 becomes deprecated after 2028, and the Secure Enclave has no P-384 keys, so Bound skips it.

### v0.5.0: hybrid or native

| Part | Choice | Why |
|---|---|---|
| Keeping things secret | **Hybrid:** ML-KEM-768 and P-256 together | A mistake here can't be repaired: whoever copied a file keeps the copy. ML-KEM and its libraries are young. With both, an attacker has to break both. It costs about 65 bytes for each key, and Bound's TLS already works like this |
| Signatures | **Native:** ML-DSA-65 alone | A signature only has to hold while it's checked, so an update can repair a mistake. Two signatures would mean two sets of keys and two rules for every check |
| Typed codes | **Hybrid:** CPace, then ML-KEM inside its channel | I know of no finished standard for a post-quantum exchange with a short code. CPace proves the code at that moment, and ML-KEM keeps the recording secret later |

### v0.5.0: what changes

| Part | Now | 0.5.0 |
|---|---|---|
| File contents | AES-256-GCM, SHA-256 | The same |
| Locking a file's key to a device (prekey and hardware key) | P-256 | MLKEM768-P256, both hardware keys in the Secure Enclave |
| Owner secrets, and notes to people | P-256 | MLKEM768-P256 |
| Device, admin and recovery signatures, receipts, requests to the relay | ECDSA P-256 | ML-DSA-65, in the Secure Enclave |
| Recovery key | 24 words | 24 words. They make the new kinds of keys |
| QR code | P-256 with a secret of 256 bits in the code | The same size. The secret already protects a recording, because it's never sent. ML-KEM is added inside the channel |
| Typed code | CPace with P-256 | The same 8 digits, with ML-KEM inside |
| Connections between own devices | X25519MLKEM768, preferred | Required. ML-DSA proves who it is |
| Connections to people nearby | P-256 | Hybrid, and ML-DSA proves who it is |
| Relay | Checks P-256 signatures | Checks ML-DSA-65 |

**What stays, because others decide it:** Apple's push service wants a P-256 signature. Mac updates use the updater's Ed25519 signature next to Apple's own. Websites' certificates belong to the certificate authorities. None of them protects a file's contents, but the update signature protects the app itself, so it's listed as a known limit.

### v0.5.0: starting afresh

Every key changes, and with them the ID of every device and person.

**0.5.0 starts afresh.** Everyone sets up Bound again, gets new recovery words, and adds their devices and people again. Files already saved stay. Bound then never has to accept the old keys, so nobody can push it back to them, and there's no second set of rules to keep for years.

That's only reasonable while there are a few testers. **So the public release waits for 0.5.0.** After one, identities would have to be carried over, which is more work and more to get wrong.

### v0.5.0: steps

| Milestone | Done when |
|---|---|
| **M17 Prototypes** | The questions below are answered on a real iPhone and Mac |
| **M18 Keys and identity** | Devices with the new keys are set up, added, removed and recovered. The new formats have test vectors |
| **M19 Files and people** | Files, folders, files for any device, notes and receipts go directly and through the relay, with the new keys |
| **M20 Connections and codes** | Own devices, people nearby, QR and typed codes |
| **M21 Ready** | The old keys are gone from the code, except for what's listed above. The documents are true, and a written check like the one for 0.3 is done |

### v0.5.0: prototypes

| # | Question | If it fails |
|---|---|---|
| P23 | How long do ML-KEM and ML-DSA take in the Secure Enclave, also in the share sheet and on a locked iPhone? Does one Face ID cover a change? | Fewer signatures, or some keys in software, which the owner decides |
| P24 | Do keys in the Secure Enclave and our Rust library give the same result, against the official test values? | No release without it |
| P25 | Is there one well-tested Rust library for ML-DSA that works in the apps and in the relay? `aws-lc-rs`, which the apps already have, includes it | The relay uses another library, tested against the first |
| P26 | Does everything still fit? | Changed limits, or keys sent once and named by their hash |

**On P26:** keys and signatures grow a lot. A public key for signing goes from 33 bytes to 1,952, a signature from 64 to 3,309, and a wrapped file key from about 200 bytes to about 2,500. Files hardly notice. The device list, batches of prekeys, notes, Bluetooth and the headers of relay requests do.

**Answers so far:**

- **P23:** open. It needs a real iPhone.
- **P24: yes,** on a Mac. The core sealed 50 secrets for keys that CryptoKit made in software, and all 50 opened with their results. One made for keys in the Mac's Secure Enclave did too, and is a fixed example in `test-vectors/` with another for software. Secrets sealed by CryptoKit itself weren't tried, as only the core seals. A Secure Enclave in an iPhone comes with P23.
- **P25: `ml-dsa`,** in the core, the apps and the relay ([decision 0014](decisions/0014-hybrid-secrets-native-signatures.md)). It passes NIST's test values for ML-DSA-65 and accepts CryptoKit's signatures. It hasn't been audited.
- **P26: yes, with changed limits** ([sizes](protocol.md#keys-and-sizes)). Nothing has to be sent once and named by its hash.

### v0.5.0: risks

- The hybrid's standard is still a draft ([draft-ietf-hpke-pq](https://datatracker.ietf.org/doc/draft-ietf-hpke-pq/)). If it changes, the format gets a new number.
- Our library can't use keys in the Secure Enclave for the hybrid by itself, so a small part that joins the two results is ours. It's checked against the library and the official test values.
- The new libraries have had less testing than P-256's.

## Risks

| Risk | Response |
|---|---|
| iOS limits background uploads more than documented | P1 to P3 in the first TestFlight build. If they fail, Bound has to stay open while it uploads |
| A design mistake in the custom parts of the protocol | Reviewed building blocks, test vectors, outside review (E9-06) |
| Users swipe the app away before "Sent" | Detect at next launch and offer Resume |
| Home users can't make a relay reachable | Say so early; provide a hosted-server guide |
| App Store rejects the license or design | Early TestFlight submission; legal review if one becomes available |
| Name conflict | Checked by the owner in December 2026. The name stays |

## Open questions

1. Who will do the outside security review, and is there a budget?
2. Should the Mac app also go to the App Store?
