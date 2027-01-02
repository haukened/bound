# Architecture

Status: draft

## Components

| Component | Technology | Responsibility |
|---|---|---|
| Shared core | Rust | Identity log, policy, encryption format, transfer rules |
| iOS app and share extension | Swift, SwiftUI | Setup, sending, outbox, devices, settings |
| macOS app | Swift, SwiftUI, menu bar | Receiving, inbox folder, devices, settings |
| Relay | Rust, SQLite, local disk | Hold encrypted transfers and identity logs |
| Engine | Rust | What the Windows and Android apps do below their screens: when to connect, what goes where, and the words that are shown. It calls the shared core |
| Windows app | C#, WinUI 3, notification area | Same role as macOS. Shows what the engine says |
| Android app (later) | Kotlin, Android's own views | Same role as iOS. Shows what the engine says |

Minimum versions: iOS 26 and macOS 26.

Security-critical logic is written once, in Rust. The apps call it through generated bindings ([UniFFI](https://mozilla.github.io/uniffi-rs/) for Swift and Kotlin, to be confirmed in M0).

## Ports, adapters and effects

The core follows ports and adapters, with one change: **slow or remote work isn't called through a port. The core returns it as an effect, and the platform carries it out.** The reasons are in [decision 0001](decisions/0001-effects-for-slow-work.md).

**All dependencies point to the domain** ([decision 0002](decisions/0002-dependencies-point-to-the-domain.md)).

| Layer | Contents |
|---|---|
| Domain | Identity log, policy, transfer rules, signature checks. No I/O, and no knowledge of encodings, storage or platforms |
| Wire | Converts between outside bytes and domain types. No I/O |
| Application | Use cases: enroll, send, receive, remove, recover. Transfer state machine. Defines the ports |
| Driving adapters | Share extension, apps, command line, tests. The relay's HTTP API drives the relay |
| Driven adapters | Platform code that implements ports and carries out effects |

**The rule:** quick, local and unattended work is a port. Work that is remote, waits for a person, or may outlive the process is an effect.

### Ports

| Port | Purpose | First adapter |
|---|---|---|
| `DeviceKeys` | Sign and perform key agreement with background-usable keys. Private keys never cross the boundary | Secure Enclave (Swift) |
| `IdentityStore` | Load the log, and save a new one if nobody else saved first | SQLite (`bound-store`) |
| `TransferStore` | Save transfer state and pending effects together | SQLite (`bound-store`) |
| `Clock`, `Random` | Time and secure randomness | System |

Every port has an in-memory version for tests. Reading and writing the files themselves isn't a port, since every platform does it alike: `bound-store` does it with Rust's standard library.

### The wire boundary

`bound-wire` is the anti-corruption layer. Everything from a network, QR code or file passes through it before the core sees it.

- It checks version, size, structure and encoding, and returns either a complete domain value or an error. Nothing half-checked gets through.
- Signatures and log hashes cover encoded bytes, so a decoded value keeps the exact bytes it came from. The domain checks the signature against those and never needs to know the encoding.
- Domain types can't be serialized directly. A field added to one can't reach the network or disk by accident.
- Storage adapters map to their own records in the same way. A stored record is not a domain type.

### Storage

| Data | Clients | Relay |
|---|---|---|
| Identity logs, transfer records, pending effects or leases | SQLite | SQLite |
| Encrypted file data | Plain files | Plain files |

File data never goes in the database. The database holds each file's ID, state, size and hashes.

**What makes storage replaceable:**

- Ports are written in Bound's terms, such as "save this transfer and its effects if it is still at version 7". They expose no SQL, rows, paths, connections or transactions.
- Errors are Bound's own: not found, version conflict, full, unavailable or damaged.
- One contract test suite per port covers atomic saving, version conflicts, two processes at once, a crash midway, and a full disk. The in-memory and SQLite versions both run it, except that tests of crashes, separate processes and disks apply only to versions that keep data. A replacement must pass it too.
- Adapters are chosen in one place: `bound-ffi` for the apps, and the `bound-relay` program for the relay.
- Schema and upgrades belong to the adapter.

### Effects

| Effect | Result reported back |
|---|---|
| `ScheduleUpload` (transfer, part files with headers, earliest start) | Per part: finished with status, failed, or cancelled |
| `CancelUpload` | Cancelled, or already finished |
| `RelayRequest` (inbox, claim, receipt, log, prekeys) | Response or failure |
| `Download` (transfer, offset, destination) | Progress, finished, or failed |
| `AdminSign` | Signature, or declined by the user |
| `Notify` | None |
| `WakeAt` (time) | Time reached |

Direct connections aren't effects, because nothing about them outlives the app. The platform advertises, finds names and carries bytes over TCP. The core does everything else, including TLS ([0004](decisions/0004-tls-in-the-core.md)): it takes the bytes that arrive and says what to send, save or close.

### Example: relay upload

1. The share extension reports `SendRequested`.
2. The core encrypts the file, saves the new state, and returns `ScheduleUpload`.
3. Swift hands the upload to iOS and the extension exits.
4. Later the app is launched and reports `PartFinished` for each part. One has status `201`.
5. The core loads the saved state, moves the transfer to **Stored**, and returns `Notify`.

### Rules

- **State and effects are saved in one transaction.** At launch, the platform asks for unfinished effects, compares them with what the system is still running, and carries out the rest.
- **Effects are safe to repeat.** Each has a stable ID. Uploads reuse the transfer ID and part number, so a repeat never creates a second transfer.
- **Results are safe to repeat** and may arrive late or out of order. The core ignores ones that no longer apply.
- **Two processes share the database.** Every transfer has a version number. An update based on an old version is rejected and retried from the current state.
- **Encryption runs in the core in small steps** on a background thread, with bounded memory. If interrupted, an incomplete file is deleted and never uploaded.
- **Only the core chooses routes and checks policy.** Adapters never pick another route themselves. Receivers and the relay still check independently.
- **Add a port only** for a second implementation, a test fake or a platform boundary.

SwiftUI views show state and send events. They don't get extra layers.

### The relay

The relay is a separate application, not a client. It shares `bound-domain` and `bound-wire`, but has no transfer client states or effects. `bound-relay-core` holds its rules and defines its ports:

| Port | Purpose | First adapter |
|---|---|---|
| `RelayStore` | Logs, transfer records, quotas, leases, receipts | SQLite |
| `PartStore` | List and delete encrypted parts, and the free space | Local disk |

The time is passed in with each call, and the relay's rules need no randomness. HTTP is a driving adapter. Records and parts are separate ports so that parts could move to object storage alone.

The two can't be saved in one transaction, so order matters. A part is written and flushed first, then recorded. When deleting, the record goes first. A crash can therefore leave an unused part, which cleanup removes, but never a record of a part that doesn't exist.

### Key agreement across the boundary

Secrets are sealed with ML-KEM-768 and P-256 together ([decision 0014](decisions/0014-hybrid-secrets-native-signatures.md)). The Secure Enclave has keys for each, but not for the two joined, and the Rust library can't call out to a key in hardware. So the app does one step with each key and gives the core two results of 32 bytes. The core joins them and opens the secret. A small module of our own does that (`crates/bound-client/src/hybrid.rs`), and is tested against the library and against CryptoKit.

## Repository

One repository holds everything, because clients and relay share a protocol that will change together.

```
crates/
  bound-domain/      identity log, policy, transfer rules, signature checks
  bound-wire/        encodings, transfer file layout, packed folders, LAN messages
  bound-client/      use cases, transfer states, ports, effects
  bound-lan/         direct connections: greeting, TLS, comparing logs; no I/O
  bound-store/       The client's data in SQLite, and its files on disk
  bound-ffi/         what the apps call; Swift bindings; chooses the client's adapters
  bound-engine/      what the Windows and Android apps do below their screens; traits for what only the system can
  bound-stand-ins/   in place of a system, for tests and trying out; never in an app
  bound-windows/     the engine with Windows' keys, requests, Bluetooth and rights; C# bindings
  bound-android/     the engine with what the Android app gives it: keys, requests, photos and Bluetooth; Kotlin bindings
  bound-relay-core/  relay rules and ports
  bound-relay/       HTTP, SQLite, disk and push adapters, start-up, container file
apps/
  apple/           iOS app, share extension, macOS app, shared Swift package
  android/         Android app
  windows/         Windows app
test-vectors/      protocol fixtures every implementation must pass
prototypes/        M0 experiments; not shipped
docs/
```

### Allowed dependencies

| Crate or app | May depend on these Bound crates | Network, database, async or platform libraries |
|---|---|---|
| `bound-domain` | None | No |
| `bound-wire` | `bound-domain` | No |
| `bound-client` | `bound-domain`, `bound-wire` | No |
| `bound-relay-core` | `bound-domain`, `bound-wire` | No |
| `bound-lan` | `bound-client`, `bound-domain`, `bound-wire` | TLS only, and the system's random numbers for it |
| `bound-store` | `bound-client`, `bound-domain` | Database and hashing only |
| `bound-ffi` | `bound-client`, `bound-lan`, `bound-store`, `bound-domain` | As needed |
| `bound-relay` | `bound-relay-core`, `bound-domain`, `bound-wire` | As needed |
| `bound-engine` | `bound-ffi` | For the local network, and pictures of QR codes. What differs between systems is behind its traits, and what only phones do is in `Phone` |
| `bound-stand-ins` | `bound-engine` | Keys in software |
| `bound-windows` | `bound-engine`, and `bound-stand-ins` on other systems than Windows | Windows only |
| `bound-android` | `bound-engine` | Only what a phone needs that the app can't do in Kotlin |
| `apps/apple` | `bound-ffi` bindings only | As needed |
| `apps/windows` | `bound-windows` bindings only | As needed |
| `apps/android` | `bound-android` bindings only | As needed |

CI fails if these are broken. Checking dependencies isn't enough, because Rust's standard library can open files and sockets and read the clock. So:

- `bound-domain`, `bound-wire` and `bound-client` are `no_std`, where those don't exist. CI also builds them for a target without a standard library, which catches a dependency that brings it back.
- In `bound-relay-core`, lint rules reject direct use of files, sockets, threads, processes, environment variables and the clock.

### Build and release

- Each part uses its own tools: Cargo, Xcode, Gradle. A small `justfile` provides shared commands such as `just test`.
- CI runs only what a change affects. Changes to `bound-domain` or `test-vectors` run everything.
- Parts are released separately with tags such as `relay-v0.1.0` and `apple-v0.1.0`. Each release states the protocol version it supports.
- A part moves to its own repository only if it gains separate maintainers or outside projects depend on it.

## Device keys

Each device creates four keys in Secure Enclave:

| Key | Kind | Use | Access |
|---|---|---|---|
| Signing | ML-DSA-65 | Transfers, receipts, relay requests, TLS identity, joining an identity | After first unlock |
| Agreement | ML-KEM-768 and P-256, used together | Unwrapping file keys, owner secrets and notes | After first unlock |
| Admin | ML-DSA-65 | Log entries: enroll, revoke, policy | Requires user presence each time |

"After first unlock" is [Apple's recommendation](https://developer.apple.com/documentation/security/ksecattraccessibleafterfirstunlockthisdeviceonly) for items used in the background. Consequence: after a restart, a device cannot send or receive until it has been unlocked once.

One-time and fallback prekeys are software keys stored in the keychain with the same access level. Those for people are in the app's database instead, encrypted under an owner secret, which is in the keychain.

## iOS behaviour

- The share extension and app share an app group container and keychain group.
- The extension encrypts, writes each upload part as its own file, hands all parts to a background `URLSession`, and exits. The app does the same. A part's proof stays valid, so nothing has to run in between. **This isn't proven on a real iPhone yet** (P1 to P3).
- Only one process may use a background session at a time, so each launch makes its own. The app takes over those of earlier launches and of the extension.
- When a session is done, iOS wakes the app. It asks the relay what arrived and hands over what's missing. Uploads handed over then start at least 10 minutes later, so that one which keeps failing can't use up the battery. They start at once when the owner opens Bound and the relay answers.
- Apple's guide confirms a transfer [continues after the extension ends](https://developer.apple.com/library/archive/documentation/General/Conceptual/ExtensibilityPG/ExtensionScenarios.html).
- Background sessions support [HTTP and HTTPS only](https://developer.apple.com/documentation/foundation/urlsessionconfiguration/background(withidentifier:)).
- **Force-quitting the app cancels its background transfers**, and iOS won't relaunch it to recover. The outbox must detect this at next launch and requeue. The file then shows **Resume**.
- Large files: if the extension cannot encrypt within its limits, it copies the file to the shared container and asks the user to continue in the app. The app can use a [continued processing task](https://developer.apple.com/documentation/backgroundtasks/bgcontinuedprocessingtask), which shows progress and can be cancelled by the user or system.
- Encrypting before upload temporarily needs free space about equal to the file size.

**From v0.2, for receiving:**

- A push starts Bound's notification extension for about 30 seconds. It starts from its own text and takes only the transfer's ID from the push. The categories with buttons have a random part that only this phone knows, so a push can't name one. The extension reads the offer, finds the name of a person in the list of people, shows what the file is and, with "Save automatically" on, starts the download. It shares the app's data in the same way as the share extension. It opens file keys but never destroys any, and it doesn't put files together. That's left to the app, which may run at the same time.
- The extension notes what it began to download. For a minute, the app leaves those files to it, as it can't see another process's downloads while that still runs. These downloads begin 10 seconds later: iOS wakes the app only for downloads that end once the process that began them is gone.
- **Save** and **Decline** in a notification wake the app for a few seconds. It asks the relay first, so that it can say if the file is no longer available.
- The app gives the relay its push token when it connects, if the token is new or the relay got it more than a week ago. It has the token deleted when notifications are turned off, in Bound or in iPhone Settings, and when the owner leaves a relay or moves to another.
- Downloads use background sessions too, [one request for each part](protocol.md#downloading-in-parts). When they're done, iOS wakes the app, which checks and saves the file and sends the receipt.
- When the owner leaves Bound right after **Save**, the app stays awake until the relay has answered and the downloads are handed over. iOS decides when to start those that were handed over after the app left the screen, and may wait for power and Wi-Fi.
- The app can't run when the phone is unlocked. A file that couldn't be saved while it was locked is saved the next time Bound runs, at the latest when it's opened.
- **None of this is proven on a real iPhone yet** (P12 to P14 in [plan.md](plan.md#v02-prototypes)).

## Android behaviour

- **Nothing of Bound runs all the time.** While a file moves, Bound may go on after the owner leaves it, and Android shows a notification for just as long.
- **Push goes through Firebase** ([0015](decisions/0015-push-to-android-through-firebase.md)). The engine decides whether it's wanted: only with notifications on, Google Play services on the phone, and a relay that can use Google. It asks the relay first, by deleting an ID that the relay may not have. Until the relay has said yes, Bound asks Google for nothing.
- The app then registers at Google each time it starts, as Google wants that. It tells the relay if the ID is new or the relay got it more than a week ago. After an update of the app, this also happens without opening it.
- When notifications are turned off, in Bound or in Android, or the owner leaves the relay or deletes their identity, the relay forgets the ID. The app has Google delete it. If either can't be reached, it's tried again later.
- **A push only says that there's something.** It starts Bound without its window, in an expedited job of a few minutes. Bound asks the relay, shows the notification with **Save** and **Decline**, and with "Save automatically" on gets the file. If that takes longer than Android's job may, Android starts it again later, and the file goes on from there. If the relay can't be reached, the notification only says "A file is waiting".
- **Without push, files wait at the relay until Bound is opened,** and Settings say so. The same goes after "Force stop", until Bound is opened again.
- There are two builds. `google` has Google's library, and `plain` has nothing of Google's. The four public values of the Firebase project aren't in the repository: `FIREBASE=file` gives them to `build.sh`, in the format of `apps/android/firebase.properties`. Without them, `google` has no push either, and the build says so.
- **Push isn't proven on a real phone yet,** nor with Google's servers.

## macOS behaviour

- The app registers as a login item with `SMAppService` and lives in the menu bar.
- It checks the relay on launch, on wake ([`didWakeNotification`](https://developer.apple.com/documentation/appkit/nsworkspace/didwakenotification)), on network change, and holds a long-poll request while awake.
- It does not wake a sleeping Mac.
- From v0.2 it [updates itself](licensing-and-release.md#mac-updates) with [Sparkle](https://sparkle-project.org), which only the Mac app contains.
- From v0.2 it also sends. Uploads need Bound running. After sleep, or when it's opened again, they go on where they stopped.
- Its share extension is separate from the iPhone's. It has no keys, and passes the files to the app as if they were dropped on the Dock icon, so macOS lets the app read them. If another app shares something that isn't a file, the extension makes a copy in its own temporary folder. The app deletes it once it's encrypted, and the extension deletes any that are over an hour old the next time it runs.

## Local network permission

Both platforms ask the user before local network access. Extensions [share the containing app's permission](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy), so the app must request it during setup, before the share sheet is first used.

## Bluetooth permission

Bound uses Bluetooth only while adding a device, and asks the first time. If it's refused, Wi-Fi is used alone. The apps carry the messages with Core Bluetooth. A GATT characteristic carries a stream of bytes like TCP's in pieces, since Windows has no Bluetooth channels for apps. Messages are told apart and limited by the same code in the core. The shared core does the QR, code and channel work, so every platform behaves the same. Only a PC never [advertises](protocol.md#wi-fi-and-bluetooth), so that Windows doesn't tell its name.

The simulator has no Bluetooth, and a virtual Mac may have none, so there the apps use Wi-Fi alone. It hasn't been tried on real devices yet (P11 in [plan.md](plan.md#m0-prototypes)).

## Moving to a new phone

Hardware keys can't move to another device, so Bound's data is excluded from backups. A phone restored from backup starts as new and joins through **Add this phone** or recovery. If Bound finds its database without matching keys, it starts as new too. Adding a device while you have others asks whether it replaced one of them, and offers to remove that one.

## People

> **From v0.3.** It changes nothing for v0.1 and v0.2.

Everything new goes where the same kind of thing is now. No crate or port changes its place, and no new library is needed.

| Part | New |
|---|---|
| `bound-domain` | People and how two versions of the list merge. A transfer's sender is a device or a drop |
| `bound-wire` | Notes, the list, version 2 of the preamble and manifest, the new messages and requests |
| `bound-client` | Adding a person, sealing notes, recognizing people, choosing which devices to encrypt for. Port `PeopleStore` |
| `bound-lan` | A session with somebody else's device, next to the one with an own device |
| `bound-store` | Tables for people, notes and what's next to send. Contract tests |
| `bound-relay-core`, `bound-relay` | Drops, notes, lists and limits, and who a request is from |
| Apps | People, the changed "Send to", and requests to more than one relay |

- The core now talks to several relays: the owner's, and those of people it sends to. For each other relay there's only the outbox and the notes, no inbox.
- The share extension and the notification extension read the same list from the shared database. They don't change it.
- Uploads to another person's relay use the same background sessions as now.

## Local data

| Data | Location | Protection |
|---|---|---|
| Identity log, transfer records | SQLite in shared container, excluded from backup | Available after first unlock |
| Encrypted outbox files | Shared container, excluded from backup | Already encrypted |
| Plaintext handed to the app for large files | Shared container, deleted once encrypted | iOS "complete unless open" |
| Owner secrets | Device-only keychain, saved before the log that needs them | Available after first unlock |
| Unconfirmed recovery key | Device-only keychain | Biometrics or passcode; erased once confirmed |
| A folder on its way to its place | A hidden folder in the inbox folder on a Mac, Bound's own storage on an iPhone | Only the owner's account can open it. Deleted once the folder has moved, or at the next start |
| Received partial files (Mac) | Private temporary folder on the inbox volume | Moved into place after verification |
