# E22: Folders

For v0.4.0. Only between own devices, and Bound doesn't filter what's in them. [Where it stands](README.md#where-v040-stands)

## E22-01 Pack a folder so that it reads one way only
**As a** maintainer **I want** one strict form for a folder **so that** no two programs see different things in it.

M14 · Size M · Depends on: E9-04 · Spec: [a folder is one file](../protocol.md#folders)

- Given a folder, when it's packed twice, then the bytes are the same, and nothing in them says when or by whom.
- Given folders in folders, empty ones, empty files, hidden files, and names with umlauts and emoji, then all are there after unpacking, with the same names and bytes.
- Given a program without an ending, such as `awk`, then it's still a program after unpacking. No other permission is written, and one that's found makes the whole folder refused.
- Given a link to something in the folder, also through other links, then it's packed as a link. An absolute one, one that leads out at any step, a circle and one to nothing are left out and counted.
- Given a folder of over 4 GB, or with more than 65,535 items, then it packs and unpacks too.
- Given a ZIP that isn't exactly what Bound would have written, such as compressed, with a comment, with two lists that differ or with anything after the end, then it's refused whole.
- Given a name that's empty, `.` or `..`, has `/` or a zero byte in it, or comes twice, then it's refused whole.
- Given more than 100,000 items, 64 levels, 255 bytes for a name or 800 for a path, then packing and unpacking both refuse.
- Given random and damaged input, then reading it never crashes and never takes more memory than the limits allow.
- Given the shared test vectors, then there are good and bad folders among them, and none of the old vectors changed.

## E22-02 Send a folder from my Mac
**As an** owner **I want** to drop a folder on Bound **so that** I don't have to pack it first.

M14 · Size M · Depends on: E22-01, E10-01 · Spec: [what a folder carries](../protocol.md#names-links-and-limits)

- Given a folder or an app is picked, or dropped on the window or the Dock icon, then "Send to" shows its name, the number of files and the size, and it goes to an own device like a file.
- Given anything in it, whatever its kind, then Bound doesn't refuse or warn because of that.
- Given a folder, also together with files, then no person can be chosen, and I read why. From a person's own screen I read it as soon as I've picked the folder.
- Given links that lead outside, or things that aren't files, then "Send to" says how many will be left out **before** I send.
- Given something in it can't be read, then nothing is sent, and I read "Not sent, file can't be read".
- Given a file in it changes, appears or goes while it's encrypted, then nothing is sent, and I read "Not sent, folder changed".
- Given a file is replaced by a link meanwhile, then the link isn't followed.
- Given too many files, or names that are too long, then I'm told before I choose a device.
- Given a folder in iCloud whose files aren't on this Mac, then they're fetched first, and without internet I'm told that they can't be read.
- Given Bound stops while it's packing, then no copy that isn't encrypted is left anywhere.
- Given over the cellular or the relay's limit, or too little space, then it's as for a file of that size.

## E22-03 Send a folder from my iPhone
**As an** owner **I want** to send a folder from Files **so that** both my devices can do the same.

M14 · Size S · Depends on: E22-02, P20 · Spec: [screens](../ux.md#sending-a-folder)

- Given **Send** in Bound, then the menu has **Folder** besides **Photo** and **File**, and what I pick goes as from the Mac.
- Given the share sheet with a folder, then it says "Open Bound to send a folder" and sends nothing.
- Given a folder that came from a Mac, when I send it on to another Mac, then links and programs are as P20 found, and the help says what's lost, if anything.
- Given Bound closes or the phone locks after "Send", then the upload goes on, as for a file.
- Given Bound can't read the folder, or it's gone, then I read "Not sent, file can't be read".

## E22-04 Unpack without leaving the folder
**As an** owner **I want** a folder to stay inside its own place **so that** a stolen device of mine can't write anywhere else.

M14 · Size M · Depends on: E22-01, E5-04 · Spec: [on arrival](../protocol.md#unpacking)

- Given a complete file, then nothing is unpacked before its signature and hash were checked, and nothing written before every name and link was.
- Given names or links made to lead out, also through chains of links, circles, or a file "inside" a link, then nothing is saved, nothing outside has changed, and the sender gets a `failed` receipt.
- Given a good folder, then links are made after everything else, and nothing is ever written through one.
- Given anything is in the way in the private folder, then it isn't replaced, and unpacking ends.
- Given a half-unpacked folder is deleted, then links in it aren't followed.
- Given a folder that says it's from a person, then it's a plain file: it asks, is saved as a ZIP and isn't unpacked.
- Given an ordinary ZIP from anybody, then it isn't unpacked.
- Given too little space for the packed and the unpacked folder together, then I read "Not saved, 3.2 GB needed" before anything is unpacked.

## E22-05 Get the folder as it was
**As an** owner **I want** the whole folder to appear at once, as I sent it **so that** what's in it still works.

M14 · Size M · Depends on: E22-04, E5-01, E11-02, P22 · Spec: [on arrival](../protocol.md#unpacking)

- Given a folder arrives on the Mac, then it's in the inbox folder, and **Show in Finder** selects it. On the iPhone it's in the Bound folder in Files, with **Open in Files**, also if it's full of photos.
- Given links and programs in it, then they're as they were, and no name in it has changed.
- Given the disk can't hold it exactly, such as "a" next to "A", or links on a disk without them, then the ZIP is saved in its place, and I read "Saved as a ZIP" and why.
- Given there's already something named "Holiday", then it becomes "Holiday (2)". Nothing is merged or replaced.
- Given the Mac, then the folder and every file in it have the quarantine mark before anybody can see them.
- Given a notarized app, then its signature is still right, and macOS opens it as P22 found. Bound never opens or runs anything itself.
- Given Bound is stopped at any step, then after the next start there's one whole folder, and no leftovers.
- Given the disk fills up, or the inbox folder is gone, then nothing of it is left there, the sender isn't told "Delivered", and it's tried again as for a file.
- Given "Save automatically", and the folder was sent to this device, then it's saved without asking.
- Given I delete my identity, then packed and half-unpacked folders go, and saved ones stay.
