//! Encryption to a public key that holds as long as either ML-KEM-768 or P-256 does: HPKE with the KEM
//! MLKEM768-P256 of draft-ietf-hpke-pq.
//!
//! Where the private keys never leave secure hardware, the platform does one step with each and gives the two
//! results. Joining them is all that's done here. Everything else is the library's.
use alloc::vec::Vec;

use bound_domain::SealingKey;
use hpke::{
    Deserializable, HpkeError, Kem, OpModeR, OpModeS, Serializable,
    aead::AesGcm256,
    hybrid_array::sizes::U32,
    kdf::HkdfSha256,
    kem::{MlKem768P256, SharedSecret},
    setup_receiver, setup_sender_with_rng,
};
use rand_core::CryptoRng;
use sha3::{Digest, Sha3_256};

use crate::channel::Refused;

/// The ML-KEM-768 part of a key share, which comes first.
pub const ML_KEM_SHARE_BYTES: usize = 1088;
/// The P-256 part, an uncompressed point.
pub const P256_SHARE_BYTES: usize = 65;
/// Both parts of a key share, which come before the ciphertext.
pub const SHARE_BYTES: usize = ML_KEM_SHARE_BYTES + P256_SHARE_BYTES;
/// The label of MLKEM768-P256 in draft-irtf-cfrg-concrete-hybrid-kems.
const LABEL: &[u8] = b"MLKEM768-P256";

/// What someone needs to open what's encrypted for a device whose keys are in secure hardware.
pub struct Sealed<'a> {
    /// The key share for the ML-KEM-768 key.
    pub ml_kem: &'a [u8],
    /// The key share for the P-256 key.
    pub p256: &'a [u8],
}

/// Finds the key shares at the start of what [`seal_to`] made.
pub fn shares(sealed: &[u8]) -> Result<Sealed<'_>, Refused> {
    let (ml_kem, rest) = sealed.split_at_checked(ML_KEM_SHARE_BYTES).ok_or(Refused)?;
    let (p256, _) = rest.split_at_checked(P256_SHARE_BYTES).ok_or(Refused)?;
    Ok(Sealed { ml_kem, p256 })
}

/// What the device's two private keys make of a key share. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Halves {
    /// What ML-KEM-768 gives for its part.
    pub ml_kem: [u8; 32],
    /// The x coordinate that P-256 key agreement gives with the other part.
    pub p256: [u8; 32],
}

/// Encrypts one message to a public key. Returns the key share, then the ciphertext.
pub fn seal_to(to: &SealingKey, info: &[u8], context: &[u8], plain: &[u8], rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let key = <MlKem768P256 as Kem>::PublicKey::from_bytes(to.as_bytes()).map_err(|_| Refused)?;
    let (share, mut sender) = setup_sender_with_rng::<AesGcm256, HkdfSha256, MlKem768P256>(&OpModeS::Base, &key, info, rng).map_err(|_| Refused)?;
    let sealed = sender.seal(plain, context).map_err(|_| Refused)?;
    Ok([share.to_bytes().as_slice(), &sealed].concat())
}

/// Decrypts what [`seal_to`] made for a key in hardware, with what the platform's private keys gave for its [`shares`].
/// Of the key itself, only the P-256 part is needed: the last bytes of the [`SealingKey`].
pub fn open_with_halves(halves: &Halves, own_point: &[u8; P256_SHARE_BYTES], info: &[u8], context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused> {
    let share = shares(sealed)?;
    let joined = Sha3_256::new_with_prefix(halves.ml_kem).chain_update(halves.p256).chain_update(share.p256).chain_update(own_point);
    // Any 32 bytes are a private key to the library, and it wipes them afterwards.
    let joined = PrivateKey::from_bytes(&joined.chain_update(LABEL).finalize()).map_err(|_| Refused)?;
    open::<Joined>(&joined, info, context, sealed)
}

/// Decrypts what [`seal_to`] made for a key that's kept in software: its seed, 32 bytes.
pub(crate) fn open_with(seed: &[u8; 32], info: &[u8], context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused> {
    open::<MlKem768P256>(&PrivateKey::from_bytes(seed).map_err(|_| Refused)?, info, context, sealed)
}

/// The public half of a key that's kept in software.
pub(crate) fn public_of(seed: &[u8; 32]) -> Result<SealingKey, Refused> {
    let key = PrivateKey::from_bytes(seed).map_err(|_| Refused)?;
    SealingKey::new(&MlKem768P256::sk_to_pk(&key).to_bytes()).map_err(|_| Refused)
}

type PrivateKey = <MlKem768P256 as Kem>::PrivateKey;

fn open<K>(key: &PrivateKey, info: &[u8], context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused>
where
    K: Kem<PrivateKey = PrivateKey, EncappedKey = <MlKem768P256 as Kem>::EncappedKey>,
{
    let (share, sealed) = sealed.split_at_checked(SHARE_BYTES).ok_or(Refused)?;
    let share = <MlKem768P256 as Kem>::EncappedKey::from_bytes(share).map_err(|_| Refused)?;
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, K>(&OpModeR::Base, key, &share, info).map_err(|_| Refused)?;
    receiver.open(sealed, context).map_err(|_| Refused)
}

impl core::fmt::Debug for Halves {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Halves(hidden)")
    }
}

/// MLKEM768-P256 where the "private key" is the secret itself, already joined.
struct Joined;

impl Kem for Joined {
    type PublicKey = <MlKem768P256 as Kem>::PublicKey;
    type PrivateKey = PrivateKey;
    type EncappedKey = <MlKem768P256 as Kem>::EncappedKey;
    type NSecret = U32;
    const KEM_ID: u16 = MlKem768P256::KEM_ID;

    fn decap(joined: &PrivateKey, _: Option<&Self::PublicKey>, _: &Self::EncappedKey) -> Result<SharedSecret<Self>, HpkeError> {
        Ok(SharedSecret(joined.to_bytes()))
    }

    // Nothing below is used for receiving.
    fn sk_to_pk(key: &PrivateKey) -> Self::PublicKey {
        MlKem768P256::sk_to_pk(key)
    }

    fn derive_keypair(from: &[u8]) -> (PrivateKey, Self::PublicKey) {
        MlKem768P256::derive_keypair(from)
    }

    fn encap_with_rng(
        _: &Self::PublicKey,
        _: Option<(&PrivateKey, &Self::PublicKey)>,
        _: &mut impl CryptoRng,
    ) -> Result<(SharedSecret<Self>, Self::EncappedKey), HpkeError> {
        Err(HpkeError::EncapError)
    }
}
