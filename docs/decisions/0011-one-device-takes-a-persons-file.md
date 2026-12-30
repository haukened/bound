# 0011: One device takes a file, and two may when they're apart

Date: 2026-12-30 · Status: accepted

## Context

A file for a person can be accepted on any of their devices, and one gets it. Two devices can accept at the same moment. They may not be able to reach each other or the relay.

## Decision

Whoever hands out the file decides, and takes the first to ask:

- **At the relay,** the first claim wins, as it already does. Others hear which device has it. If the claim lapses, any of them can accept again.
- **Directly,** the sending device gives a file to the first device that accepts it, and tells the others that it's taken.
- **Both ways at once,** when the sender can't reach the relay, two of the recipient's devices can each get a copy. Bound allows that. Both save the file, and both receipts are valid. The sender shows "Delivered" once.

A decline counts only while no device has accepted. "Delivered" always replaces "Declined", because the file was saved.

## Consequences

- Nobody loses a file, and nobody waits for a device that's switched off.
- At worst there's one more copy on the recipient's own devices.
- Today a relay takes a decline from any device the file is for, even while another is getting it, and an app never changes "Declined" to "Delivered". Both have to change for files with several devices.

## Alternatives

- **Ask all the recipient's devices first.** That can't work when one is off.
- **The sender, or the recipient beforehand, picks one device.** There'd never be two, but the file waits for the wrong device, and the sender would have to know the other's devices.
