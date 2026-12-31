# 0004: TLS for direct connections runs in the shared core

Date: 2026-12-29 · Status: proposed

> From v0.5, the hybrid of X25519 and ML-KEM-768 is required, and the signing keys are ML-DSA-65 ([0014](0014-hybrid-secrets-native-signatures.md)).

## Context

Direct connections between an owner's devices use mutual TLS 1.3. The first plan was to use each platform's own TLS, with self-signed certificates. Building it showed three problems:

- Before TLS starts, both sides must prove that they know the owner's secret, because TLS shows each side's permanent key. Apple's Network framework can't start TLS on a connection that already carried other messages.
- Each platform would need its own code to make certificates, check them and connect them to hardware keys. These are easy to get wrong, and hard to test together.
- Certificates would only wrap a key that the identity log already vouches for.

## Decision

A new crate, `bound-lan`, runs the greeting and TLS with [rustls](https://github.com/rustls/rustls) and its `aws-lc-rs` cryptography. The platform only finds devices and carries bytes over TCP. The crate does no I/O itself.

- Devices show plain public keys ([RFC 7250](https://www.rfc-editor.org/rfc/rfc7250)), not certificates.
- The signing key stays in secure hardware. The core asks the platform for each signature.
- The only key exchange is the hybrid of X25519 and ML-KEM-768, so recorded traffic stays private even if quantum computers break elliptic curves.
- Keys and signatures are ML-DSA-65, from v0.5. `rustls` can use such keys without certificates, so no proof of our own is needed.

## Consequences

- iPhone, Mac, Android and Windows behave the same, and tests run both sides without a network.
- The apps carry their own TLS library, so its security fixes must be shipped as app updates.
- `aws-lc-rs` contains C and assembly, so builds need a C compiler for each target.
- Of the crates in the apps, only `bound-lan` may use `rustls`. The relay also uses it, [to reach Apple](0005-push-in-the-relay.md). It could be replaced without changing the client.

## Alternatives

- **Each platform's TLS:** rejected for the reasons above.
- **rustls with `ring`:** a smaller build, but no post-quantum key exchange.
- **QUIC:** also needs TLS and proof before it. Its gains, such as many streams and changing networks, matter little for one transfer at a time on a local network.
- **Noise or our own channel:** less reviewed in practice than TLS, and more of our own protocol code.
