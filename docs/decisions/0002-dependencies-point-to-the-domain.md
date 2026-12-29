# 0002: Dependencies point to the domain, and storage is replaceable

Date: 2026-12-29 · Status: proposed

## Context

[Decision 0001](0001-effects-for-slow-work.md) keeps slow work out of the core. Three gaps remained:

- Wire formats and the domain's own types shared one crate, so a protocol change could leak into the rules.
- SQLite was named as the storage, with nothing to stop its details spreading.
- "No I/O" was a statement, not something the build enforces.

## Decision

- **Every dependency points inward.** The domain depends on no other Bound crate. Application crates define the ports they need, and adapters depend on the application, never the reverse.
- **`bound-wire` is the anti-corruption layer.** It is the only code that turns bytes from outside into domain types, and domain types into bytes.
- **Storage is a port.** SQLite and local disk are the first adapters. Each lives in one place and must pass the same contract tests as any replacement.
- **The build enforces this.** `bound-domain`, `bound-wire` and `bound-client` are `no_std`. CI checks the dependency table and blocks direct I/O in `bound-relay-core`.

## Consequences

- Replacing SQLite or the disk means writing one adapter and passing its contract tests. No rule, use case or app screen changes.
- Stored data still needs moving. A new adapter doesn't migrate an existing installation by itself.
- There are more crates, and some mapping code between stored, sent and domain types.
- Ports describe what Bound needs ("save this transfer and its effects together"), not what a database offers. Features of one database can't be used from outside its adapter.

## Alternatives

- **A general repository per table:** familiar, but saving state and effects together would then need transactions in the core.
- **A fully I/O-free client:** purer, but every 1 MiB chunk would become an effect crossing between Rust and the app.
- **Modules instead of crates:** less ceremony, but the compiler wouldn't enforce the direction.
