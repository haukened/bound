//! Notes: what one person's device tells another person's, directly or through a relay.
use alloc::vec::Vec;

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit},
};
use bound_domain::{DeviceId, DropId, DropSeed, EntryHash, Fallback, Histories, IdentityLog, PublicKey, Signature, SignedFallback, is_signed_by};
use bound_wire::{
    NoteContents, SealedNote, decode_note_contents, decode_signed_note, encode_prekeys, encode_sealed_note, fallback_to_sign, note_to_sign, pad_note,
    prekeys_to_sign, unpad_note,
};
use hpke::{Kem as _, Serializable, kem::DhP256HkdfSha256};
use p256::ecdsa::{SigningKey, signature::Signer};
use rand_core::CryptoRng;

use crate::{
    channel::Refused,
    pairing::random,
    prekeys::{Prekey, PrekeyBatch, PrekeySecret},
    secrets::seal_to,
};

/// The HPKE `info` for a note's key. The associated data is the ID of the drop where it's left.
pub const NOTE_INFO: &[u8] = b"bound/v1/person/note";

/// Signs what somebody does at another person's relay. All of that somebody's devices have it.
pub struct DropKey(SigningKey);

impl DropKey {
    /// Makes the key from its seed, in HPKE's own way.
    pub fn new(seed: &DropSeed) -> Result<Self, Refused> {
        let secret = DhP256HkdfSha256::derive_keypair(&seed.0).0;
        SigningKey::from_slice(&secret.to_bytes()).map(Self).map_err(|_| Refused)
    }

    /// The public half, which the relay gets.
    pub fn public(&self) -> Result<PublicKey, Refused> {
        let point = self.0.verifying_key().to_sec1_point(true);
        PublicKey::from_compressed(point.as_bytes().try_into().map_err(|_| Refused)?).map_err(|_| Refused)
    }

    /// The drop's name.
    pub fn id(&self) -> Result<DropId, Refused> {
        Ok(DropId::of(&self.public()?))
    }

    /// Signs a request or a part of a file.
    pub fn sign(&self, bytes: &[u8]) -> Result<Signature, Refused> {
        let signature: p256::ecdsa::Signature = self.0.try_sign(bytes).map_err(|_| Refused)?;
        Ok(Signature(signature.to_bytes().into()))
    }
}

/// Makes a new drop's seed.
pub fn new_drop_seed(rng: &mut impl CryptoRng) -> DropSeed {
    DropSeed(random(rng))
}

/// A new fallback for all of one person's devices, before it's signed.
pub struct NewFallback {
    fallback: Fallback,
    /// Save it before the note goes out.
    pub secret: PrekeySecret,
}

impl NewFallback {
    /// Makes one of device `me`, for the devices of the identity `reader`.
    pub fn new(me: DeviceId, reader: EntryHash, time: u64, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        Self::again(me, reader, time, PrekeySecret::new(rng))
    }

    /// The one that this person's devices have already, for another note.
    pub(crate) fn again(me: DeviceId, reader: EntryHash, time: u64, secret: PrekeySecret) -> Result<Self, Refused> {
        Ok(Self { fallback: Fallback { device: me, reader, time, key: secret.public()?.0 }, secret })
    }

    /// What to sign with the device's signing key.
    pub fn to_sign(&self) -> Vec<u8> {
        fallback_to_sign(&self.fallback)
    }

    /// The fallback, for a note.
    pub fn signed(&self, signature: Signature) -> SignedFallback {
        SignedFallback { fallback: self.fallback, signature }
    }
}

/// Encrypts a signed note for every device of the person it's for, to leave it at this drop. The
/// relay sees neither which devices they are nor exactly how many.
pub fn seal_note(signed: &[u8], drop: DropId, reader: &IdentityLog, rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let key: [u8; 32] = random(rng);
    let mut readers: Vec<PublicKey> = reader.devices().filter(|(_, record)| record.active).map(|(_, record)| record.device.agreement_key).collect();
    // The others are sealed as well, for keys that nobody has. Random bytes wouldn't be a point on
    // the curve, so anybody could tell them apart.
    while readers.len() < SealedNote::keys_for(readers.len()) {
        readers.push(PrekeySecret::new(rng).public()?.0);
    }
    shuffle(&mut readers, rng);
    let keys = readers.iter().map(|reader| seal_to(reader, NOTE_INFO, &drop.0, &key, rng)).collect::<Result<_, _>>()?;
    let plain = pad_note(signed).map_err(|_| Refused)?;
    // The key is used for this one message.
    let ciphertext = Aes256Gcm::new(&key.into()).encrypt(&[0; 12].into(), plain.as_slice()).map_err(|_| Refused)?;
    Ok(encode_sealed_note(&SealedNote { keys, ciphertext }))
}

/// Decrypts a note, given the key that this device's hardware key found in one of
/// [`SealedNote::keys`]. Returns the signed note for [`read_note`].
pub fn open_note(sealed: &SealedNote, key: &[u8]) -> Result<Vec<u8>, Refused> {
    let key: [u8; 32] = key.try_into().map_err(|_| Refused)?;
    let plain = Aes256Gcm::new(&key.into()).decrypt(&[0; 12].into(), sealed.ciphertext.as_slice()).map_err(|_| Refused)?;
    Ok(unpad_note(&plain).map_err(|_| Refused)?.into())
}

/// A note that was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// What it says. Fallbacks of devices that were removed are left out. While the histories
    /// disagree, only those count.
    pub contents: NoteContents,
    /// The writer's log, with whatever the note brought.
    pub log: Histories,
}

impl Note {
    /// The prekeys for this device of the reader's.
    pub fn prekeys_for(&self, me: DeviceId) -> Option<PrekeyBatch> {
        let batch = &self.contents.prekeys.iter().find(|signed| signed.batch.sender == me)?.batch;
        Some(PrekeyBatch { time: batch.time, is_fallback: false, prekeys: batch.keys.iter().copied().map(Prekey).collect() })
    }
}

/// Checks a signed note, given what's known of its writer's log. `me` is the reader's identity.
pub fn read_note(signed: &[u8], known: &Histories, me: EntryHash) -> Result<Note, Refused> {
    let (encoded, signature) = decode_signed_note(signed).map_err(|_| Refused)?;
    let mut contents = decode_note_contents(encoded).map_err(|_| Refused)?;
    let mut log = known.clone();
    if let Some(brought) = &contents.log
        && !log.learn(&IdentityLog::from_entries(brought.iter().cloned()).map_err(|_| Refused)?)
    {
        return Err(Refused);
    }
    let writer = log.identity().filter(|writer| *writer != me).ok_or(Refused)?;
    // Newer entries count, also if they're known here and not to the writer.
    let (theirs, record) = log.logs().iter().find_map(|log| Some((log, log.active(&contents.device)?))).ok_or(Refused)?;
    let key = &record.device.signing_key;
    let batches_are_signed = contents.prekeys.iter().all(|one| is_signed_by(key, &prekeys_to_sign(&encode_prekeys(&one.batch)), &one.signature));
    if !is_signed_by(key, &note_to_sign(writer, me, encoded), &signature) || !batches_are_signed || !contents.nearby.number.fits(theirs) {
        return Err(Refused);
    }
    contents.fallbacks.retain(|one| theirs.active(&one.fallback.device).is_some());
    let is_genuine = |one: &SignedFallback| {
        let key = theirs.active(&one.fallback.device).map(|record| record.device.signing_key);
        one.fallback.reader == me && key.is_some_and(|key| is_signed_by(&key, &fallback_to_sign(&one.fallback), &one.signature))
    };
    if contents.fallbacks.iter().all(is_genuine) { Ok(Note { contents, log }) } else { Err(Refused) }
}

/// Puts things in a random order.
pub(crate) fn shuffle<T>(things: &mut [T], rng: &mut impl CryptoRng) {
    for last in (1..things.len()).rev() {
        // 64 random bits for a few hundred places leave no order noticeably likelier.
        let other = u64::from_le_bytes(random(rng)) % (last as u64 + 1);
        things.swap(last, usize::try_from(other).unwrap_or(last));
    }
}
