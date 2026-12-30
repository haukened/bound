# Transports

Status: draft

## LAN and relay

| Route | Used when | Sender must stay reachable? |
|---|---|---|
| LAN | The destination is found on the local network | Yes, until delivered |
| Relay | The destination isn't found and relay use is allowed | Only until **Stored** |
| Outbox | Neither works, or policy forbids the relay | Yes, and Bound must be opened again; the app shows why |

### Choosing a route

1. **Check policy first.** If this sender and destination aren't allowed, stop. No route is tried.
2. Look for the destination on the LAN for up to 2 seconds. An iPhone and a Mac that are close to each other don't need a shared network, only Wi-Fi turned on: Apple's Network framework can link them directly.
3. If found, transfer directly with the share sheet or app open.
4. Otherwise, if the relay is allowed, hand the missing parts of the transfer file to the system for background upload. This happens while Bound is on screen, or as it leaves, because iOS puts off uploads that start later.
5. If the relay is allowed, step 3 also schedules a background upload of the **same file and transfer ID**, starting 2 minutes later. It is cancelled when the LAN receipt arrives. If the user closes the share sheet or the LAN transfer breaks, delivery continues without the app. If both arrive, the receiver keeps one.
6. If there is no relay, or it isn't allowed, keep the transfer in the outbox.

A LAN transfer needs the sending app to keep running. Without a relay, closing the share sheet pauses the transfer, and iOS won't let Bound look for the Mac in the background. The user must open Bound near the Mac to continue.

The same is true the other way round. A Mac can send directly only while Bound is open on the iPhone. Otherwise the file goes through the relay, and [push](relay.md#push) tells the phone.

A blocked transfer must never move to another route. Policy is checked again before every route change and by the receiver.

### Routes to a person

> **Proposed for v0.3, not approved.** Nothing here is built, and it changes nothing for v0.1 and v0.2.

The order is the same: policy, then direct, then relay, then the outbox. The differences:

- "The destination" is any device of that person. If several are near, the file is offered to all, and the first to accept gets it.
- The relay is the recipient's. The policy for relay use counts on both sides.
- Without a relay on the recipient's side, both apps must be open near each other. On a Mac, the menu bar is enough.
- Two iPhones that aren't on the same Wi-Fi should reach each other as an iPhone and a Mac do. **That's unproven** (P16 in [plan.md](plan.md#v03-prototypes)).
- If a device is near but its owner doesn't answer, the upload to the relay still starts after 2 minutes.

## Later: offline without a shared network

Only the iPhone ↔ Mac row is in v0.1. The iPhone ↔ Android row is prototyped in M0 so the protocol doesn't become Apple-only.

| Pair | Candidate path | Confidence |
|---|---|---|
| iPhone ↔ Mac | Apple peer-to-peer Wi-Fi through Network framework | High: [documented by Apple](https://developer.apple.com/documentation/technotes/tn3111-ios-wifi-api-overview), Apple devices only. It worked on 2026-12-29 between an iPhone and a Mac, after the iPhone left the shared Wi-Fi |
| Android ↔ Android | Wi-Fi Direct or Wi-Fi Aware | Assumption |
| Android ↔ Windows | Wi-Fi Direct | Assumption |
| iPhone or Mac ↔ Android or Windows | BLE handshake, then join a temporary network hosted by the Android or Windows device | Assumption; the user sees a system prompt to join |
| iPhone ↔ Android | Wi-Fi Aware | Low: [reported as not working](https://p.codekk.com/detail/typescript/mahdidavoodi7/react-native-wifi-aware) by one library author |

- **Wi-Fi Aware** is on [iOS and iPadOS 26](https://developer.apple.com/documentation/wifiaware), iPhone 12 and later. Native macOS isn't listed. Apple's developer terms [reportedly](https://phillipshoemaker.substack.com/p/dpla-337g-wi-fi-aware) forbid storing data received this way on a remote service. Read the original agreement before using it.
- **UWB** measures distance and direction; it doesn't carry files. It may later help pick a nearby device.
- **BLE** is suitable for discovery and handshakes, and too slow for large files.

Every future route carries the same transfer file and receipts.
