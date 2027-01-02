# Help

Status: draft for v0.1, which isn't released yet. The app explains briefly; there's more here.

## Sending, Sent, Delivered

- **Sending:** on its way.
- **Sent:** on your relay.
- **Delivered:** saved on the other device.

Without a relay, both devices must be on the same network at the same time.

## It says Sent, but not Delivered

The file is on your relay, waiting for the other device. Your phone may show **Delivered** only the next time you open Bound.

If the other device doesn't connect before the file expires, normally after 7 days, the relay deletes it and you see **Not delivered, expired**.

## Sending a folder

From v0.4, folders go to your own devices and arrive as they were: every file, also hidden ones, every name, and which files are programs. An app is a folder too. Links to something in the same folder stay links.

- **Left out** are links to anywhere else and things that aren't files. **Send to** says how many.
- **Not kept** are dates, tags, comments and permissions, as with single files.
- **Saved as a ZIP** means that the device can't hold the folder exactly, for example because two names differ only in capital letters. All of it is in the ZIP.
- **To a person** you can send a ZIP. In Finder, choose **Compress**. It stays a ZIP on their side.

Bound never opens what's in a folder. On a Mac, everything in it is marked as downloaded, so macOS checks an app before it opens it the first time. If Terminal refuses a tool that you trust, `xattr -d com.apple.quarantine` and its path remove the mark.

## Any of my devices

From v0.4, with at least two other devices, **Any of my devices** sends a file to all of them. Each one asks, and the one where you choose **Save** gets it. The others then say where it is. **Decline** ends it on all of them.

It's never saved by itself, also with **Save automatically** on. For that, send it to one particular device.

## Not added, another device answered

It means that somebody else nearby is adding a device too, and none of the devices that answered had your code. Show a new code, or scan it.

## Someone else used this code

Two devices used the same QR code, so someone else may have seen or photographed it. Nothing was added. Start again somewhere others can't see your screen.

Only approve a new device while it says it's waiting for you.

## This code adds a device, or a person

A code works for one thing only. **Add a device** in **You** is for your own phones and computers, which then share everything. **Add a person** in **People** is for somebody else. The two of you can send each other files, but neither sees the other's devices or files.

If it says **Wrong code**, check the digits, and that both of you chose **Add a person**, or both **Add a device**. After a wrong code, the next one takes a few seconds longer, so that nobody nearby can guess quickly.

## Sending to people is experimental

Nobody outside the project has checked the cryptography for this yet. A mistake in it could let others read what you send or learn who you know, so don't send anything that must stay secret. The project's own checks of [v0.3](checks/v0.3-cryptography.md) and [v0.5](checks/v0.5-cryptography.md) have the details.

## Adding a person

You have to be together. One shows a code, the other scans or types it, and both approve. It works over Wi-Fi or Bluetooth, without internet. All your devices then know the person.

**Not finished** means that the connection was lost at the last step. Add each other again, which repairs it.

The name you choose for yourself is what they see. You can call them something else, and only your devices show that. If their name changes, Bound keeps the old one until you choose **Use**.

## Sending to a person nearby

Bound has to be open on both devices, on the same network or close together. People who can be reached now say **Nearby**. Whatever you send always asks them first, and only one of their devices saves it.

If somebody next to you isn't **Nearby**, check that **Show me to people nearby** is on in **Settings** on both devices. It's a setting for each device. While it's off, people neither see this one nor are seen by it. Your own devices still see each other.

**Not sent, waiting for Sam's devices** means that Bound has no keys from them yet. Open Bound near each other once, with its latest version on both.

A picture from a person stays covered until you choose **Show preview**. **Save automatically** is only for your own devices.

## Sending to a person who's far away

Files go to **their** relay, where they wait until one of their devices gets them. You don't need a relay of your own for that. Once it says **Sent**, you can put your phone away. **Sends through**, on the person's screen, shows which relay it is.

If they have no relay, Bound says so before you send. The file then waits on your device until you're near each other. If they add a relay later, your Bound learns of it when you're next near each other, or through your own relay if you have one.

- **Not sent, Sam's relay is offline:** leave Bound open, or open it again later. It goes on by itself.
- **Not sent, Sam's relay is full:** the files that you've sent wait there until Sam saves or declines them, and there's only so much room for each person. It goes on once there's room.
- **Not sent, no longer available:** the relay takes nothing from you any more. Sam may have removed you or changed relays. If you still want to send each other files, meet and add each other again.

Bound asks a person's relay only while a file of yours is there or on its way, and otherwise once a day at most. That relay's operator sees a network address, sizes and times, but no names.

## Getting files from a person

Through a relay, they reach you only through your own. All of your devices ask, and the first one where you choose **Save** gets the file. The others then say where it went.

If your relay's screen says **This relay only takes files from your own devices**, whoever runs it has turned files from people off.

One person can't fill your relay, as each has a limited share, and at most 50 files can wait. If somebody sends too much, remove them. Their waiting files go too.

## Removing a person

You can't send each other files any more, and they aren't told. Files already saved stay. **Not updated** on one of your devices means that it hasn't heard yet. To undo it, add each other again.

If you remove one of your devices, the people that it had added need your approval. Usually you confirm both at once, for example with Face ID or your fingerprint. Otherwise, **People** says **Sending paused** until you approve them or remove them.

## Your recovery key

The 24 words let you add a new device and remove the old ones if you lose them all. Anyone with the words can do the same, so keep them on paper, somewhere safe. If you use a relay, keep its address with them.

Bound doesn't move to a new phone with a backup. Add the new phone from another device, or use the recovery key. Files that were still waiting can't be recovered, so send them again.

If your relay has your people, Bound shows them to you first. Remove anyone who shouldn't be there. Until you've answered, nothing goes to them or comes from them.

## Setting up again for version 0.5.0

Version 0.5.0 has new keys that quantum computers can't break. Nothing made with the old ones works with it, so every device starts afresh:

1. Update your relay, if you run one, and then all your devices.
2. Choose **Set up** on one device, and save the new recovery key. The old one no longer works, so destroy it.
3. Add your other devices, your relay and your people again.

Files you saved are still there. Files that were still waiting are gone, so send them again.

## Removing a device

A removed device gets no new files. Files it already saved stay on it. **Not updated** means another of your devices hasn't heard about the removal yet. It will when it next connects.

## Deleting your identity

**Delete my identity**, at the end of **Settings**, deletes your keys, people, history and settings on this device, and everything about you at your relay, also files that still wait there. Files you saved stay, and so does what people already have from you. Nobody can undo it, not even with your recovery key.

Your other devices share the identity, so it ends for them too. They say **Your relay doesn't know you**. Delete it on each of them as well. To give away or drop only one device, remove it from another one instead.

**Not deleted yet** means that a relay couldn't be asked. Try again later. If you delete it only on this device, that relay keeps your IDs, and files until they expire. Then only its operator can remove you.

If a relay says **Doesn't know you** and you deleted nothing, its operator may have removed you or lost the data. Remove the relay in Bound, then add it again with a new code.

## Sending paused, devices changed twice

Two of your devices changed the device list while they were apart. If you didn't make both changes, one device may be in someone else's hands. Keep the version you recognize, and confirm with your recovery key.

## Bound on Android

Bound needs Android 12 or later, and a screen lock.

- **Files arrive while Bound is closed** only if your relay can send notifications through Google, and the phone has Google Play services. Otherwise they wait at the relay until you open Bound. **Settings** says so if that's the case.
- **After "Force stop"** in Android's settings, nothing arrives until you open Bound again.
- **Saved files** are in Downloads, and photos and videos in Photos.
- **Two Android phones** can't add each other over Bluetooth. Connect both to the same Wi-Fi.
- **"Nearby devices" is off** means that Android doesn't let Bound look for your devices. Choose **Settings**, then allow it under the permissions.

**Keep your screen lock.** If you remove it, Android deletes the key that confirms changes, and a new lock doesn't bring it back. The phone still gets files, but it can't add or remove anything. Then remove it on another of your devices, and add it again. Changing the PIN or adding a fingerprint is fine.

## Updates on the Mac

Bound for Mac asks GitHub once a day whether there's a new version. It installs one when its window is closed and no file is moving or waits for you, and is back in the menu bar a moment later. Only versions signed by Bound's publisher are installed.

GitHub sees your IP address, the time and the version you have. It learns nothing about you, your devices or your files.

You can turn off **Update automatically** in Settings. Bound then contacts GitHub about updates only when you choose **Check for updates**. If macOS asks for your permission to install one and you refuse, Bound goes on as before and only offers that version in Settings.

**Not updated, move Bound to Applications** means that macOS runs Bound from a temporary place. Quit it, move it to your Applications folder in Finder and open it again.

## What the relay can see

The relay can't read your files or their names. It can see sizes, timing and network addresses.
