# E8: Policy

## E8-01 Turn off relay use
**As an** owner **I want** to keep a device LAN-only **so that** its files never leave my network.

M3 · Size S · Depends on: E1-04, E7-02 · Spec: [routes](../transports.md#choosing-a-route)

- Given relay use is off for a device, then nothing is uploaded from it or addressed to it through the relay.
- Given its destination isn't nearby, then the transfer waits and says why.

## E8-02 Set allowed directions
**As an** owner **I want** a device to only send or only receive **so that** a work Mac can receive photos but not send files out.

M3 · Size M · Depends on: E1-04 · Spec: [log entries](../identity.md#log-entries)

- Given the Mac is receive-only, then Bound offers no way to send from it.
- Given a modified app on the Mac tries to send anyway, then receiving devices and the relay refuse it.
- Given a restricted device, then it can't change any device or policy, even after a presence check.
- Given I change the policy from an unrestricted device, then the presence check is required and other devices follow it once synced.

## E8-03 Enforce policy on every route
**As an** owner **I want** a blocked transfer to stay blocked **so that** changing networks isn't a loophole.

M3 · Size M · Depends on: E8-01, E8-02 · Spec: [routes](../transports.md#choosing-a-route)

- Given a blocked transfer, then LAN, relay, retry and fallback all refuse it.
- Given policy changes while a transfer is queued, then it's checked again before sending.
- Given the sender has an old policy, then the receiver still refuses.
