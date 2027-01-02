# Threat model

Status: draft, not independently reviewed

**v0.1 scope:** one owner with their own devices. Rows about contacts apply from v0.3. Rows about push and updates apply from v0.2, and rows about folders and files for any device from v0.4.

## Protected

- File contents, filenames, previews and types.
- Who can send to a person, and which devices can receive.
- The integrity of a person's device list.

## Adversaries

| Adversary | Can | Must not be able to |
|---|---|---|
| Relay operator, or someone who compromises the relay | See IP addresses, timing, sizes, device counts and results; delay, withhold or delete transfers; withhold log updates | Read files or manifests; forge senders, receipts or devices; add a device |
| Network observer | See that Bound is in use, and traffic timing and volume | Read or alter transfers |
| Nearby stranger | Detect that some device runs Bound on the same network | Identify the owner or device, recognize it later, or prompt it |
| Someone who photographs an enrollment QR code | Try to join the session before the owner's device does | Read or alter the owner's session; join without the owner's approval; stay unnoticed if the owner's device also connects |
| Malicious contact (v0.3) | Send unwanted or harmful files within quota; see device count; keep anything received | Save or open a file without acceptance; reach other contacts |
| Thief with a locked device | Attack the operating system | Use the device keys |
| Thief with an unlocked device | Read saved files; send and accept as the owner until removed, also files for any of the owner's devices | Change the device list or delete the identity without the passcode or biometrics ([on Windows, Bound itself asks](#known-limits)); extract hardware keys |
| Thief who also knows the passcode | Everything above; enroll or remove devices; delete the identity at the relay | Undo a recovery-signed entry (they can pause sending by causing a conflict) |
| Someone with the recovery key | Take over the identity and enroll devices | Decrypt past or waiting files |

## Controls

| Threat | Control | Stories |
|---|---|---|
| Relay reads files | Encryption before upload; no keys on the relay | E4-01, E9-05 |
| Relay lies about delivery | Sender checks the signed receipt | E6-02 |
| QR interception | The QR code carries a fresh public key and a one-time secret; approval on the existing device; the secret changes every 5 seconds; a second device using the code stops both | E1-03 |
| Pairing code sent by email or shown on a website | Connects only to nearby devices | E1-03 |
| Code that asks for more than it says | Purpose is bound to the channel and shown before approval | E1-03 |
| Guessing or overhearing a typed code | CPace; one attempt per code. From v0.4, 10 seconds between wrong answers | E1-10, E24-03 |
| Stranger answering over Bluetooth or Wi-Fi | Nothing is trusted without the QR secret or typed code. Before that, a connection holds 4 KiB at most, and Bluetooth has room for 3 that others opened. Strangers who connect don't keep a device from connecting to the right one | E1-03, E1-10, E1-11 |
| Lost or stolen device | Removal, recovery key, user presence for device changes ([on Windows, Bound itself asks](#known-limits)) | E1-05, E1-06, E1-07 |
| Somebody else deletes the identity at a relay | Only the admin key can sign it, for one relay and once, and only on a device without limits | E14-08 |
| Leaked recovery key | Replacement that can't be undone once seen | E1-08 |
| Tracking on local networks | Names that change and can't be linked; proof of discovery key before revealing device keys; keys from before a removal count for 90 days | E3-01 |
| Somebody between two devices on a local network | Everything after the proof is encrypted with a key from the same secret, so passing the proof on gives nothing | E15-01 |
| Recording today, and breaking P-256 later | File keys, owner secrets, notes and direct connections need ML-KEM-768 broken too. Codes agree on a second secret with ML-KEM before anything is said | |
| Pushing a device back to weaker keys | There's one set of algorithms for each version, and nothing of version 1 is read | |
| Restricted device lifting its own limits | Restricted devices can't sign device or policy changes | E8-02 |
| Replay or duplicate delivery | Transfer IDs remembered by the receiver | E4-06 |
| Harmful filename or content | Safe names without invisible characters, verification, quarantine mark, never auto-open | E5-04, E5-05 |
| Folder that writes outside its place, or fills the device | Only one form is read, and everything is checked before anything is written: names, levels, the number of items and where each link leads. It's unpacked in a private folder that nothing else uses, links last, and moved in one step. A refused one leaves nothing | E22-01, E22-04 |
| Programs in a folder | They're kept as they are, with the quarantine mark on a Mac. Bound never runs one | E22-05 |
| Folder from a person | It's an ordinary file and never unpacked | E22-04 |
| Policy bypass by changing route | Policy checked on both ends and before each route | E8-03 |
| Plaintext left on the phone | Immediate encryption, prompt deletion, no backup | E2-04 |
| Metadata in logs | Fixed list of loggable fields; full client addresses only for security events | E7-04 |
| Guessing or flooding | Files are refused before they're read, and other requests if nobody here is named in them; limited places, time and rates; security events that ban tools can read | E7-03, E7-04 |
| Metrics reveal activity | Totals only, on an internal port | E7-08 |
| Push messages reveal something | Apple's say only "A file is waiting", with a random ID. Google's say nothing but that there's something. The phone fetches and decrypts the rest itself | E12-01 |
| Unwanted pushes | Only a completely stored file causes one, and at most 10 files an hour from one person. No request asks for a push | E12-02, E17-04 |
| Push with false words or buttons | The phone shows its own text, takes only the transfer's ID from a push, and adds names and buttons after checking the offer. **Save** and **Decline** count only in a notification that Bound made on that phone | E12-01 |
| Stolen push key | Limited to Bound at Apple, and to sending messages at Google. Never logged, and revocable. It opens nothing | E12-02 |
| False updates of the Mac app | The app and the list of versions are both signed, with a key that isn't on GitHub | E13-03 |
| Relay used by strangers | Invite-only registration, quotas | E7-02, E7-03 |

### People (v0.3)

> **Experimental.** Nobody outside the project has checked the cryptography for sending to other people, so a mistake in it could break any control below. The project's own checks of [v0.3](checks/v0.3-cryptography.md) and [v0.5](checks/v0.5-cryptography.md) aren't an independent review. This part changes nothing for v0.1 and v0.2.

| Threat | Control | Stories |
|---|---|---|
| Stranger recognizes or follows somebody by Bound's advertisement | Tags that only the right person can compute, new every 15 minutes, with a fixed number | E15-01 |
| Removed person looks for the owner nearby | A key for each person. The removed one's tag is left out at once | E14-07, E15-01 |
| Contact passes off a file as somebody else's | The signature covers the sender's identity, and the drop belongs to one person | E16-02 |
| Contact takes over another contact's name | The approved name stays until the owner accepts a new one | E18-02 |
| Contact presents a log that isn't theirs | Proof with a device key, bound to the channel | E14-01 |
| Contact fills the relay or sends too much | A share for each person, fixed numbers of files and pushes, no lasting room for files that don't come, removal | E17-05, E19-02 |
| Unwanted or harmful pictures | The preview isn't opened until it's tapped, and nothing is saved unasked | E17-01 |
| Relay's database shows who knows whom | It has only drops | E19-04 |
| A restricted or stolen device adds people | Admin key and a presence check ([on Windows, Bound itself asks](#known-limits)). Devices with a limit can't | E14-01, E14-05 |
| Code for the wrong purpose | Separate codes, bound to the channel, and a full-screen warning | E14-02 |

What stays possible, and joins the known limits if this is approved:

- The operator of the recipient's relay sees the sender's network address. If both use one relay, its operator can work out who knows whom.
- A person can tell when the owner is near, as long as both have Bound open and neither turned that off. Somebody who shouldn't know has to be removed.
- After removing a person, the owner's other devices go on showing up for them until they've heard of it.
- A recorded advertisement, played back within about 45 minutes, shows whether somebody who knows its sender is there.
- A thief with one of a person's devices can send in that person's name until the owner's app hears of the removal.
- A device that the owner removed can recognize the owner's other devices nearby until each person has confirmed their new key, for at most 90 days. For 30 days it can use up space in the old drops.
- After recovery, a relay can hand out an older list of people, with somebody who was removed since. From v0.3.1, the owner looks through the list before anything goes to people or comes from them, and can remove them again. Any other device of the owner that's left also corrects it.
- Notes have no forward secrecy: whoever takes over a device's hardware key can read recorded ones, with names, device lists, drops and nearby keys. They hold no files.
- A person can keep and pass on everything they received, including the owner's name and device list.
- Two devices of a person can both save the same file, if they accept it over different routes while the sender is offline.

## Known limits

- "Zero knowledge" is not an accurate description of the relay. Say **end-to-end encrypted: the relay can't read your files**.
- Someone who photographs a QR code, connects first **and** blocks the owner's own device from connecting is added if the owner approves anyway. The owner's device never shows that it's waiting for approval, which is the only sign.
- Removing a device isn't immediate for devices that are offline or served by a dishonest relay.
- A removed device can recognize the owner's other devices nearby for up to 90 days after each of them learned of the removal, which is also how it hears that it was removed. A device that hasn't learned of it goes on answering.
- A removed device keeps files it already saved, and could open waiting files that were already wrapped for it if it obtained them.
- Someone with a leaked recovery key can mislead devices or contacts that haven't seen its replacement.
- A thief who has a device and knows its passcode can add and remove devices until the owner removes that device, or overrules it with the recovery key. This can also pause sending.
- That thief can also delete the identity at the relay, and the recovery key doesn't bring it back there. The owner's other devices keep theirs, and can use the relay again with a new code. An owner with no other device has lost it.
- A relay can say that it deleted an identity and keep it. It never had anything that opens files.
- If the recovery key was replaced in one version of a conflict, a relay that has the other version can't be brought to the owner's choice. Its operator has to remove the identity, and the owner adds the relay again.
- Expiry removes the relay's copy. It cannot erase a file already saved.
- A compromised operating system on either end defeats the protections there.
- Names inside a folder aren't changed, or programs in it could stop working. One of the owner's own devices could send misleading ones. They can't lead out of the folder.
- For a file for any of the owner's devices, the relay learns that several may take it, and which one did. If two take it at the same time, one from the relay and one nearby, while the sending device can't reach the relay, both get it.
- Somebody nearby can still get in the way of a typed code, but not add a device with it. Scanning isn't affected.
- On an iPhone, iPad or Mac, the admin key doesn't work without Face ID, Touch ID or the passcode. On Windows, Bound asks for Windows Hello before each change, but the key itself doesn't need it. So Windows Hello there protects against somebody who uses Bound on an unlocked PC, and not against other software that runs as the owner on it. Removing the PC from the owner's devices ends what its keys can do.
- Hardware protection varies by device. The app must report when a key is not hardware-backed.
- With push, the relay knows each phone's push token, and Apple or Google knows when Bound gets a notification, and from the address of which relay.
- If iOS shows a push without letting Bound change it first, the words in it are the relay's. It has no **Save** or **Decline**, and tapping it only opens the file in Bound.
- Whoever controls the place where Mac updates are published can hold them back, but not change them.
- Whoever has the key that signs Mac updates, and that place, can replace Bound on every Mac that updates itself.
- Signatures depend on ML-DSA alone, and its Rust library hasn't been audited. A mistake in it could let a false signature through until an update, but not open files.
- Mac updates are signed with Ed25519, next to Apple's own signature. Whoever can break that, and controls the place where updates are published, could replace the app.
- Somebody who records the HTTPS connection to a relay and later breaks the relay's key exchange sees what the relay sees. Bound doesn't choose that exchange, the relay's web server does.

## Before a public release

- Independent review of the protocol and its implementation. Until somebody outside the project has done one, releases are labelled **experimental**.
- Tests that relay storage and logs contain no plaintext, filenames or keys.
- Tests for forked logs, replayed transfers, removed devices and withheld updates.

## Reviews

| Date | Reviewer | Result |
|---|---|---|
| 2026-12-29 | An AI agent that hadn't written the code | Eight problems fixed, each with a test unless noted in the change. What was accepted is under [known limits](#known-limits) |

This isn't a review by somebody outside the project. None has happened yet.
