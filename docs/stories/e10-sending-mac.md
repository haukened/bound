# E10: Sending from Mac

## E10-01 Send from the window
**As a** sender **I want** to send files from Bound on my Mac **so that** my iPhone and other Macs get them too.

M6 · Size M · Depends on: E2-08, E5-01 · Spec: [sending](../ux.md#sending-mac)

- Given another device that may receive, when I choose **Send**, then I can pick one or more files, a device and an expiry.
- Given I drop files on the window or the Dock icon, then "Send to" opens with them.
- Given several files, then each becomes its own transfer with its own state.
- Given a folder, then nothing is sent and I'm told that folders can't be sent. From v0.4 it's sent ([E22-02](e22-folders.md)).
- Given a file that can't be read, then nothing is sent and I'm told.

## E10-02 Send from Finder and other apps
**As a** sender **I want** Bound in the Mac's Share menu **so that** I can send without opening it.

M6 · Size M · Depends on: E10-01 · Spec: [sending](../ux.md#sending-mac)

- Given a file in Finder or another app, when I choose Share, then Bound is available and opens "Send to".
- Given setup isn't finished, then it says so.
- Given I close "Send to" after sending, then the file still goes.

## E10-03 Follow sent files
**As a** sender **I want** to see what I sent from my Mac **so that** I know it arrived.

M6 · Size S · Depends on: E10-01, E6-01 · Spec: [Mac window](../ux.md#receiving-mac)

- Given I sent a file, then the Files screen shows it with its device and state, and with **Cancel** or **Retry** when they apply.
- Given it's delivered or couldn't be, while the window is closed, then I'm notified.

## E10-04 Keep sending after sleep
**As a** sender **I want** an interrupted upload to go on by itself **so that** I can close my Mac.

M6 · Size S · Depends on: E10-01, E4-01 · Spec: [macOS behaviour](../architecture.md#macos-behaviour)

- Given the Mac sleeps or loses its network during an upload, when it's back, then the upload goes on, repeating at most one part.
- Given I quit Bound during an upload, when I open it again, then the upload goes on.
- Given the file expired meanwhile, then it isn't sent and I'm told.
