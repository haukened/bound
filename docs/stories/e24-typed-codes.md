# E24: More reliable typed codes

For v0.4.0. The messages stay as they are. [Where it stands](README.md#where-v040-stands)

## E24-01 Show digits that nobody nearby uses
**As a** user **I want** my code to be told apart from others in the room **so that** two people can add devices at the same time.

M16 · Size S · Depends on: E1-10 · Spec: [typed codes](../protocol.md#with-a-typed-code)

- Given another device nearby shows a code that begins with 42, when I show one, then mine begins with something else.
- Given all 100 beginnings seem to be in use, then it's any of them, as today.
- Given Local Network is off or refused, or nothing answers, then my code still appears within a second.
- Given the six secret digits, then they're as random as before, and the first two still say nothing about them.

## E24-02 Go on to the right device
**As a** user **I want** Bound to find the device whose code I typed **so that** another one nearby doesn't stop me.

M16 · Size M · Depends on: E1-10, E1-11, P21 · Spec: [typed codes](../protocol.md#with-a-typed-code)

- Given two devices nearby begin with the same two digits, and the first to answer goes silent, closes or says that it's over, then Bound tries the other by itself, over Wi-Fi and Bluetooth.
- Given the right device was only slow, then Bound comes back to it with the same share, and it doesn't count as a second try there.
- Given a device answers with a wrong proof, then the attempt ends with "Wrong code", as today. Bound never checks more than one answer for each time the code is typed.
- Given that happened and there was another device, then typing the same code again tries that other one first.
- Given no device answers properly until the code runs out, then I read "Not added, another device answered" and what to do, and not just that it took too long.
- Given a v0.3 device shows the code, then all of this works with it.
- Given 1,000 random orders of answers, silences and lost connections, then a device is only added after a right answer, and at most one answer was checked each time.

## E24-03 Count wrong codes together
**As a** user **I want** a limit on wrong codes over time **so that** trying again and again doesn't give anybody more guesses.

M16 · Size S · Depends on: E24-02 · Spec: [typed codes](../protocol.md#with-a-typed-code)

- Given five wrong answers within an hour on the device where codes are typed, then it takes no typed code until the first is an hour old, and says so. A QR code still works.
- Given Bound is closed or the device restarted in between, then the count stays.
- Given the clock is changed meanwhile, then nobody has to wait longer than an hour.
- Given a device was added with a right code, then the count starts again.
- Given silence from a device, then it doesn't count, because nothing was checked.
- Given VoiceOver, then the message is read out when it appears.
