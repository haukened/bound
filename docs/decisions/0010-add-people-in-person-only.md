# 0010: v0.3 adds people in person only

Date: 2026-12-30 · Status: accepted

## Context

Somebody far away can't scan a code. Adding them needs a way to meet through a server, and a way to be sure that nobody sits in between.

## Decision

In v0.3, two people add each other only when their devices are near, over Wi-Fi or Bluetooth, also with no internet. It uses the channel that adds devices, with a code of its own purpose. Both people approve. Once added, they can send from anywhere, if the recipient has a relay.

## Consequences

- There are no links or invitations that could be faked, forwarded or posted.
- Nobody can ask to be added from afar, so there's no spam.
- People who live apart can't use v0.3 with each other until they meet once.

## Alternatives

- **Remote adding with a code compared over a call.** It needs a meeting place on a relay that people who aren't known yet can reach, a comparison code that's bound to both identities, and screens that make people really compare. It's one or two large stories, and shouldn't ship without outside review. It suits v0.4, and nothing in v0.3 stands in its way.
- **An invitation link.** Easy, but whoever controls the channel that carries it can replace it, and nobody would notice.
- **Introduction by a common contact.** Trust would pass from person to person, which is hard to explain and hard to take back.
