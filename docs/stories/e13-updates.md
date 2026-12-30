# E13: Mac updates

## E13-01 Update by itself
**As an** owner **I want** Bound on my Mac to stay up to date **so that** I get fixes without doing anything.

M5 · Size M · Depends on: E9-01 · Spec: [updates](../licensing-and-release.md#mac-updates)

- Given a newer version, then Bound downloads it, and installs it when its window is closed and no file is moving or waits for an answer.
- Given it was installed, then Bound is back in the menu bar without a window, with its devices, files and settings.
- Given a file is moving, then nothing is installed until it's done, or until its connection has been gone for 15 seconds.
- Given the installation needs my permission, then I'm asked, and Bound works on if I refuse.

## E13-02 Control updates
**As an** owner **I want** to decide about updates **so that** nothing changes against my will.

M5 · Size S · Depends on: E13-01 · Spec: [Settings](../ux.md#receiving-mac)

- Given I turn off "Update automatically", then Bound contacts nobody about updates until I choose **Check for updates**.
- Given I choose it, then I'm told "Up to date", or offered the new version, or told that the check failed.

## E13-03 Refuse false updates
**As an** owner **I want** only genuine updates **so that** nobody can take over my Mac through Bound.

M5 · Size M · Depends on: E13-01 · Spec: [updates](../licensing-and-release.md#mac-updates)

- Given a changed app or a changed feed, then nothing is installed, wherever it came from.
- Given an older version, then it isn't offered.
- Given a public version, then it's never offered a test version.
