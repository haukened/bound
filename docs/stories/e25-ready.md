# E25: Ready for v0.4.0

For v0.4.0. [Where it stands](README.md#where-v040-stands)

## E25-01 Keep older versions working
**As an** owner **I want** to update one device at a time **so that** nothing breaks meanwhile.

M16 · Size M · Depends on: E22-05, E23-04, E24-02 · Spec: [old and new](../protocol.md#files-for-any-of-the-owners-devices)

- Given the released v0.2 and v0.3 apps and relays, then every test between own devices passes with v0.4 on either side, directly and through a relay. For v0.3, so does every test between people.
- Given a folder goes to a v0.2 or v0.3 device, then it saves "Holiday.zip", which Finder and Files open as P19 found.
- Given a file for any device, a v0.2 or v0.3 Mac with "Save automatically" on and a v0.4 iPhone, then the Mac neither shows nor saves it, no connection breaks, and the iPhone asks. After the Mac's update, it asks too.
- Given the databases of a v0.2 and a v0.3 app with files waiting, sent and half received, then after the update everything is there.
- Given an older version opens a v0.4 database, then it refuses and changes nothing.
- Given the update of the database is interrupted, then the next start finishes it or begins again.

## E25-02 Say what's true
**As a** user **I want** the documents and tests to match v0.4 **so that** I don't have to take it on trust.

M16 · Size S · Depends on: E22-05, E23-05, E24-03, E19-04 · Spec: [threat model](../threat-model.md)

- Given marked names of a folder and of the files in it, then a search finds none of them in what a relay stores or logs. A marker planted on purpose is found.
- Given the help, then it says what a folder carries and what it leaves out, how it arrives on an older version, what macOS does with apps and tools from it, that old devices don't show files for any device, and that the relay should be updated first.
- Given the threat model, the protocol, the delivery and the screens, then each says what v0.4 does, and none still says that no folder can be sent.
- Given nobody outside the project has reviewed it, then everything that E20-03 names still says "Experimental".
- Given a critical or high finding by the outside review or by our own, then it's fixed and released before v0.4 is.

## E25-03 Use the new screens with assistive technology
**As a** person using assistive technology **I want** the new screens to work for me **so that** I can use them independently.

M16 · Size S · Depends on: E22-05, E23-05, E24-03, E9-03 · Spec: [accessibility](../ux.md#accessibility)

- Given VoiceOver, then I can send a folder, hear what's left out and why no person can be chosen, choose any of my devices, and answer on one.
- Given the largest text size, on an iPhone and on the Mac, then no name, state or button is cut off.
- Given only a keyboard on the Mac, then all of it can be reached.
- Given a state that has a color, then it also has text.
- Given Reduce Motion, then nothing new moves.
