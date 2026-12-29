# Identity

Status: draft

**v0.1 scope:** one owner with their own devices. Everything about contacts is specified here but built in the next release.

## Model

- A **person** is an append-only, signed log. The identity ID is the hash of its first entry.
- A **device** has its own P-256 keys, generated in Secure Enclave, Android Keystore or a TPM and never exported. Signing, key agreement and administration use separate keys ([architecture.md](architecture.md#device-keys)).
- A **recovery key** is created with the identity, shown for the owner to print or write down, and erased from the device once they confirm it. If they postpone, it stays in the device-only keychain, viewable only with biometrics or passcode, until confirmed. It never reaches the relay.
- A **contact** is a person whose identity ID was verified in person with a QR code or typed code ([steps](protocol.md#adding-a-person)). Other verification methods are undecided.

## Log entries

Each entry holds a sequence number and the hash of the previous entry.

| Entry | Signed by |
|---|---|
| Create identity (first device, recovery public key) | First device and recovery key |
| Enroll device | An active device and the new device, or the recovery key and the new device |
| Revoke device | An active device or the recovery key |
| Set device policy (may send, may receive, may use relay) | An active device or the recovery key |
| Replace recovery key | Current recovery key, new recovery key and an active device |
| Change inbox relay | An active device or the recovery key |

A device with any restriction can't sign changes to devices, policy or the relay. Otherwise it could lift its own restriction, or move the owner's files to another relay.

Changes signed by a device use its admin key, which requires user presence (biometric or passcode) every time.

Device names and relay details are stored in the log encrypted with a secret that only the owner's devices share. The recovery key can open that secret too, so names can be shown during recovery ([protocol.md](protocol.md#identity-log)).

## Keeping devices in sync

Devices exchange missing log entries whenever they connect, over LAN or through the relay. No relay is needed: a LAN-only installation syncs the next time both devices are on the same network. Until then, a device may act on an older log, as described under revocation limits.

Removing a device also replaces the shared secret, and with it the discovery key, and stops the relay from accepting that device's requests.

## Conflicts and stolen devices

An unlocked stolen device could enroll an attacker's device or revoke the owner's real ones. Therefore:

- The recovery key outranks devices. An entry signed by it can undo earlier device-signed entries.
- If a contact sees two different entries with the same sequence number, sending to that person pauses until a recovery-signed entry resolves it.
- Contacts are told when a person's devices change.
- Contacts see each other when they're nearby, once both have added the other. Nobody else nearby is ever shown, and strangers can't tell whose device it is. How contacts recognize each other nearby has yet to be specified.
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

The recovery key is 256 random bits shown as 24 words from the BIP-39 English list, which includes a checksum. A P-256 signing key and a P-256 encryption key are derived from it. The printable recovery sheet also carries the identity ID. When a relay is connected or changed, the app offers a supplement with the relay address and no words. The app asks for three of the words back before finishing setup.

Recovery after losing every device needs a copy of the identity log. The relay holds one. A LAN-only owner who loses every device has no copy, so they start a new identity.

The recovery key can enroll a replacement device and revoke lost ones. It **cannot** decrypt files. If every device is lost, transfers waiting in the inbox are unreadable and must be sent again. Losing every device *and* the recovery key means starting a new identity and pairing again.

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

## Open questions

- How the contact list is backed up. The identity survives losing every device; the contact list does not yet.
- How contacts are verified when they can't meet in person.
- Whether personal identities need an optional second approval for enrollment.
