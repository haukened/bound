# Identity

Status: draft

**v0.1 scope:** one owner with their own devices. Everything about contacts is specified here but built in the next release.

## Model

- A **person** is an append-only, signed log. The identity ID is the hash of its first entry.
- A **device** has its own P-256 keys, generated in Secure Enclave, Android Keystore or a TPM and never exported. Signing, key agreement and administration use separate keys ([architecture.md](architecture.md#device-keys)).
- A **recovery key** is created with the identity, shown for the owner to print or write down, and erased from the device once they confirm it. If they postpone, it stays in the device-only keychain, viewable only with biometrics or passcode, until confirmed. It never reaches the relay.
- A **contact** is a person whose identity ID was verified by scanning a QR code in person. Other verification methods are undecided.

## Log entries

Each entry holds a sequence number and the hash of the previous entry.

| Entry | Signed by |
|---|---|
| Create identity (first device, recovery public key) | First device and recovery key |
| Enroll device | An active device and the new device, or the recovery key and the new device |
| Revoke device | An active device or the recovery key |
| Set device policy (may send, may receive, may use relay) | An active device |
| Replace recovery key | Current recovery key and an active device |
| Change inbox relay | An active device |

A device with any restriction can't sign changes to devices or policy. Otherwise it could lift its own restriction.

Changes signed by a device use its admin key, which requires user presence (biometric or passcode) every time.

Device names are stored in the log encrypted for the owner's own devices, and for a recovery encryption key so they can be shown during recovery.

## Keeping devices in sync

Devices exchange missing log entries whenever they connect, over LAN or through the relay. No relay is needed: a LAN-only installation syncs the next time both devices are on the same network. Until then, a device may act on an older log, as described under revocation limits.

Removing a device also replaces the discovery key and stops the relay from accepting that device's requests.

## Conflicts and stolen devices

An unlocked stolen device could enroll an attacker's device or revoke the owner's real ones. Therefore:

- The recovery key outranks devices. An entry signed by it can undo earlier device-signed entries.
- If a contact sees two different entries with the same sequence number, sending to that person pauses until a recovery-signed entry resolves it.
- Contacts are told when a person's devices change.
- Conflicts can also happen innocently, when two devices make changes while apart. The owner resolves either kind with the recovery key.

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

## Adding devices and contacts without a shared network

Planned for the next release. v0.1 needs both devices on one local network.

The enrollment steps in [protocol.md](protocol.md#enrollment) don't depend on the channel, so only the way messages travel changes.

| Method | How it works | Use |
|---|---|---|
| **QR code and Bluetooth** (preferred) | The QR code proves which device you're looking at; Bluetooth LE carries the messages | Adding devices and contacts in person, with no network |
| **Two-way QR** | Each device scans the other's screen | Fallback when Bluetooth is unavailable. Both need a camera; large messages need several codes |
| **UWB** | Confirms that the device is close, on hardware that has it | Extra check only |
| **Relay** | Messages travel through the relay; people compare the code over a call | Remote contacts; needs separate security review |

**Being nearby is never enough to create trust.** Signals can be relayed, and a stranger can stand close. Every method still needs a scan or a code comparison, and confirmation on both devices.

## Open questions

- How the contact list is backed up. The identity survives losing every device; the contact list does not yet.
- How contacts are verified when they can't meet in person.
- Whether personal identities need an optional second approval for enrollment.
