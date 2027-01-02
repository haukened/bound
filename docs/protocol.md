# Protocol

Status: **provisional** until the prototypes pass. Version 2, from v0.5.0.

All structures are deterministic CBOR. Signatures are ML-DSA-65 over a purpose label (for example `bound/v2/transfer/receipt`) followed by the encoded structure. Unknown versions and algorithms are rejected, and version 1 is one of them.

## Keys and sizes

| Used for | Algorithm | Public key | Result |
|---|---|---|---|
| Signing: a device's signing and admin key, the recovery key, drops | ML-DSA-65 ([FIPS 204](https://doi.org/10.6028/NIST.FIPS.204)) with an empty context | 1,952 bytes | Signature, 3,309 bytes |
| Opening: a device's agreement key, prekeys, the recovery key | MLKEM768-P256 with HPKE ([draft-ietf-hpke-pq](https://datatracker.ietf.org/doc/draft-ietf-hpke-pq/), KEM `0x0050`) | 1,249 bytes: 1,184 of ML-KEM-768, then an uncompressed point | Key share, 1,153 bytes: 1,088 of ML-KEM-768, then an uncompressed point |
| The key in a QR code, and CPace | P-256 | 33 and 65 bytes | [ML-KEM follows inside the channel](#ml-kem-inside-the-channel) |

- **IDs stay SHA-256 hashes** of 32 bytes. So an ID in a header, a name or a list is no longer than before.
- **Secrets hold as long as either ML-KEM or P-256 does.** Signatures depend on ML-DSA alone, because a signature only has to hold while it's checked.
- **Any 1,952 bytes are a signing key** to ML-DSA. An opening key is refused if one of its ML-KEM numbers isn't below 3,329, or its point isn't on the curve.
- **With a private key in hardware,** the platform does one step with each half: ML-KEM-768 on the first 1,088 bytes of the share, and P-256 key agreement with the other 65. It gives back 32 bytes each. The core joins them as the draft says, with `SHA3-256(ML-KEM result || x coordinate || share's point || own point || "MLKEM768-P256")`, and goes on with HPKE.
- **A message of more than 16 KiB is hashed first.** What's signed is then `bound/v2/long-message` followed by the SHA-512 hash of the whole message, with its label. Windows signs at most 32,767 bytes with a key that it keeps isolated, and a batch of 100 prekeys has 125,000. It's the length that decides, for every kind of message and on every platform, so there's one way to sign each. SHA-512 is used because FIPS 204 wants a hash at least as strong as the key.
- **Signing in software** (recovery key and drops) uses the deterministic form of ML-DSA. Hardware may use the randomized one. Both are checked the same way.

### What the sizes change

| What | Before | From v0.5.0 | Limit |
|---|---|---|---|
| One sealed secret of 32 bytes | 113 bytes | 1,201 bytes | Exact |
| Wrapped file key, sealed twice | 194 bytes | 2,370 bytes | 1 MiB for part 0, which has room for all 256 |
| Entry that adds a device | 0.3 KB | 15 KB | 64 KiB, as before |
| Entry that removes one, with 32 readers | 4 KB | 43 KB | 64 KiB, as before |
| Log of three devices | 1 KB | 50 KB | See below |
| Batch of 100 prekeys | 4 KB | 129 KB | 1 MiB directly. At a relay, 256 KiB for a pair of devices |
| Note for a person with three devices | 7 KB | 0.1 to 0.2 MB | 2 MiB, before 1 MiB |
| A person with three devices in the [list](#the-list-of-people) | 3 KB | 60 KB | 16 MiB for the list, before 4 MiB |
| Header of a request to a relay | 0.3 KB | 4.8 KB | 5.5 KB |
| First message after a QR code | 0.2 KB | 1.3 KB | 4 KiB, as before |

- **A log has at most 256 entries,** before 1,024, and 8 MiB. Every length in it is fixed or limited, so the largest log that the other rules allow is 7.2 MB. So nobody can fill it up in bytes to stop a removal. With 1,024, a relay would have to take 32 MiB from anyone. 128 changes by devices are enough for a lifetime of adding and removing.
- **A list of people** has room for 250 people with three devices each. With more, the longest logs are left out, as before, and up to 500 still fit. Devices then get those logs from notes.
- **Every request to a relay has one signature in one header.** nginx and Apache accept 8 KB for a header unless told otherwise, so nothing has to be moved into the body. That matters for uploads in the background, which are prepared in advance.
- **Prekeys stay at 100.** Fewer would save 60 KB a week for each pair of devices, and run out sooner.
- **Bluetooth** only carries what adding a device needs: about 75 KB with three devices.
- Keys aren't sent once and named by their hash later. It would make logs and notes smaller, but everything that reads them would need a place to look keys up, and an answer for a missing one.

## Identity log

Each entry contains: `version`, `sequence`, `previous_hash`, `time`, `type`, `body`, and one or more signatures. Entry types and required signers are listed in [identity.md](identity.md).

- **Hash:** SHA-256 over the label `bound/v2/log-entry` and the encoded entry **without** its signatures. Signing the same entry again therefore doesn't create a conflict. The identity ID is the hash of entry 0.
- **Signatures** cover the same bytes. An entry has exactly the signatures its type requires, and no others.
- **`time`** is what the signing device claims. It's only for display and never decides anything.
- **A device** is listed with its signing, agreement and admin public keys and whether it says they are in secure hardware. Its ID is the SHA-256 hash of its signing key. No key may appear twice in a log, so a removed device returns only with new keys. For agreement keys that goes for each half: the ML-KEM key, and the x coordinate of the point.

Rules for accepting a log:

1. Sequence numbers are continuous and hashes link.
2. Every signer was active immediately before the entry. A new device also signs its own arrival, in entry 0 too, with both its admin key and its [signing key](#what-a-new-device-proves). So does a new recovery key. Otherwise someone could present another person's device or recovery key as theirs.
3. If two valid entries share a sequence number, stop using the log for new transfers.
4. A recovery-signed entry may name an earlier entry as its predecessor. It replaces everything after that point. If both branches contain a recovery-signed entry, treat as conflict and stop. [Settling a conflict](identity.md#conflicts-and-stolen-devices) uses this: the recovery key signs an existing entry again, in place of its device. A device that has the same entry with both signers keeps the recovery key's.
5. **Replacing the recovery key is final.** Once a verifier has accepted a replacement, it rejects any branch that omits it, so the old key can't undo it.
6. A device with any restriction can't sign log entries that change devices, policy or the relay. Only an unrestricted device or the recovery key can.
7. Never accept a shorter log than one already seen, except under rule 4.

**Encoding.** Arrays in a fixed order, with no maps. A decoder encodes what it read again and rejects the entry unless the bytes are identical. An entry is at most 64 KiB, a sealed name or relay address 512 bytes, and a log 256 entries and 8 MiB. From entry 128 on, a device can only revoke devices or, with the recovery key, replace that key. So a device can't fill the log to keep itself from being removed. Entries signed by the recovery key can use the whole log.

**Devices.** At most 16 at once, or 32 if the recovery key signs, so that a thief who filled the list can't keep the owner out. A removal holds a sealed secret for each device that stays, so without a limit it might not fit in an entry.

```text
log        = [entry, ...]
entry      = [content, [[signer, signature], ...]]
content    = [2, sequence, previous_hash, time, type, body]
signer     = device ID, null for the recovery key, true for the new recovery key in type 4,
             or false for the new device's signing key in types 0 and 1
device     = [signing_key, agreement_key, admin_key, protection, sealed_name]
policy     = [may_send, may_receive, may_use_relay]
```

| Type | Body |
|---|---|
| 0 Create | `[device, signing_key, agreement_key, sealed_secrets]` |
| 1 Enroll | `[device, policy]` |
| 2 Revoke | `[device ID, [[reader, sealed_secret], ...]]` |
| 3 Set policy | `[device ID, policy]` |
| 4 Replace recovery key | `[signing_key, agreement_key, sealed_secrets]` |
| 5 Set relay | `[sealed_relay or null]` |

Keys and signatures have the [sizes above](#keys-and-sizes), hashes and IDs are 32 bytes, and `time` is in seconds since 1970. `previous_hash` is all zeros in entry 0. `protection` is 0 for secure hardware and 1 for software. In types 0 and 4, the two keys are the recovery key's.

<a id="what-a-new-device-proves"></a>**What a new device proves.** Create and enroll entries bring a device's three public keys.

| Key | Proof |
|---|---|
| Admin | Signs the same bytes as the other signers, as the device's ID |
| Signing | Signs `bound/v2/new-device` followed by those bytes, as signer `false`. The label keeps this apart from everything else that this key signs |
| Agreement | None, as it can't sign. The device's other two keys vouch for it, because the bytes they sign contain it |

So whoever adds a device has its signing key, which its ID stands for, and nobody can list another person's device as their own. A log without either proof is refused, also when the recovery key adds the device. It isn't proven that the device can open what is sealed to its agreement key. A device that lists a key it doesn't have, or somebody else's, harms only itself: it can't read what's sealed for it, and whoever has that key could.

**Owner secrets** are 32 random bytes shared by all the owner's devices. The first is made with the identity, and a new one whenever a device is removed.

- **Who gets them:** a revoke entry holds the new secret for every device that remains, in order of their IDs, and then for the recovery key (reader null). Any other list is rejected, so no device is left out by mistake. Create holds the first secret for the recovery key, and a replacement holds all of them for the new one: 1,201 bytes, and 32 more for each removal before it. A log with any other length is refused. A new device gets them while [enrolling](#enrollment).
- **How they're sealed:** HPKE as for [file keys](#wrapping-the-file-key), in base mode to the reader's agreement key, with `info` `bound/v2/owner-secrets`. The result is the 1,153-byte key share, then the ciphertext of one or more secrets, oldest first. In a revoke entry that's one secret, 1,201 bytes, and any other length is rejected.
- **If one can't be opened,** a device still follows the log and puts random bytes in the secret's place. So does the recovery key. Otherwise a thief could sign a removal that holds rubbish, and devices would never hear that the thief was removed. The next removal brings everyone a good secret.
- **What comes from them:** HKDF-SHA256 with an empty salt gives the discovery key (`bound/v2/discovery`) and the log key (`bound/v2/log`), 32 bytes each.
- **Names and relay details** are sealed with AES-256-GCM under the log key: a random 12-byte nonce, then the ciphertext. The associated data is `name` and the device ID, or `relay`. The secret to use is the newest one before that entry, so its number is the count of revoke entries before it.

**Recovery key.** 32 random bytes, shown as 24 BIP-39 words. HKDF-SHA256 with an empty salt gives two 32-byte seeds, labelled `bound/v2/recovery/signing` and `bound/v2/recovery/agreement`. The first is the seed of an ML-DSA-65 key (`ξ` in FIPS 204). The second is the seed of an MLKEM768-P256 key, which is what the draft calls its private key.

Two devices that change the log while apart create a conflict. To make this rare, a device fetches the latest log from the relay, if one is reachable, before signing a change. A conflict is resolved with the recovery key.

## Enrollment

The device already in the identity is **E**, the new one **N**. Either can be the one that shows. If there's a phone, it scans the other device's QR code. If nothing can scan, one device shows a short code and the other types it.

**Being nearby or on the same network proves nothing.** Only the QR code or typed code does.

### With a QR code

1. The showing device makes a fresh key pair and a random 256-bit secret. The QR code carries the protocol version, its purpose (add a device or add a person), the device's role (E or N), the fresh public key, the secret, a random 128-bit session ID and its local addresses.
2. **The secret changes every 5 seconds.** Only the current one and the one before it are accepted, so a photo is useless within about 10 seconds. The public key and session ID stay the same.
3. The scanning device connects and opens an HPKE channel to that public key in pre-shared key mode, using the secret. This proves to the scanner that it reached the device whose screen it saw, and to the other device that the scanner saw its screen. Keys for replies come from the HPKE exporter.
4. The QR code disappears once a device has connected.

**Every code has one purpose.** Codes for adding a device and adding a person share a design and a scanner, but nothing else. Each is made for one session, with its own key, secret and session ID, and never reused for the other purpose. The purpose is in the prefix and in the HPKE `info`, so changing it breaks the channel. In the core they are separate types, so one can't be passed where the other is expected. A code for a person can never add a device, and the reverse. Typed codes work the same way: the purpose is an input to CPace.

**Nearby only.** The scanner connects over Bluetooth, or to an address on a network it is directly attached to. It never connects through a router, VPN or the internet, so a code on a website or in an email leads nowhere.

**Contents.** `BOUND2D:` for a device or `BOUND2P:` for a person, followed by the encoded fields in base45 ([RFC 9285](https://www.rfc-editor.org/rfc/rfc9285)). The digit is the protocol version. The fields are encoded like log entries: fixed order, no maps, and refused unless encoding them again gives the same text.

```text
device     = [role, key, secret, session, [address, ...]]
person     = [key, secret, session, [address, ...]]
address    = 4 or 16 bytes of IP address, then 2 bytes of port, highest byte first
```

`role` is 0 for E and 1 for N, `key` is a compressed P-256 point of 33 bytes, `secret` 32 and `session` 16. A code carries at most two addresses, and none if the device can only be reached over Bluetooth. Loopback, multicast, broadcast and unspecified addresses, port 0, and IPv4 addresses written as IPv6 are refused.

The longest code is 199 characters, which fits a version 8 QR code at error correction level M. It isn't a link. Anything else is refused, and the reader tells apart a code that isn't Bound's, one from a newer or an older version, one for the other purpose and a damaged one.

**Opening the channel.** HPKE uses DHKEM P-256, HKDF-SHA256 and AES-256-GCM in PSK mode. The PSK is the secret, and `psk_id` is `bound/v2/pairing/qr`. `info` is one of these labels followed by the session ID:

- `bound/v2/pairing/device/existing` or `bound/v2/pairing/device/new`, naming the device that showed the code
- `bound/v2/pairing/person`

The scanning device's first message is the 65-byte HPKE key share, then its [ML-KEM key](#ml-kem-inside-the-channel) sealed as HPKE message 0 with no associated data. The showing device tries the secrets that still work.

### With a typed code

1. The showing device displays 8 random digits. The first two find the session and are public. The other six are the secret.
2. Both run CPace, a password-authenticated key exchange (PAKE), with the six digits. Someone listening can't work them out. An attacker who gets in between has one guess in a million against each device.
3. **One wrong code ends the session.** The next attempt gets a new code. The session also ends if a second device tries before the first has proved it knows the code.

**Digits that nobody nearby uses.** Before it shows a code, a device looks around for up to a second, for services of others that show one ([Wi-Fi and Bluetooth](#wi-fi-and-bluetooth)). Its first two digits are any that it hasn't seen, or any at all if it has seen all 100 or can't look. The other six are chosen first and don't depend on it. Two devices can still begin with the same digits, for example if neither could see the other.

**The exchange.** CPace is used as in [draft-irtf-cfrg-cpace-21](https://datatracker.ietf.org/doc/draft-irtf-cfrg-cpace/21/), suite `CPACE-P256_XMD:SHA-256_SSWU_NU_-SHA256`, with roles and key confirmation.

| Step | From | Contents |
|---|---|---|
| 1 | Showing | Session ID, 16 bytes |
| 2 | Typing | Its share, 65 bytes |
| 3 | Showing | Its share, 65 bytes, and its proof, 32 bytes |
| 4 | Typing | Its proof, 32 bytes, and its [ML-KEM key](#ml-kem-inside-the-channel) as message 0 of the channel |

- The PRS is the six secret digits as ASCII, `sid` is the session ID, and both associated data fields are empty. `CI` is the same purpose label as for a QR code, followed by the two public digits.
- The proofs are the draft's HMAC tags. Each side checks the other's before it trusts anything else. A message that merely decrypts isn't enough, because one AES-GCM ciphertext can be made to decrypt under many keys, which would allow many guesses at once.
- The first channel's keys come from HKDF-SHA256 with an empty salt, the CPace key as input, and the labels under [Messages](#then-either-way).
- After a dropped connection, the same device sends the same share and proof again, and gets the same answer.

**Finding the right device.** Others nearby can show a code that begins the same, so the typing device connects to every one that may be the right one. They take turns, and it sends its share only to the one whose turn it is.

- A turn lasts 5 seconds, or 10 over Bluetooth. It ends early if the connection closes, or if anything comes that doesn't belong there, such as `pairing_over`. The next is the device that had the fewest turns. The session ID tells devices apart, so one on both Wi-Fi and Bluetooth counts once.
- Silence isn't an answer. A device that was passed over gets another turn later, with the same share for the same session ID. For that device it's the same try. If it answers when it isn't its turn, the answer waits until it is.
- **At most one answer is checked each time the code is typed,** because each check is a guess at the code. If it's wrong, the attempt ends, whoever else is there. If it's right, the typing device closes all other connections, and from then on only accepts the same device again.
- If the same code is typed again, devices whose answer wasn't checked come first, with the same share as before. Others wait for them for up to 10 seconds.
- A connection that names no session within a turn's time, or stays silent for two turns, is closed. The device can come back on a new one.
- After a wrong answer, the typing device waits 10 seconds before it tries the next typed code. The user can type it meanwhile. QR codes don't wait, and there's no limit on how many codes can be tried. Even somebody who typed codes without a break would let an attacker nearby guess no more than 360 times an hour, each with one chance in a million.
- If no answer could be checked before the session expires, the user learns whether any device was there at all.

### ML-KEM inside the channel

A recording of a typed code's exchange, or a photo of a QR code together with one, could be opened once P-256 is broken. So both devices agree on a second secret with ML-KEM-768 before they say anything, not even their names:

1. The scanning or typing device makes an ML-KEM-768 key pair and sends the public key, 1,184 bytes, encrypted in the channel that the code opened.
2. The showing device answers with the ML-KEM ciphertext, 1,088 bytes, as its message 0 in that channel.
3. Both derive all keys again, and use the first ones for nothing else.

This is HPKE once more: KEM ML-KEM-768 (`0x0041`), HKDF-SHA256 and AES-256-GCM in PSK mode. The PSK is 32 bytes that the first channel exports with the label `bound/v2/pairing/first`, and `psk_id` and `info` are both `bound/v2/pairing/inside`. So the new keys hold as long as either exchange does, and only for the two devices that saw the code. The code itself is no longer than before.

### Then, either way

1. Each side sends its device name, and N its device public keys and where they're kept, inside the channel.
2. The scanning or typing device shows that it's waiting for approval.
3. E shows N's name and asks for approval with user presence. If N is the one that showed the code, N's user must also confirm E's name, so that someone who photographed the code can't pull N into another identity.
4. E signs an enroll entry. It sends its complete log and the entry, but **not its signature**: whoever has everybody's signatures can add the device, even if this attempt ends without adding anything. New devices are unrestricted unless the user chooses otherwise here.
5. N checks the log, and that the entry describes N exactly. If N's user must confirm, it waits for that. Then N signs the entry with its admin key and its signing key, and sends both signatures.
6. E checks both signatures, adds the entry and saves its log. Then it sends its own signature and the owner secrets.
7. N checks that signature and adds the entry. It saves the log and the secrets, and says it's done.

Either side can decline until it has signed for good: N when it sends its signatures, E when it adds the entry. If the log changed meanwhile, or anything is out of order, the attempt fails and nothing is added. If the connection is lost for good between steps 6 and 7, E lists a device that never finished, and the user removes it and starts again.

```text
0 existing hello   [0, name]
1 new hello        [1, name, signing_key, agreement_key, admin_key, protection]
2 offer            [2, log, entry]
3 accepted         [3, signature, signature with the signing key]
4 welcome          [4, signature, [owner secret, ...]]
5 done             [5]
6 declined         [6]
7 code used twice  [7]
```

These are encoded like log entries, with `log` and `entry` as byte strings holding their own encoding. A message is at most 8 MiB and 128 KiB, for the longest log and an entry. A name is 1 to 64 characters, without control characters or invisible ones that could change how the question reads.

A new device gets all the [owner secrets](#identity-log), oldest first, so it can read the whole log.

**Messages.** Each side's hello is its first message once ML-KEM is done. Each direction has its own AES-256-GCM key and base nonce, derived with these labels, using the HPKE exporter: `bound/v2/pairing/showing/key`, `bound/v2/pairing/showing/nonce`, `bound/v2/pairing/joining/key` and `bound/v2/pairing/joining/nonce`. A message is its 4-byte number, highest byte first and starting at 0, then the ciphertext. The nonce is the base nonce XOR the number. The showing device's ML-KEM answer is its number 0. A receiver accepts only the next number, and ignores ones it already has. After reconnecting, both sides send all their messages again.

**A session belongs to the first device that completes the channel.** If a different device then proves it knows the QR secret, both are rejected, nothing is added, and the user is warned on every device that can still be reached, because someone else has seen the code. The showing device tells both others inside their own channels, so nobody who hasn't seen the code can cause the warning. For this check, the last two secrets count even after they stop working. After a dropped connection, the same device continues by repeating its first message exactly. Messages already sent are repeated unchanged, never encrypted again with different contents.

A session is single-use and expires after 5 minutes. Its key and secret are then erased.

### Wi-Fi and Bluetooth

Both carry the same messages, framed as in [LAN](#lan). The devices try both at once and use the first that works.

- **Wi-Fi:** the showing device listens on TCP, and the other connects to an address in the QR code or finds the session by Bonjour. The service is `_bound-pair._tcp`. Its name is the session ID in hexadecimal for a QR code. For a typed code it is the two public digits, a hyphen and the first 4 bytes of the session ID in hexadecimal. The name only helps to find the device. It proves nothing.
- **Bluetooth LE:** one device advertises a service, and the other looks for it and connects. The system's own Bluetooth pairing isn't used.
  - **An iPhone or Mac that shows a code** advertises until the session ends, also once a device is connected, or it couldn't notice a second one that saw the code.
  - **An iPhone or Mac that scanned or typed a code** looks for the other device. It also advertises, from when it has the code until the other device has proved itself. If that connection breaks, it advertises again until there's another, or the session ends. Otherwise a PC, which can only connect to something that advertises, couldn't come back.
  - **A PC never advertises.** According to Microsoft's documentation, Windows would add the PC's name, and gives apps no way to leave it out. So a PC looks for the other device and connects to it, whoever shows the code. Two PCs can't find each other over Bluetooth and need a network.
  - An advertisement has the one service and no name.
  - The service's UUID is the session ID. For a typed code it is the first 16 bytes of the SHA-256 of `bound/v2/pairing/bluetooth` followed by the two public digits as ASCII.
  - The service has one characteristic, which carries [a stream in pieces](#a-stream-in-pieces). That's the same bytes as a TCP connection carries, and nothing else. Bluetooth also has channels (L2CAP), but Windows doesn't offer them to apps, so Bound has one way for all systems.
  - A device holds at most 3 Bluetooth connections that others opened, and 3 that it opened. The two are counted apart, so strangers who connect to it don't keep it from connecting to the right one. Together they're fewer than the 8 that a device holds in all, which leaves room for Wi-Fi. It closes one that another device opened if nothing arrives for 5 seconds.
- If a place accepts the connection but says nothing for 5 seconds, the connecting device goes on to the others and leaves that one alone for 10 seconds.
- A code without addresses is for Bluetooth alone. That's what a showing device without Wi-Fi shows.
- Bluetooth is only for adding devices. Files don't travel over it.

**What others nearby see over Bluetooth.** That a device is adding another with Bound now, the session ID or a number that gives away the two public digits, how strong the signal is, and how many bytes go each way. The session's messages are inside the encrypted channel, as on Wi-Fi. Bound sends nothing that outlasts the session. The operating system controls two things that Bound can't: the radio address, which it changes regularly, and its own name for the device, which it may tell any device that connects. What iOS and macOS really give away is checked with P11.

**Test versions up to 0.5.0 beta 2** used a channel, so they can't add each other and newer ones over Bluetooth. Wi-Fi is unaffected.

**Bluetooth is unproven.** It's built from Apple's and Microsoft's documentation and has never run between real devices. Only the code around the radio is tested. P11 in [plan.md](plan.md#m0-prototypes) stays open until then, and may change this section.

| Type | Message | From | Body |
|---|---|---|---|
| 16 | `pairing_first` | Scanning | The message that opens the channel |
| 17 | `pairing_session` | Showing | Step 1 of the typed code |
| 18 | `pairing_share` | Typing | Step 2 |
| 19 | `pairing_answer` | Showing | Step 3 |
| 20 | `pairing_proof` | Typing | Step 4, or empty if the code was wrong |
| 21 | `pairing_sealed` | Either | A message in the channel |
| 22 | `pairing_over` | Either | Empty. The sender ended the session |

- Who opened a connection makes no difference. What each side says depends only on who showed the code.
- Until a connection has proved that it saw the code, a body is at most 4 KiB. A device holds at most 8 connections.
- **Several connections at once.** A scanning device sends `pairing_first` on each, and keeps every connection open until one has proved itself, which is the first on which it can open a sealed message. It closes those on which none came within 5 seconds, or 10 over Bluetooth. The showing device answers each `pairing_first` that repeats the one it accepted, uses the newest such connection and closes the one before. If that was the one the scanning device used, it goes on over the other. For that, it keeps one more connection on which a sealed message was only repeated, and closes any others, so that playing one back on many gives nobody more room. After typing, [devices take turns](#with-a-typed-code).
- A connection that sends anything unexpected is closed. The session goes on.
- `pairing_over` isn't encrypted, so it's treated like a connection that won't come back, and is accepted only on the connection in use.

#### A stream in pieces

The characteristic is `2409E85A-084D-4815-9A70-6DD181391724`. It can be written with and without a response, and it notifies. It can't be read, and needs no pairing or encryption by Bluetooth. What the connecting device says is written. What the other device says is notified, to the connecting one only.

Each value is one piece: a byte for its kind, a byte with the stream's number, a byte with the piece's number, then the bytes that it carries.

| Kind | From | Meaning | Piece's number | Bytes |
|---|---|---|---|---|
| 0 | Connecting | The stream begins | 0 | None |
| 1 | Either | The next bytes | Counts these pieces in each direction from 0. After 255 comes 0 | At least 1 |
| 2 | Either | The sender closes the stream | The next one of that count | None |
| 3 | Either | The sender has room for more | The first one of the other device's count that it has no room for | None |

- **Beginning.** The connecting device first subscribes to notifications, then begins a stream with a number that it didn't use for the one before. The first number is random. Only this piece is written with a response, which says whether the other device takes the stream. A notification can arrive before that response. Subscribing alone begins nothing.
- **Ending.** A stream ends with a piece of kind 2, or when the other device unsubscribes, disconnects or begins another. Whoever gets a piece of kind 2 sends nothing more on that stream. Bluetooth itself may stay connected, and a new stream can begin on it.
- **Keeping devices apart.** The system says which device wrote something. Each has at most one stream, and its number only keeps late pieces of the stream before out of the new one. So two devices can use the same number. Both sides ignore pieces with another stream's number.
- **Length.** A value is at most 512 bytes, and short enough for one Bluetooth packet: 3 bytes less than the MTU that the two systems agreed on, so a piece carries 6 less. With the smallest MTU that's 17 bytes. The length can change between two pieces.
- **Room.** At first, each side can send 8 pieces, which are at most 4 KiB. The receiver says when it has taken some and there's room for more, always more than before. It never has room for more than 32. Bound gives that much only once more than 4 KiB have come and the core took them. Besides that, each system says when its own queue is full, and the sender waits.
- **Nothing is sent again.** If a piece of kind 1 or 2 doesn't have the next number, comes without room for it, or if a piece of kind 3 gives no more room than before, the stream is over. Both sides close the connection, and the session goes on over a new one, as on Wi-Fi.
- **What's refused.** A value with an offset, such as the parts of a long or prepared write, or one that isn't a piece also ends the sender's stream. Where the device that advertises has to answer, it does so with the error "request not supported" (0x06), also for a stream that there's no room for and for a device that hasn't subscribed. It never answers with an error about encryption or authorization, because a system could then offer its own pairing.
- Pieces aren't protected. Somebody who changes, drops or repeats one only breaks the connection, as on Wi-Fi.

## Adding a person

Planned for v0.3, as [specified here](#people). It uses the same steps to open a channel as [enrollment](#enrollment), with a separate code made for adding a person. Nothing is added to either device list.

1. Each side sends its identity log and display name inside the channel.
2. Each side checks the other's log, and that the device it's talking to is active in it.
3. Each person confirms the other's name. If either declines, neither keeps anything.
4. Each stores the other's identity ID as a contact and shares it with their own devices.

One scan is enough for both sides. After that, the person's devices are trusted through their log, so nobody scans each device.

## Transfer file

One transfer is encrypted once and used unchanged on LAN and relay. For the relay it is sent in parts ([Uploading in parts](#uploading-in-parts)).

| Part | Readable by the relay | Contents |
|---|---|---|
| Preamble | Yes | Version, algorithm suite, transfer ID, sender device ID, recipient identity ID, `expires_at`, section lengths, upload part size |
| Wrapped keys | Yes (cannot open) | For each device: recipient type, device ID, prekey ID, wrapped file key |
| Payload | No | File in 1 MiB chunks |
| Manifest | No | Name, type, size, SHA-256 of the original, thumbnail, sender signature |

- The transfer ID is a random 128-bit value created once per send. Retries reuse it.
- `file_key` is 32 random bytes. Payload and manifest keys are derived from it with HKDF-SHA256 and different labels.
- Payload chunks use AES-256-GCM. The nonce is 3 zero bytes, the chunk number (8 bytes, big-endian, from 0) and a byte that is 1 for the last chunk, so truncation and reordering are detected. An empty file is one empty chunk.
- The manifest signature also covers the transfer ID, recipient identity and a hash of the preamble and wrapped keys. A recipient therefore cannot pass the transfer on as if it were addressed to someone else.
- Section lengths are computable before encryption, so everything can be written in one pass.

```text
preamble     = [2, 2, kind, transfer ID, sender device ID, recipient identity ID, expires_at,
                payload length, manifest length, part size]
wrapped_keys = [[0, device ID, prekey ID, sealed key], ...]
manifest     = [name, media type, size, SHA-256, thumbnail or null]
```

- These use the same strict encoding as the [identity log](#identity-log). The second field is the suite, and 2 is the one described here. `kind` is 0 for one of the owner's devices, 1 [for a person](#files-for-a-person) and 2 [for any of the owner's devices](#files-for-any-of-the-owners-devices). Lengths are of the encrypted sections. The number of parts follows from them.
- Transfer and prekey IDs are 16 bytes. Wrapped keys are in order of their device IDs, 1 to 256 of them, with no device twice.
- `header_hash` is SHA-256 over the encoded preamble, then the encoded wrapped keys. The manifest signature covers `bound/v2/transfer/manifest`, that hash and the encoded manifest.
- The manifest is encrypted as one AES-256-GCM message with an all-zero nonce, since its key is used once. Inside are its encoded length (4 bytes, big-endian), the signature, the encoded manifest, and zeros up to a multiple of 1,024 bytes, so its length doesn't give away the name's.
- The HKDF labels are `bound/v2/transfer/payload` and `bound/v2/transfer/manifest`, with an empty salt.
- A name is at most 1,024 bytes, a media type 255 and a thumbnail 64 KiB.

### Wrapping the file key

The file key is sealed with HPKE ([RFC 9180](https://www.rfc-editor.org/rfc/rfc9180), [MLKEM768-P256](#keys-and-sizes), HKDF-SHA256, AES-256-GCM) to the device's **prekey**, and the result is sealed again to its hardware **agreement key**. Opening it needs both. The preamble is bound in as associated data.

The HPKE `info` is `bound/v2/transfer/prekey` for the inner seal and `bound/v2/transfer/device` for the outer. Each result is the 1,153-byte key share, then the ciphertext, so a wrapped key is 2,370 bytes. The agreement key is in hardware as two keys, and the prekey is in software.

### Prekeys

Each device publishes signed batches of 100 one-time prekeys and one fallback prekey, rotated weekly. Own devices exchange batches in advance, so the share sheet doesn't wait for the network. Each prekey batch is reserved for one sender, so two senders can't pick the same key. A one-time private key is destroyed when its transfer finishes or expires. A sender stops using one that's 30 days old, and the device that made it destroys it after 90 days at the latest, once it has checked its inbox. So a file that a relay kept back can't be opened later either. A fallback private key is destroyed only when 30 days have passed since its replacement was published **and** the device has since checked its inbox. All prekeys for a device are destroyed once it's removed. A device keeps at most 50 batches for each sender. A batch is `[2, device ID, sender device ID, time, is_fallback, [public key, ...]]`, signed with the publishing device's signing key over `bound/v2/prekeys` and those bytes. It holds 1 to 100 keys, or exactly one if it's a fallback. A prekey's ID is the first 16 bytes of the SHA-256 hash of its public key. Its private half is the 32-byte seed that the draft calls the private key.

Devices that are connected directly top each other up. Once both have the same log, each sends `prekeys_left`, which says how many of the other's prekeys it has. If fewer than 50 one-time prekeys are left, or the fallback is a week old or missing, the other saves the private halves of new ones and sends each batch in a `prekeys` message. Each side does this once for each connection.

Through a relay, a device publishes new batches when its inbox says that another device could pick up only a few, at most every 10 minutes for each. A device that has fewer than 50 of another's fetches what's there. It remembers the first key of every batch, so it never uses one twice when the relay hands out the same batch again.

If a transfer still can't be opened, the receiver returns a `failed` receipt so the sender knows to resend.

## Folders

From v0.4, between an owner's own devices only. A folder is sent as one file, a ZIP with the media type `application/vnd.bound.folder+zip`. The name in the manifest is the folder's own name with `.zip` after it, because the packed form is a ZIP that any program opens. From a person, the media type means nothing, and the file stays a ZIP.

**There is one form.** The same folder always gives the same bytes, and they don't say when or by whom it was packed. A reader works out what Bound would have written for what it finds, and refuses the whole ZIP if a byte differs.

### Names, links and limits

A path is the top folder's own name, then the names down to the item, with `/` between them. The sender and the recipient judge with the same code:

- The first item is the top folder. Every other item is in a folder that's an item too, also an empty one. Nothing is in a file or a link.
- A name is UTF-8, 1 to 255 bytes, isn't `.` or `..`, and has no `/` and no zero byte. It's kept exactly, also if it can mislead. It can't lead anywhere else, because everything is judged before anything is written, and [unpacked](#unpacking) without a link in the way.
- At most 100,000 items, 64 names in a path, and 800 bytes for a path. The top folder counts in all three.
- Items are in order of their paths, compared byte by byte as if `/` came before every other byte. So a folder comes right before what's in it, and no path comes twice.
- An item is a folder, a file, a program (a file that its owner may run) or a link. Nothing else about it is kept.

**A link leads inside** if its path, followed name by name from the folder that the link is in, ends at an item without ever leaving the top folder:

- An empty name, as in `a//b` or `a/`, and `.` stay where they are. `..` goes to the folder above, and from the top folder it leads out. Before each of these and each name there must be a folder.
- A link on the way is followed first. At most 32 links are followed in all, counting the first, because macOS stops there too. A circle therefore never ends well.
- An empty path, an absolute one, one with a zero byte and one over 800 bytes lead nowhere. So does a path that leaves the folder and comes back, as in `../Holiday/a`, because the folder can get another name.
- A name must be spelled as the item's is. A disk that takes `A` for `a` makes no difference here.
- A link can end at a folder that it's in, or at the top folder. Whoever goes through the items must not follow links.

The sender leaves out links that don't lead inside, and says how many. The recipient refuses the whole folder because of one.

### The ZIP

Nothing is compressed, encrypted or split, and there are no comments. Numbers are little-endian. For each item, in order:

| Bytes | Field | Value |
|---|---|---|
| 4 | Signature | `0x04034b50` |
| 2 | Version needed | 45 if this header has an extra field, otherwise 20 |
| 2 | Flags | `0x0808` for files and programs: UTF-8 names, checksum after the content. `0x0800` for folders and links |
| 2 | Method | 0 |
| 2, 2 | Time, date | 0, `0x0021`, which is 1 January 1980 |
| 4 | CRC-32 | Of a link's path. 0 for all others |
| 4, 4 | Compressed and real size | The size, twice. `0xffffffff` if it's that or more |
| 2, 2 | Length of the name and of the extra field | |
| | Name | The path. A folder's has a `/` at the end |
| | Extra field | Only if the size is `0xffffffff` or more: `0x0001`, 16, and the size twice with 8 bytes each |
| | Content | Of a file, or the path in a link |

After the content of a file or program, also of an empty one: `0x08074b50`, the CRC-32 of the content, and the size twice. The sizes have 8 bytes each if there's an extra field, otherwise 4.

Then the directory, with the items in the same order:

| Bytes | Field | Value |
|---|---|---|
| 4 | Signature | `0x02014b50` |
| 2 | Made by | `0x032d`: Unix, version 4.5 |
| 2 | Version needed | 45 if this entry has an extra field, otherwise 20 |
| 2, 2, 2, 2 | Flags, method, time, date | As above |
| 4 | CRC-32 | Of the content or the link's path. 0 for a folder |
| 4, 4, 2, 2 | Sizes and lengths | As above |
| 2, 2, 2 | Comment, disk, internal attributes | 0 |
| 4 | External attributes | Folder `0x41ed0010`, file `0x81a40000`, program `0x81ed0000`, link `0xa1ff0000` |
| 4 | Where the item starts | `0xffffffff` if it's that or more |
| | Name | As above |
| | Extra field | `0x0001`, its length, the size twice if it's `0xffffffff` or more, and where the item starts if that is. 8 bytes each. Left out if it would be empty |

At the end come the usual 22 bytes, with all disks 0 and no comment. If there are 65,535 items or more, or the directory is `0xffffffff` bytes or more or starts there or later, a Zip64 record of 56 bytes (length field 44, made by `0x032d`, version 45) and its locator of 20 bytes come before that. The old fields that are too small then have all bits set, and the others keep their values.

**Packing** reads each file once, while it's encrypted, so no other copy is made. All lengths are known from looking at the folder, so the length of the ZIP is known before anything is encrypted. No link is followed. The folder is looked at again at the end. If anything came, went or changed meanwhile, nothing is sent.

**Reading** starts once the whole file has arrived and its signature and hash were checked:

1. Read the end and the directory, then all that's before and after each item's content, and the paths in links. Compare each byte, and judge names, limits and links. Nothing is written before that.
2. Compare the name of the top folder with the one in the manifest, without its `.zip`, both cleaned like any file's name. If they differ, refuse the whole folder.
3. Copy the files' contents, and compare each with its CRC-32. If one differs, refuse the whole folder.

A folder that's refused is deleted, and the sender gets a `failed` receipt that says "damaged".

### Unpacking

1. Make a private folder on the disk where the folder is going, which only the owner's account can open: on a Mac a hidden one in the inbox folder, on an iPhone in Bound's own storage. If it's there already, nothing is unpacked.
2. Make the folders, then the files. Each has to be new, so nothing is replaced. On a Mac, each gets the quarantine mark here.
3. Make the links last. Until then there's none that a path could follow, and after that nothing is written.
4. Read the names, sizes and links back. If the disk refused a name or a link, or keeps one in another form, delete all of it and put the ZIP in the private folder instead, with its `.zip`.
5. Write to the disk for good. Then choose a free name, note it in the private folder, and move the folder there in one step. If the name was taken meanwhile, the next one is tried. Only an empty folder could be replaced.
6. Note where it is, delete the private folder and the packed one, and send the receipt.

If Bound is stopped, it looks at the private folder at the next start. If the folder had left it, the noted name says where it is, and step 6 follows. Otherwise all of it is deleted, without following links, and the work begins again.

### What other programs do with it

Tried on macOS 26 with folders in folders, umlauts in both Unicode forms, emoji, hidden and empty items, programs, links through links, and a file full of ZIP signatures:

| Program | Result |
|---|---|
| `ditto`, which uses the same system library as the Finder's Archive Utility | Every byte, name, link and program as packed. 70,000 items too. It goes through the ZIP from the start, and began unpacking a file over 4 GB, but wasn't left to finish |
| `unzip` | The same. It also checked 70,000 items and a file of 4.4 GB with a program and a link after it |
| `bsdtar` | The same, but it writes `ü` as `u` with two dots, which the Mac's disk takes for the same name. Reading from a pipe, it can't know what's a program or a link, as that's only at the end |
| Python's `zipfile` | Reads all of it, also 70,000 items and over 4 GB |

- **The sizes are in front of each file although the checksum comes after it.** The ZIP specification wants zeros there. With zeros, `bsdtar` lost every file's content when it read from a pipe. With the sizes, all of the programs above are right. Java's `ZipInputStream` is known to refuse uncompressed files with the checksum after them.
- **Not tried yet:** unpacking over 4 GB with the Finder, and the iPhone's Files.

## LAN

**Discovery.** Devices advertise `_bound._tcp`. The instance name is 48 hexadecimal digits: 8 random bytes, then the first 16 bytes of a tag. There is no TXT record. A device takes a new name every 15 minutes, and whenever its log changes. It waits up to 2 minutes more, at random, so that not all devices do it at the same moment.

The tag is HMAC-SHA-256 under the discovery key, over `bound/v2/discovery/name`, the period (seconds since 1970 divided by 900, as 8 big-endian bytes) and the 8 random bytes. Only the owner's devices recognize it. They accept the periods before and after their own, since clocks differ.

The discovery key comes from the newest owner secret, so it's replaced whenever a device is removed. Devices advertise with the newest, but also recognize names made with an earlier one for 90 days. That way a device that missed a removal, or was itself removed, can still be found and told. The same goes for the proof of the discovery key and the envelope [before TLS](#lan).

The 90 days begin when this device learns of the removal that replaced the secret, by its own clock, and the time in the entry doesn't count. If the noted time turns out to be in the future, because the clock was ahead, it becomes the current time. A device that joined after a removal uses the time in the entry if that's earlier. After the 90 days, an own device that still hasn't heard of the removal hears of it from the relay. Without a relay, it finds only devices that haven't heard either, so the owner removes it and adds it again.

Both devices connect to each name they recognize, because only the side that connects learns which name belongs to which device.

**Before TLS.** A TLS server reveals its permanent key to anyone who connects. Therefore both sides first prove that they know a discovery key. While adding a device, the [enrollment](#enrollment) channel is used instead of TLS.

| Type | Message | Body |
|---|---|---|
| 24 | `nonce` | 32 random bytes. Sent by both sides at once |
| 25 | `proof` | HMAC-SHA-256 under the discovery key, over a label, the connecting side's nonce and the listening side's nonce |

The label is `bound/v2/lan/connecting` or `bound/v2/lan/listening`, for the side that sends the proof. The connecting side goes first, using the secret that made the name. The listening side answers with the same secret. If the proof is wrong, it closes the connection without having revealed anything.

**Envelope.** The proofs alone don't show that TLS runs between the same two devices. Somebody in between could pass them on, and then speak TLS with each side. So everything after the proofs, TLS included, is encrypted with keys that take the same secret:

```text
key    = HKDF-SHA256(salt = connecting side's nonce || listening side's nonce, secret = discovery key,
                     info = the label of the proof || "/key")
record = length of the ciphertext in 2 bytes || AES-256-GCM(key, nonce = number of the record, bytes)
```

- Each side has its own key, from the label of its own proof. Records are numbered from 0, as 12 big-endian bytes, without associated data. They hold 1 to 65,519 bytes, and it doesn't matter how TLS is split into them. A record that's empty or can't be opened closes the connection.
- TLS inside still does its own work: it shows which device is on the other side, and keeps old connections secret if the discovery key leaks later.

**Connection.** TLS 1.3 with mutual authentication, inside the shared core ([0004](decisions/0004-tls-in-the-core.md)). Each side shows its signing key as a raw public key ([RFC 7250](https://www.rfc-editor.org/rfc/rfc7250)), with no certificates, and proves it with ML-DSA-65 ([draft-ietf-tls-mldsa](https://datatracker.ietf.org/doc/draft-ietf-tls-mldsa/), `0x0905`). The only key exchange is X25519MLKEM768, so a device that can't do it can't connect. The application protocol is `bound/4`, and both sides must name it. Versions before 0.5 have others, so they can't connect. There is no resumption, so every connection proves both keys again.

TLS only shows that the other side holds its key. Comparing logs shows whether that key belongs to the owner. Until then, only log entries are exchanged.

**Comparing logs.** Both sides send `log_head`, and answer the other's first one with `log_entries`: everything after that entry, or the whole log if they don't know it. Entries are sent in runs of up to 256 KiB. Each side then applies the [log rules](#identity-log) to what arrived.

- Whoever learned something saves it, new owner secrets first, and sends `log_head` again. That tells the other side that this device is up to date.
- A removed device gets entries only up to its own removal, so it learns that it was removed and nothing later. The connection then closes.
- A device that isn't in the log at all gets none, as it may be a removed one under a new key. If it was only just added elsewhere, its own log says so.
- If the logs conflict, neither side changes its log, and the connection closes. A device that this side has removed doesn't count.
- Entries from the last one that the recovery key signed in place of a device are always sent, even if the heads are equal. The head doesn't cover signatures, so it can't show whether the other side knows.
- A device keeps the time of its last contact with each other one, and the newest entry that device is known to have. That's how it can say that another device may not know about a removal yet.

**Exchange.**

1. Compare logs, as above.
2. Sender offers the preamble, wrapped keys and manifest.
3. Receiver replies `accept` with the number of the first chunk it needs, or a receipt if it declines or already has the file. While its owner decides, it says nothing, and the connection may close.
4. Sender streams the payload chunks from that number.
5. Receiver verifies, saves and returns a receipt.

The sender offers every transfer that waits for a device each time they connect, and an offer can be repeated without harm. So if the owner accepts later, the receiver just connects again.

Two devices often have two connections, because both sides connect. The receiver takes each transfer from only one of them. Before it saves anything, it checks that the offer is byte for byte the one its owner saw, whichever connection it came over. An offer that arrives while the receiver still saves the log waits until that's done. While a [conflict](#identity-log) isn't settled, nothing new is offered or accepted.

**Resuming.** The receiver keeps a SHA-256 of every chunk it has verified and saved. Before replying, it checks its partial file against them and asks for the first missing or damaged chunk. It doesn't trust the partial file's length.

**Messages.** After TLS, each message is a 1-byte type, a 4-byte big-endian length and a body.

| Type | Message | Body |
|---|---|---|
| 1 | `log_head` | `[sequence number, hash]` of the newest entry |
| 2 | `log_entries` | `[sequence number of the first, whether this is the last run, entries]` |
| 3 | `offer` | `[preamble, wrapped keys, encrypted manifest]`, each as encoded bytes |
| 4 | `accept` | `[transfer ID, first chunk needed]` |
| 7 | `chunk` | 8-byte chunk number, then the encrypted chunk |
| 8 | `receipt` | `[receipt, signature]` |
| 9 | `cancel` | Transfer ID |
| 10 | `prekeys_left` | `[one-time prekeys left, time of the fallback or null]` |
| 11 | `prekeys` | `[batch, signature]` |

- Bodies are CBOR, except `chunk`, which is raw so file data isn't encoded twice.
- A `chunk` body is at most 1 MiB plus 24 bytes (number and authentication tag). Every other body is at most 1 MiB. The receiver checks the length before allocating memory.
- One transfer runs at a time on a connection, and chunks arrive in order. An unknown type, wrong order or oversized body closes the connection.
- A connection that isn't open after 10 seconds is closed.
- Either side closes the connection after 30 seconds without a message, except while the receiver waits for the user to accept.

## Relay API

HTTPS only. Requests carry a device signature, in the header `Bound-Request`. The relay checks the key against the identity log.

```text
Bound-Request = base64url([2, identity ID, device ID, time, nonce, signature])
signed        = "bound/v2/relay/request" || [relay address, method, path and query, SHA-256 of the body,
                                             identity ID, device ID, time, nonce]
```

- The relay's address is the scheme and host the owner entered, such as `https://relay.example`. It stops one relay from repeating a request at another.
- The relay refuses times more than 5 minutes from its own clock, and a nonce (16 random bytes) it has seen in that time. It remembers up to 5,000 requests for each device, whatever the others do, then answers `429`. A restart forgets them, so until 5 minutes later, someone who could read a request inside TLS could repeat it once.

There are three exceptions:

- **Uploads** use [their own header](#uploading-in-parts), prepared in advance, so iOS can send them without the app running. Repeating one is harmless.
- **Log entries** are authorized by their own signatures, so a recovering device that isn't in the log yet can submit them. Size and rate are limited.
- **Deleting the identity** is [signed by the admin key](#deleting-the-identity).

| Request | Purpose |
|---|---|
| `POST /v2/identities` | Register an identity with a setup code |
| `GET /v2/identities/{id}/log?from=` | Read log entries, from a position on |
| `POST /v2/identities/{id}/log` | Append log entries |
| `DELETE /v2/identities/{id}` | [Delete the identity](#deleting-the-identity) and everything with it |
| `GET /v2/recovery/{hash}?from=` | Find a log by the SHA-256 of the recovery signing key, which must sign |
| `PUT`, `GET /v2/devices/{id}/prekeys` | Publish or fetch prekey batches |
| `PUT /v2/transfers/{id}/parts/{n}` | Upload one part |
| `GET /v2/usage` | Storage used and allowed, and the largest file accepted: `[2, used, allowed, largest file]`, in bytes |
| `GET /v2/inbox?after=&wait=60` | What waits for this device; long-poll |
| `GET /v2/transfers/{id}/offer` | Read part 0, before the owner decides |
| `POST`, `DELETE /v2/transfers/{id}/claim` | Take, renew or release a 10-minute lease, or a [longer one](#downloading-in-parts) with `?for=background` |
| `GET /v2/transfers/{id}/payload` | Download the encrypted file with a lease, from any byte on |
| `GET /v2/transfers/{id}/parts/{n}` | Download one part in the background |
| `PUT`, `DELETE /v2/devices/{id}/push` | Save or delete this device's push token from Apple |
| `PUT`, `DELETE /v2/devices/{id}/push/google` | The same for Google's |
| `POST /v2/transfers/{id}/receipt` | Submit the receipt |
| `GET /v2/transfers/{id}/status` | Sender checks progress, and which parts are missing |
| `DELETE /v2/transfers/{id}` | Sender cancels |

**Recovery.** Every device that was ever removed knows the recovery key's hash, so the recovery key signs the request. The `Bound-Request` header holds `[2, time, signature]`. The signature covers `bound/v2/relay/recovery` and `[relay address, hash, from, time]`, and the time may differ from the relay's by 5 minutes.

**Inbox.** The answer is `[newest, [transfer IDs], log head, [[device, prekeys left]], over, people, any]`. The last two are about [people](#relay-api-for-people) and [files for any device](#files-for-any-of-the-owners-devices). `over` is how many of the transfers that the caller sent have ended and aren't forgotten yet, so a sender hears of a receipt at once and then asks for the status. Each complete transfer gets the next number, and `newest` is the highest. With `wait`, the relay holds the request, for at most 60 seconds, until there is something newer than `after` or until anything else in the answer changes. What changed since the last answer to the same device counts too, so nothing is missed between two requests. A device therefore also hears about new log entries, and when another device has used up its prekeys.

**Leaving.** A device that learns that the relay was removed connects to it once more, only to send the new log entries. The owner's other devices then get them there and stop too. If that fails, they learn it when they're near. If the owner knows people, it also leaves [notes](#notes) with the new address for them. Files that the relay still has expire there.

**Receiving.** A device reads the offer of each waiting transfer once per connection and treats it like one from the local network. When its owner has accepted, it claims the transfer, continues after its last verified chunk, renews the lease every 4 minutes, and sends the receipt after saving the file. If the disk is full or the folder is missing, it releases the lease and tries again later. A damaged file is fetched once more before a `failed` receipt ends the transfer.

If a transfer that waited is no longer in the inbox, the device asks for its offer. `410` means that it ended there, and `404` that the relay lost it. Neither ends the transfer on the device, because only the relay says so, and it can be wrong. The sender can still offer it directly, or upload it again after a `404`.

**Lease.** The answer to a claim is the number of seconds it lasts, as clocks can differ. A lease can't be renewed once the transfer has expired.

**Ranges.** Only `Range: bytes=<first>-` is accepted. The relay checks the lease again before each stored part.

**Prekeys.** For each pair of devices, the relay keeps the newest batch of one-time keys and the newest fallback key. It returns a batch again when asked again, as the first answer may have been lost, so the sender must remember which keys it has used.

**Refusals** have a status and one word as plain text:

| Response | Word | Meaning |
|---|---|---|
| `400` | `malformed` | Not a valid request |
| `401` | `unauthorized`, `wrong_time`, `replayed` | The signature isn't an active device's, or the request is too old or came before |
| `401` | `removed` | The device was removed from its identity |
| `403` | `bad_invite`, `forbidden` | The setup code doesn't work, or policy forbids it |
| `404` | `not_found` | It doesn't exist, or isn't for this device |
| `409` | `conflict` | Something else is there already, or another device has the lease |
| `410` | `gone` | The transfer is over |
| `413`, `429`, `507` | `too_large`, `too_many`, `full` | A limit is reached. Only `429` and `507` can work later |
| `500`, `503` | `broken`, `stopping` | The relay has a problem or is stopping; retry later |

### Deleting the identity

`DELETE /v2/identities/{id}` deletes everything that the relay has about an identity. Its header `Bound-Request` has the same six fields as other requests, but the device's **admin** key signs, which needs Face ID, Touch ID or the passcode:

```text
signed = "bound/v2/relay/delete" || [relay address, identity ID, device ID, time, nonce]
```

- The other key of the device can't do it, and this signature is good for nothing else. The time and the nonce count as for every request. A removed device gets `removed`, and one that has a limit `forbidden`.
- `204` means that it's gone: log, devices, prekeys, push tokens, files, drops, notes and the list of people. Uploads and downloads that are under way stop. The relay overwrites the rows in its database, and deletes its copy from before the last upgrade.
- **The relay remembers nothing of it.** Whoever asks afterwards, with a device, a drop or the recovery key, gets the answer that they'd get about an identity that was never there. A repeated request gets `unauthorized`, for the same reason. To be let in again, the owner needs a new setup code.

**The app** goes to every relay that the identity's log names, the present one and all before it. It first sends the log, since the relay may not know this device yet. `404 not_found` then says that there's nothing to delete, for example because an earlier answer was lost. `404` or `405` to the `DELETE` means that the relay is older than this request. Only when every relay is done, or the owner doesn't want to wait, does the app delete its keys.

**The owner's other devices** get `401`, send the log once, and get `404 not_found`. They tell the owner, change nothing, and try again after 10 minutes. They never register the identity by themselves. They can't take it as proof that the owner deleted it, because only the relay says so.

### Setup code

A relay's setup code is `BOUND2R:` followed by `[2, relay address, 16 random bytes]` in base45, like a [pairing code](#with-a-qr-code). Apps refuse it where they expect a device or a person, and the reverse. It is valid for 24 hours and works once. The relay stores only its SHA-256.

The body of `POST /v2/identities` is the code and the whole log. Registering an identity that the relay already has succeeds without a valid code, if one of its devices signed the request, because the first answer may have been lost.

### Uploading in parts

Many proxies and hosts limit request size. Cloudflare's Free and Pro plans, for example, allow [100 MB](https://developers.cloudflare.com/workers/platform/limits/index.md). Bound therefore never sends more than one part per request.

- **Part 0** holds the preamble, wrapped keys and manifest, as in the LAN's offer. It is at most 1 MiB.
- **Parts 1 to n** are consecutive slices of the encrypted payload. Each is 64 MiB except the last. Relays must accept 64 MiB parts.
- Every part carries the header `Bound-Part`, prepared and signed during encryption, so parts can arrive **in any order** with no earlier request needed:

```text
Bound-Part = base64url([2, preamble, part number, length, SHA-256, signature])
signed     = "bound/v2/relay/part" || [preamble, part number, length, SHA-256]
```

- The preamble in part 0 must be the one in its header. The wrapped keys and the manifest are covered by the sender's signature inside the manifest, which only the recipient can check.
- The relay checks the signatures, sender status, policy and limits **before reading the body**. It checks the hash afterwards and discards a part that doesn't match.
- For a part with a valid signature, the relay reads the whole body even if it doesn't need it. Closing the connection early could keep the answer from the device, which would then send the part again and again.
- Sending the same part twice is harmless. While one is arriving, a newer try replaces it, because the older connection is probably dead. An interrupted part is sent again from its start, so at most 64 MiB is repeated.
- The transfer becomes **Stored** when every part is safely on disk. The response to whichever part completes it says so. If that response is lost, the sender asks for the status.

Resuming inside a part with the [IETF resumable upload draft](https://datatracker.ietf.org/doc/draft-ietf-httpbis-resumable-upload/) is optional and not needed for v0.1.

| Response | Meaning |
|---|---|
| `201` | Part saved and transfer complete (**Stored**) |
| `202` | Part saved, others missing |
| `200` | Already had this part |
| `400` | `malformed`, or `interrupted` if the body stopped coming or a newer try replaced this one. Send it again after `interrupted` |
| `401` | Device unknown, removed or signature invalid |
| `403` | Blocked by policy |
| `409` | Different content already exists for this part or transfer |
| `410` | The transfer was cancelled, expired or answered |
| `413` | Part or transfer too large |
| `429` | Too many requests or unfinished uploads; retry later |
| `507` | Inbox full |

### Downloading in parts

From v0.2. iOS can download while the app isn't running, but only requests that were prepared before. An ordinary request is valid for 5 minutes, and a claim for 10. So for background downloads:

- **The claim** is made with `POST /v2/transfers/{id}/claim?for=background`. It lasts 24 hours, but not longer than 10 minutes past the transfer's expiry. Renewing never makes it shorter. The receipt ends it, and a device that gives up releases it.
- **Each part** is its own request, with a header that stays valid as long:

```text
Bound-Fetch = base64url([2, identity ID, device ID, transfer ID, part number, valid until, signature])
signed      = "bound/v2/relay/fetch" || [relay address, identity ID, device ID, transfer ID, part number, valid until]
```

- The relay refuses one that's valid for more than 24 hours and 5 minutes from now. It allows only `GET` of that part, only for the device that holds the claim, and may come more than once. Policy and the device's status are checked each time. One whose time is up gets `409`, like one without a claim, since the phone may just have been without a network.
- The answer is the part exactly as it was uploaded. Part 0 is the offer, which is read with an ordinary request.
- The app decrypts the parts in order and deletes each one afterwards. A part that fails its check is fetched once more.
- When the transfer's time runs out, parts that are here are kept for another day, and a file that's complete and checked for 30 more, until it can be put in its place. A receipt still counts then.

### Push

From v0.2, for relays that [offer it](relay.md#push). The body of `PUT /v2/devices/{id}/push` is `[2, token]`, with the 1 to 200 bytes that Apple gave the app. A device can only do this for itself. `DELETE` has no body. A relay without push answers `404`, and the app takes that as a normal answer. The app sends the token whenever Apple changes it, and at least every 30 days.

A phone with Android does the same at `/v2/devices/{id}/push/google`, with its [Firebase installation ID](https://firebase.google.com/docs/cloud-messaging/migrate/tokens-to-fids) as the token: 1 to 200 visible ASCII characters. A relay answers `404` if it has no key for that service, and older relays do anyway. So no relay takes a token that it can't use. A device has only one token, and the last one counts.

Apple's push has `aps` with the alert "A file is waiting" and `mutable-content`, and `t` with the transfer ID in base64url. The app treats it as a hint only: it takes nothing but the ID, shows its own text, asks the relay about that transfer, and checks the answer like any other. Names, **Save** and **Decline** come only from an offer it could open and check.

Google's push has only `about` with the word `files`. The app takes nothing from it, and asks the relay what's new.

## Receipts

A receipt is `[2, transfer ID, offer hash, result, problem, time, device ID]`, signed by the receiving device over `bound/v2/transfer/receipt` and those bytes. The offer hash is the SHA-256 of the encoded `offer`, so a receipt covers everything the sender said. The result is 0 for `delivered`, 1 for `declined` or 2 for `failed`. Only `failed` has a problem, otherwise it's null: 1 means the device no longer has the key, 2 that the file was damaged, and 3 that the disk is full. A valid `delivered` receipt overrides **Expired**, because the file was saved. The sender verifies the signature itself; the relay's word is not enough to show **Delivered**.

The receiver records completed transfer IDs before sending the receipt, and keeps them until 30 days after expiry. If it sees the ID again, it resends the receipt without saving another file.

## People

> **From v0.3.**

A is one person and B the other. Each has an identity with up to 16 devices, and up to 32 during a recovery. [identity.md](identity.md#people-in-v03) says what happens to people, and this section how.

### Messages for adding a person

The channel is the one for [enrollment](#enrollment), opened with a code for a person. Both sides must be set up already, and neither may have an unsettled conflict in its log.

1. Each side sends its name, then its log and the ID of its device. The scanning side's name is in the message that opens the channel.
2. Each checks the other's log, and that it's a different identity. Then it signs the proof below with its device's signing key. The other side checks it against an active device in the log.
3. Only now does each side ask its user: "Add Sam?" An approval is signed with the admin key, as part of the [list of people](#the-list-of-people).
4. Each says that it agreed, and only after both did, each sends its [note](#notes).
5. Each saves the other as a person and says that it's done. The side that scanned or typed the code says so only after it has heard it from the other. So the showing side can leave as soon as it hears it, and nobody waits for a message that was lost.

If either declines or the connection is lost before step 4, nobody keeps anything. If it's lost later, one side can have the other and not the reverse. Nothing works between them then, and adding again repairs it.

```text
0 hello            [0, name]
1 identity         [1, log, device ID]
2 proof            [2, signature]
3 agreed           [3]
4 note             [4, contents, signature]
5 done             [5]
6 declined         [6]
7 code used twice  [7]

proof = "bound/v2/person/proof" || [binding, side, identity ID of the showing side, identity ID of the joining side, device ID]
```

The messages are encoded like those for [enrollment](#then-either-way), with the same limits. `log` is a byte string, and so are a note's `contents`, which hold their own encoding.

`binding` is 32 bytes from the channel, with the label `bound/v2/person/binding` from the HPKE exporter, after the exchange with ML-KEM. `side` is 0 for the showing side and 1 for the joining one. Without the proof, somebody could present another person's log as theirs. With both identities and the binding in it, it can't be used in another session.

### Notes

A **note** is how one person's device tells the other person everything they need. It's sent on every direct connection, and left at a relay in between.

```text
contents  = [2, device ID, number, time, name, log or null, drop, [nearby number, nearby key],
             [[batch, signature], ...], [[fallback, signature], ...], seen]
drop      = [relay address or null, drop seed]
fallback  = [3, device ID, identity ID of the reader, time, prekey]
seen      = [log_head of the reader's log, number of the reader's nearby key, or 0 if none has arrived]
signed    = "bound/v2/person/note" || [identity ID of the writer, identity ID of the reader, contents]
```

- Contents, log, batches, fallbacks and `log_head` are byte strings with their own encoding, as strict as that of the [identity log](#identity-log). A relay address is `https://`, a host in lowercase and, if needed, a port, with at most 255 bytes in all. A path or anything else is refused, here and in a relay's setup code.
- `number` goes up with every note of a device. Older ones are ignored, apart from their batches: a note at a relay can be read after a direct one, and its keys count as given. The nearby number is one of [these](#numbers).
- **Notes from different devices** of a person can name different drops. A new drop always comes with a new nearby key, so the drop in the note with the highest nearby number counts. With the same number, the note with the later `time` does. That only matters for owners whose devices all have a version before 0.3.1: they keep the number when their relay changes. Apart from that, `time` is only for display. There are two exceptions. A device with a limit doesn't get a say, so its note changes neither. And the first note whose `seen` has the newest nearby key made for them counts, whatever its number: what's known until then may come from an own device that was stolen and has been removed since.
- **Drop seed:** 32 random bytes. They're the seed of the ML-DSA-65 key that signs uploads to the writer's relay. The drop's ID is the SHA-256 of the public key.
- **Batches** are ordinary [prekey batches](#prekeys), 20 keys for each device of the reader. A note that goes over a direct connection, or to somebody who's being added, has at most the one for the device on the other side, because no other device gets to read it. **Fallbacks** are for any of the reader's devices, so that a new device can send at once. They're signed over `bound/v2/person/fallback` and their bytes, and replaced and destroyed like the others.
- A note has at most one batch for each device of the reader and one fallback for each device of the writer, both in order of the devices' IDs and at most 32. The batches are of the device that wrote the note. A fallback of a device that was removed is ignored, and one with a wrong signature or for another reader spoils the note.
- `seen` tells the reader which of its removals and new keys have arrived.
- A log of over 512 KiB is left out. It then only travels directly, in `log_entries` runs before the note.
- A reader accepts a note only from a device that's active in the writer's log, including the entries the note brings. The [log rules](#identity-log) decide about those. If the log then has two histories, that's all the note is good for.
- While there are two, notes are still read, directly and at the relay, because only a note can bring the entry that settles them. The nearby keys known from before then don't count any more, whatever their numbers, and the person gets a new nearby key and drop, as after a removal: a device of the other history knows the old ones.
- Contents have at most 2,048,000 bytes, so that a sealed note always fits in 2 MiB.

**Sealed for a relay,** a note is encrypted once with AES-256-GCM, under a random 32-byte key that's used for nothing else, with an all-zero nonce. What's encrypted is `[contents, signature]`. That key is sealed for each of the reader's active devices with HPKE, as for [owner secrets](#identity-log), with `info` `bound/v2/person/note` and the drop's ID as associated data.

```text
sealed note = [2, [sealed key, ...], ciphertext]
```

The sealed keys don't name their devices and come in random order. Others fill the list up to a multiple of 4. They're sealed the same way, but for a new key pair that's thrown away, because random bytes aren't a point on the curve and would stand out. A device tries each. There are at most 32. Before encryption, the note is padded with zeros to a multiple of 4,096 bytes, after 4 bytes with its length. Notes use no prekeys, so someone who takes over a device's hardware key could still read old ones. They hold no files.

**A device writes a new note** when its log, name, relay, drop or nearby key changed, when the other person's devices have fewer than 5 of its prekeys or a fallback is a week old, and after reading a note that lacks something. It leaves notes at its own relay, and at the other person's when it [contacts that](#relay-api-for-people), because it can't know whether they've heard of its owner's relay yet.

**When the owner changes or removes their relay,** the new address, or none, goes into a note for each person. A device leaves it at the old relay, and at the other person's relay if there's one. The first device that can reach them does so, also if the owner's relay is already gone. The owner's identity and drops stay at the old relay for 30 days, so that people can read the note. Files that were waiting there expire there, because no app visits a relay that its owner has left. Until then they can still go directly. The relay isn't told about the move, because the address in the log is encrypted, and needs nothing for it: an app reads the notes at a drop before every upload and while a file of its own is open there, so it finds the new address by itself.

**From v0.3.1, a change of relay also makes a new nearby key** for each person, with a [number](#numbers) above every earlier one. So the new address counts whatever the clocks of the owner's devices say. The drop stays the same, unlike after a removal. Notes at the old relay are left there, and somebody who missed several changes still knows only that one. The last confirmed key is still advertised until the new one is confirmed, so both find each other nearby meanwhile. Every device of the owner checks this against the log, so it doesn't matter which one changed the relay.

### Numbers

A number says which of two versions is newer. It's the count of devices that the owner had removed by then, times 2^32, plus a count that starts at 1. The next one takes the current count of removals and adds 1 to the lower half. After a removal, a lower half above 2^31 becomes 2^31 first.

Whoever reads a number refuses it if the owner's log has fewer removals. So a stolen device can use up only the numbers until it's removed. Otherwise it could take the highest one there is, and nobody could ever change that person or key again.

**For the owner's nearby keys,** the lower half also counts the changes of the relay in the owner's log, with or without a new address. It's at least that count times 2^16, plus 1. A newest key with a lower number is from before the last change. If the first key after a removal would get a number that's 2^16 or more above that, it gets the lowest one instead: a device that was removed had used up the numbers.

### The list of people

```text
list     = [2, own name or null, [person, ...]]
own name = [number, name, device ID, signature]
person   = [identity ID, standing, details or null]
standing = [number, whether added, time, device ID, signature]
details  = [number, name, own name for them or null, logs, drops for them, nearby keys for them,
            their drop, their nearby keys, their fallbacks, device ID, signature]

logs                 = [log, ...]                                     none, one or two
drops for them       = [[time, drop seed], ...]                       one or two
nearby keys for them = [[[number, nearby key], time, confirmed], ...] one or two
their nearby keys    = [[number, nearby key], ...]                    one or two
```

- People are in order of their identity IDs. The newest drop and nearby key come last, and the numbers of nearby keys go up. Their drop and fallbacks are as in a [note](#notes). Every number is one of [these](#numbers), and a reader ignores parts whose number it refuses. It also ignores details in which the number of a nearby key for them is refused. Otherwise the next key would get a lower number, and nobody could read the list any more.
- **Logs** are byte strings with their own encoding. There are two if the person's log has two histories, so that all of the owner's devices know. Nothing is then sent to that person or accepted from them. Of three or more, two are kept. There's none if it was too large for the list.

- **Merging:** for each person, the standing with the higher number wins, and brings its details along. Otherwise, old details could return after somebody was removed and added again. With equal numbers, removed wins. Both added: the higher SHA-256 of the standing wins, and the details with the higher number do, then with the higher SHA-256. The own name is like the details. Each SHA-256 is over what was signed, followed by the signature.
- **Logs are always merged** by their own rules, whichever standing wins, unless the person is removed. So a device that signs the list again with an older log can't undo a removal in it. There's one exception. If the standings have different numbers and different times, the owner removed the person and added them again, which settled their history. From the older side, only logs that continue or overrule the newer side's then count. Whoever approves or adds somebody who's still in the list keeps the time.
- The order of merging doesn't matter, with two exceptions. An entry of a log can be missing after the person was removed and added again, and with more than two histories another two can remain. Both end once the devices have merged each other's lists.
- **Signatures** cover the following. Adding is signed with the admin key, everything else with the signing key. A device ignores parts signed by a device that is removed or has a limit. Without a standing there's no person, and without details they're null. The logs aren't covered, because they're merged separately and are signed themselves.

  ```text
  "bound/v2/person/own-name" || [owner's identity ID, number, name, device ID]
  "bound/v2/person/standing" || [owner's identity ID, person's identity ID, number, whether added, time, device ID]
  "bound/v2/person/details"  || [owner's identity ID, person's identity ID, number, name, own name for them or null,
                                 drops for them, nearby keys for them, their drop, their nearby keys,
                                 their fallbacks, device ID]
  ```
- **Encryption:** AES-256-GCM with a random 12-byte nonce in front. The key comes from the newest owner secret with HKDF-SHA256 and the label `bound/v2/people`. The associated data is `people` and the secret's number, as 8 bytes. Before that, the list is padded to a multiple of 64 KiB like a note. It's at most 16 MiB. If it would be larger, the longest logs are left out, so that no person can keep the owner's devices from sharing the list.
- **After a device was removed,** the first device that knows makes new drops and nearby keys for everyone, signs again whatever it has to, and encrypts the list under the new secret. It does this for any removal that the list doesn't reflect, because a removal can also come from a device that couldn't change the list then. The number of a person's details shows whether they're from after the last removal.
- **What the removed device had signed** no longer counts. Each device keeps its last copy, and signs that again with its signing key: names, details and removals. That somebody was added takes the admin key. When a device removes another, the same confirmation by the owner covers both. Otherwise, the app asks the owner later. Until then, nothing is sent to or accepted from the people that the removed device had added. One device that signs is enough. A limit on a device has the same effect.
- **When the other person removed a device,** the same happens for that person only.
- **After recovery,** the new device takes the list as it is before it removes the lost devices, and then does the same. Nothing shows whether the relay's list is the newest one, so the owner looks through it first. The question comes up once: when a device that was added with the recovery key first gets a list from the relay with somebody whom an earlier device had added. It's saved in the same step as the list, and only on that device.
  - **Until it's answered,** nobody is sent anything or listened to: no nearby keys are advertised or looked for, no connections are made to people or accepted from them, no notes are read or written, no drops are made, no offers are shown, and no file from a person is saved. Only the list still goes to the owner's other devices and comes from them, so a removal on one of them counts here too.
  - **The answer** names everybody whom the owner saw. If somebody else is there by then, the question stays. Removing people works as always. With nobody left, there's no question. Whoever a lost device had added also needs the owner's approval, as above.
- **Two devices can add the same person at once,** or make new keys for them. Then two nearby keys have the same number, or the version that wins has the lower one, and the person may have either. The device that merges the lists keeps the key and drop of the version that wins, gives the key the next number after both as one that isn't confirmed, and keeps the other pair as the earlier one if there's room, or if the person has confirmed that key.
- An old drop is deleted after 30 days, and not as soon as the new one is used, because a file could still be on its way through it. An own nearby key that the other person hasn't confirmed yet doesn't replace the last confirmed one for 90 days. Both are advertised, or two people without a relay could miss each other for good.
- A removed person stays in the list without details, so that an older copy can't bring them back. After 500 of those, the oldest by `time` is dropped.

Two devices of one owner exchange the encrypted list on every connection, and again after every change. A device answers with its own list if that changed, so each knows which removals the other has heard of. Through a relay, a device replaces the whole block, and the relay refuses if somebody else did so meanwhile. Then the device merges and tries again.

### People nearby

This extends a published method, the IETF draft [Privacy Extensions for DNS-SD](https://datatracker.ietf.org/doc/html/draft-ietf-dnssd-privacy-05). [Decision 0008](decisions/0008-recognizing-people-nearby.md#prior-work) says what's the same and what isn't.

A device goes on advertising [one name](#lan), whose 8 random bytes also serve here. From v0.3 there's a TXT record. It has one to four entries with the keys `0` to `3`, and each holds 30 tags of 8 bytes. There are as few entries as the tags need, and always at least one, also for owners without people. Random bytes fill the rest, and the order is random.

**With more than 120 tags,** each is cut to its first 4 bytes, and there are always four entries with 60 tags each. With more than 240, the device has up to five records and advertises each for 5 seconds, in turn, under the same name. Those for confirmed keys come first, and more than 1,200 are left out. Nothing says which kind a record has, so a reader compares the first 4 bytes at each multiple of 4. A stranger's tag then looks like somebody's now and then. The proof fails, and nothing is shown.

```text
tag = the first 8 bytes of HMAC-SHA-256(nearby key,
      "bound/v2/person/name" || identity ID of the advertiser || period || the name's 8 random bytes)
```

- `period` is as for names, in 8 bytes, and the periods before and after are accepted too. A reader looks at the first four entries, and ignores any that isn't 240 bytes long. It remembers the last five records of a name. The key is one that the **advertiser** made for the reader. So nobody can recognize an advertisement of their own that's played back.
- A device that recognizes a tag connects when it's [time to](#when-to-connect-to-people), and both prove the key as [before TLS](#lan), with the labels `bound/v2/person/connecting` and `bound/v2/person/listening`. A wrong proof closes the connection before anything is shown. The [envelope](#lan) takes the nearby key in place of the discovery key.
- TLS is the same as between own devices, but with the application protocol `bound-person/2`. So a connection between people can never be taken for one between own devices.
- Each side checks that the other's TLS key belongs to an active device in the log it has for this person, or in the newer one that arrives. Until both notes are checked, nothing else is sent.
- If the other side's key belongs to a device in the owner's own log, removed or not, the connection ends at once. Only a removed one would come as a person.
- A note has keys in it, so a device sends its own only once the other's device is in that log. If it isn't there yet, the device sends just its owner's log, as `log_entries` without a note, and the note as soon as the other's log or note shows that the device belongs to them. Otherwise two new devices would wait for each other. If the log says that the device was removed, the connection ends at once.
- If the owner doesn't want to be seen by people nearby, a device advertises only random tags, accepts no proofs of nearby keys, and doesn't look for people either.

#### When to connect to people

If everybody in an office has added everybody, connecting to each new name would take a number of connections that grows with the square of the people. So a device decides by how many different people it recognizes nearby. Its owner's own devices don't count, and always connect.

- **For a file** that either side has for the other, a device connects at once, whatever follows here.
- **With up to 8 people,** it connects to each new name. One connection serves both sides, so only the device whose own name is lower makes it. The other connects if it has heard nothing after 3 seconds, as it may not be recognized itself.
- **With more,** it connects to each person once after it starts, and again when it has news: a change of the owner's log, or of the nearby keys it made. It does so with one person at a time, and closes the connection after 5 seconds without a file. It tries somebody who didn't answer again after a minute. Everybody whose tag it recognizes counts as nearby, although nothing was proven yet.
- **A name is looked at once,** until its tags, the period or the list of people change. There can be hundreds of strangers' names.
- **When iOS wakes the app** for a transfer, it doesn't look for anybody nearby.

These rules can change without a new version of the protocol: devices with others work together with these.

**Messages.** `log_entries`, `offer`, `accept`, `chunk`, `receipt` and `cancel` are as in [LAN](#lan). New:

| Type | Message | Body |
|---|---|---|
| 12 | `taken` | Transfer ID. Another device accepted it first |
| 13 | `note` | `[contents, signature]` |
| 14 | `people` | `[position of the first byte, whether this is the last run, bytes]` of the encrypted list. A run has at least one byte and ends within 16 MiB. Only between own devices |
| 15 | `settled` | `[[transfer ID, state, device ID], ...]`: what this owner's devices did with files from people, at most the last 100. `state` is as in the [inbox](#relay-api-for-people). Only between own devices |

### Files for a person

The [transfer file](#transfer-file) is the same, with these differences:

```text
preamble = [2, 2, 1, transfer ID, drop ID, recipient identity ID, expires_at,
            payload length, manifest length, part size]
manifest = [name, media type, size, SHA-256, thumbnail or null, sender identity ID, sender device ID]
```

- Kind 1 is only for people. It's refused where a file from an own device belongs, and the reverse.
- The file key is wrapped for every active device of the recipient that may receive and whose prekeys or fallback the sender has. A device that hasn't made any yet is left out. If none is left, the file waits.
- The recipient checks that the sending device is active in the log of the person **who was given this drop**, and that the file is for its own identity. A file that names somebody else is refused.
- A sender leaves its newest note at the relay **before** it uploads. If a recipient doesn't know the sending device, it reads the notes again. If that doesn't help, the file isn't shown.
- Receipts don't change. The sender checks the signature against the recipient's log. `delivered` from any device counts, also after a `declined` from another.
- While a file waits, at most 50 from one person are kept. More are ignored directly, and refused by the relay.

**Claims.** A relay takes a `declined` or `failed` only while no other device has the claim, and answers `409` otherwise. A `delivered` replaces a `declined`. Directly, the sending device answers the first `accept`, and sends `taken` to every other. If the first connection is lost, the file can be accepted anywhere again after 60 seconds. If the sending device can reach the relay, it asks for the status first and gives nothing away directly while the file is claimed there.

### Relay API for people

Requests by the owner's devices are signed as before. Somebody who has a drop signs with its key:

```text
Bound-Drop = base64url([2, drop ID, time, nonce, signature])
signed     = "bound/v2/relay/drop" || [relay address, method, path and query, SHA-256 of the body, drop ID, time, nonce]
```

Time and nonce are checked as for `Bound-Request`. For uploads, `Bound-Part` stays as it is, with the preamble above and signed by the drop's key.

| Request | By | Purpose |
|---|---|---|
| `GET`, `PUT /v2/people` | Owner | Read the encrypted list, as `[2, list or null]`, or replace it with `[2, SHA-256 of the one before or null, list]`. `409` if there's another one meanwhile |
| `PUT`, `DELETE /v2/drops/{id}` | Owner | Make a drop, with `[2, public key]`, or delete it with everything in it. `403` if the operator [turned people off](relay.md#settings-for-people) |
| `GET /v2/drops/{id}?after=&wait=60` | Both | `[2, newest, largest file, room left, [[slot, number], ...], over]`. Waits like the inbox |
| `GET`, `PUT /v2/drops/{id}/notes/{slot}` | Both | Read a note of the other side, or replace an own one. A slot is 16 random bytes that a device picks once |
| `PUT /v2/transfers/{id}/parts/{n}`, `GET .../status`, `DELETE /v2/transfers/{id}` | Drop | As for own devices |
| `GET /v2/inbox?after=&wait=60` | Owner | `people`, the sixth field, is `[SHA-256 of the list or null, [[drop ID, number], ...], [[transfer ID, device ID, state], ...]]` |

- The body of a note is the [sealed note](#notes) itself. For a drop, the slots are those of the notes that the **other** side left, in ascending order, and `number` goes up when a note is replaced. Numbers count for one drop only and skip some, so they say nothing about the rest of the relay. The inbox has the drops with notes for the owner, in order of their IDs, and `number` goes up with every new one. The owner then asks for the drop, to learn the slots. The other fields of a drop are in bytes, and `over` counts the files that were sent there and are over.
- In the inbox, files from people are in the second field with all others. `state` is 0 for claimed, 1 for delivered and 2 for declined, for the last 100 files from people in 30 days: first the claimed ones, then the others, the newest first. So the other devices can say who took a file.
- `PUT /v2/people` also succeeds if the relay has exactly this list already, as the first answer may be lost. The list doesn't count toward the owner's share, and works with people turned off.
- An identity can have 1,250 drops, a drop 32 notes for each side, and a note 2 MiB. Notes count toward the drop's share, which has room for them besides the files. `room left` is the largest encrypted file that still fits.
- When part 0 of a file for a person names devices that were removed or may not receive, the relay leaves those out and doesn't refuse the file. The sender may not have heard yet. If none is left, it refuses.
- A deleted drop answers `401` with `removed` for 30 days, which isn't treated as an attack. The app then stops asking.

**When an app contacts another person's relay:** to send, while a file that it sent is still open, and otherwise at most once a day while Bound is open. More would show the relay's operator when the app is in use. If the relay doesn't know the drop yet, which is normal just after adding somebody, the app tries again after 10, 40 and 160 seconds, with or without a file.

### New uses of cryptography

Nothing here is a new algorithm.

| Use | Standard | Library | Outside review |
|---|---|---|---|
| Channel for adding a person | HPKE with a pre-shared key (RFC 9180), or the CPace draft | `hpke`, own CPace module | Already on the list for v0.1 (E9-06) |
| Proof of identity in that channel | ML-DSA-65 (FIPS 204) over a value bound to the channel | Secure Enclave, `ml-dsa` | **Needed.** The signed content is our design |
| Notes | HPKE base mode with MLKEM768-P256, AES-256-GCM (SP 800-38D), ML-DSA-65 | `hpke`, `aes-gcm`, `ml-dsa` | **Needed**, for signing then encrypting to several devices |
| List of people, and prekeys for people in the database | AES-256-GCM, HKDF-SHA256 (RFC 5869) | `aes-gcm`, `hkdf` | Together with the merging rules |
| Tags, proofs and envelope nearby | HMAC-SHA-256 (FIPS 198-1), HKDF-SHA256 and AES-256-GCM, then TLS 1.3 (RFC 8446) with raw public keys (RFC 7250) | `hmac`, `hkdf`, `aes-gcm`, `rustls` with `aws-lc-rs` | **Needed.** Recognizing without being tracked is our design |
| Drop keys | ML-DSA-65 from a seed (FIPS 204) | `ml-dsa` | **Needed**, with what a relay can still link |
| Files for a person | As for own devices | As for own devices | With the changed signature |
| MLKEM768-P256 with keys in hardware | draft-ietf-hpke-pq, FIPS 203, SHA-3 (FIPS 202) | Secure Enclave, `hpke`, `sha3` | **Needed**, for joining the two results. It's checked against the library and CryptoKit |
| ML-KEM inside the channel of a code | HPKE with a pre-shared key and ML-KEM-768 | `hpke` | **Needed**, with the channel |
| Deleting an identity at a relay | ML-DSA-65 by the admin key, with a label of its own | Secure Enclave, `ml-dsa` | With the other signed requests |

### What's kept

- **In the app's database,** the table `contact` is about the last contact with an own device, and `person` about people. The list is kept as it's sent, encrypted under an owner secret. So are the private halves of prekeys and fallbacks for people, each under a key from HKDF-SHA256 with the label `bound/v2/person/prekeys` and with the person's and the prekey's IDs as associated data. Saving a person and these keys is then one step, and so is destroying them. With each file for a person, the database keeps the drop that it's for, because the list may have a newer one by the time it's uploaded: `drop seed || relay address`, encrypted the same way with the label `bound/v2/person/sent-to` and the transfer's ID as associated data. Of the drops at relays it keeps in the clear only their IDs, whose they are, the hash of the relay's address, and what was last read and left there.
  It also notes when this device learned of each removal, for the [90 days](#lan) that an old secret still counts.

## Files for any of the owner's devices

From v0.4. The owner sends a file without choosing a device. All the others ask, and the first on which the owner taps **Save** gets it. That's the same as for [files for a person](#files-for-a-person), but among own devices. No device saves such a file by itself, whatever its settings say.

The [transfer file](#transfer-file) is the same, except for its kind:

```text
preamble = [2, 2, 2, transfer ID, sender device ID, recipient identity ID, expires_at,
            payload length, manifest length, part size]
```

- The recipient is the owner's own identity. The kind alone says that every device has to ask. The number of wrapped keys doesn't, because only one device may be left that can open the file.
- The file key is wrapped for each of the owner's other active devices that may receive and has left prekeys. If there's none, nothing is sent. A device that's added later can't open the file, so it isn't offered it.
- The manifest and its signature are as for one device. The header hash covers the kind, so a signature for one kind is good for no other.
- Each kind is refused where another belongs.
- Once the file is over, each device destroys its prekey for it as soon as it hears that.

**Nearby.** It has no messages of its own:

- `taken` is also used between own devices, for these files only.
- `settled` also covers these files, and the sending device says what it knows about its own: who is getting one, or saved or declined it.
- The sending device decides who gets the file, as in [Claims](#files-for-a-person): the first `accept` counts, and if that connection is lost, the file is free again after 60 seconds. If the relay has the whole file too, the sending device asks for its status there first. If the file is claimed, nothing is given away directly. If there's no answer in 5 seconds, it is, so without internet two devices can end up with the file ([decision 0011](decisions/0011-one-device-takes-a-persons-file.md)).
- A `declined` ends the file on all devices, unless another one is getting it. A device that no longer has the key or whose disk is full sends its `failed` receipt as always, but that doesn't end a file that others can open too.

**At the relay.** `any`, the seventh field of the inbox, is `[[transfer IDs], [[transfer ID, device ID, state], ...]]`. The first are the files for any device that wait for the caller, and aren't in the second field. The others say what the owner's devices did with some, as in the [sixth field](#relay-api-for-people).

- Part 0 may name devices that were removed or may not receive. The relay leaves those out, as for a person's file, and refuses the file only if none is left.
- A `declined` or `failed` gets `409` while another device has the claim. A `delivered` replaces a `declined`. A device that has no key for a file that others can open too says nothing to the relay.
- Uploads, downloads, background downloads and receipts are the same as for one device. The file counts once toward the owner's share.

## Compatibility

**Version 1,** of Bound before 0.5.0, had P-256 keys only. Nothing of it is read any more, so nobody can push a device back to it: every encoding has another version number, every label begins with `bound/v2`, the relay's paths with `/v2`, and codes with `BOUND2`. Old data isn't converted. Everyone set Bound up again with 0.5.0.

- **An older app at a relay** gets `404` with `old_app` for everything under `/v1`. It shows that the relay refused it.
- **An app at an older relay** gets `404` with an empty body, which no relay since 0.5.0 sends. It then says that the relay has to be updated.

`test-vectors/` holds fixed inputs and outputs for logs, enrollment channels, wrapping, transfer files, folders, receipts and invalid cases. Every implementation must pass all of them.
