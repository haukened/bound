# 0001: Return slow work as effects

Date: 2026-12-28 · Status: accepted

## Context

Bound's rules should be shared across platforms and testable without devices. Ports and adapters gives us that, and usually means the core calls the network through a port and waits.

That doesn't work on iOS. The share extension starts an upload and is then terminated. iOS finishes the upload in another process and may launch the app hours later to report the result. No waiting call survives that.

## Decision

The core doesn't call or wait for slow work. It saves the new state together with a description of the work (an *effect*), and returns. The platform carries it out and reports the result as an event, possibly from another process.

Quick, local, unattended operations such as signing with a device key stay as ordinary ports.

## Consequences

- An upload can finish after the process that started it is gone.
- Lost receipts, crashes, late results and expiry can be tested in Rust with a simulated clock.
- New routes such as Wi-Fi Direct are new effect handlers. Transfer rules and policy stay in one place.
- Following one transfer means reading events and saved state, not a single function. Each transition is therefore logged locally with its transfer ID.
- Effects and results must be safe to repeat, and two processes may race. The rules are in [architecture.md](../architecture.md#rules).

## Alternatives

- **Async network port in Rust:** simpler to read, but can't survive the extension ending, and can't use iOS background uploads.
- **Transfer logic in each app:** natural on each platform, but the most error-prone rules would be written three or four times.
