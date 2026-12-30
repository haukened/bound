# E15: People nearby

For v0.3. [Where it stands](README.md#where-v03-stands)

## E15-01 See people who are near
**As an** owner **I want** to see people I've added when they're near **so that** I can send to them directly.

M10 · Size L · Depends on: E14-01, E3-01 · Spec: [people nearby](../protocol.md#people-nearby), [decision 0008](../decisions/0008-recognizing-people-nearby.md)

- Given two people who added each other, with Bound open and near each other, then each sees the other within 2 seconds, 19 of 20.
- Given only one still has the other, then neither sees the other.
- Given a stranger who records everything for an hour, then nothing in it is the same after 15 minutes except what the system itself sends, and nothing names a person or device.
- Given owners with none and with 30 people, then their advertisements have the same length.
- Given a stranger connects, then the device closes the connection without showing its key.
- Given an own advertisement is played back, then the device doesn't connect to it.
- Given an own device with v0.2, then it still finds and is found by one with v0.3.

## E15-02 Not be seen
**As an** owner **I want** to turn this off **so that** nobody knows I'm around.

M10 · Size S · Depends on: E15-01 · Spec: [settings](../ux.md#settings)

- Given "Show me to people nearby" is off, then no person recognizes any of my advertisements, and my own devices still do.
- Given it's off on one device, then the others follow only if it's turned off there too, and the setting says "On this iPhone".

## E15-03 Send directly to a person
**As a** sender **I want** a file to go straight to somebody next to me **so that** we need no internet and no relay.

M10 · Size L · Depends on: E15-01, E16-01, E3-02, E17-01 · Spec: [files for a person](../protocol.md#files-for-a-person)

- Given two people nearby with internet off and no relay, when one sends and the other accepts, then the file arrives byte for byte.
- Given two iPhones without shared Wi-Fi, then it works too.
- Given the file isn't accepted yet, then only what the approval shows was transferred.
- Given the connection breaks, then it goes on where it stopped.
- Given a device that isn't in the person's log, then nothing is offered to it or accepted from it.
