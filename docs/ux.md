# User experience

Status: draft

The Bound design system, kept outside this repository, decides how Bound looks and sounds. If this document disagrees with it, the design system wins. This document says which screens exist and what each one says.

## Principles

- One column, one job per screen, one cobalt button.
- The fewest words that are still clear. Failures say what didn't happen, then why.
- **"Sent" is exact.** It appears only when the whole file is on the relay. From then on the phone can be off. Until then, it is "Sending".
- **Top-level statuses are short. Details can explain.** A list row, notification title or heading uses the fewest words. A file's own screen, a confirmation or an error screen can say more where someone has to decide or fix something ([below](#details)). [Help](help.md) has the longer explanations.
- Use the device's own name.

## First-time setup (iPhone first)

| Screen | Text | Button |
|---|---|---|
| Welcome | Logo | **Set up**, and **Use recovery key** |
| Name | "Name this iPhone", with a field | **Continue** |
| Recovery key | "Write these 24 words down. Bound can't recover them." | **Continue**, and **Print**, **Later** |
| Check | "Enter words 4, 11 and 19" | **Continue** |
| Add a device | "Add a device", with the camera | None. Scanning continues by itself. **Enter code** if scanning isn't possible |
| Waiting | "Approve on My Mac". Only when the other device must approve | **Cancel** |
| Approve | "Add My Mac?" | **Add**, then Face ID, Touch ID or passcode |
| Relay | "Add a relay", with the camera | **Skip** |

- **Later** leaves "Recovery key not saved" on the main screen and blocks adding a relay. Viewing the words again needs Face ID, Touch ID or passcode.
- The device you already had always gives the approval. A new device that showed the code also asks, for example "Join David's iPhone?", with **Join**.
- After adding a relay, Bound offers **Print** for a sheet with the relay address.
- Setup can also start on the Mac. A phone scans and a computer shows. Between two computers, one shows an 8-digit code and you type it on the other. The Mac's QR screen has **Use a code instead**.
- Wi-Fi or Bluetooth is chosen automatically and never mentioned unless both are off.
- The Mac also asks for the inbox folder (default `~/Downloads/Bound`) and has a switch, "Save automatically".

## Main screen (iPhone)

A list of files, newest first. Each row has the filename, then the device and status. Devices and Settings are separate screens. When empty: "No files" or, with nothing paired, "No devices" and **Add a device**.

## Sending (share sheet)

One screen: the filename and size, your devices, the expiry ("7 days", which can be changed), and **Send**. A device on the same network shows "Nearby". With only one other device, it is already selected.

| State | Text | Action |
|---|---|---|
| Queued or sending | Sending | **Cancel** |
| Stored on the relay | Sent | **Cancel** |
| Delivered | Delivered | |
| Declined | Not delivered, declined | |
| Expired | Not delivered, expired | **Send again** |
| Cancelling | Cancelling | |
| Cancelled | Cancelled | |
| Failed | Not sent or Not delivered, then the reason | **Retry** |

- On the same network, "Sending" goes straight to "Delivered".
- If something is stopping a queued file, show the reason instead of "Sending" ([below](#errors)). Bound still sends it when it can.
- After the share sheet closes, "Sent" and later results appear as notifications if allowed, and always in the list. Notifications on the lock screen don't include filenames by default.

## Receiving (Mac)

- **Save automatically off:** a notification and a menu bar item with the sender, name, type and size, and **Save** and **Decline**.
- **On:** the file is saved, then a notification offers **Show in Finder**.
- **Name already taken:** save as `Photo (2).heic`. Never overwrite.
- **Window:** one column with the same file list as iPhone. No sidebar. Devices and Settings are separate screens.

## Managing devices

Each row has the device's name and last contact. Its own screen adds the date it was added, and "Software keys" if its keys aren't in secure hardware.

| Task | Text | Button |
|---|---|---|
| Remove | "Remove My Mac?" | **Remove**, in red |
| Removed, but another device doesn't know yet | "Not updated" on that device's row | |
| Changed in two places | "Sending paused, devices changed twice", then both versions | **Keep this one**, then the recovery key |
| Replace the recovery key | "Your old recovery key will stop working." | **Replace** |
| Recover | "Enter your 24 words", then the relay address | **Continue** |
| Choose old devices to remove | "Remove old devices", all selected | **Remove** |

Removing a device, replacing the recovery key and recovering need Face ID, Touch ID or passcode.

## Errors

| Situation | Text | Action |
|---|---|---|
| Code used by two devices | [Full-screen warning](#code-used-twice) | **Start again** |
| Wrong code typed | Not added, wrong code | **Start again** |
| Code too old | Not added, code expired | **Start again** |
| Devices can't reach each other | Not added, My Mac not found | **Retry** |
| Wi-Fi and Bluetooth both off or not allowed | Not added, Wi-Fi and Bluetooth off | **Settings** |
| No relay, and the device isn't nearby | Not sent, My Mac not nearby | |
| No connection | Not sent, offline | |
| Relay can't be reached | Not sent, relay offline | |
| Relay full | Not sent, relay full | **Retry** |
| Receiving device full | Not delivered, storage full | **Retry** |
| Not enough space to prepare the file | Not sent, 1.2 GB needed | **Retry** |
| File over the relay's limit | Not sent, over 5 GB | |
| Over the cellular limit | Not sent, waiting for Wi-Fi | **Send now** |
| Closed in the App Switcher | Not sent, Bound was closed | **Resume** |
| Local Network turned off | Local Network is off | **Settings** |
| Turned off by policy | Not sent, turned off for My Mac | |
| Too late to cancel | Not cancelled, already received | |
| Inbox folder missing (Mac) | Not saved, folder missing | **Choose folder** |
| Phone restarted and still locked | Nothing. Sending continues after the first unlock | |
| File arrived damaged | Nothing. It's downloaded again. If that keeps failing: Not delivered, file damaged | **Send again** |

## Details

Only where someone has a decision to make or something to fix. Normal statuses, such as Sending, Sent and Delivered, never have one.

| Short text | Detail |
|---|---|
| Remove My Mac? | "Files it already saved stay on it." |
| Not sent, over 5 GB | "Send it when My Mac is nearby." |
| Sending paused, devices changed twice | "If you didn't make both changes, someone else may have one of your devices." |
| Recovered | "Files that were waiting are gone. Send them again." |

### Code used twice

This is the one loud warning in Bound. It appears when a second device uses the same QR code, which means someone else has seen it. It fills the screen in `red` on every device that can still be reached:

> **Someone else used this code**
>
> Someone may be interfering. Nothing was added.

The attempt ends at once. There's no way to continue anyway. The only button is **Start again**, which makes a new code.

## The pairing code

One design and one scanner, for adding a device and, from the next release, a person. The codes themselves are always separate: each is new and works for one purpose only. The moving code is Bound's one signature animation, used nowhere else.

- **Look:** round dots and rounded corner markers in `#0a1440` on a white card, in dark mode too, because some scanners can't read light on dark. No logo inside, because it covers data.
- **Motion:** a soft wave moves diagonally through the dots, from 70% to 95% of full size. Every 5 seconds a new code sweeps across in 0.7 seconds. Dots that are in both codes don't change.
- **Reduce Motion:** no wave or sweep. The code still changes.
- **Reading it:** the camera screen is Bound's, and the system's own reader finds the code. If phones struggle, soften the wave before anything else.
- **Titles:** "Add a device" or "Add a person". Approval names the same thing: "Add My Mac?" with "It joins your devices.", or "Add Sam?" with "You can send each other files."
- **Wrong kind of code:** "Not added, code is for a person" or "Not added, code is for a device".

## Accessibility

Every status is read by VoiceOver, text follows the person's size and bold settings, and the layout scrolls instead of cutting text off. Color never carries meaning alone. Typing a code is always possible instead of scanning.
