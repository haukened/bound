# 0009: Keep the list of people outside the identity log

Date: 2026-12-30 · Status: accepted

## Context

All of an owner's devices need the same list of people, also when changes are made while they're apart. It should survive losing every device. The identity log already does both for devices.

## Decision

The list is a separate record that the owner's devices merge. It's encrypted with a key that comes from the newest [owner secret](../protocol.md#identity-log), exchanged directly between v0.3 devices, and kept by the relay as one block it can't read.

- Each person has two parts with a counter each: whether they're added or removed, and their details. The higher counter wins. If both are equal, removed wins over added.
- Adding a person is signed with a device's admin key, so it needs Face ID, Touch ID or the passcode. Devices with a limit can't change the list.
- The recovery key can open every owner secret. So with a relay, recovery brings the people back too. Without a relay, the list is lost with the last device, like the identity itself.

## Consequences

- v0.1 and v0.2 devices keep working, because the log doesn't change. They reject any log with an unknown type of entry, so a new type would cut them off from later removals.
- Other people get a copy of the log. A list inside it would show them everyone the owner knows, or at least how many.
- The relay learns when the list changes and its rough size, in steps of 64 KiB.
- Changes made apart never cause a conflict that needs the recovery key. The price is that one of two different names for the same person is dropped.
- Encryption is AES-256-GCM with keys from HKDF-SHA256 (RFC 5869), as for device names. No new library.

## Alternatives

- **Entries in the log.** One mechanism instead of two, but it breaks both points above.
- **iCloud.** It wouldn't work for Android and Windows, and would tie the list to an Apple account.
- **MLS** ([RFC 9420](https://www.rfc-editor.org/rfc/rfc9420)) for keys between people's devices. It's made for groups, and needs a service that puts messages in order. Worth another look if groups are ever added.
