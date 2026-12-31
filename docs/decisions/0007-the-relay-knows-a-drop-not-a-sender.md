# 0007: The relay knows a drop, not who sends

Date: 2026-12-30 · Status: accepted

## Context

A relay has to refuse strangers and stop one person from filling it. In v0.1 it does that by checking the sender against the recipient's own device list. Doing the same for other people would give each relay a list of its owner's contacts, with their devices.

## Decision

For each person, the recipient's device makes a **drop** at its relay: an ML-DSA-65 signing key made for this one pair of people. The relay stores the public half and counts what arrives under it. The private half goes to the other person, encrypted, and all of that person's devices use it.

- Uploads and questions about them are signed with the drop's key. The relay sees a drop's ID, which is the hash of its key, and nothing that names a person or device.
- Who really sent the file is inside the encryption, signed by the sending device. Only the recipient's devices can check it.
- Removing a person deletes the drop. That ends their uploads and their waiting files at once.
- A transfer to a person has version 2 of the [preamble](../protocol.md#files-for-a-person), with the drop's ID instead of the sending device's. Transfers between an owner's devices don't change.

## Consequences

- The relay still learns how many drops an owner has, which files came through the same one, their sizes and times, and network addresses. If both people use the same relay, its operator can match addresses and times. [relay.md](../relay.md#what-the-relay-learns-about-people) has the full list.
- Someone who gets a drop's key, such as a thief with one of the sender's devices, can fill that person's share of the storage. They can't make a file that's shown, because it must also be signed by one of the sender's active devices.
- The relay's records change little. A drop's ID is 32 bytes long, like a device's, and takes its place.
- The building blocks are the ones that Bound has: ML-DSA-65 (FIPS 204, ECDSA before v0.5), and HPKE (RFC 9180). How they're combined is ours, so it needs outside review.

## Alternatives

- **Tell the relay who the contacts are.** Simplest, at about one story less, and it could also check removed devices. But whoever gets the relay's database gets the owner's contacts.
- **Tokens that can't be linked**, as in Privacy Pass ([RFC 9576](https://www.rfc-editor.org/rfc/rfc9576) to [9578](https://www.rfc-editor.org/rfc/rfc9578)). Not even two uploads by the same person could be linked. But a limit for each person and stopping one person get hard, tokens must be fetched ahead, and network addresses give much of it away anyway. It would be the largest part of v0.3.
