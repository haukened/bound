# User stories

Index of the epic files. Each story has acceptance criteria that include at least one failure case.

**Sizes:** S is a focused change, M spans a few parts, L is the largest allowed before splitting. They are relative, not time estimates.

**Done means:** every criterion has an automated test, or a written manual test where real devices are needed; specs are updated; wording matches [ux.md](../ux.md).

## Where v0.1 stands

The code for every story is written, except what [E9-01](e9-release.md) and [E9-02](e9-release.md) need from a first release: signing, notarization, TestFlight and a published image. Automated tests cover the core, the relay, the Mac's receiving and the iPhone's screens in the simulator.

No story is done until its part of this list has passed on a real iPhone and Mac.

Passed on 2026-12-29 with the first signed builds: the Mac app opened, a Mac was set up and an iPhone was added to it, and a photo went over directly, both on a shared Wi-Fi and after the iPhone had left it. With Wi-Fi off, the photo waited, and it arrived once Wi-Fi was on again. The Mac asked for a fingerprint about a dozen times during setup, because listing keychain items asks for it while the recovery words are among them. Bound no longer lists that one. Check again that setup asks once.

Also passed that day: a relay added on the iPhone reached the Mac by itself, a file sent over cellular arrived through the relay, and the "Delivered" notification came while the iPhone was locked, with the filename hidden until Face ID unlocked it.

Still to check:

| Check | Stories |
|---|---|
| Keys are made in the Secure Enclave, and Face ID, Touch ID or the passcode is asked for | E1-01, E1-02, E1-03, E1-05, E1-08 |
| The moving code scans within 2 seconds, 20 of 20 | E1-03 |
| Adding a device over Bluetooth, with Wi-Fi off and on a network that keeps devices apart | E1-11 |
| A phone restored from a backup can be added again | E1-09 |
| Devices find each other within 2 seconds, 19 of 20, and a network capture shows nothing that lasts and nothing outside the network | E3-01, E3-03 |
| Refusing Local Network, camera, Bluetooth and notifications | E1-10, E1-11, E3-01, E6-03 |
| Sharing from Photos and Files: one item, several, and one too large for the extension | E2-01, E2-04 |
| An upload finishes with the phone locked and Bound closed, also after the network drops and through a proxy that limits requests to 100 MB | E4-01, E3-05 |
| A large file is saved with Bound left right after **Save** and the phone locked, over Wi-Fi and over cellular, with one network drop. A photo too | E11-04 |
| The cellular limit, "Send now", "Receive now", and cellular turned off | E2-07, E11-03 |
| A photo, a Live Photo's picture and a video from the Mac are in Photos with the original bytes and name, and another file is in the Bound folder. **Open in Files** shows it | E11-02 |
| The Mac fetches files within 30 seconds of waking, and after a restart and first unlock | E4-03 |
| Bound opens at login, and says so when that's turned off in System Settings | E5-06 |
| The relay guide works on a new server, from a phone on cellular | E7-01, E7-02 |
| Setup, sending, receiving, removal and recovery with VoiceOver | E9-03 |
| The Mac app opens without an override, and macOS refuses a changed one | E9-01 |
| The documented command accepts the released image and refuses a changed one | E9-02 |

Nobody outside the project has reviewed its security, so v0.1 is labelled experimental ([E9-06](e9-release.md)).

## Where v0.3 stands

The code for the stories of [v0.3](#v03) is written, except for the outside review ([E20-04](e20-people-release.md)), which the release doesn't wait for. Automated tests run two owners, each with several devices, and two relays.

Nothing of it has been tried on real devices yet. That takes a second iPhone with its own Bound identity:

| Check | Stories |
|---|---|
| Two iPhones add each other by QR and by digits, over Wi-Fi, and over Bluetooth with Wi-Fi off ([P17](../plan.md#v03-prototypes)) | E14-01, E14-02 |
| Face ID is asked for once when several people are approved again | E14-05, E14-07 |
| People see each other within 2 seconds, 19 of 20, also next to a device with v0.2, and a network capture shows nothing that lasts ([P15](../plan.md#v03-prototypes)) | E15-01 |
| Two iPhones without shared Wi-Fi exchange a file ([P16](../plan.md#v03-prototypes)) | E15-03 |
| Ana sends from a walk and turns her phone off. Sam, with another relay, accepts on one of his two devices, and only that one gets the file | E16-02, E17-02, E17-03 |
| An upload to a person with the phone locked, from the share sheet, and over cellular | E16-02, E16-04 |
| "From Sam" on a locked iPhone, also with 100 people ([P18](../plan.md#v03-prototypes)) | E17-04 |
| **Delete my identity** on an iPhone with a Mac and a relay: Face ID is asked for once, the relay forgets the owner, notifications that were shown are gone, and the Mac says so | E14-08 |
| Adding somebody, sending and receiving with VoiceOver | E14-02, E16-01, E17-01 |

## Where v0.3.1 stands

The code for the three stories of [v0.3.1](#v031) is written and tested automatically. Still to check on real devices:

| Check | Stories |
|---|---|
| A new relay on one device, and a file from somebody who hears about it later | E21-01 |
| Recovery on an iPhone and on a Mac, with the question about people, also in dark mode and with VoiceOver | E21-02 |
| People see each other when more than 120 devices belong to somebody's people, also next to a device with v0.3.0 | E21-03 |

## Where v0.4.0 stands

The code for the stories of [v0.4.0](../plan.md#v040) is written, and tested automatically. Still to check on real devices:

| Check | Stories |
|---|---|
| A folder with links and programs goes Mac, iPhone, Mac, and is the same ([P20](../plan.md#v040-prototypes)) | E22-03, E22-05 |
| Apps, scripts and tools that arrived in a folder, on a second Mac ([P22](../plan.md#v040-prototypes)) | E22-05 |
| A folder between disks of different kinds, and one from iCloud whose files aren't on the Mac | E22-02, E22-05 |
| Finder and the iPhone's Files open a folder that an older version saved as a ZIP, also over 4 GB ([P19](../plan.md#v040-prototypes)) | E25-01 |
| A file for any device on a locked iPhone, with "Save automatically" on and Bound closed. It's saved on the Mac, and the notification goes | E23-04, E23-05 |
| Two pairs of devices with codes that begin the same, over Wi-Fi and over Bluetooth ([P21](../plan.md#v040-prototypes)) | E24-01, E24-02 |
| Folders and any of my devices with VoiceOver | E25-03 |

## Where v0.5.0 stands

The code for [v0.5.0](../plan.md#v050) is written. Still to check on real devices:

| Check | Prototype |
|---|---|
| How long the keys in the Secure Enclave take on an iPhone, also in the share sheet and while it's locked. The debug log says it | [P23](../plan.md#v050) |
| Setting up, removing a device and recovering ask for Face ID once each | [P23](../plan.md#v050) |
| An update from v0.3 or v0.4 asks to set up again, and saved files are still there | |
| Adding a device over Bluetooth alone, as its messages are larger | [P26](../plan.md#v050) |
| A notification on a locked iPhone opens what it says | |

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

## M5 (3 stories, v0.2)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E13-01](e13-updates.md) | Update by itself | M | E9-01 |
| [E13-02](e13-updates.md) | Control updates | S | E13-01 |
| [E13-03](e13-updates.md) | Refuse false updates | M | E13-01 |

## M6 (4 stories, v0.2)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E10-01](e10-sending-mac.md) | Send from the window | M | E2-08, E5-01 |
| [E10-02](e10-sending-mac.md) | Send from Finder and other apps | M | E10-01 |
| [E10-03](e10-sending-mac.md) | Follow sent files | S | E10-01, E6-01 |
| [E10-04](e10-sending-mac.md) | Keep sending after sleep | S | E10-01, E4-01 |

## M7 (3 stories, v0.2)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E11-01](e11-receiving-iphone.md) | Accept or decline on iPhone | M | E5-02 |
| [E11-02](e11-receiving-iphone.md) | Find received files | M | E11-01, E5-04, E5-05 |
| [E11-03](e11-receiving-iphone.md) | Receive over cellular with care | S | E11-01, E2-07 |

## M8 (4 stories, v0.2)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E11-04](e11-receiving-iphone.md) | Download with Bound closed | L | E11-02, E4-06 |
| [E12-01](e12-waking.md) | Hear about a file at once | L | E11-01, E12-02 |
| [E12-02](e12-waking.md) | Send pushes from the relay | L | E7-02, E7-04 |
| [E12-03](e12-waking.md) | Run a relay without push | S | E12-02 |

## v0.3

The stories below belong to [v0.3](../plan.md#v03).

### M9 (7 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E14-01](e14-people.md) | Add a person with a code | L | E1-03, E9-04 |
| [E14-02](e14-people.md) | Be warned about a wrong or reused code | S | E14-01 |
| [E14-03](e14-people.md) | Add a person without Wi-Fi or a camera | S | E14-01, E1-10, E1-11 |
| [E14-04](e14-people.md) | See my people | M | E14-01 |
| [E14-05](e14-people.md) | Have the same people on all my devices | L | E14-04 |
| [E14-07](e14-people.md) | Remove a person | M | E14-05 |
| [E20-02](e20-people-release.md) | Share test vectors for people | M | E9-04 |

### M10 (5 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E15-01](e15-people-nearby.md) | See people who are near | L | E14-01, E3-01 |
| [E15-02](e15-people-nearby.md) | Not be seen | S | E15-01 |
| [E15-03](e15-people-nearby.md) | Send directly to a person | L | E15-01, E16-01, E3-02, E17-01 |
| [E16-01](e16-sending-to-people.md) | Choose a person | S | E14-04, E2-02 |
| [E17-01](e17-receiving-from-people.md) | Approve a person's file | M | E14-04, E5-02, E11-01 |

### M11 (11 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E14-06](e14-people.md) | Keep my people after losing every device | M | E14-05, E1-06, E19-03 |
| [E16-02](e16-sending-to-people.md) | Send through their relay | L | E16-01, E19-01, E4-01 |
| [E16-03](e16-sending-to-people.md) | Know what became of it | M | E16-02, E6-02 |
| [E16-04](e16-sending-to-people.md) | Send to somebody without a relay | S | E16-02, E15-03 |
| [E17-02](e17-receiving-from-people.md) | Accept on one of several devices | L | E17-01, E19-01, E4-06 |
| [E17-03](e17-receiving-from-people.md) | Accept twice at the same moment | M | E17-02, E15-03 |
| [E17-04](e17-receiving-from-people.md) | Hear about it on my iPhone | M | E17-02, E12-01 |
| [E17-05](e17-receiving-from-people.md) | Stop somebody who sends too much | S | E17-01, E19-02, E14-07 |
| [E19-01](e19-relay-for-people.md) | Let my people upload | L | E7-02, E14-01 |
| [E19-02](e19-relay-for-people.md) | Limit what people can use | M | E19-01, E7-03 |
| [E19-03](e19-relay-for-people.md) | Keep the list of people | M | E14-05, E7-05 |

### M12 (8 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E18-01](e18-changes-at-the-other-end.md) | Follow somebody's devices | M | E16-02, E15-03 |
| [E18-02](e18-changes-at-the-other-end.md) | Follow somebody's name | S | E14-04 |
| [E18-03](e18-changes-at-the-other-end.md) | Follow somebody's relay | S | E16-02 |
| [E18-04](e18-changes-at-the-other-end.md) | Stop when somebody's device list has two histories | M | E18-01, E1-07 |
| [E18-05](e18-changes-at-the-other-end.md) | Add somebody who started over | S | E14-07 |
| [E19-04](e19-relay-for-people.md) | Prove what the relay learns | M | E16-03, E17-04, E9-05 |
| [E20-01](e20-people-release.md) | Keep older versions working | M | E15-03, E17-02, E19-03 |
| [E20-03](e20-people-release.md) | Say that v0.3 is experimental | M | E18-04, E19-04, E20-01 |

### Added to v0.3 (1 story)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E14-08](e14-people.md) | Delete my identity | L | E7-07, E14-07 |

### After M12 (1 story)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E20-04](e20-people-release.md) | Have the new cryptography reviewed | L | E9-06, E20-02 |

## v0.3.1

### M13 (3 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E21-01](e21-loose-ends.md) | Reach somebody after a change of relay | S | E18-03 |
| [E21-02](e21-loose-ends.md) | Check my people after recovery | S | E14-06, E14-07 |
| [E21-03](e21-loose-ends.md) | Have up to 500 people | M | E15-01, E14-05 |

## v0.4.0

### M14 (5 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E22-01](e22-folders.md) | Pack a folder so that it reads one way only | M | E9-04 |
| [E22-02](e22-folders.md) | Send a folder from my Mac | M | E22-01, E10-01 |
| [E22-03](e22-folders.md) | Send a folder from my iPhone | S | E22-02, P20 |
| [E22-04](e22-folders.md) | Unpack without leaving the folder | M | E22-01, E5-04 |
| [E22-05](e22-folders.md) | Get the folder as it was | M | E22-04, E5-01, E11-02, P22 |

### M15 (5 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E23-01](e23-any-device.md) | Choose any of my devices | S | E23-02, E16-01 |
| [E23-02](e23-any-device.md) | Encrypt one file for all of them | M | E2-04, E16-02, E9-04 |
| [E23-03](e23-any-device.md) | Save it on one that's nearby | M | E23-02, E15-03, E17-03 |
| [E23-04](e23-any-device.md) | Save it from the relay | M | E23-02, E17-02, E19-01 |
| [E23-05](e23-any-device.md) | Be asked everywhere, and answer once | S | E23-04, E12-01 |

### M16 (6 stories)

| ID | Story | Size | Depends on |
|---|---|---|---|
| [E24-01](e24-typed-codes.md) | Show digits that nobody nearby uses | S | E1-10 |
| [E24-02](e24-typed-codes.md) | Go on to the right device | M | E1-10, E1-11, P21 |
| [E24-03](e24-typed-codes.md) | Pause after a wrong code | S | E24-02 |
| [E25-01](e25-ready.md) | Keep older versions working | M | E22-05, E23-04, E24-02 |
| [E25-02](e25-ready.md) | Say what's true | S | E22-05, E23-05, E24-03, E19-04 |
| [E25-03](e25-ready.md) | Use the new screens with assistive technology | S | E22-05, E23-05, E24-03, E9-03 |

## Template

```
## E0-00 Title
**As a** … **I want** … **so that** …

M0 · Size S · Depends on: none · Spec: [name](../file.md#section)

- Given …, when …, then …
- Given (a failure case) …, then …
```
