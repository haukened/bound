//! Keys that a device uses for one transfer each, and locking file keys with them.
//!
//! Once a prekey is destroyed, even someone who takes over the device's hardware key can't open
//! what was sent with it.
use alloc::vec::Vec;

use bound_domain::{DeviceId, Preamble, PrekeyId, PublicKey, Signature, WrappedKey, is_signed_by};
use bound_wire::{PrekeysLeft, SignedPrekeys, UnsignedPrekeys, decode_prekeys, encode_preamble, encode_prekeys, prekeys_to_sign};
use hpke::{Deserializable, Kem as _, Serializable, kem::DhP256HkdfSha256};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{
    channel::Refused,
    pairing::random,
    secrets::{open_with, seal_to},
    transfer::FileKey,
};

/// A device with fewer of another's one-time prekeys than this gets more.
pub const FEW_PREKEYS: u64 = 50;
/// A person's device with fewer one-time prekeys of this one than this gets more.
pub(crate) const FEW_PREKEYS_FOR_PERSON: usize = 5;
/// How long a one-time prekey is used. The device that made it destroys the private half after
/// [`PREKEY_KEPT`], when nothing that was sent with it can still be on its way.
pub const PREKEY_SECONDS: u64 = 30 * 24 * 60 * 60;
/// How long the private half of a one-time prekey is kept at most.
pub const PREKEY_KEPT: u64 = 90 * 24 * 60 * 60;
/// How long a fallback is given out before a new one replaces it.
pub(crate) const FALLBACK_SECONDS: u64 = 7 * 24 * 60 * 60;

/// How many one-time prekeys a batch has.
pub const BATCH_PREKEYS: usize = 100;
/// How many one-time prekeys each device of another person gets with a note.
pub const BATCH_PREKEYS_FOR_PERSON: usize = 20;
/// The HPKE `info` for the inner seal.
pub const PREKEY_INFO: &[u8] = b"bound/v1/transfer/prekey";
/// The HPKE `info` for the outer seal, which the device's hardware key opens. The associated data
/// is the encoded preamble.
pub const WRAPPING_INFO: &[u8] = b"bound/v1/transfer/device";

type PrivateKey = <DhP256HkdfSha256 as hpke::Kem>::PrivateKey;

/// The public half of a prekey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prekey(pub PublicKey);

impl Prekey {
    /// Its name.
    pub fn id(&self) -> PrekeyId {
        let hash: [u8; 32] = Sha256::digest(self.0.as_bytes()).into();
        let mut id = [0; 16];
        id.iter_mut().zip(hash).for_each(|(to, from)| *to = from);
        PrekeyId(id)
    }
}

/// The private half. Destroy it when its transfer is over. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct PrekeySecret(pub [u8; 32]);

impl PrekeySecret {
    /// Makes one.
    pub fn new(rng: &mut impl CryptoRng) -> Self {
        Self(DhP256HkdfSha256::derive_keypair(&random::<32>(rng)).0.to_bytes().into())
    }

    /// The public half.
    pub fn public(&self) -> Result<Prekey, Refused> {
        let key = DhP256HkdfSha256::sk_to_pk(&self.key()?);
        PublicKey::from_uncompressed(&key.to_bytes().into()).map(Prekey).map_err(|_| Refused)
    }

    fn key(&self) -> Result<PrivateKey, Refused> {
        PrivateKey::from_bytes(&self.0).map_err(|_| Refused)
    }
}

impl core::fmt::Debug for PrekeySecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PrekeySecret(hidden)")
    }
}

/// Makes whatever another device needs more of, given what it has left.
pub fn top_up(me: DeviceId, sender: DeviceId, left: PrekeysLeft, now: u64, rng: &mut impl CryptoRng) -> Result<Vec<NewPrekeys>, Refused> {
    let mut new = Vec::new();
    if left.one_time < FEW_PREKEYS {
        new.push(NewPrekeys::one_time(me, sender, now, rng)?);
    }
    if left.fallback.is_none_or(|made| now.saturating_sub(made) >= FALLBACK_SECONDS) {
        new.push(NewPrekeys::fallback(me, sender, now, rng)?);
    }
    Ok(new)
}

/// New prekeys, before their batch is signed.
pub struct NewPrekeys {
    batch: UnsignedPrekeys,
    /// Save these before publishing the batch.
    pub secrets: Vec<PrekeySecret>,
}

impl NewPrekeys {
    /// Makes one-time prekeys of device `me`, for transfers from `sender` only. That way two
    /// senders never pick the same one.
    pub fn one_time(me: DeviceId, sender: DeviceId, time: u64, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        Self::new(me, sender, time, false, BATCH_PREKEYS, rng)
    }

    /// Makes one-time prekeys of device `me`, for one device of another person.
    pub fn for_person(me: DeviceId, sender: DeviceId, time: u64, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        Self::new(me, sender, time, false, BATCH_PREKEYS_FOR_PERSON, rng)
    }

    /// Makes a fallback, for when the one-time prekeys run out.
    pub fn fallback(me: DeviceId, sender: DeviceId, time: u64, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        Self::new(me, sender, time, true, 1, rng)
    }

    fn new(device: DeviceId, sender: DeviceId, time: u64, is_fallback: bool, count: usize, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        let secrets: Vec<_> = (0..count).map(|_| PrekeySecret::new(rng)).collect();
        let keys = secrets.iter().map(|secret| Ok(secret.public()?.0)).collect::<Result<_, Refused>>()?;
        Ok(Self { batch: UnsignedPrekeys { device, sender, time, is_fallback, keys }, secrets })
    }

    /// When they were made.
    pub fn time(&self) -> u64 {
        self.batch.time
    }

    /// Whether it's a fallback.
    pub fn is_fallback(&self) -> bool {
        self.batch.is_fallback
    }

    /// What to sign with the device's signing key.
    pub fn to_sign(&self) -> Vec<u8> {
        prekeys_to_sign(&encode_prekeys(&self.batch))
    }

    /// The batch, for a note.
    pub fn signed(&self, signature: Signature) -> SignedPrekeys {
        SignedPrekeys { batch: self.batch.clone(), signature }
    }

    /// The batch to publish.
    pub fn encoded(&self) -> Vec<u8> {
        encode_prekeys(&self.batch)
    }
}

/// Prekeys that another device published, checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrekeyBatch {
    /// When it was made, as that device claims.
    pub time: u64,
    /// Whether its one key may be used again.
    pub is_fallback: bool,
    /// The keys.
    pub prekeys: Vec<Prekey>,
}

impl PrekeyBatch {
    /// Reads a batch that the device with this signing key made for `me`.
    pub fn read(bytes: &[u8], signature: &Signature, signing_key: &PublicKey, me: DeviceId) -> Result<Self, Refused> {
        let batch = decode_prekeys(bytes).map_err(|_| Refused)?;
        if batch.device != DeviceId::of(signing_key) || batch.sender != me || !is_signed_by(signing_key, &prekeys_to_sign(bytes), signature) {
            return Err(Refused);
        }
        Ok(Self { time: batch.time, is_fallback: batch.is_fallback, prekeys: batch.keys.into_iter().map(Prekey).collect() })
    }
}

/// Locks a file key so that only this device can open it, and only while it has the prekey.
pub fn wrap_key(
    file_key: &FileKey,
    preamble: &Preamble,
    device: DeviceId,
    agreement_key: &PublicKey,
    prekey: &Prekey,
    rng: &mut impl CryptoRng,
) -> Result<WrappedKey, Refused> {
    let context = encode_preamble(preamble);
    let inner = seal_to(&prekey.0, PREKEY_INFO, &context, &file_key.0, rng)?;
    Ok(WrappedKey { device, prekey: prekey.id(), sealed: seal_to(agreement_key, WRAPPING_INFO, &context, &inner, rng)? })
}

/// Opens what's left once the device's hardware key has opened the outer seal.
pub fn unwrap_key(inner: &[u8], preamble: &Preamble, prekey: &PrekeySecret) -> Result<FileKey, Refused> {
    let plain = open_with(&prekey.key()?, PREKEY_INFO, &encode_preamble(preamble), inner)?;
    plain.try_into().map(FileKey).map_err(|_| Refused)
}
