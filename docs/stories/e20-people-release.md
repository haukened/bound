# E20: Ready for other people

For v0.3. [Where it stands](README.md#where-v03-stands)

## E20-01 Keep older versions working
**As an** owner **I want** to update one device at a time **so that** nothing breaks meanwhile.

M12 · Size M · Depends on: E15-03, E17-02, E19-03 · Spec: [old and new](../protocol.md#old-and-new-versions-together)

- Given released v0.2 apps and relays, then every test between own devices passes with v0.3 on either side, directly and through the relay.
- Given a v0.2 relay, then people nearby work, and the app says that the relay needs an update.
- Given an own device with v0.2, then files from people skip it and nothing on it fails.
- Given the databases of a v0.2 app and relay with waiting files, then after the update everything is still there.
- Given an older version opens a newer database, then it refuses and changes nothing.

## E20-02 Share test vectors for people
**As a** developer **I want** fixed examples **so that** another implementation can be checked.

M9 · Size M · Depends on: E9-04 · Spec: [people](../protocol.md#people)

- Given vectors for adding, notes, the list and its merging, tags, version 2 of the transfer and drop requests, then the code matches them, valid and invalid.
- Given each milestone, then its vectors exist before the apps use the format.

## E20-03 Say that v0.3 is experimental
**As a** user **I want** to know that nobody outside the project has checked this **so that** I can decide what to send with it.

M12 · Size M · Depends on: E18-04, E19-04, E20-01 · Spec: [new uses](../protocol.md#new-uses-of-cryptography)

- Given each row of that table, then the project has gone through it itself, in writing, and every critical and high finding is fixed before public release.
- Given nobody outside the project has reviewed it, then the release notes and the help say "Experimental", and what that means in one sentence. The screens for adding a person said it too until 0.3.0 beta 4.
- Given the README and the threat model, then neither calls v0.3 secure without saying that.

## E20-04 Have the new cryptography reviewed
**As a** user **I want** somebody independent to look at it **so that** I can rely on it with other people's files.

After M12 · Size L · Depends on: E9-06, E20-02 · Spec: [new uses](../protocol.md#new-uses-of-cryptography)

- Given each row of that table, then the review says whether it's sound.
- Given a critical or high finding, then it's fixed, checked again and released before any new feature.
- Given the review is done and its findings are fixed, then the label "Experimental" goes.
