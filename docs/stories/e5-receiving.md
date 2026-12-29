# E5: Receiving on Mac

## E5-01 Choose an inbox folder
**As a** recipient **I want** files saved where I choose **so that** they fit how I work.

M2 · Size S · Depends on: E1-01 · Spec: [receiving](../ux.md#receiving-mac)

- Given setup, then `~/Downloads/Bound` is suggested and I can choose another.
- Given the folder is missing or not writable, then transfers wait, the sender isn't told "Delivered", and I'm asked to choose again.

## E5-02 Accept or decline
**As a** recipient **I want** to approve files **so that** nothing is saved without my consent.

M2 · Size M · Depends on: E3-02, E5-01 · Spec: [accepting](../delivery.md#accepting)

- Given automatic saving is off, then I see sender, name, type and size before anything is saved.
- Given I decline, then the sender sees "Not delivered, declined" and any relay copy is deleted.
- Given I ignore it, then it stays available until expiry.
- Given an unknown device, then I never see a prompt.

## E5-03 Save automatically
**As an** owner **I want** files from my own devices saved without asking **so that** they're ready when I get home.

M2 · Size S · Depends on: E5-02 · Spec: [accepting](../delivery.md#accepting)

- Given a new install, then automatic saving is off.
- Given I turn it on, then files from my active devices are saved and I'm notified.
- Given the sending device was removed, then its files aren't saved.

## E5-04 Verify before saving
**As a** recipient **I want** each file checked **so that** I never get a damaged or altered one.

M2 · Size M · Depends on: E3-02 · Spec: [transfer file](../protocol.md#transfer-file)

- Given a complete download, then the sender's signature and the file's hash are checked before it appears in the inbox.
- Given a check fails, then nothing appears in the inbox and the transfer isn't marked delivered.
- Given the disk fills up, then partial data is removed and I'm told.

## E5-05 Handle names and content safely
**As a** recipient **I want** received files handled cautiously **so that** a hostile file can't harm me by arriving.

M2 · Size M · Depends on: E5-04 · Spec: [controls](../threat-model.md#controls)

- Given a name with path separators, control characters, a leading dot or excessive length, then it's made safe and stays inside the inbox.
- Given a name already in use, then a numbered name is used and nothing is overwritten.
- Given any file, then macOS's quarantine mark is set and Bound never opens or runs it.

## E5-06 Start at login
**As a** recipient **I want** Bound running in the background **so that** I don't have to remember it.

M2 · Size S · Depends on: E5-01 · Spec: [macOS behaviour](../architecture.md#macos-behaviour)

- Given I agree during setup, then Bound starts at login in the menu bar.
- Given I turn it off in System Settings, then Bound shows that it won't receive files after a restart.
