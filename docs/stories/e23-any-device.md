# E23: Any of my devices

For v0.4.0. Every device asks, none saves it by itself, and **Decline** ends it on all. [Where it stands](README.md#where-v040-stands)

## E23-01 Choose any of my devices
**As an** owner **I want** to send without picking a device **so that** I can decide later where to save the file.

M15 · Size S · Depends on: E23-02, E16-01 · Spec: [screens](../ux.md#any-of-my-devices)

- Given at least two other devices that may receive, then "Send to" has "Any of my devices" above them, and it isn't chosen by itself.
- Given only one other device, then the row isn't there.
- Given an older relay, then I read "Not sent, update your relay", nothing is uploaded, and the file goes directly once another device is near.
- Given it's sent, then it's one row in Home and History, with today's words, and once it's delivered its own screen says "Saved on My Mac".
- Given **Send again**, then "Any of my devices" is chosen already, if it's still there.
- Given VoiceOver, then the row says what it does and whether it's chosen.

## E23-02 Encrypt one file for all of them
**As an** owner **I want** each of my devices to be able to open the file **so that** it doesn't matter which one I use.

M15 · Size M · Depends on: E2-04, E16-02, E9-04 · Spec: [one file, several keys](../protocol.md#files-for-any-of-the-owners-devices)

- Given three other devices, then the file is encrypted and uploaded once, and each device opens it with its own key.
- Given a folder, then it works the same.
- Given a device that may not receive, or that has left no keys here yet, then it's left out, and the others get the file.
- Given no device has left keys, then nothing is sent, and I read "Not sent, no device nearby" and what to do.
- Given only one device is left that can open it, then it still asks, because the version says so and not the number of keys.
- Given version 3 where version 1 or 2 belongs, or the reverse, then it's refused, and there are test vectors for that.
- Given a device that's added after sending, then it can't open the file and doesn't show it.
- Given a device that's removed after sending, then it gets the file from nobody any more: not from the relay, and not from a device that has heard of the removal.
- Given the file is over, then each device destroys its key for it as soon as it hears that, and at the latest when keys expire today.

## E23-03 Save it on one that's nearby
**As an** owner **I want** only the device where I tap **Save** to get it **so that** I don't have copies everywhere.

M15 · Size M · Depends on: E23-02, E15-03, E17-03 · Spec: [who gets it](../decisions/0013-files-for-any-device-have-a-version-of-their-own.md)

- Given two devices nearby, then both ask, and once one has saved it, it's no longer waiting on the other, which says "Saved on My Mac".
- Given **Save** on both at the same moment, 1,000 times, then one gets the file each time and the other says which one has it.
- Given the one that has it goes away halfway, then after a minute another can be chosen.
- Given the file is at the relay too, then the sending device asks the relay before it gives it away nearby.
- Given the sending device has no internet and another device gets the file from the relay, then both can save it, nothing is damaged, and I see "Delivered" once.
- Given a v0.2 or v0.3 device nearby, then it isn't offered the file and gets no message that it doesn't know. After its update it shows a file that still waits.
- Given **Decline** on one device, then the file ends on all. If another is getting it already, that one goes on.
- Given I cancel before anybody has it, then it's gone on all devices, and one that was off shows nothing of it later.

## E23-04 Save it from the relay
**As an** owner **I want** the relay to keep it for all my devices **so that** the sending phone can be off.

M15 · Size M · Depends on: E23-02, E17-02, E19-01 · Spec: [at the relay](../protocol.md#files-for-any-of-the-owners-devices)

- Given two devices ask for it at the same moment, then one gets it, and the other says "Being saved on My Mac", then "Saved on My Mac".
- Given the one that has it stops, then any of them can take it once its claim has lapsed.
- Given a decline while another device has the claim, then the relay refuses the decline. A "delivered" replaces a "declined".
- Given a device was removed and the sender hasn't heard, then the relay leaves that device out and takes the file. If none is left, it refuses.
- Given a v0.2 or v0.3 device with "Save automatically" on, then the relay doesn't tell it about the file, its iPhone gets no push for it, and it can't take it by asking.
- Given files for one device or from people, then nothing changes, whatever version the devices have.
- Given a relay with v0.3, then the app notices before it uploads, and no request is refused or counts as an attack.
- Given the relay's database is updated with files waiting, then all are still there.
- Given I delete my identity, then the relay also deletes such files.

## E23-05 Be asked everywhere, and answer once
**As an** owner **I want** every device to ask until I've answered on one **so that** I decide where the file goes.

M15 · Size S · Depends on: E23-04, E12-01 · Spec: [any of my devices](../ux.md#any-of-my-devices)

- Given "Save automatically" on everywhere, then no device saves or downloads the file before I tap **Save**, whether Bound is open or closed and the phone locked or not.
- Given a file for one particular device, then "Save automatically" works as today.
- Given a locked iPhone, then its notification has **Save** and **Decline**, and "Save" there takes it for this iPhone.
- Given I answered on another device, then the file is no longer waiting here, and its notification goes the next time that Bound runs.
- Given I tap **Save** in a notification that's out of date, then I read "Saved on My Mac" or "No longer available", and nothing is saved twice.
- Given the Mac's menu bar and window, then the same holds there.
