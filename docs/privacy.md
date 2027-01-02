# Privacy policy

Effective 2 January 2027, for the test versions of Bound on iPhone, Mac, Android and Windows. Bound is published by [haukened](https://github.com/haukened), one person, called "I" here.

**Bound sends me nothing.** It has no account, ads, analytics or tracking. The only exception is a relay that I run, if I've invited you to it.

## On your device

Your keys, your devices and people, and the history of your files stay on your device. Files are encrypted before they're sent, and only the devices they're for can open them.

**Delete my identity**, in Settings, deletes all of this except files you saved. Do it on each of your devices.

## People you add

They get the name you chose, IDs and public keys of your devices, your relay's address if you have one, and the files you send them. Removing somebody doesn't delete what they already have.

## Nearby

While Bound looks for your devices and people, others on the same network or close to you can see that a device uses Bound, its network address, and roughly how many people you've added. The system may also show the device's name.

## If you use a relay

A relay holds files for devices that are away. You don't need one, and anybody can run one. Whoever runs it is responsible for it.

It can't read files, their names, or the names of devices and people. It keeps only what it needs to deliver files and to stop abuse:

| What | How long |
|---|---|
| Encrypted files | Until they're delivered or expire, 30 days at most |
| Times, sizes and results of transfers, with random IDs | About 30 days after they end |
| IDs and public keys of your devices, and your encrypted list of people | Until you delete your identity, or its operator removes you |
| What Apple or Google needs to notify your phone | Until you turn notifications off, or 90 days after Bound last renewed it |
| Network addresses of requests that it refused | As long as its operator keeps logs |

**Delete my identity** also deletes everything about you at your relay and at those you used before, except lines in its logs. If one can't be reached or is too old, Bound says so. Then ask its operator to remove you. For mine, ask me. Copies can stay in my relay's backups for up to 12 months. For another relay, ask its operator.

Only leaving a relay doesn't delete your IDs there.

If you've added people, their relays may have a small encrypted note from you, which only they can open. It stays until they remove you.

A file for somebody else goes through their relay if they're away. Its operator can then see your network address, and the file's size and time.

## Apple, Google and GitHub

- **Notifications on the iPhone** go through Apple. It learns that a file is waiting, and nothing about the file or who sent it. Turn them off in Settings.
- **Notifications on Android** go through Google, if your relay can do that. Google gets an ID for Bound on your phone, and details such as the phone's model and the versions of Android and Bound. It learns when something is waiting and your relay's address, and nothing about the file or who sent it. Turn notifications off in Settings, and Bound has Google delete the ID. That can take Google [up to 180 days](https://firebase.google.com/support/privacy). Without notifications, or without such a relay, Bound sends Google nothing.
- **The Mac app** asks GitHub about once a day whether there's an update. GitHub sees your network address, your version of Bound, and perhaps your languages. Turn this off in Settings.
- **TestFlight** shows me your version of Bound, how often you opened it, crashes, and the feedback you send. Apple may include your name and email address.

I use what reaches me only to fix Bound, answer you, and run and protect my relay. I don't sell it or pass it on.

## Debug log

It's off unless you turn it on, and it stays on your device unless you share it. It has no names or addresses, but it shows when you used Bound. An issue on GitHub is public, so read the log before you attach it.

## Questions and changes

To ask what I have about you, or to have it deleted, [open an issue](https://github.com/haukened/bound/issues). Issues are public, so only say that you'd like to be contacted. If this policy changes, the new one appears here with a new date.
