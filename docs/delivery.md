# Delivery

Status: draft

**Scope:** v0.1 sends from an iPhone to a Mac of the same owner, and v0.2 between all of the owner's devices, over LAN or relay. Sending to contacts is specified here but built in v0.3. Exact formats are in [protocol.md](protocol.md).

## Model

A file is addressed to a **person** and accepted on one of their **devices**. Sending to one of your own devices can target that device only ("My Mac").

- The **outbox** is a queue on the sending device.
- The **inbox** is a mailbox on the recipient's chosen relay. The sender's app learns its address from the recipient's identity log and uploads there directly. People on different relays can exchange files without a central directory.

## Encryption

**Decision (2026-12-28): files are encrypted to device keys, not to a key shared by all of a person's devices.** A shared key could be stored wrapped by each device's hardware key, but every device would have to unwrap it into app memory to use it. A compromised device could then copy it and use it elsewhere until it was replaced. It would also need replacing after every revocation, and sending to a single device needs device keys anyway.

1. Generate a random file key. Encrypt the file once, in authenticated chunks.
2. Encrypt a manifest: filename, type, size, preview and content hash.
3. Wrap the file key separately for each active device in the recipient's log.
4. Sign the transfer with the sending device's key. The signature is inside the encryption.

The relay stores the encrypted file **once**. Each extra device adds one small wrapped key (about 200 bytes with P-256, a little over 1 KB with a post-quantum hybrid), and only the accepting device downloads the file.

Each wrapped key names its recipient type. Only `device` is defined now; `person` is reserved so a shared key could be added without breaking the format.

Each wrap requires both the device's hardware key and a one-time prekey that the device published to its inbox. Destroying the prekey after use limits what a later device compromise exposes. If prekeys run out, a weekly rotated fallback is used. LAN and relay use the same encrypted file, so switching routes needs no re-encryption.

Use reviewed constructions (HPKE is the leading candidate). Reserve algorithm identifiers for post-quantum hybrids.

### Consequences

- Contacts can see how many devices a person has, though not their names.
- A device enrolled after a file was sent cannot open it by default. In a later release, an existing eligible device will be able to grant it access with the owner's approval, using a separate signed object so the original signatures stay valid. New devices never silently gain access. Transfers the sender targeted at one device can't be granted to another.
- If every device is lost, waiting files cannot be recovered, even with the recovery key.

## Accepting

1. Every eligible device can decrypt the manifest and show sender, name, type and size.
2. The person accepts on one device, which claims the transfer from the relay on a renewable lease.
3. (v0.3; until then a file is always for one device.) Other devices show "Accepted on My Mac". If the lease lapses, any of them can accept.
4. The device downloads, verifies, saves, and then sends a signed receipt.

Automatic saving is available only for files from the owner's own devices. It is off until the owner enables it on the receiving device.

**Decision (2026-12-28): upload happens before acceptance.** Otherwise the sender could not go offline. Approval controls what reaches the recipient's *devices*, not what encrypted data reaches their inbox. Only contacts can upload, each within a quota. LAN transfers send only the encrypted manifest before acceptance.

## Lifetime

- Expiry is fixed when the user taps Send and covers outbox and inbox time together.
- Default: 7 days. Minimum: 1 hour. Maximum: 30 days, or less if the relay operator sets it.
- The deadline is an absolute time, signed inside the transfer. The relay uses the earlier of that and its own maximum. Receivers enforce it too, on both routes, allowing 5 minutes of clock difference.
- A download already running at the deadline may finish until its current lease ends (at most 10 minutes). The lease can't be renewed.
- If a valid receipt shows the file was saved, **Delivered** replaces **Expired**.
- On receipt or expiry, the relay deletes the encrypted file and wrapped keys. It keeps a status record without content for 30 days so the sender can learn the outcome.
- An unfinished upload is deleted at expiry too.

## Sender-visible states

These are internal names. [ux.md](ux.md#sending-share-sheet) has the words people see. For example, Stored is shown as "Sent".

| State | Meaning | Can the sender go offline? |
|---|---|---|
| Queued | In the outbox | No |
| Sending | Upload or direct transfer in progress | No |
| Stored | The relay confirmed the complete upload | Yes |
| Delivered | The sender's app checked a signed receipt: a recipient device verified and saved the file | Done |
| Declined / Expired / Cancelled | Ended without delivery | Done |
| Failed | Stopped by a problem. The encrypted file is kept, so Retry works, until expiry or dismissal | No |

Transfer IDs are chosen by the sender and are unique, so retries never create a second upload or a second saved file. A retry sends the same encrypted file. If it can't be reused, the user sends again as a new transfer.

## Limits

Every limit is configurable. These are the defaults:

| Limit | Default | Set by |
|---|---|---|
| Largest file through a relay | 5 GB | Relay operator |
| Storage per identity | 20 GB | Relay operator |
| Largest file over LAN | None | - |
| Cellular use without asking, for sending and receiving | 200 MB | The owner of the phone, in app settings |
| Expiry | 7 days | Sender: a default in app settings, changeable per transfer |

- **Full inbox:** the relay refuses the upload. The transfer returns to **Queued** with the reason, and the app retries when it next runs.
- **Over the cellular limit:** the app waits for Wi-Fi and offers **Send now** or **Receive now**. If cellular use is off, it only waits. The limit counts for the relay, as direct transfers never use a cellular network.

## Cancelling

- **Queued or Sending:** the transfer stops and partial data is deleted.
- **Stored:** the relay is asked to delete it. If a device has already claimed it, cancelling is refused. An iPhone that downloads in the background can hold its claim for up to a day.
- **Delivered:** cannot be cancelled. The app never claims to remove a file from another device.

## Transport constraints

- Relay uploads are HTTPS requests of at most 64 MiB each, from already encrypted files on disk, so iOS can continue them after the share sheet closes. Force-quitting the app cancels them ([architecture.md](architecture.md#ios-behaviour)).
- Policy is checked before a route is chosen. A blocked transfer is blocked on every route.
- Bound uses LAN and relay only. Offline radio paths are prototyped alongside it.

## Sending to people

> **Proposed for v0.3, not approved.** Nothing here is built, and it changes nothing for v0.1 and v0.2.

**The way of a file**, from Ana to Sam:

1. Ana picks Sam, not a device. Her app encrypts the file once, with the key wrapped for each of Sam's devices.
2. If one of Sam's devices is near, it's offered there directly. That device gets only what the approval shows.
3. Otherwise it goes to **Sam's** relay, where it counts against Sam's storage ([decision 0006](decisions/0006-files-wait-at-the-recipients-relay.md)). Ana needs no relay. After "Sent", her phone can be off.
4. All of Sam's devices ask. He accepts on one, and that one gets it ([decision 0011](decisions/0011-one-device-takes-a-persons-file.md)). The others say which device has it.
5. The relay deletes its copy, and Ana sees "Delivered". She doesn't see which device it was. Her app could tell, because the receipt is signed by that device, but it has no name for it.

| Who has a relay | Ana sends to Sam | Sam sends to Ana |
|---|---|---|
| Both | Direct, or Sam's relay | Direct, or Ana's relay |
| Only Sam | Direct, or Sam's relay | Direct only |
| Neither | Direct only | Direct only |

**Approval.** A file from a person always asks. "Save automatically" stays for the owner's own devices, and its setting says so. Offering it for people would take one switch for each person, but then somebody else decides what lands on the disk.

**The preview** of a file from a person isn't opened until it's tapped. So nobody can put a picture on somebody's screen unasked, and a harmful one can't attack the program that shows it.

**Two devices accept at once.** At one relay, or from one sending device, the first gets the file. If one device takes it from the relay while another takes it directly from a sender without internet, both save it. Nothing is lost or damaged by that.

**A device added after a file was sent** can't open it, as before. The others can.

### Limits for people

| Limit | Default | Set by |
|---|---|---|
| Room at the relay for one person | 5 GB, and always enough for one file of the largest size | Relay operator |
| Room for all people together | 10 GB of the owner's 20 GB | Relay operator |
| Files waiting from one person | 50 | Fixed |
| Unfinished uploads by one person | 5 | Fixed |
| Notifications because of one person | 10 an hour | Fixed |
| Largest file, expiry, cellular use | As for own devices | As before |

If Sam's share for Ana is full, her app says "Not sent, Sam's relay is full" and tries again later. Sam's own files aren't affected. There's no setting for each person in the app. Whoever is a nuisance can be removed.

**What somebody can do with a code or key they shouldn't have:**

| They have | They can | They can't |
|---|---|---|
| A photo of a code for a person, over 10 seconds old | Nothing. If they try while the session lasts, it stops with a warning | Connect |
| A code within those 10 seconds, and are near | Show up as a person to add, under any name. If the real one connects as well, both stop with a warning | Be added without approval on the owner's device, become a device, or see a file or another person |
| A place on the list, because the owner approved them | Send files that ask, up to their share. See when the owner is near | Save anything unasked, or see the owner's devices' names or other people |
| A drop's key, from one of the person's devices | Fill that person's share at the relay with rubbish that's never shown | Send a file in the person's name, or read one |

## Open questions

- Quotas per contact. An answer is [proposed for v0.3](#limits-for-people).
- Whether to pad the number of wrapped keys and the file size.
- Whether the relay needs to know which device sent a contact transfer. [Proposed](decisions/0007-the-relay-knows-a-drop-not-a-sender.md): no.
