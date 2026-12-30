# 0006: Files for another person wait at that person's relay

Date: 2026-12-30 · Status: accepted

## Context

Two people often have different relays, or only one of them has any. A file for somebody who isn't nearby has to wait somewhere, and somebody's storage pays for it.

## Decision

- The sender's app uploads straight to the **recipient's** relay, as [delivery.md](../delivery.md#model) already says. Relays never talk to each other, and there's no central directory.
- The relay's address and the right to upload come from the recipient when the two people add each other. A stranger never gets either.
- What waits counts against the **recipient's** storage, within a share for each person and one for all people together. So nobody can use up the room for the owner's own files.
- If the recipient has no relay, the file goes only when the two are near each other, even if the sender has a relay.

## Consequences

- One person's relay is enough for that person to receive from everyone.
- Files reach a relay before their recipient approves them. Nothing reaches a device before that, except what the approval shows. This keeps the decision of 2026-12-28, without which a sender couldn't go offline.
- The operator of the recipient's relay sees the sender's network address. With self-hosted relays, that's often the recipient.
- Apps connect to addresses that other people gave them. They use only HTTPS and follow no redirects, and the person's screen shows the address.
- The recipient's relay must be updated to v0.3. The sender's doesn't matter for this.

## Alternatives

- **The sender's relay keeps the file, and the recipient fetches it.** It would help recipients without a relay. But their apps would have to ask every such relay again and again, each of them would see when the recipient is online, and push couldn't work. It could be added later without changing the rest. It adds about one more large story and a second receiving path to test.
- **Relays pass files to each other.** The sender's address would stay hidden from the other relay. But both must be online and updated, files are stored twice, and relays would make connections to addresses that strangers choose.
- **A shared public relay.** Someone would have to run and pay for it, and it would see everybody.
