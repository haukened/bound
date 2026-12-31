# E14: People

For v0.3. [Where it stands](README.md#where-v03-stands)

## E14-01 Add a person with a code
**As an** owner **I want** to add a friend by scanning a code **so that** we can send each other files.

M9 · Size L · Depends on: E1-03, E9-04 · Spec: [messages](../protocol.md#messages-for-adding-a-person), [screens](../ux.md#adding)

- Given two people with Bound and no internet, when one scans the other's code and both approve, then each has the other in People.
- Given either declines, or doesn't pass the presence check, then neither keeps anything.
- Given somebody presents another person's log, then the proof fails and nobody is asked to approve.
- Given a proof from another session, then it's refused.
- Given the code of an own device, then it says "Not added, that's you".
- Given a device with a limit, then it can't add a person, even with a changed app, because the owner's other devices ignore it.
- Given the connection is lost at any step, then adding again works and leaves one entry.
- Given two physical iPhones, then the code scans within 2 seconds at arm's length, 20 of 20.

## E14-02 Be warned about a wrong or reused code
**As an** owner **I want** a loud warning **so that** I never add the wrong thing.

M9 · Size S · Depends on: E14-01 · Spec: [warnings](../ux.md#codes-that-are-wrong-or-used-twice)

- Given a code for a device where a person is expected, or the reverse, then a full-screen warning says which it is, and nothing is added.
- Given that code with its prefix changed, then the channel doesn't open and nothing is added.
- Given a second device uses the code, then both devices that can be reached show the warning.
- Given wrong digits, then the attempt ends with a warning and the next one has a new code.
- Given any of these warnings, then **Start again** is the only way on, and it makes a new code.

## E14-03 Add a person without Wi-Fi or a camera
**As an** owner **I want** Bluetooth and typed codes to work for people too **so that** it works anywhere.

M9 · Size S · Depends on: E14-01, E1-10, E1-11 · Spec: [Wi-Fi and Bluetooth](../protocol.md#wi-fi-and-bluetooth)

- Given Wi-Fi is off on both, when we scan and approve, then both have the other.
- Given two computers, when I type the 8 digits of a session for people, then it works, and the same digits never open a session for a device.
- Given both radios are off, then it says so.

## E14-04 See my people
**As an** owner **I want** a list of people **so that** I know who can send me files.

M9 · Size M · Depends on: E14-01 · Spec: [a person's screen](../ux.md#a-persons-screen)

- Given people, then I see each one's name and status, and on their screen their relay, number of devices and files.
- Given I change a person's name for myself, then only my devices show it.
- Given nobody was added, then there's a way to add somebody.

## E14-05 Have the same people on all my devices
**As an** owner **I want** to add somebody once **so that** all my devices know them.

M9 · Size L · Depends on: E14-04 · Spec: [the list](../protocol.md#the-list-of-people), [decision 0009](../decisions/0009-people-list-outside-the-identity-log.md)

- Given I add a person on my phone, when my Mac connects directly, then it has them too, without internet or a relay.
- Given changes on two devices that were apart, then both end up with the same list, in whatever order they meet, and nothing needs the recovery key.
- Given one removed a person while the other renamed them, then they're removed.
- Given a list signed by a removed device or one with a limit, then those parts are ignored.
- Given a removed device has a copy of the newer list, then it can't read it.
- Given another own device with v0.2, then it goes on working and doesn't get the list.

## E14-06 Keep my people after losing every device
**As an** owner **I want** recovery to bring my people back **so that** I don't have to meet everyone again.

M11 · Size M · Depends on: E14-05, E1-06, E19-03 · Spec: [people](../identity.md#people-in-v03)

- Given a relay and my recovery key, when I recover, then my people are there, and each gets new keys.
- Given a file from a person that was waiting, then I'm told that it can't be recovered.
- Given no relay, then I'm told before setup ends that people have to be added again.
- Given a relay with an old copy of the list, then a device that has a newer one brings it.

## E14-07 Remove a person
**As an** owner **I want** to remove somebody **so that** they can't send to me or see me.

M9 · Size M · Depends on: E14-05 · Spec: [people](../identity.md#people-in-v03)

- Given I remove a person, then this device stops showing itself to them and refuses their connections at once, also offline.
- Given files from them are waiting, then I'm told how many, and they're gone from this device.
- Given another own device hasn't heard yet, then I see "Not updated" on it, and once it connects, the person is gone there too.
- Given an older copy of the list arrives later, then the person stays removed.
- Given I add them again in person, then both can send again, with new keys.

## E14-08 Delete my identity
**As an** owner **I want** to delete everything about me **so that** neither this device nor a relay keeps it.

Addition to v0.3 · Size L · Depends on: E7-07, E14-07 · Spec: [deleting an identity](../identity.md#deleting-an-identity), [request](../protocol.md#deleting-the-identity), [screens](../ux.md#deleting-your-identity)

- Given I choose **Delete my identity**, then I'm told what goes, what stays and that it ends for my other devices too, and nothing happens before Face ID, Touch ID or the passcode.
- Given I confirm, then my relay and those I used before delete everything about me, also waiting files, and uploads and downloads that are under way stop.
- Given it's deleted at a relay, when I, my other devices, a person or somebody with my recovery key asks there, then the answer is the same as for an identity that was never there.
- Given somebody has my unlocked device but not its passcode, or repeats my request, or has a device that I removed or limited, then the relay refuses.
- Given the relay did it, then my keys, people, history, settings, files on their way, previews, debug log and shown notifications are gone from this device, saved files are still there, and Bound opens as if new.
- Given a relay is offline or too old, then nothing is deleted here, I see which one and why, and I can try again, delete only on this device, or cancel.
- Given Bound is stopped halfway, when I open it again, then it either asks me to go on or finishes by itself.
- Given another of my devices, when it next asks the relay, then it says that the relay doesn't know me, neither registers again nor deletes anything, and goes on working nearby.
- Given I use **Set up again** instead, then nothing of the old identity's data is kept on this device.
