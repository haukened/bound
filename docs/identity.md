# Identity

Status: draft

**v0.1 scope:** one owner with their own devices. Everything about contacts is specified here but built in v0.3.

## Model

- A **person** is an append-only, signed log. The identity ID is the hash of its first entry.
- A **device** has its own keys, generated in secure hardware and never exported. It signs and administrates with two ML-DSA-65 keys, and opens what's sent to it with an ML-KEM-768 and a P-256 key together ([sizes](protocol.md#keys-and-sizes), [architecture.md](architecture.md#device-keys)). Its ID is the SHA-256 hash of its signing key.
- A **recovery key** is created with the identity, shown for the owner to print or write down, and erased from the device once they confirm it. If they postpone, it stays in the device-only keychain, viewable only with biometrics or passcode, until confirmed. It never reaches the relay.
- A **contact** is a person whose identity ID was verified in person with a QR code or typed code ([steps](protocol.md#adding-a-person)). Other verification methods are undecided.

## Log entries

Each entry holds a sequence number and the hash of the previous entry. A log has at most 256, and after 128, devices can only remove devices, or replace the recovery key together with the old one ([why](protocol.md#what-the-sizes-change)).

| Entry | Signed by |
|---|---|
| Create identity (first device, recovery public key) | First device and recovery key |
| Enroll device | An active device and the new device, or the recovery key and the new device |
| Revoke device | An active device or the recovery key |
| Set device policy (may send, may receive, may use relay) | An active device or the recovery key |
| Replace recovery key | Current recovery key, new recovery key and an active device |
| Change inbox relay | An active device or the recovery key |

A device with any restriction can't sign changes to devices, policy or the relay. Otherwise it could lift its own restriction, or move the owner's files to another relay.

Changes signed by a device use its admin key, which requires user presence (biometric or passcode) every time. On Windows, Bound asks for Windows Hello each time, but [the key itself doesn't need it](threat-model.md#known-limits). A new device also signs with its signing key, to prove that it has it ([why](protocol.md#what-a-new-device-proves)).

Device names and relay details are stored in the log encrypted with a secret that only the owner's devices share. The recovery key can open that secret too, so names can be shown during recovery ([protocol.md](protocol.md#identity-log)).

## Keeping devices in sync

Devices exchange missing log entries whenever they connect, over LAN or through the relay. No relay is needed: a LAN-only installation syncs the next time both devices are on the same network. Until then, a device may act on an older log, as described under revocation limits.

Removing a device also replaces the shared secret, and with it the discovery key, and stops the relay from accepting that device's requests.

## Conflicts and stolen devices

An unlocked stolen device could enroll an attacker's device or revoke the owner's real ones. Therefore:

- The recovery key outranks devices. An entry signed by it can undo earlier device-signed entries.
- If a contact sees two different entries with the same sequence number, sending to that person pauses until a recovery-signed entry resolves it.
- Contacts are told when a person's devices change.
- Contacts see each other when they're nearby, once both have added the other. Nobody else nearby is ever shown, and strangers can't tell whose device it is. How contacts recognize each other is [specified for v0.3](protocol.md#people-nearby).
- Conflicts can also happen innocently, when two devices make changes while apart. The owner resolves either kind with the recovery key.

**Settling a conflict.** The device shows both versions from where they part, and the owner chooses one and enters the 24 words. The recovery key then signs the first entry of that version, in place of the device that did. Its hash stays the same, so the changes after it remain valid, and every other device adopts that version when it next connects.

- A version in which the recovery key was replaced is the only one that can be kept, with the new key. Each device in conflict has to be told, because the new key can't sign for a time when the old one was in use.
- If the owner settles the same conflict in different ways on two devices, the recovery key has signed both. Neither can win, so one of the devices must be set up again.
- A device that was removed in this device's version can't cause a conflict here when they meet. Otherwise a stolen phone could stop its owner from sending. Through a relay it can: the relay may have heard the thief first, and then only the recovery key can settle it.

## Revocation limits

A contact cannot act on a revocation it has not seen. A revoked device can keep presenting the old log, and it can sign claims that the old log is current. Expiring, self-signed device lists therefore do **not** bound this window.

- Contacts learn of a revocation from the person's relay, or from another of their devices.
- A device's own statement never counts as proof that it is still active.
- When a direct offline send relies on an old log, the app shows when it was last confirmed elsewhere.
- A relay that withholds log updates can delay revocation. See the threat model.

## Recovery

**If the recovery key leaks,** replace it at once. The replacement is final for every device and relay that has seen it. Someone holding the old key could still mislead a device or contact that hasn't.

The recovery key is 256 random bits shown as 24 words from the BIP-39 English list, which includes a checksum. An ML-DSA-65 signing key and an MLKEM768-P256 encryption key are derived from it ([how](protocol.md#identity-log)). Words from before v0.5.0 make other keys, so they open nothing any more. The printable recovery sheet also carries the identity ID. When a relay is connected or changed, the app offers a supplement with the relay address and no words. The app asks for three of the words back before finishing setup.

Recovery after losing every device needs a copy of the identity log. The relay holds one. A LAN-only owner who loses every device has no copy, so they start a new identity.

The recovery key can enroll a replacement device and revoke lost ones. It **cannot** decrypt files. If every device is lost, transfers waiting in the inbox are unreadable and must be sent again. Losing every device *and* the recovery key means starting a new identity and pairing again.

## Deleting an identity

From v0.3, the owner can end the identity, from any device without limits. It takes Face ID, Touch ID or the passcode, or Windows Hello on a PC, and nobody can undo it, not even with the recovery key.

1. **At the relays,** the one in use and all before it, everything about the identity is deleted ([request](protocol.md#deleting-the-identity)). This comes first, as it takes the device's keys.
2. **On this device,** the keys go first, then everything else: the database, files on their way, previews, the debug log, settings, and notifications that are still shown. Bound then opens as if new.

If a relay can't be asked, or is too old, the owner can try again or delete only on this device. Bound remembers that it had begun, also if it's stopped. While it still has the keys, it asks again at the next start. Once it has begun with this device, it finishes that at the next start.

**What stays:**

- Files that were saved, in Photos or in the inbox folder.
- **On the owner's other devices,** everything, until the owner deletes it there too. They find no relay any more, but still find each other and people nearby. Nothing is deleted there by itself, since only the relay says that the identity is gone, and it can be wrong.
- **What people have:** files, the owner's name and device list. They aren't told. Files that they send stay on their device, with "Not sent, waiting for Sam's devices", until they expire.
- [Notes](protocol.md#notes) that this owner's devices left at the relays of people. They're encrypted for that person, and go when that person removes the owner, or their identity. Deleting them would mean asking every person's relay first, and there's no request for it.
- A relay's backups, until its operator deletes them.
- If the owner chose to delete only here: everything at that relay, until its operator removes the identity. Files expire there as always.

To drop only one device, **Remove** is enough.

## Adding devices and contacts

v0.1 adds devices with a QR code or a typed code, over Wi-Fi or Bluetooth ([protocol.md](protocol.md#enrollment)). The steps don't depend on what carries the messages, so more ways can be added:

| Method | Use | When |
|---|---|---|
| **QR code** | Whenever one device is a phone | v0.1 |
| **Typed code** | Two computers, or no working camera | v0.1 |
| **NFC tap** | Carries the same secret as the QR code. Two iPhones can't do it | Later |
| **Two-way QR** | Each phone scans the other. The strictest check, for contacts | Later |
| **Relay** | Remote contacts, with a code compared over a call. Needs separate security review | Later |

**Being nearby is never enough to create trust.** Signals can be relayed, and a stranger can stand close.

## People in v0.3

> **From v0.3.** It doesn't change v0.1 or v0.2.

"Contact" and "person" mean the same. Apps say "person".

**What each side keeps about the other:** the identity ID, a checked copy of the log, a name, where to send files, and the keys to recognize each other nearby. All of the owner's devices share this list ([decision 0009](decisions/0009-people-list-outside-the-identity-log.md)). An identity can have 500 people, and 100 before v0.3.1.

**What the other person's app can see:** the owner's name, the devices there are and were, when they were added, their public keys and limits, and the address of the relay. Device names stay encrypted.

| What happens | What the other person's app does |
|---|---|
| **New name** | Keeps the name that was approved, and offers the new one. So nobody can quietly take the name of somebody else |
| **Device added** | Says so on the person's screen and in one notification. Later files are for that device too. Sending goes on |
| **Device added with the recovery key** | The same, but says "with the recovery key", since that can also mean a stolen key |
| **Device removed** | Stops encrypting for it, refuses its files, and makes new keys for this person |
| **Recovery key replaced** | Follows the log. The old key no longer counts ([rule 5](protocol.md#identity-log)) |
| **Two histories** | Stops sending to and accepting from this person, until an entry signed by their recovery key settles it. If both histories have one, the two have to remove and add each other again |
| **Relay changed or removed** | Learns of it from a [note](protocol.md#notes) at the old relay, at their own relay, or directly when near. Uses the new address from then on. Files at the old relay stay there until they expire, and can still go directly. If the old relay is gone and the sender has none, they have to meet once |
| **Everything lost, new identity** | It's a new person. After adding them, the app asks whether they replaced somebody |

The other side hears of any of this only from the person's devices, directly or through a relay. Until then it goes by what it knows, as [described above](#revocation-limits).

**Removing somebody** is the only way to stop them. There's no separate block, because nobody can come back without being added in person again.

- **On this device, at once:** they're no longer recognized nearby, no connection from them is accepted, and their waiting files are gone. Files on their way to them are cancelled where possible.
- **At the owner's relay, as soon as one device reaches it:** their drop is deleted, with every file in it. Nothing new is accepted, whatever the other devices know.
- **On the owner's other devices:** when they next connect. Until then one could still see them nearby or accept a file directly.
- **What stays:** files that were saved, on both sides, with the person's name in History. They also keep the owner's name and device list as they last knew them. A file that's at their relay, and that no device could cancel in time, may still arrive.
- **They aren't told.** Their files stop with "Not sent, no longer available". Since that can also mean other things, it's a hint, not a message.

**Losing every device.** With a relay, the recovery key brings the people back. From v0.3.1, the owner looks through them first, and removes anyone who shouldn't be there. Nothing goes to them or comes from them until then. The new device makes new keys for each of them, and their apps hear about it as above. Without a relay, everybody has to be added again.

**A thief with an unlocked device** can send to the owner's people as the owner, until the device is removed and they've heard of it. Adding a person needs Face ID, Touch ID or the passcode, or Windows Hello on a PC, where [Bound itself asks](threat-model.md#known-limits).

## Open questions

- How the contact list is backed up. [From v0.3](#people-in-v03), with the relay.
- How contacts are verified when they can't meet in person. [Not in v0.3](decisions/0010-add-people-in-person-only.md).
- Whether personal identities need an optional second approval for enrollment.
