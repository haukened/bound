# E17: Receiving from people

For v0.3. [Where it stands](README.md#where-v03-stands)

## E17-01 Approve a person's file
**As a** recipient **I want** to decide about every file from others **so that** nothing gets onto my device unasked.

M10 · Size M · Depends on: E14-04, E5-02, E11-01 · Spec: [receiving](../ux.md#receiving-from-a-person)

- Given a file from a person, then I see who it's from, the name, type and size, and nothing is saved until I choose **Save**.
- Given "Save automatically" is on, then files from people still ask.
- Given a picture, then its preview isn't decoded or shown until I tap it.
- Given I removed the person, or their device was removed, then their file isn't shown or can't be saved.

## E17-02 Accept on one of several devices
**As a** recipient **I want** to accept on whichever device I have at hand **so that** one gets the file and the others leave me alone.

M11 · Size L · Depends on: E17-01, E19-01, E4-06 · Spec: [claims](../protocol.md#files-for-a-person)

- Given a phone and a Mac, then both ask. When I accept on one, only that one downloads, and the other says which it is.
- Given the one that accepted loses its network for longer than its claim, then I can accept on the other.
- Given a device declines while another is getting the file, then the download goes on.
- Given one device declines and none has accepted, then the file is gone on all of them.
- Given a device was added after the file was sent, then it doesn't show the file.

## E17-03 Accept twice at the same moment
**As a** recipient **I want** no harm done if two devices accept at once **so that** I needn't think about it.

M11 · Size M · Depends on: E17-02, E15-03 · Spec: [decision 0011](../decisions/0011-one-device-takes-a-persons-file.md)

- Given two claims arrive at the relay together, then exactly one gets the file, in 1,000 tries.
- Given two devices accept directly from one sender, then one gets the file and the other is told.
- Given one takes it from the relay and the other directly from a sender without internet, then both copies are whole, and the sender sees "Delivered" once.
- Given the relay and direct route lead to the same device, then it saves one file.

## E17-04 Hear about it on my iPhone
**As a** recipient **I want** a notification for files from people **so that** I don't miss them.

M11 · Size M · Depends on: E17-02, E12-01 · Spec: [push](../relay.md#settings-for-people)

- Given a relay with push, then each of my iPhones that may receive says "From Sam", unless previews are hidden.
- Given Apple gets a push, then it has no name, person or drop in it.
- Given I've dealt with the file on another device, when I open the notification, then it says which.
- Given more than 10 files from one person in an hour, then the others wait without a notification.

## E17-05 Stop somebody who sends too much
**As a** recipient **I want** limits for each person **so that** nobody can fill my relay or my screen.

M11 · Size S · Depends on: E17-01, E19-02, E14-07 · Spec: [limits](../delivery.md#limits-for-people)

- Given 50 files from one person are waiting, then the next is refused and the sender sees why.
- Given one person's share is full, then others and my own devices can still send.
- Given I remove the person, then all their waiting files are gone at the relay and on every device that has heard.
