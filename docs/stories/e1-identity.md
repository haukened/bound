# E1: Identity and devices

## E1-01 Create an identity
**As a** new user **I want** to set up Bound without an account **so that** no company controls my access.

M1 · Size M · Depends on: E9-04 · Spec: [identity](../identity.md), [device keys](../architecture.md#device-keys)

- Given a new install, when I name my device and continue, then an identity is created with no network connection.
- Given a device with Secure Enclave, then its signing, agreement and admin keys are created there and can't be exported.
- Given key creation fails, then setup stops with an explanation and leaves no partial identity.

## E1-02 Save the recovery key
**As an** owner **I want** a recovery key I can write down or print **so that** losing my devices doesn't lose my identity.

M1 · Size M · Depends on: E1-01 · Spec: [recovery](../identity.md#recovery)

- Given a new identity, then I see 24 words and can print a sheet that also has the identity ID.
- Given I enter the three requested words correctly, then the key is marked saved and the app erases it.
- Given I enter a wrong word, then I can try again or view the words again.
- Given I choose **Later**, then a reminder stays visible, I can't connect a relay, and viewing the words needs Face ID, Touch ID or passcode.
- Given the words are on screen, then they are hidden from the app switcher and never written to logs.

## E1-03 Add a second device by QR
**As an** owner **I want** to add my Mac by scanning a code **so that** my devices trust each other without a server.

M1 · Size L · Depends on: E1-01 · Spec: [enrollment](../protocol.md#enrollment)

- Given both devices are on the same network with internet off, when I scan and approve, then both list each other.
- Given either device is the new one, then the same scan works, and the existing device asks for Face ID, Touch ID or passcode.
- Given the new device showed the code, then it also asks me to confirm which device it's joining.
- Given I don't approve or don't pass the presence check, then nothing is added on either device.
- Given a session is over 5 minutes old or already used, then scanning it fails with "Not added, code expired".
- Given a photo of the QR code taken more than 10 seconds ago, then it doesn't work.
- Given a code whose address isn't on a directly attached network, then Bound doesn't connect to it.
- Given a code for adding a person, then it can't add a device, even if its purpose is altered.
- Given a physical iPhone and Mac, then the moving code scans within 2 seconds at arm's length, 20 of 20.
- Given a second device uses the same QR code before I approve, then nothing is added and a [full-screen warning](../ux.md#code-used-twice) with no way to continue is shown.
- Given the connection drops and the same device reconnects, then it continues without that warning.

## E1-04 See my devices
**As an** owner **I want** to see my devices and how they're protected **so that** I can spot a problem.

M1 · Size S · Depends on: E1-03 · Spec: [managing devices](../ux.md#managing-devices)

- Given two devices, then I see each one's name, date added, last contact and key protection.
- Given a device whose keys aren't hardware-backed, then it's clearly marked.
- Given the log contains a conflict, then I see a warning and sending is paused.

## E1-05 Remove a device
**As an** owner **I want** to remove a lost device **so that** it can't receive new files.

M1 · Size M · Depends on: E1-04 · Spec: [revocation limits](../identity.md#revocation-limits)

- Given I remove my Mac, then this phone stops offering it at once and the discovery key is replaced.
- Given the removed device connects over LAN, then the connection is refused.
- Given another device hasn't synced, then I see that it doesn't know yet, and it can still find my other devices and learn of the removal.
- Given I fail or cancel the presence check, then nothing changes.
- Given a third device was added elsewhere, when it connects before this one knows it, then only log entries are exchanged until it's verified.
- Given I'm removing a device, then the confirmation says that files it already saved stay on it.

## E1-06 Recover after losing every device
**As an** owner **I want** to restore my identity on a new device **so that** I can remove the lost ones.

M3 · Size L · Depends on: E1-02, E1-05, E7-02 · Spec: [recovery](../identity.md#recovery)

- Given my 24 words and relay address, when I recover, then the new device joins the same identity, and I see the old devices' names and can remove them in the same step.
- Given a mistyped word, then the checksum error is caught before contacting the relay.
- Given a removed device had made changes, then my recovery-signed entry overrides them.
- Given files were waiting, then I'm told they can't be recovered.
- Given there's no copy of my log, then I'm told that I need a new identity.

## E1-07 Resolve a device-list conflict
**As an** owner **I want** to fix conflicting changes **so that** sending can resume safely.

M1 · Size M · Depends on: E1-02, E1-05 · Spec: [conflicts](../identity.md#conflicts-and-stolen-devices)

- Given two devices made changes while apart, when they sync, then sending pauses and both versions are shown.
- Given I choose a version and enter my recovery key, then every device adopts it and sending resumes.
- Given a wrong recovery key, then nothing changes.
- Given a relay is reachable, then a device gets the latest log before making a change.

## E1-08 Replace my recovery key
**As an** owner **I want** to replace a lost or exposed recovery sheet **so that** the old one stops working.

M1 · Size M · Depends on: E1-02, E1-05 · Spec: [recovery](../identity.md#recovery)

- Given my current 24 words and the presence check, then I get new words and must confirm them.
- Given a device has seen the replacement, then it rejects anything signed by the old key, including a branch from before the replacement.
- Given I no longer have the current words, then I'm told that the key can't be replaced and that I need a new identity to have a working one.

## E1-09 Move to a new phone
**As an** owner **I want** clear steps after getting a new phone **so that** I'm not left with a broken app.

M3 · Size S · Depends on: E1-03, E1-06 · Spec: [moving to a new phone](../architecture.md#moving-to-a-new-phone)

- Given a phone restored from backup, when I open Bound, then I can add it from my Mac or use my recovery key.
- Given Bound's data exists without its keys, then it doesn't appear set up and nothing can be sent.
- Given I've added the new phone, then I'm offered to remove the old one.

## E1-10 Add a device by typing a code
**As an** owner **I want** to type a code when nothing can scan **so that** I can add a computer from another computer.

M1 · Size M · Depends on: E1-03 · Spec: [typed code](../protocol.md#with-a-typed-code)

- Given one device shows 8 digits, when I type them on the other and approve, then both list each other.
- Given I type a wrong code, then the attempt ends with "Not added, wrong code" and the next one has a new code.
- Given someone records the whole exchange, then they can't work out the code or read the messages.
- Given camera access is denied on a phone, then I can use a code instead.

## E1-11 Add a device over Bluetooth
**As an** owner **I want** to add a device without shared Wi-Fi **so that** it works on guest networks and with no network.

M1 · Size L · Depends on: E1-03, E1-10 · Spec: [Wi-Fi and Bluetooth](../protocol.md#wi-fi-and-bluetooth)

- Given Wi-Fi is off on both devices, when I scan or type a code and approve, then both list each other.
- Given a network that keeps devices apart, then Bluetooth is used without asking me.
- Given Bluetooth is off or refused, then Wi-Fi is used alone. If neither is available, I see "Not added, Wi-Fi and Bluetooth off".
- Given someone scans for Bluetooth nearby, then they see no name or identifier that lasts beyond the session.
- Given a nearby device answers without the QR secret or typed code, then the connection closes and no prompt appears.
