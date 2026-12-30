# 0008: Recognizing people nearby

Date: 2026-12-30 · Status: proposed

## Context

Two people who added each other may see each other when they're near. Strangers must not be able to tell whose device it is, or follow it. Today a device advertises one name that only its owner's devices recognize ([LAN](../protocol.md#lan)).

## Decision

Each person has a separate random **nearby key** for each other person. A device keeps its one name, and adds a short tag for each person to the advertisement's TXT record. Only that person's devices can recompute the tag. The record always has 30, 60, 90 or 120 tags, and random bytes fill the unused ones. Tags and name change together every 15 minutes.

After recognizing a tag, both sides prove that they know its key before either shows a device key, as the owner's own devices do. Then TLS starts. The [protocol](../protocol.md#people-nearby) has the details.

## Consequences

- Removing a person works at once and offline: their tag is left out.
- A stranger sees that a device runs Bound, and in steps of 30 roughly how many people its owner has. Everyone with up to 30 looks alike.
- Someone could record an advertisement and play it back elsewhere within about 45 minutes. A contact's device then connects, and the attacker learns that somebody there knows somebody, but not who. The owner's own devices have the same limit today.
- Tags are HMAC-SHA-256 ([FIPS 198-1](https://csrc.nist.gov/pubs/fips/198-1/final)) cut to 8 bytes, with the `hmac` crate that Bound already uses. The idea is the one behind Bluetooth's private addresses, but this use is ours, so it needs outside review.
- A TXT record of up to about 1 KB must work between iPhones and Macs, also without shared Wi-Fi. P15 finds out.

## Alternatives

- **One key for all of an owner's people.** One tag would do. But after removing somebody, everyone else needs a new key before the removed person stops seeing the owner. That fails where it matters most.
- **One advertised name for each person.** Nothing new in the record, but strangers can count them, and it fills the network. It's the way out if P15 fails.
- **Bluetooth advertisements.** They would work in more places, but iOS limits them in the background, and Bound sends no files over Bluetooth. Later, perhaps.
- **Private set intersection.** It hides more, but needs a connection to every stranger nearby, and we know of no established standard to use.
