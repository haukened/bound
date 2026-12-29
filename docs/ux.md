# User experience

Status: draft

The Bound design system, kept outside this repository, decides how Bound looks and sounds. If this document disagrees with it, the design system wins. This document says which screens exist and what each one says.

## Principles

- One column, one job per screen, one cobalt button.
- The fewest words that are still clear. Failures say what didn't happen, then why.
- **"Sent" is exact.** It appears only when the whole file is on the relay. From then on the phone can be off. Until then, it is "Sending".
- **Top-level statuses are short. Details can explain.** A list row, notification title or heading uses the fewest words. A file's own screen, a confirmation or an error screen can use full sentences where they help someone decide or act ([below](#details)). [Help](help.md) has the longer explanations.
- Use the device's own name.

## First-time setup (iPhone first)

| Screen | Text | Button |
|---|---|---|
| Welcome | Logo | **Set up**, and **Use recovery key** |
| Name | "Name this iPhone", with a field | **Continue** |
| Recovery key | "Write these 24 words down. Bound can't recover them." | **Continue**, and **Print**, **Later** |
| Check | "Enter words 4, 11 and 19" | **Continue** |
| Add a device | "Add a device", with the camera | None. Scanning continues by itself. **Enter code** if scanning isn't possible |
| Compare | The 6-digit code, and "Same code on My Mac?" | **Same**, and **Different** |
| Relay | "Add a relay", with the camera | **Skip** |

- **Later** leaves "Recovery key not saved" on the main screen and blocks adding a relay. Viewing the words again needs Face ID, Touch ID or passcode.
- Adding a device also needs Face ID, Touch ID or passcode.
- After adding a relay, Bound offers **Print** for a sheet with the relay address.
- Setup can also start on the Mac. The iPhone always does the scanning. The Mac shows its QR code, with an 8-character code below it.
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
| Codes differ | Not added, different codes | **Start again** |
| Code too old | Not added, code expired | **Start again** |
| Not on the same network | Not added, different networks | **Retry** |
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

Shown under the short text, on the file's own screen, in a confirmation or on the error screen. Never in a list.

| Short text | Detail |
|---|---|
| Sending, through the relay | "Keep your phone on, and don't swipe Bound away. You can lock it or use other apps." |
| Sending, on the same network | "Keep Bound open." |
| Sent | "On your relay. You can turn off your phone." |
| Not delivered, expired | "My Mac didn't connect within 7 days, so the relay deleted the file." |
| Not sent, relay offline | "Bound keeps trying until Friday 14:00." |
| Not sent, Bound was closed | "Swiping Bound away stops the upload." |
| Not sent, over 5 GB | "Your relay's limit is 5 GB. Send it when My Mac is nearby." |
| Not added, different codes | "Someone may be interfering. Start again on a network you trust." |
| Remove My Mac? | "It gets no new files. Files it already saved stay on it." |
| Sending paused, devices changed twice | "Two devices changed the list while apart. If you didn't make both changes, someone else may have one of them." |
| Recovered | "Files that were waiting can't be recovered. Send them again." |

## Accessibility

Every status is read by VoiceOver, text follows the person's size and bold settings, and the layout scrolls instead of cutting text off. Color never carries meaning alone. Typing a code is always possible instead of scanning.
