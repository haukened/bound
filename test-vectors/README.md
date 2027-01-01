# Test vectors

Fixed inputs and results for [the protocol](../docs/protocol.md). An implementation passes if it gets the same result in every case, and refuses every case that isn't valid.

Each file has a `format`, a `version` and a list of `cases`. Bytes are in hexadecimal. In invalid cases, `reason` and `refused_at` say what's wrong. Other implementations can use other words.

| File | What to check |
|---|---|
| `ml-dsa-65.json` | The library for signatures. With `seed`: make a key. With `private_key`, in the long form of FIPS 204: sign without randomness. With `signature`: check it. Those from NIST have a `context`, which Bound always leaves empty |
| `hybrid-key.json` | `sealed` was made for `public_key`. The two results are what CryptoKit's keys gave for its key share. Join them, and open it |
| `identity-log.json` | Decode `log` and apply the log rules. `id` and `head` are the hashes of the first and last entries, and `entry` is the first one to refuse |
| `identity-secrets.json` | Recovery words to keys, keys from an owner secret, sealed names and relay, and a secret sealed for a device's agreement key |
| `enrollment.json` | Messages for adding a device |
| `pairing-code.json` | QR codes |
| `pairing-channel.json` | The channel after a QR code. `first_message` has the sealed `ml_kem_private_key`'s public half, and `answer` is message 0 of the side that shows the code. `binding` is only for people |
| `typed-code.json` | The channel after a typed code. `proof` goes on with the sealed public half of `ml_kem_private_key`, and `ml_kem_answer` is message 0 of the side that shows the code. `binding` is only for people |
| `bluetooth-pieces.json` | One `value` of the characteristic that carries a stream over Bluetooth, and what it says |
| `person-adding.json` | Messages for adding a person, and proofs over `signed` in the channel "adding a person" of `pairing-channel.json` |
| `person-note.json` | A drop's ID, fallbacks, notes and sealed notes. See below |
| `person-list.json` | The list of people. See below |
| `person-nearby.json` | Whether `txt`, next to the name `name_on_network`, is from the identity `advertiser` at the time `now`, with the `nearby_key` it made. And the proofs before TLS, over that key or the one from `owner_secret`, with the first two records that each side sends in the envelope: `first` and `second` |
| `person-relay.json` | Requests with a drop's key, and what a relay and a device say about people. `what` says which body `bytes` is |
| `person-lan.json` | Messages 12 to 15 on a direct connection. `what` is the type, and `bytes` the body |
| `any-device.json` | What a relay and a device say about files for any of the owner's devices. `what` is `inbox`, with the last field in `waiting` and `settled`, or `part`, a header that's only valid for such a file |
| `prekeys.json` | A `signed_batch` as `sender` receives it, and the `keys` in it with their `ids` |
| `transfer.json` | See below |
| `folder.json` | See below |
| `receipt.json` | A `signed_receipt` for the offer called "small file" in `transfer.json` |
| `relay.json` | See below |

**Randomness.** Signatures and HPKE use random numbers, so another implementation doesn't get the same bytes when it signs or seals. It must accept or open these. Where a private key is given, use it to open what was sealed. An `agreement_private_key` or `prekey_private_key` is the seed of an MLKEM768-P256 key, 32 bytes. `agreement_ml_kem_seed`, 64 bytes, and `agreement_p256_private_key`, 32 bytes, are the two keys that SHAKE256 makes of the first, for implementations that lack it. And an `ml_kem_private_key` is the seed of an ML-KEM-768 key, 64 bytes. The keys here are for tests only.

## Transfers

Byte `i` of each file is `i` modulo 251.

1. Decode `offer`. Its first part is `preamble`.
2. Open `wrapped_key` with `agreement_private_key`, which gives `inner`. Open that with `prekey_private_key`, which gives `file_key`.
3. Open the manifest, check its signature with `sender_signing_key`, and compare its fields.
4. Encrypt the file with `file_key`. `chunk_hashes` has the SHA-256 of each encrypted chunk with its tag. If there's only one, `payload` is the chunk itself.

A case called "for a person" is a file from another person, of kind 1. It has the same steps, with these differences. `recipient` is the reader's identity, and `drop` is the one that it gave to the person whose log is `sender_log`. The signature is by `sender_device`, which must be active in that log. It's named in the manifest, after that person's identity.

A case that starts with "for any device" is for whichever of the owner's other devices takes it, of kind 2. The steps are the same, and each device has its own keys for the same `offer`. Decode it as that kind, as only a reader that expects one is meant to accept it. The same goes for "for one device" and "for a person".

In invalid cases, `chunks` lists which chunks of the valid case `chunks_of` arrive, in this order. `refused_at` is the step that must fail: `offer`, `wrapped key`, `manifest` or `chunks`. A file that ends early fails at `chunks`.

## Folders

- With `items`: pack them in this order, which gives `zip`. Read `zip`, which gives the items. `content` is a file's, in hexadecimal. The large case has `zip_pieces` in place of `zip`: hexadecimal bytes, and a number for so many zeros. Its file has as many `zeros`.
- With `found`: that's what is on a disk, in any order. `packed` has the paths of those that are packed, in order. The others are links to leave out.
- Invalid cases have a `zip` to refuse. In "other bytes in a file", only the checksum of the content tells.

## Notes

`note` is `[contents, signature]`. Read it as the identity `reader` that knows `known_log` of the writer. `log_head` is the newest entry known afterwards. A `sealed_note` was left at `drop`. Each of the `agreement_private_keys` opens it and gives `note`.

## The list of people

- With `sealed`: decrypt it with `owner_secret`, whose number is `secret_number`. That gives `list`, after the padding.
- With `owner_log`: decode `list`, and check who signed its parts. `counts` is the list without those that don't count. Without `counts`, all do.
- With `lists`: merge them in any order, which gives `merged`. Not every signature in them needs to be checked for that.

## Requests to a relay

One relay gets all of them, in this order. Its address is `https://relay.example`, its clock stays at 1,800,000,000, it has given out `setup_code`, and it can send pushes. `value` is the header called `header`. `answer` is `ok` or the word for the refusal. The recovery key is that of "new identity" in `identity-secrets.json`.

## Changing them

The tests called `shared_vectors_match`, and `crates/bound-client/tests/vectors.rs`, compare these files with what the code does. After a deliberate change of the format, run them with `BOUND_WRITE_VECTORS=1`, and look at the difference before you commit it.
