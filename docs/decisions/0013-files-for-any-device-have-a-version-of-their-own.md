# 0013: Files for any of the owner's devices have a version of their own

Date: 2026-12-31 · Status: accepted

## Context

An owner can send a file without choosing a device. All the others ask, and the first on which the owner taps **Save** gets it. No device may save it by itself, also with "Save automatically" on.

The transfer format could already hold keys for several devices. But a device with v0.2 or v0.3 would open such a file, and with "Save automatically" on it would save it before the owner could choose.

## Decision

- **Such files have transfer version 3.** The version is signed, and says that every device has to ask.
- **Older devices never hear of them.** Nearby they're offered only with `bound/3`, and at the relay only to devices that ask with `any=1` ([protocol](../protocol.md#files-for-any-of-the-owners-devices)). Since v0.5 there are no older devices to think of: these files have a kind instead of a version, and nobody has to ask for them.
- **Who gets it** is decided as for a person's file ([0011](0011-one-device-takes-a-persons-file.md)): the first claim at the relay, or the first to accept nearby. Two may get it if the sending device can't reach the relay.
- **Decline** on one device ends the file on all, unless another is getting it.

## Consequences

- An older device shows nothing until it's updated. Then files that still wait appear. The app says which device needs the update.
- The relay needs an update too. With an older one, the app uploads nothing, says so, and sends the file directly once another device is near.
- If one slips through to an older device anyway, that device can't read it.
- The relay learns that several devices may take the file, and which one did.

## Alternatives

- **Version 1 with several keys.** Less work, but older devices would save the file unasked.
- **Leaving out older devices when sending.** Through a relay, the sender often can't know which version a device has.
- **The first device with "Save automatically" takes it.** Then the owner doesn't choose, and the file is wherever a device happened to be awake.
