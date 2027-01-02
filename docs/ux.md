# User experience

Status: draft

The Bound design system and the "Bound iPhone app" designs, kept outside this repository, decide how Bound looks and sounds. If this document disagrees with them, they win. Version 0.1 is their iPhone and Mac pages. This document says which screens exist, what each one says, and the cases the designs don't show.

## Principles

- One column, one job per screen, one cobalt button.
- The fewest words that are still clear. Failures say what didn't happen, then why.
- **"Sent" is exact.** It appears only when the whole file is on the relay. From then on the phone can be off. Until then, it is "Sending".
- **Top-level statuses are short. Details can explain.** A list row, notification title or heading uses the fewest words. A file's own screen, a confirmation or an error screen can say more where someone has to decide or fix something ([below](#details)). [Help](help.md) has the longer explanations.
- Use the device's own name.

## First-time setup (iPhone first)

| Screen | Text | Button |
|---|---|---|
| Welcome | Logo. After an update from a version before 0.5.0, also **Set up Bound again** and why | **Set up**, **Add this iPhone** and **Use recovery key** |
| Name | "Name this iPhone", with a field | **Continue**, then Face ID, Touch ID or passcode |
| Recovery key | "Recovery key", then "Write these 24 words down. Bound can't recover them." | **Continue**, and **Print**, **Later** |
| Check | "Enter words 4, 11 and 19" | **Continue** |
| Add a device | "Add a device", with the camera | None. Scanning continues by itself. **Enter code** if scanning isn't possible |
| Enter code | "Enter code", with eight boxes split four and four. It continues after the last digit | **Cancel** |
| Waiting | "Approve on My Mac". Only when the other device must approve | **Cancel** |
| Approve | "Add My Mac?", with "It joins your devices." | **Add**, then Face ID, Touch ID or passcode, and **Cancel** |
| Relay | "Add a relay", with the camera | **Skip** |

- **Later** leaves "Recovery key not saved" on Home and in You, and blocks adding a relay, so setup then ends without the relay step. Viewing the words again needs Face ID, Touch ID or passcode.
- **Add this iPhone** (or **Add this Mac**) joins an identity you already have. It asks for this device's name, then goes straight to "Add a device".
- The device you already had always gives the approval. A new device that showed the code also asks, for example "Join My iPhone?", with **Join** and **Cancel**.
- If the connection is lost after the new device was approved but before it finished, the first device says "Not finished", then "Remove My Mac, then add it again."
- Leaving the app while adding a device stops it, and adds nothing.
- The relay step comes once, on the device you started with, after you add your second device. Afterwards, "Add a relay" is in You.
- After adding a relay, Bound offers **Print** for a sheet with the relay address.
- Setup can also start on the Mac. A phone scans and a computer shows. Between two computers, one shows an 8-digit code and you type it on the other. The Mac's QR screen has **Use a code instead**, which shows "Enter this code" and "On your other device.", with **Show a QR code** to go back and **Enter a code** for when the other computer is the one showing it.
- Wi-Fi or Bluetooth is chosen automatically and never mentioned unless both are off. The system asks about each the first time, once a code is shown or used.
- The Mac also asks for the inbox folder (default `~/Downloads`) with **Change**, and has two switches, "Save automatically" and "Open at login", which start off. If the owner turned Bound off in System Settings, "Open at login" says "Turned off in System Settings".

## Main screens (iPhone)

Three tabs: Home, History and You. [People](#people) joins them in v0.3.

| Tab | Contents | Main button |
|---|---|---|
| Home | "Nearby": devices that can be reached directly now. "Recent": the latest files, each with its name, status and device, and a progress bar while it moves. From v0.2, "Waiting" comes first, and a small broom next to "Recent" (**Clear**) takes away the files that are done. They stay in History | **Send** |
| History | Every file, grouped by day | |
| You | "Devices", then recovery key, relay and settings | **Add a device** |

- **Send** picks a photo or file, then opens "Send to". Tapping a nearby device does the same with that device already selected.
- **With nothing paired,** Home says "No devices" with **Add a device**.
- **A file's own screen** has a preview, the name, the device, and the status or progress, with its action from the table below.
- **Relay** is a row in You, with its status. It opens a screen with the address, status and storage used, such as "1.2 of 20 GB", with **Remove**. The statuses are "Connecting", "Online", "Offline", "Not allowed" and "Clock is wrong", and from v0.3 "Doesn't know you". The last three also say what to do.
- **Settings** is a row in You, and on the Mac a screen of its own. It has "Save automatically", "Files expire after", "Cellular use" with its limit (iPhone), notifications, help, the privacy policy, "Licenses" with those of the libraries in Bound, "Debug logging" and the version, as reports need it: "Bound 0.3.0 (75), macOS 26.2". From v0.3, the last row is [**Delete my identity**](#deleting-your-identity), in red.
- **Debug logging** says "Off after 24 hours" while it's on. Once there's a log, **Share log** shows all of it below "It has no names, files or addresses. Anyone can read it once it's in a public report.", with **Share**.

## Sending (share sheet)

"Send" in the share sheet and "Send to" in the app are the same screen: the filename and size, your devices, the expiry ("7 days", which can be changed), and **Send**. A device on the same network shows "Nearby". With only one other device, it is already selected.

| State | Text | Action |
|---|---|---|
| Queued or sending | Sending | **Cancel** |
| Stored on the relay | Sent | **Cancel** |
| Delivered | Delivered | |
| Declined | Not delivered, declined | |
| Expired | Not delivered, expired. Its own screen adds "Choose the file again. Bound didn't keep a copy." For a folder it says "the folder". | **Send again**, with the same device already chosen |
| Cancelling | Cancelling | |
| Cancelled | Cancelled | |
| Failed | Not sent or Not delivered, then the reason | **Retry**, or **Send again** if the file arrived damaged or couldn't be opened |

- On the same network, "Sending" goes straight to "Delivered".
- If something is stopping a queued file, show the reason instead of "Sending" ([below](#errors)). Bound still sends it when it can.
- A file over the cellular limit shows "Waiting for Wi-Fi" and **Send now**. With cellular use off there's no **Send now**.
- On the iPhone, notifications say "Sent to MacBook Pro", "Delivered to MacBook Pro" or "Not delivered to MacBook Pro" while Bound isn't on screen. Bound asks for permission once the first file is on its way.
- After the share sheet closes, "Sent" and later results appear as notifications if allowed, and always in History. Notifications on the lock screen don't include filenames by default.

## Sending a folder

From v0.4. A folder is anything that the system keeps as one, also an app, or a document that looks like one file.

- **On the iPhone,** **Send** offers **Photo**, **File** and **Folder**. The share sheet says "Open Bound to send a folder" and sends nothing.
- **On the Mac,** a folder is picked, dropped or shared like a file, also together with files. Those are then "3 items".
- **"Send to"** shows its name, then "124 files, 1.2 GB". If something stays behind, it says "3 items will be left out", then "Links that lead outside, for example."
- **People** can't be chosen: "Folders only go to your own devices. Compress it to send it to a person." If the owner started from a person's screen, that's at the top, and nobody is chosen.
- Nothing is refused because of its kind, and there's no list of what's in it.

## Any of my devices

From v0.4. Each of the owner's other devices asks, and the file is saved on the one where they choose **Save**.

- **"Send to"** has "Any of my devices" as its first row, then "Save it on the one you want", with at least two other devices that may receive. It isn't chosen by itself. Folders can go there too.
- **On its way** it's one row in Home and History, with the usual words and "Any of my devices" where a device's name would be. Once it's delivered, the device's name is there, and its own screen says "Saved on My Mac". **Send again** has "Any of my devices" chosen already.
- **The other devices** ask as they do for a file from a person, whatever "Save automatically" says. After that they say "Being saved on My Mac", "Saved on My Mac" or "Declined on My Mac". **Decline** ends it on all of them.
- **Notifications** say "Sent to any of your devices", then "Delivered to My Mac".

## Sending (Mac)

From v0.2. "Send to" is the same screen as on the iPhone, in a sheet.

- **Send** in the window picks files. Dropping them on the window or the Dock icon, or choosing Bound in another app's Share menu, does the same.
- While files are held over the window, it says "Drop to send".
- A file that can't be read says "Not sent, file can't be read", and a folder can have [other problems](#errors) too. Then none of the others are sent either.
- If this Mac can't send yet, it says "Not set up" or "No devices" instead of opening "Send to".
- Notifications are the same as on the iPhone, while the window is closed.

## Receiving (iPhone)

From v0.2.

- **Home** shows waiting files first, below "Waiting", with **Decline** and **Save**. Files that are arriving or have arrived are below "Recent" and in History, like those that were sent.
- **Photos and videos** go to Photos, and everything else to the Bound folder in Files. Bound asks for access to Photos when the first photo or video is saved. If Bound may not add to Photos, or Photos can't show or doesn't take a file, that file goes to the Bound folder too.
- **A received file's own screen** says "Saved in Photos" or "Saved in Files". One in Files has **Share** and **Open in Files**, unless it was moved or deleted since. One in Photos is shared from there: Bound may only add to Photos, never look into it, and keeps no copy.
- **From a device that was removed:** "No longer available".
- **Settings** gets "Save automatically", which starts off.
- **Over the cellular limit:** "Waiting for Wi-Fi" with **Receive now**. With cellular use off there's no **Receive now**.
- **Too little space:** "Not saved, 1.2 GB needed". Nothing is left of it on the phone. The file is below "Waiting" again the next time that Bound connects.
- **Notifications from the relay** say "From My Mac" and the file, with **Save** and **Decline**, which need the phone unlocked. If the phone couldn't ask the relay in time, or previews are hidden, they say "A file is waiting". Once it's saved, "Received from My Mac" takes its place. After **Save**, one that ended meanwhile says "No longer available", and one that can't come now says why, such as "Not received, relay offline". Tapping a notification opens the file.
- **A relay without push** has "Can't notify this iPhone" on its screen, then "Open Bound to get your files."

## Receiving a folder

From v0.4, from an own device. It waits as "Folder, 1.2 GB" and is saved like a file, whole and in one step. On the iPhone it goes to the Bound folder in Files, also if it's full of photos.

- **If the device can't hold it as it is,** it's "Saved as a ZIP", then "This Mac can't hold some of its names or links." On the Mac that's in the list, on the iPhone on its own screen.
- **"Not saved, 1.2 GB needed"** counts the packed and the unpacked folder.
- **A folder that a person compressed** is saved as the ZIP it is. Bound never unpacks those.

## Receiving (Mac)

- **Save automatically off:** a notification and a menu bar item with the sender, name, type and size, and **Save** and **Decline**.
- **On:** the file is saved, then a notification offers **Show in Finder**.
- **Name already taken:** save as `Photo (2).heic`. Never overwrite.

**Files that were saved** open in Finder, never in an app.

**Menu bar:** "Recent" with the latest files, then **Open Bound** and **Quit**. While a file waits for an answer, it shows "From My iPhone" with the file, **Decline** and **Save** instead.

**Window:** one column, no sidebar.

| Screen | Contents |
|---|---|
| Files | From v0.2, **Send** and the files that were sent too. Waiting files first, with **Decline** and **Save**. One that ended at the relay has neither and says "No longer available", unless the sender is near. Then those on their way, with progress, then the others. A file that was sent opens its own screen, with **Cancel**, **Retry** or **Send again**. One that was received opens in Finder. Buttons at the top open Devices and Settings |
| Devices | This Mac, then the others with their last contact. **Add a device** |
| Settings | Inbox folder, "Save automatically", "Open at login", from v0.2 "Files expire after", "Notifications", from v0.2 "Update automatically" with **Check for updates**, then recovery key, relay, help, the privacy policy and "Debug logging" with **Share log**. From v0.3, [**Delete my identity**](#deleting-your-identity) is last |

**Updates** are the row below "Update automatically". It names a version, says what's going on, and has one button. A version always has its build number: "Bound 0.3.0 (75)". Sparkle's own windows never appear, except a small one with progress if replacing the app takes long.

| Situation | Text | Button |
|---|---|---|
| Nothing yet | Bound 0.2.0 (61) | **Check for updates** |
| Asking, then nothing new | Checking, then Up to date | None, then **Check for updates** |
| New version, and it doesn't install by itself | Bound 0.2.1 (63), New version | **Update** |
| Downloading | Bound 0.2.1 (63), "Downloading, 45%" | |
| Ready, with a window open | Bound 0.2.1 (63), "Installs when you close this window" | **Update**, to not wait |
| **Update** was chosen while a file is moving or "Send to" is open | Bound 0.2.1 (63), "Installs when your files are done" | |
| Failed | "Not checked, offline", "Not checked, try again later" or "Not checked, file damaged". The same with "Not updated", which can also say "macOS too old" or "move Bound to Applications" | **Check for updates** |

## Windows

The Windows app has the Mac app's screens and texts, with "PC" for "Mac". These differ:

- **Start with Windows** takes the place of "Open at login". The Microsoft Store updates Bound, so there's nothing about updates.
- The icon in the notification area has a menu of lines: "From My iPhone" with the file, **Save** and **Decline** while one waits, otherwise "Recent" with three files. One that was sent opens its screen, and one that was saved its folder. **Open Bound** and **Quit** are always there, and a person's preview only in the window.
- Windows keeps what the window needed until the program ends. So 20 seconds after the window was closed and nothing happens any more, Bound starts itself again without it. It doesn't while something waits for the owner.
- Files that were saved are shown in their folder, with **Show in folder** in the notification.
- **Share** opens Windows' Share window, and **Print** the one for printing. If that fails, it's "Not shared" or "Not printed".

## Android

The same as on the iPhone, apart from what Android does in its own way:

- **Questions from Android** come when they're first needed: "Nearby devices" when a device or person is added, the camera when a code is scanned, and notifications once the first file is on its way.
- **Without "Nearby devices",** the screens for adding have a card: ""Nearby devices" is off", then "Connect both devices to the same Wi-Fi." if only Bluetooth is missing, otherwise "Bound can't find the other device." **Settings** opens Android's settings for Bound.
- **Confirming** is Android's own question, "Confirm to set up this phone", with the fingerprint, PIN or pattern. If the key for it fails, it says "Not confirmed", then "Try again."
- **Adding over Bluetooth** needs an iPhone or a Mac at the other end. Android's side can only connect, and can't be found. Two phones with Android, or one and a PC with Windows, have to be on the same Wi-Fi.
- **Notifications** have the same text as on the iPhone, with **Decline** and **Save** while a file waits for an answer. Android may ask to unlock the phone for those. A tap opens the file. If the lock screen hides what's private, it only says "A file is waiting".
- **While files move,** there's a silent notification, "Moving files", also after Bound is closed. It goes away by itself.
- **Without push,** Settings says "While Bound is closed, it can't notify you. Open Bound to get your files."

## Adding a relay

The row says "Add a relay" while there's none. Until the recovery key is saved, it's off and says "Save your recovery key first".

| Step | Text | Buttons |
|---|---|---|
| Scan (iPhone) | "Add a relay", with the camera | **Enter code** |
| Paste (Mac, or after **Enter code**) | "Code from your relay". Below it if wrong: "Not a code from a relay", "This code isn't for a relay", "This code is incomplete" or "Update Bound to use this code" | **Continue** |
| Confirm | "Use relay.example?", then "It keeps files until your devices get them. It can't read them." | **Use**, **Cancel** |
| Result | "Relay added" with the address, then "If you lose all your devices, you need this address and your recovery key." | **Done**, **Print** |

Adding and removing need Face ID, Touch ID or passcode. **Remove** asks "Remove relay.example?", then "Your devices can then send only when they're near each other." If the relay still has files from this device, "A file you sent hasn't arrived yet." or "2 files you sent haven't arrived yet." comes first. Those files stay on the device, and go directly once the other one is near.

## Managing devices

Each device's own screen has its last contact and the date it was added, with **Send** (iPhone) and **Remove**. It says "Software keys" if its keys aren't in secure hardware. Last contact is "Nearby", "Today" or a date.

| Task | Text | Button |
|---|---|---|
| Add a device when you already have others | "My iPhone added", then "Did it replace one of these?" and the others, each with **Remove** | **Keep all** |
| Add a 17th device | "Not added, 16 devices at most", then "Remove one that you no longer use." | **OK** |
| Remove | "Remove My Mac?", then "Files it already saved stay on it." | **Remove**, in red |
| Removed, but another device doesn't know yet | "Not updated" on that device's row | |
| This device was removed by another | "This iPhone was removed", then "Another of your devices removed it." | **Start again** |
| Changed in two places | "Sending paused" with "Devices changed twice" above the devices. It opens "Sending paused, devices changed twice", with one card for each version, listing its changes with the device and time | **Keep this one** after choosing a card, then "Enter your 24 words" and **Continue** |
| Both versions already confirmed with the recovery key | The same screen, with "Both were confirmed with your recovery key. Set up one of these devices again." | **Set up again**, in red |
| What a device may do, on its screen | "Can send", "Can receive" and "Can use a relay", each with a switch. Without the relay it says "Only sends and receives nearby". On a device that has a limit itself, the switches are off limits, with "This iPhone has limits, so it can't change your devices. Use another one." | The switches, each with Face ID, Touch ID or passcode |
| Replace the recovery key, from its row in You | "Your old recovery key will stop working.", a field for the current 24 words, and "Without these words it can't be replaced. You'd have to set up Bound again." | **Replace**, then the new words as in setup |
| Recover | "Enter your 24 words" | **Continue** |
| Relay address | "Enter your relay's address", with "Your relay has a list of your devices. Without a relay, you have to set up Bound again." | **Continue** |
| Name | As in setup | **Continue** |
| Old devices | "Remove lost devices", with "They won't get any more of your files." Each has a switch, which starts on | **Continue**, then Face ID, Touch ID or passcode |
| While Bound asks the relay | "Recovering" | |
| Your people, only if the relay has any | "Your people", then "Remove anyone who shouldn't be here." Each row has the name, "Added Dec 30, 2026" and **Remove**, in red. It's asked once, and is there again if Bound was closed before the answer. Until then, nothing goes to people or comes from them | **Keep all**, or **Continue** once somebody was removed, then Face ID, Touch ID or passcode if a lost device had added them |
| Result | "Recovered", with "Files that were waiting are gone. Send them again." | **Done** |
| Choose old devices to remove | "Remove old devices", all selected | **Remove** |

On Android, a phone can't confirm changes without a screen lock. Once the lock is removed, Android deletes the key for that, and a new lock doesn't bring it back. The phone still receives files. Adding, removing and the relay say this at once, and so does Home:

| Situation | Text | Button |
|---|---|---|
| No screen lock now | "No screen lock", then "Without one, this phone can't confirm changes." | |
| Key deleted, and another device can change devices | "This phone can't confirm changes anymore", then "Its screen lock was removed, and Android then deleted the key for that." or "The key for that is gone." if the reason isn't known, and "Remove this phone on another of your devices, then add it again." | |
| No other device can, but there's a relay and the recovery key is saved | The same, with "Set up this phone again with your recovery key and your relay's address, relay.example." | **Set up again**, then "Do you have your recovery key?" with "You need all 24 words and your relay's address, relay.example. Without them, nothing can bring your identity back.", then the screen lock if there's one |
| Neither, or the relay doesn't know the owner | The same, with "Nothing can bring your identity back without your recovery key and a relay. Bound has to start over, and people have to add you again. Files already saved stay." If a relay knows the owner, also "Your relay may keep your IDs and waiting files until the operator removes you." | **Start over**, then the screen lock if there's one |

Removing a device, replacing the recovery key and recovering need Face ID, Touch ID or passcode.

## Deleting your identity

From v0.3, the last row of Settings, in red.

| Step | Text | Buttons |
|---|---|---|
| Before | "Delete your identity?", then "Nobody can undo this, not even with your recovery key." One card with "On this iPhone", "At your relay" and "Your other devices", each with what happens there, and one with "What stays". The rows for the relay and other devices are only there if there are any | **Delete**, in red, then Face ID, Touch ID or passcode |
| While it goes on | "Deleting", then "Keep Bound open." | |
| Done | The first screen, as if new | |
| A relay couldn't do it | "Not deleted yet", with each relay and why: "Offline", "Clock is wrong", "Relay too old" or "Not allowed, use another device". Then "If you delete it only on this iPhone, your relay may keep your IDs and waiting files until the operator removes you." | **Try again**, **Delete only on this iPhone**, in red, and **Cancel** |
| Bound was closed meanwhile | "Not deleted yet", then "It didn't finish." and the same | The same |
| The owner's other devices | "Your relay doesn't know you", then "Did you delete your identity on another device?", on Home or above the files. It opens the relay, with "Doesn't know you" and "If you deleted your identity on another device, delete it here too. If not, remove the relay, then add it again with a new code." | |

Until **Not deleted yet** is settled, nothing is sent or received, and the share sheet says "Sending paused" and "Open Bound to go on."

## Errors

| Situation | Text | Action |
|---|---|---|
| Code used by two devices | [Full-screen warning](#code-used-twice) | **Start again** |
| Wrong code typed | [Full-screen warning](#codes-that-are-wrong-or-used-twice). The next typed code is tried 10 seconds later at the earliest, and until then it says "Connecting" | **Start again** |
| Code too old | Not added, code expired | **Start again** |
| The same on a PC that had no network and reached nothing. Over Bluetooth it finds iPhones and Macs, but [no other PC](protocol.md#wi-fi-and-bluetooth) | Not added, no network, then "Connect both devices to the same network, then try again." | **Start again** |
| Digits typed, others answered, and none gave an answer that could be checked | Not added, another device answered, then "Show a new code, or scan it instead." On a Mac: "Show a new code, or a QR code on this Mac." | **Start again** |
| Relay can't be reached while adding it | Not added, relay offline | |
| Relay's code used or too old | Not added, code expired, then "Get a new code from the relay." | |
| Relay from before v0.5 | Not added, relay too old, then "Update your relay, then get a new code from it." | |
| Clock is wrong, here or on the relay | Not added, clock is wrong, then "Check the date and time on this iPhone." | |
| Relay doesn't accept the request | Not added, relay refused | |
| Devices can't reach each other | Not added, My Mac not found | **Retry** |
| Wi-Fi and Bluetooth both off or not allowed | Not added, Wi-Fi and Bluetooth off | **Settings** |
| No relay, and the device isn't nearby | Not sent, My Mac not nearby | |
| For any device, and none has been near this one yet | Not sent, no device nearby, then "Open Bound on another of your devices near this iPhone, then try again." | |
| Relay from before v0.5 | Not sent, update your relay, or Not sent, Ana's relay is too old | |
| For any device, without a relay | Not sent, no device nearby, then "Open Bound on another of your devices near this iPhone. It will be sent then." | |
| No relay, and Wi-Fi is off on this device | Not sent, Wi-Fi off, then "Turn on Wi-Fi. It will be sent when My Mac is nearby." | |
| The same on a PC, which may use a cable | Not sent, no network, then "Connect this PC to a network. It will be sent when My Mac is nearby." | |
| No connection | Not sent, offline | |
| Relay can't be reached | Not sent, relay offline | |
| Relay can't be reached while a file waits there | Not received, relay offline | |
| Relay full | Not sent, relay full | **Retry** |
| Receiving device full | Not delivered, storage full | **Retry** |
| Not enough space to prepare the file | Not sent, 1.2 GB needed | **Retry** |
| Something can't be read, or it's gone | Not sent, file can't be read | |
| A file changed while it was encrypted | Not sent, file changed. For a folder: Not sent, folder changed | |
| Over 100,000 items in a folder | Not sent, too many files | |
| A folder with long names, or over 64 levels | Not sent, names too long, then "Use shorter names or fewer folders inside each other." | |
| Not enough space for a file from another device | Not saved, 1.2 GB needed | |
| File over the relay's limit | Not sent, over 5 GB | |
| Over the cellular limit | Waiting for Wi-Fi | **Send now** or **Receive now** |
| Closed in the App Switcher | Not sent, Bound was closed | **Resume** |
| Local Network turned off | Local Network is off, on Home | **Settings** |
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

This was the first loud warning in Bound, and v0.3 has [three more](#codes-that-are-wrong-or-used-twice). It appears when a second device uses the same QR code, which means someone else has seen it. It fills the screen in `warning`, with white text, on every device that can still be reached:

> **Someone else used this code**
>
> Someone may be interfering. Nothing was added.

The attempt ends at once. There's no way to continue anyway. The only button is **Start again**, which makes a new code.

## The pairing code

One design and one scanner, for adding a device and, from v0.3, a person. The codes themselves are always separate: each is new and works for one purpose only. The moving code is Bound's one signature animation, used nowhere else.

- **Look:** round dots in `#0a1440` on a white card, in dark mode too, because some scanners can't read light on dark. Two dots' width of white around it. No logo inside, because it covers data.
- **Corner markers:** the outer corners are almost square, with a radius of 0.3 dots. Rounder ones stop some readers from finding the code at all. Inside, the white square's radius is 1.2 dots and the center's is 0.9. They never move.
- **Motion:** a soft wave moves diagonally through the dots, from 70% to 95% of full size. Every 5 seconds a new code sweeps across in 0.7 seconds. Dots that are in both codes don't change.
- **Reduce Motion:** no wave or sweep. The code still changes every 5 seconds, all at once.
- **Reading it:** the camera screen is Bound's, and the system's own reader finds the code. If phones struggle, check the corner markers first, then soften the wave.
- **Titles:** "Add a device" or "Add a person". Approval names the same thing: "Add My Mac?" with "It joins your devices.", or "Add Sam?" with "You can send each other files."
- **Wrong kind of code:** a [full-screen warning](#codes-that-are-wrong-or-used-twice).

## People

> **From v0.3.** It changes nothing for v0.1 and v0.2. These screens use the existing parts: one column, cards with rows, one cobalt button, and the same code and scanner.

**Where.** On the iPhone, People is a tab between Home and History. On the Mac, a button next to Devices opens it. "Contact" is never used on screen.

**The list.** One row for each person, with the name and, if there's something to say, one status: "Nearby", "Sending paused", "Added a device" or "New name". If several apply, the first of "Sending paused", "Added a device", "New name" and "Nearby" is shown. The main button is **Add a person**. With nobody there: "No people", then "Add someone who's with you." "Added a device" stays until the owner has opened the person's screen. If two people have the same name, their rows here and in "Send to" say when they were added: "Added Dec 30, 2026".

### Adding

| Step | Text | Buttons |
|---|---|---|
| Own name, the first time | "Your name", then "People see it when you add each other." A field | **Continue** |
| Phone | "Add a person", with the camera | **Show my code**, **Enter code**, **Cancel** |
| Showing | "Add a person", then "Scan with Bound on their phone", with the moving code | **Scan their code** (iPhone), **Use a code instead**, **Cancel** |
| Showing digits | "Enter this code", then "On their device, to add a person." | **Show a QR code**, **Enter a code**, **Cancel** |
| Typing digits | "Enter code", then "From the person you're adding." | **Show a QR code** (Mac), **Cancel** |
| Approve, on both devices | "Add Sam?", then "You can send each other files." | **Add**, then Face ID, Touch ID or passcode, and **Cancel** |
| Waiting for the other | "Sam has to approve" | **Cancel** |
| Result, on both | "Sam added" | **Done**, **Send a file** |
| Result, if there are others | "Sam added", then "Did they replace one of these?" Only if the name is the same as somebody's | **Keep both**, and **Remove** on the row |

- One person shows and the other scans. Either can do either, and one scan is enough for both.
- Two computers use the 8-digit code, as for devices.
- "Add a person" shows only codes for a person and accepts only those. The title says which one it is, and the code's prefix and channel make sure of it.

| Problem | Text |
|---|---|
| Own code, or another own device | "Not added, that's you" |
| Already there | "Add Sam again?", then "Sam is already added. Do this if sending doesn't work." The keys are renewed |
| Lost at the last step | "Not finished", then "Add Sam again.", with **Start again** |
| 500 people | "Not added, 500 people at most", then "Remove somebody first." |
| Their device list has two histories | "Not added, their devices changed twice", then "They have to settle it in Bound." |
| This device has a limit | "This iPhone has limits, so it can't add people. Use another one.", in the list |
| Own devices in conflict | "Sending paused, devices changed twice", as elsewhere |
| Other app too old | "Not added, Bound is out of date on the other device" |

### Codes that are wrong or used twice

From v0.3, all of these fill the screen in `warning`, for devices and people alike. Each ends the attempt, and the only button is **Start again**.

| Situation | Title | Text |
|---|---|---|
| Used by a second device | "Someone else used this code" | "Someone may be interfering. Nothing was added." |
| For a device, scanned to add a person | "This code adds a device" | "It's only for your own devices. Nothing was added." |
| For a person, scanned to add a device | "This code adds a person" | "Nothing was added." |
| Wrong 8 digits | "Wrong code" | "Check that you're both adding the same thing. Nothing was added." |
| Wrong 8 digits, while another device nearby showed a code that begins the same | "Wrong code" | "Another device nearby answered. Type the code again." |

Codes that aren't Bound's are still ignored by the camera, and expired ones still say "Not added, code expired".

### A person's screen

The name, then "Nearby" or "Last contact: Today" or a date, and **Send**. Below that:

| Row | Contents |
|---|---|
| Name | The name, which can be changed for oneself: "Only your devices show it.", with **Save**, and **Use Sam** to go back to their own. If theirs changed: "Now called Samuel", with **Use** |
| Sends through | The address of their relay, or "Only nearby" |
| Devices | "3 devices". It opens the changes with their dates: "Device added", "Device added with the recovery key", "Device removed", "Recovery key replaced". Until the owner has opened this screen, the row says what's new: "Added a device: Today", or "Added a device with the recovery key: Today" |
| Files | How many were sent to and received from them. It opens them, as in History. The row is there once there are any |
| **Remove** | In red |

**Remove** asks "Remove Sam?", then "You can't send each other files any more. Files already saved stay." If files are waiting: "2 files from Sam are waiting and will be gone." It needs no Face ID, Touch ID or passcode, so that it's quick. While another own device doesn't know yet, that device's row says "Not updated".

| Situation | Text | Button |
|---|---|---|
| Their device list has two histories | "Sending to Sam paused", then "Sam's devices changed twice. Sam has to settle it in Bound." | |
| Both histories confirmed with their recovery key | "Sending to Sam paused", then "Remove Sam, then add each other again." | **Remove**, in red |
| The device that added them was removed or got a limit elsewhere | "Sending to Sam paused", then "The device that added Sam was removed or limited." In the list: "Sending paused", then "Some people need your approval". Both open "Keep Sam?" or "Keep these people?" | **Keep** or **Keep all**, then Face ID, Touch ID or passcode, and **Remove** on each row |
| A device was added | Notification: "Sam added a device" | |

### Sending to a person

"Send to" has two cards, "Devices" and "People". People who are nearby come first, then the rest by when something was last sent. One tap chooses a person or a device, never both and never several. If there are more than 8 people, there's a search field. The headings are only there if there are people. Nobody is chosen already, unless the owner came from their screen: only a device can be, if it's the only one.

Somebody who can't be sent to now is still shown, but can't be chosen, and the row says why: "Sending paused, needs your approval", "Sending paused, their devices changed twice" or "Sending paused, add each other again".

| Situation | Text | Action |
|---|---|---|
| Uploaded to their relay | "Sent" | **Cancel** |
| No relay, not near. Also said in "Send to" once Sam is chosen, and the file can be sent all the same | "Not sent, Sam not nearby", then "Sam has no relay. Open Bound near each other." | **Cancel** |
| The same, and this device isn't shown to people nearby | "Not sent, Sam not nearby", then "Turn on "Show me to people nearby" in Settings, then open Bound near each other." | **Cancel** |
| Paused after it was sent | "Not sent, sending paused", then "Open Sam in People." | **Cancel** |
| This device may not use relays, and Sam isn't near. Also said in "Send to" | "Not sent, Sam not nearby", then "The relay is off for this iPhone. Open Bound near each other." | **Cancel** |
| Their relay offline | "Not sent, Sam's relay is offline" | |
| Their relay doesn't know this side yet, as none of Sam's devices has been there since | "Not sent, waiting for Sam's devices", then "Open Bound near each other." It's tried again by itself | |
| The clocks of this device and their relay differ | "Not sent, clock is wrong", then "Check the date and time on this iPhone." | |
| Over the cellular limit | "Waiting for Wi-Fi", as for own devices | **Send now** |
| Too late to cancel | "Not cancelled, already received" | |
| Their share full | "Not sent, Sam's relay is full" | **Retry** |
| Too large for their relay | "Not sent, too large", then "Send it when Sam is nearby." | |
| Removed there, or the relay changed and nobody heard | "Not sent, no longer available" | |
| No keys of their devices are here yet | "Not sent, waiting for Sam's devices", then "Open Bound near each other, with its latest version on both. Leave this open until then." It goes on by itself | **Cancel** |

Names of people replace names of devices in statuses and notifications: "Sent to Sam", "Delivered to Sam", "Declined by Sam". Several files are sent to one person at once, as to a device.

### Receiving from a person

The same cards and notifications as from own devices, with "From Sam", **Decline** and **Save**. The differences:

- The picture is covered, with "Show preview" on the file's own screen, on the iPhone, and on its card on the Mac. Lists show a symbol. It's covered again the next time. For a file, there's only its type and size.
- "Save automatically" gets the line "Only from your own devices".
- On the other devices, the card changes to "Saving on My Mac", then "Saved on My Mac" or "Declined on My Mac", and moves to "Recent". A notification that's still there opens the same.
- Notifications from the relay say "From Sam", and always ask, whatever "Save automatically" says. Until this phone knows Sam's device or can open the list of people, they say "A file is waiting". If another own device was faster than **Save**, "Saved on My Mac" takes their place.
- If somebody chooses **Save** a moment too late: "Being saved on My Mac". Until it's known which device it is: "Saving on another device".
- A file sent before this device was added isn't shown on it.

### Settings

- **Your name:** in You, above the devices. On the Mac, in Settings.
- **"Show me to people nearby":** starts on, and is for one device: "On this iPhone" or "On this Mac". When off, this device doesn't look for people either: "People can reach you only through your relay." Own devices still see each other.
- On the relay's screen, if its operator turned people off: "This relay only takes files from your own devices".

## Accessibility

Every status is read by VoiceOver, text follows the person's size and bold settings, and the layout scrolls instead of cutting text off. Color never carries meaning alone. Typing a code is always possible instead of scanning.
