# 0008: Recognizing people nearby

Date: 2026-12-30 · Status: accepted · Prior work added 2026-12-31

## Context

Two people who added each other may see each other when they're near. Strangers must not be able to tell whose device it is, or follow it. Today a device advertises one name that only its owner's devices recognize ([LAN](../protocol.md#lan)).

## Decision

Each person has a separate random **nearby key** for each other person. A device keeps its one name, and adds a short tag for each person to the advertisement's TXT record. Only that person's devices can recompute the tag. The record always has 30, 60, 90 or 120 tags, and random bytes fill the unused ones. Tags and name change together every 15 minutes.

A device doesn't connect to everybody it recognizes. With more than 8 people near, it does so only for a file or for news, one person after another ([when to connect](../protocol.md#when-to-connect-to-people)).

After connecting, both sides prove that they know its key before either shows a device key, as the owner's own devices do. Then TLS starts. The [protocol](../protocol.md#people-nearby) has the details.

## Consequences

- Removing a person works at once and offline: their tag is left out.
- A stranger sees that a device runs Bound, and in steps of 30 roughly how many people its owner has. Everyone with up to 30 looks alike.
- Someone could record an advertisement and play it back elsewhere within about 45 minutes. A contact's device then connects, and the attacker learns that somebody there knows somebody, but not who. The owner's own devices have the same limit today.
- Tags are HMAC-SHA-256 ([FIPS 198-1](https://csrc.nist.gov/pubs/fips/198-1/final)) cut to 8 bytes, with the `hmac` crate that Bound already uses. The method is a published one with small changes, described under [prior work](#prior-work). The changes still need outside review.
- With more than 8 people near, somebody is shown as nearby because of their tag alone. A recorded advertisement can make them seem near for up to about 45 minutes. A file still goes only to whoever proves the key, and otherwise through the relay.
- A TXT record of up to about 1 KB must work between iPhones and Macs, also without shared Wi-Fi. P15 finds out.

## Prior work

This is a simple extension of [Privacy Extensions for DNS-SD](https://datatracker.ietf.org/doc/html/draft-ietf-dnssd-privacy-05) by Christian Huitema and Daniel Kaiser, a draft of the IETF's DNSSD working group. Its [first versions](https://datatracker.ietf.org/doc/html/draft-huitema-dnssd-privacy-01) are from 2016. The last is from 2018, and it expired without becoming a standard. The working group's requirements became [RFC 8882](https://www.rfc-editor.org/rfc/rfc8882.html).

What Bound does as the draft describes:

- Two devices that were paired share a key. A device advertises over DNS-SD, for each pairing, a proof that's a hash of a nonce and that key. Whoever has the key recognizes it, and to everyone else it looks random (section 2.2.1).
- The time goes into the proof, and a reader also accepts the periods before and after (2.2.2).
- The proof is cut short. A false match is rare and only costs a connection, because the real authentication comes afterwards (2.2.3).
- Then both sides prove that they know the key, and use TLS.

What's different here, each a small step from there:

| | The draft | Bound |
|---|---|---|
| **Where the proofs are** | One advertised instance for each pairing, so an observer can count them | Together in the TXT record of one instance |
| **How many there seem to be** | As many as there are | Filled up with random ones to a multiple of 30, in random order |
| **Hash** | SHA-256 of the nonce and the key, 6 bytes | HMAC-SHA-256 over a label, the advertiser's identity, the period and a random nonce, 8 bytes |
| **Nonce** | The time, so a reader can calculate all proofs in advance | Random for each name, and the time besides |
| **Keys** | One for each pair of devices | One for each direction between two people, shared by all of a person's devices |

Identifiers that change, and that only the holder of a key can recognize, are older still. Bluetooth has them as resolvable private addresses.

### Variants

Other ways to build the same, written down for whoever works on this later. Bound does none of them today.

- **Shorter tags,** such as 4 bytes, with room for twice as many people. There are more false matches, which the proofs catch.
- **Taking turns.** With more people than fit, the tags are split into groups, and the device advertises one group after another for a few seconds each. It's enough if one of the two sides recognizes the other.
- **Tags that only depend on the time,** as in the draft. A reader calculates them once for each period and looks each one up in a table, however many strangers are near.
- **A compact set,** such as a Bloom filter, in place of a list of tags.
- **Exchanging the tags over a connection,** when there are too many to advertise.

## Alternatives

- **One key for all of an owner's people.** One tag would do. But after removing somebody, everyone else needs a new key before the removed person stops seeing the owner. That fails where it matters most.
- **One advertised name for each person,** as in the draft above. Nothing new in the record, but strangers can count them, and it fills the network. It's the way out if P15 fails.
- **Bluetooth advertisements.** They would work in more places, but iOS limits them in the background, and Bound sends no files over Bluetooth. Later, perhaps.
- **Private set intersection.** It hides more, but needs a connection to every stranger nearby, and we know of no established standard to use.
