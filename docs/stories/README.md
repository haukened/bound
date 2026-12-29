# User stories for v0.1

Index of the epic files. Each story has acceptance criteria that include at least one failure case.

**Sizes:** S is a focused change, M spans a few parts, L is the largest allowed before splitting. They are relative, not time estimates.

**Done means:** every criterion has an automated test, or a written manual test where real devices are needed; specs are updated; wording matches [ux.md](../ux.md).

## M1 (12 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E1-01](e1-identity.md) | Create an identity | M | E9-04 |
| [E1-02](e1-identity.md) | Save the recovery key | M | E1-01 |
| [E1-03](e1-identity.md) | Add a second device by QR | L | E1-01 |
| [E1-04](e1-identity.md) | See my devices | S | E1-03 |
| [E1-05](e1-identity.md) | Remove a device | M | E1-04 |
| [E1-07](e1-identity.md) | Resolve a device-list conflict | M | E1-02, E1-05 |
| [E1-08](e1-identity.md) | Replace my recovery key | M | E1-02, E1-05 |
| [E1-10](e1-identity.md) | Add a device by typing a code | M | E1-03 |
| [E1-11](e1-identity.md) | Add a device over Bluetooth | L | E1-03, E1-10 |
| [E3-01](e3-lan.md) | Find my devices privately | M | E1-03 |
| [E9-04](e9-release.md) | Share protocol test vectors | M | none |
| [E9-07](e9-release.md) | Keep the core free of I/O and storage replaceable | M | none |

## M2 (17 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E2-01](e2-sending.md) | Share to Bound | M | E1-03 |
| [E2-02](e2-sending.md) | Choose a device | S | E2-01 |
| [E2-03](e2-sending.md) | See details before sending | S | E2-02 |
| [E2-04](e2-sending.md) | Encrypt without altering the file | L | E1-01, E9-04 |
| [E2-05](e2-sending.md) | Manage the outbox | M | E2-04, E6-01 |
| [E2-08](e2-sending.md) | Send from the app | M | E2-01, E2-02 |
| [E3-02](e3-lan.md) | Transfer directly | L | E1-03, E2-04, E3-01 |
| [E3-03](e3-lan.md) | Work with no internet and no relay | S | E3-02 |
| [E3-04](e3-lan.md) | Resume an interrupted transfer | M | E3-02 |
| [E5-01](e5-receiving.md) | Choose an inbox folder | S | E1-01 |
| [E5-02](e5-receiving.md) | Accept or decline | M | E3-02, E5-01 |
| [E5-03](e5-receiving.md) | Save automatically | S | E5-02 |
| [E5-04](e5-receiving.md) | Verify before saving | M | E3-02 |
| [E5-05](e5-receiving.md) | Handle names and content safely | M | E5-04 |
| [E5-06](e5-receiving.md) | Start at login | S | E5-01 |
| [E6-01](e6-status.md) | Understand transfer states | M | E2-01 |
| [E6-02](e6-status.md) | Get a trustworthy delivery receipt | M | E3-02, E5-04 |

## M3 (20 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E1-06](e1-identity.md) | Recover after losing every device | L | E1-02, E1-05, E7-02 |
| [E1-09](e1-identity.md) | Move to a new phone | S | E1-03, E1-06 |
| [E2-06](e2-sending.md) | Cancel a transfer | M | E2-05, E4-02 |
| [E2-07](e2-sending.md) | Control cellular use | S | E4-01 |
| [E3-05](e3-lan.md) | Fall back to the relay | M | E3-04, E4-01, E8-03 |
| [E4-01](e4-relay-delivery.md) | Upload in the background | L | E2-04, E7-02 |
| [E4-02](e4-relay-delivery.md) | Know when it's safe to go offline | M | E4-01, E6-01 |
| [E4-03](e4-relay-delivery.md) | Retrieve when the Mac wakes | M | E4-02, E5-01, E5-06 |
| [E4-05](e4-relay-delivery.md) | Expire undelivered files | M | E4-02 |
| [E4-06](e4-relay-delivery.md) | Never save duplicates | M | E4-03, E6-02 |
| [E6-03](e6-status.md) | Be notified | S | E4-02, E5-02, E6-01 |
| [E6-04](e6-status.md) | Understand undelivered files | S | E2-05, E4-05 |
| [E7-01](e7-relay.md) | Deploy the relay | M | E9-04 |
| [E7-02](e7-relay.md) | Connect my identity | M | E1-02, E7-01 |
| [E7-03](e7-relay.md) | Stay within storage limits | M | E4-01 |
| [E7-04](e7-relay.md) | Log safely and usefully | M | E7-01 |
| [E7-08](e7-relay.md) | See the relay's state and storage | M | E7-01, E7-03 |
| [E8-01](e8-policy.md) | Turn off relay use | S | E1-04, E7-02 |
| [E8-02](e8-policy.md) | Set allowed directions | M | E1-04 |
| [E8-03](e8-policy.md) | Enforce policy on every route | M | E8-01, E8-02 |

## M4 (9 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E7-05](e7-relay.md) | Back up and restore | M | E7-02 |
| [E7-06](e7-relay.md) | Upgrade safely | S | E7-05 |
| [E7-07](e7-relay.md) | Remove an identity or relay | S | E7-02 |
| [E9-01](e9-release.md) | Install signed apps | M | E4-03 |
| [E9-02](e9-release.md) | Verify the relay image | S | E7-01 |
| [E9-03](e9-release.md) | Use Bound with assistive technology | M | E1-06, E2-05, E5-02 |
| [E9-05](e9-release.md) | Prove the relay can't read files | M | E4-06, E7-04 |
| [E9-06](e9-release.md) | Complete a security review | L | E1-06, E3-05, E4-06, E8-03, E9-05 |
| [E9-08](e9-release.md) | Share a debug log with a bug report | M | E3-02, E4-03 |

## Template

```
## E0-00 Title
**As a** … **I want** … **so that** …

M0 · Size S · Depends on: none · Spec: [name](../file.md#section)

- Given …, when …, then …
- Given (a failure case) …, then …
```
