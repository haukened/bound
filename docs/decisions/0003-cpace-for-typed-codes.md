# 0003: CPace for typed codes, on top of the P-256 library

Date: 2026-12-29 · Status: proposed

## Context

A typed code has only six secret digits, so both devices need a password-authenticated key exchange. The choice was between SPAKE2 ([RFC 9382](https://www.rfc-editor.org/rfc/rfc9382)) and CPace. We planned to pick whichever has a reviewed Rust library. We found no review of any of them:

| Library | Problem |
|---|---|
| `spake2` | Only supports another curve |
| `pakery-cpace`, `pakery-spake2` | New, from a single author |

## Decision

Use CPace with P-256, in a small module of our own (`crates/bound-client/src/cpace.rs`). The `p256` crate does all curve work, including turning the code into a curve point. The module only puts the draft's steps in order, and a test checks the generator, shares, shared secret and key against the draft's official values.

CPace won the IETF research group's PAKE selection, has a suite for the curve we already use, and needs no fixed constants that someone must have generated honestly.

## Consequences

- No new unreviewed dependency, but about 100 lines of our own protocol code. It must be part of the security review before public release (E9).
- CPace is still a draft in the final stage before becoming an RFC. If the RFC differs, we change to match it before release.
- The typing device can have a run with several devices nearby at once, each with its own scalar and session ID. A share says nothing about the code. Only checking an answer does, so it does that once for each time the code is typed, and waits 10 seconds after a wrong one. A limit on wrong codes over time was built first and dropped: it could lock the owner out, also because of somebody else nearby, and a person gives up long before the guesses add up.
- If a reviewed library appears, it can replace the module without changing the protocol.

- P-256 may be broken one day, and then a recording of the exchange would show the code and the channel's keys. So both devices agree on a second secret with ML-KEM-768 inside the channel, before they say anything ([protocol](../protocol.md#ml-kem-inside-the-channel)). CPace only has to hold at that moment.

## Alternatives

- **SPAKE2:** already an RFC, but depends on fixed constants, and has no better library for P-256.
- **A longer code with a simple key derivation:** someone recording the exchange could try every code offline, so it would need to be far too long to type.
