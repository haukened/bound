# User experience

Status: draft

## Principles

- Say what happened and what the user can do next. Never show protocol terms such as "prekey" or "identity log".
- Always answer one question while sending: **can I put my phone away?**
- Say "device", "recovery key" and "relay". Say "remove" for revoke and "add" for enroll.

## First-time setup (iPhone first)

1. Welcome: "Send files between your devices. Only your devices can open them."
2. Name this device.
3. Recovery key: show 24 words, offer to print, then ask for three of them. Skipping isn't possible; "Do this later" leaves a persistent reminder and blocks adding a relay. Until then the words can be viewed only with Face ID, Touch ID or passcode.
4. Allow local network access, with the reason shown first.
5. Add your Mac: open Bound on the Mac, choose **Add this Mac to my devices**, scan its QR code, compare the 6-digit code on both, confirm with Face ID.
6. Optional: connect a relay by scanning its invite. "Without a relay, both devices must be on the same network at the same time." Then offer to print the relay address to keep with the recovery sheet.

Setup can also start on the Mac. The iPhone always does the scanning.

On the Mac, setup asks for the inbox folder (default `~/Downloads/Bound`) and whether to save files from your devices automatically.

## Sending (share sheet)

1. Shows your devices with "Nearby" where found.
2. Tap one. Shows the file name, size, route and expiry ("Kept up to 7 days"). Expiry can be changed.
3. Tap **Send**.

| State | Message |
|---|---|
| Queued, relay allowed | "Waiting for a connection. Keep your phone on and don't swipe Bound away." |
| Queued, no relay | "Not sent yet. Open Bound near My Mac to send." |
| Sending on LAN | "Sending to My Mac. Keep this open." With a relay: "If you close this, Bound will use your relay." |
| Sending to relay | "Uploading. You can close this, but don't swipe Bound away or turn off your phone." |
| Stored | "Safe to turn off your phone. My Mac will get this when it wakes." |
| Delivered | "Saved on My Mac" |
| Declined | "Declined on My Mac" |
| Expired | "My Mac didn't connect in time. The file was not delivered." with **Send again** |
| Cancelled | "Cancelled" |
| Failed | The reason, with **Try again** |

When the share sheet has closed, **Stored** and later results appear as notifications if allowed, and always in the outbox. Notifications don't include filenames on the lock screen by default.

**Limitation to state plainly:** while the sender's app isn't running, "Delivered" may appear only when it is next opened. v0.1 has no push service.

## Receiving (Mac)

- With automatic saving off: a notification and menu bar item with sender, name, type and size, and **Save** or **Decline**.
- With it on: the file is saved, then a notification offers **Show in Finder**.
- Name already taken: save as `Photo (2).heic`. Never overwrite.

## Managing devices

**Resolve a conflict:** "Your device list was changed in two places. Sending is paused." The app shows both versions and asks for the recovery key to keep one.

**Replace the recovery key:** available in Settings. Needs the current 24 words and Face ID, Touch ID or passcode. "Your old recovery key will stop working."

**New phone:** "Bound doesn't move with a backup. Add this phone from your Mac, or use your recovery key."

The device list shows name, date added, last contact, and whether its keys are protected by hardware.

**Remove device:** "My Mac won't receive new files. Files it already saved will stay on it." Requires Face ID, Touch ID or passcode. Afterwards the app lists the devices that don't know about the removal yet.

**Lost every device:** Welcome → **I have a recovery key** → enter the 24 words and relay address → choose which old devices to remove (all selected by default). "Files that were waiting can't be recovered. Send them again."

## Errors

| Situation | Message |
|---|---|
| Codes differ | "The codes don't match. Someone may be interfering. Start again." |
| Relay unreachable | "Can't reach your relay. Bound will keep trying until Friday 14:00." |
| Relay full | "Your relay is out of space. Remove waiting files or try again later." |
| File too large | "This relay accepts files up to 5 GB. Send it over your local network instead." |
| Upload stopped by force quit | "The upload stopped because Bound was closed. Resume?" |
| Local network denied | "Bound can't find nearby devices. Allow Local Network in Settings." |
| Blocked by policy | "Sending from this phone to My Mac is turned off." |
| Phone restarted, still locked | Nothing is shown; transfers continue after the first unlock |
| File failed verification | "The file arrived damaged and was not saved. It will be downloaded again." |

## Accessibility

VoiceOver labels for every state, Dynamic Type, no meaning carried by colour alone, and an alternative to scanning (typing the 8-character code shown under the QR).
