# 0014: ML-KEM with P-256 for secrets, ML-DSA alone for signatures

Date: 2026-12-31 · Status: accepted, not reviewed from outside

## Context

What somebody records today must stay secret when P-256 is broken, and the first public release shouldn't start with keys that have to be replaced ([plan](../plan.md#v050)). Keys have to stay in the Secure Enclave, which knows ML-KEM-768, ML-DSA-65 and P-256.

## Decision

- **Secrets** are sealed with HPKE and MLKEM768-P256. An attacker has to break both.
- **Signatures** are ML-DSA-65, without a second one next to it.
- **Everyone starts afresh.** Nothing of version 1 is read any more ([sizes and formats](../protocol.md#keys-and-sizes)).
- **The library for ML-DSA is `ml-dsa`** of RustCrypto, everywhere: in the core, the apps and the relay.
- **The library for ML-KEM is the one inside `hpke`,** which Bound used already. Its hybrid can't use keys in hardware, so a small module of ours joins the two results (`crates/bound-client/src/hybrid.rs`).

## Why `ml-dsa`

- It's the only one that fits all three places. `bound-domain` checks signatures, has no standard library, and is built for a bare ARM processor in CI.
- It's written in Rust without `unsafe`, by the same project as the libraries for P-256, SHA-2 and AES here, and under the same licenses.
- It gives what NIST's validation program expects for ML-DSA-65: all 25 keys, 6 signatures, and 15 right and wrong signatures. It also accepts signatures by CryptoKit, from software and from the Secure Enclave (`test-vectors/ml-dsa-65.json`).
- TLS between devices checks the same signatures with `aws-lc-rs`. So a mistake in one of the two would show in the tests.

## Consequences

- `ml-dsa` hasn't been audited, as its own README says. A mistake in checking could let a forged signature through. An update repairs that, which isn't true for secrets.
- Private signing keys are in hardware. In software there are only the recovery key, which is used rarely, and keys for drops.
- Keys, signatures and everything with them are larger, so some limits changed.
- If the draft of the hybrid changes before it's a standard, the format gets another suite number.

## Alternatives

- **`aws-lc-rs`:** tested more, and in the apps already for TLS. But it's C and assembly, needs the standard library, and would come into the relay's image next to `ring`. Two libraries for one thing would be two chances for a mistake.
- **`fips204` or `libcrux-ml-dsa`:** also Rust without the standard library. The first is a smaller project. The second is partly verified, but its version numbers say that it isn't finished.
- **ECDSA next to ML-DSA:** two sets of keys and two rules for every check, for something an update can repair.
- **Keys in hardware through the library:** `hpke` would need a way to call out to the platform for ML-KEM and P-256.
