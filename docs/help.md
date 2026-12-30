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

## Someone else used this code

Two devices used the same QR code, so someone else may have seen or photographed it. Nothing was added. Start again somewhere others can't see your screen.

Only approve a new device while it says it's waiting for you.

## This code adds a device, or a person

A code works for one thing only. **Add a device** in **You** is for your own iPhones and Macs, which then share everything. **Add a person** in **People** is for somebody else. The two of you can send each other files, but neither sees the other's devices or files.

If it says **Wrong code**, check the digits, and that both of you chose **Add a person**, or both **Add a device**.

## Sending to people is experimental

Nobody outside the project has checked the cryptography for this yet. A mistake in it could let others read what you send or learn who you know, so don't send anything that must stay secret. The project's [own check](checks/v0.3-cryptography.md) has the details.

## Adding a person

You have to be together. One shows a code, the other scans or types it, and both approve. It works over Wi-Fi or Bluetooth, without internet. All your devices then know the person.

**Not finished** means that the connection was lost at the last step. Add each other again, which repairs it.

The name you choose for yourself is what they see. You can call them something else, and only your devices show that. If their name changes, Bound keeps the old one until you choose **Use**.

## Sending to a person nearby

Bound has to be open on both devices, on the same network or close together. People who can be reached now say **Nearby**. Whatever you send always asks them first, and only one of their devices saves it.

If somebody next to you isn't **Nearby**, check that **Show me to people nearby** is on in **Settings** on both devices. It's a setting for each device. While it's off, people neither see this one nor are seen by it. Your own devices still see each other.

**Not sent, waiting for Sam's devices** means that Bound has no keys from them yet. Open Bound near each other once, with its latest version on both.

A picture from a person stays covered until you choose **Show preview**. **Save automatically** is only for your own devices.

## Removing a person

You can't send each other files any more, and they aren't told. Files already saved stay. **Not updated** on one of your devices means that it hasn't heard yet. To undo it, add each other again.

If you remove one of your devices, the people that it had added need your approval. Usually the same Face ID, Touch ID or passcode covers both. Otherwise, **People** says **Sending paused** until you approve them or remove them.

## Your recovery key

The 24 words let you add a new device and remove the old ones if you lose them all. Anyone with the words can do the same, so keep them on paper, somewhere safe. If you use a relay, keep its address with them.

Bound doesn't move to a new phone with a backup. Add the new phone from another device, or use the recovery key. Files that were still waiting can't be recovered, so send them again.

## Removing a device

A removed device gets no new files. Files it already saved stay on it. **Not updated** means another of your devices hasn't heard about the removal yet. It will when it next connects.

## Sending paused, devices changed twice

Two of your devices changed the device list while they were apart. If you didn't make both changes, one device may be in someone else's hands. Keep the version you recognize, and confirm with your recovery key.

## Updates on the Mac

Bound for Mac asks GitHub once a day whether there's a new version. It installs one when its window is closed and no file is moving or waits for you, and is back in the menu bar a moment later. Only versions signed by Bound's publisher are installed.

GitHub sees your IP address, the time and the version you have. It learns nothing about you, your devices or your files.

You can turn off **Update automatically** in Settings. Bound then contacts GitHub about updates only when you choose **Check for updates**. If macOS asks for your permission to install one and you refuse, Bound goes on as before and only offers that version in Settings.

**Not updated, move Bound to Applications** means that macOS runs Bound from a temporary place. Quit it, move it to your Applications folder in Finder and open it again.

## What the relay can see

The relay can't read your files or their names. It can see sizes, timing and network addresses.
