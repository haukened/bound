//! Encryption to a public key that holds as long as either ML-KEM-768 or P-256 does: HPKE with the KEM
//! MLKEM768-P256 of draft-ietf-hpke-pq.
//!
//! The private keys never leave secure hardware, so the platform does one step with each and gives the two
//! results. Joining them is all that's done here. Everything else is the library's.
use alloc::vec::Vec;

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

/// The public key: 1,184 bytes of ML-KEM-768, then an uncompressed point.
pub const HYBRID_KEY_BYTES: usize = 1184 + 65;
/// The key share: 1,088 bytes of ML-KEM-768, then an uncompressed point.
pub const HYBRID_SHARE_BYTES: usize = 1088 + 65;
/// The label of MLKEM768-P256 in draft-irtf-cfrg-concrete-hybrid-kems.
const LABEL: &[u8] = b"MLKEM768-P256";

/// What the device's two private keys make of a key share.
pub struct Halves<'a> {
    /// What ML-KEM-768 gives for the first 1,088 bytes.
    pub ml_kem: &'a [u8; 32],
    /// The x coordinate that P-256 key agreement gives with the other 65 bytes.
    pub p256: &'a [u8; 32],
    /// This device's P-256 public key, uncompressed.
    pub own_point: &'a [u8; 65],
}

/// Encrypts one message to a public key. Returns the key share, then the ciphertext.
pub fn seal_to(to: &[u8; HYBRID_KEY_BYTES], info: &[u8], context: &[u8], plain: &[u8], rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let key = <MlKem768P256 as Kem>::PublicKey::from_bytes(to).map_err(|_| Refused)?;
    let (share, mut sender) = setup_sender_with_rng::<AesGcm256, HkdfSha256, MlKem768P256>(&OpModeS::Base, &key, info, rng).map_err(|_| Refused)?;
    let sealed = sender.seal(plain, context).map_err(|_| Refused)?;
    Ok([share.to_bytes().as_slice(), &sealed].concat())
}

/// Decrypts what [`seal_to`] made, with what the platform's keys gave for its key share.
pub fn open_with_halves(halves: &Halves<'_>, info: &[u8], context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused> {
    let (share, sealed) = sealed.split_at_checked(HYBRID_SHARE_BYTES).ok_or(Refused)?;
    let (_, point) = share.split_at_checked(1088).ok_or(Refused)?;
    let joined = Sha3_256::new_with_prefix(halves.ml_kem).chain_update(halves.p256).chain_update(point).chain_update(halves.own_point);
    // Any 32 bytes are a private key to the library, and it wipes them afterwards.
    let joined = PrivateKey::from_bytes(&joined.chain_update(LABEL).finalize()).map_err(|_| Refused)?;
    let share = <MlKem768P256 as Kem>::EncappedKey::from_bytes(share).map_err(|_| Refused)?;
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Joined>(&OpModeR::Base, &joined, &share, info).map_err(|_| Refused)?;
    receiver.open(sealed, context).map_err(|_| Refused)
}

type PrivateKey = <MlKem768P256 as Kem>::PrivateKey;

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
