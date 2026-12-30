# E16: Sending to people

For v0.3. [Where it stands](README.md#where-v03-stands)

## E16-01 Choose a person
**As a** sender **I want** people in "Send to" **so that** sending to them is like sending to my own devices.

M10 · Size S · Depends on: E14-04, E2-02 · Spec: [sending](../ux.md#sending-to-a-person)

- Given people and devices, then both are in the share sheet, on the iPhone's Home and on the Mac, and I can choose one.
- Given a person has several devices, then I see one entry and no devices.
- Given sending to somebody is paused, then I can't choose them and see why.
- Given this device may not send, then people aren't offered.

## E16-02 Send through their relay
**As a** sender **I want** my file to wait at the other person's relay **so that** I can put my phone away.

M11 · Size L · Depends on: E16-01, E19-01, E4-01 · Spec: [sending to people](../delivery.md#sending-to-people), [decision 0006](../decisions/0006-files-wait-at-the-recipients-relay.md)

- Given the other person has a relay and I have none, when I send and close the share sheet, then the file gets there and I see "Sent".
- Given we have different relays, then mine isn't contacted for this file.
- Given a device of theirs was removed, then the file key isn't wrapped for it once I've heard, and before that their relay doesn't give it the file.
- Given my own new device sends the first time, then the recipient hears of the device first, and the file shows.
- Given a file that names another sender than the person who has the drop, then it isn't shown.
- Given their relay redirects or has no valid certificate, then nothing is sent.

## E16-03 Know what became of it
**As a** sender **I want** honest states **so that** I know when it arrived.

M11 · Size M · Depends on: E16-02, E6-02 · Spec: [receipts](../protocol.md#receipts)

- Given any device of theirs saved the file, then I see "Delivered" and no device name.
- Given the relay claims that it was delivered without a valid receipt, then I don't see "Delivered".
- Given one device declined and another saved it, then I see "Delivered".
- Given I cancel before anyone accepted, then it's gone from their relay. Given somebody has, then I'm told that it's too late.
- Given nothing of mine is on its way, then my app contacts their relay at most once a day.

## E16-04 Send to somebody without a relay
**As a** sender **I want** to be told when we have to be near each other **so that** I don't wait in vain.

M11 · Size S · Depends on: E16-02, E15-03 · Spec: [sending](../ux.md#sending-to-a-person)

- Given the other person has no relay and isn't near, then I'm told before I send, and the file waits here until it expires.
- Given they come near while Bound is open on both, then it's offered without my doing anything.
- Given they add a relay later and my app has heard of it, then the file goes there.
