use alloc::{string::String, vec::Vec};
use core::fmt;

use bip39::{Error, Language, Mnemonic};
use bound_domain::{OwnerSecret, PublicKey, RecoveryKeys, Signature};
use hkdf::Hkdf;
use hpke::{Kem as _, Serializable, kem::DhP256HkdfSha256};
use p256::ecdsa::{SigningKey, signature::Signer};
use rand_core::CryptoRng;
use sha2::Sha256;

use crate::{channel::Refused, pairing::random, secrets::open_secrets};

/// The recovery key: 256 random bits, written down as 24 words. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryKey([u8; 32]);

/// What's wrong with the words someone typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrongWords {
    /// There aren't 24.
    Count(usize),
    /// The word at this position, from 0, isn't on the list.
    Unknown(usize),
    /// Every word is on the list, but one is wrong or two are swapped.
    Mistyped,
}

type PrivateKey = <DhP256HkdfSha256 as hpke::Kem>::PrivateKey;

impl RecoveryKey {
    /// Makes a new one.
    pub fn new(rng: &mut impl CryptoRng) -> Self {
        Self(random(rng))
    }

    /// The 24 words, from the English BIP-39 list.
    pub fn words(&self) -> Vec<&'static str> {
        // 32 bytes always make 24 words.
        Mnemonic::from_entropy_in(Language::English, &self.0).map(|m| m.words().collect()).unwrap_or_default()
    }

    /// Reads typed words, in any case and with any spacing.
    pub fn from_words(text: &str) -> Result<Self, WrongWords> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        if words.len() != 24 {
            return Err(WrongWords::Count(words.len()));
        }
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &words.join(" ")).map_err(|e| match e {
            Error::UnknownWord(at) => WrongWords::Unknown(at),
            _ => WrongWords::Mistyped,
        })?;
        mnemonic.to_entropy_array().0.first_chunk().map(|bits| Self(*bits)).ok_or(WrongWords::Mistyped)
    }

    /// The public half, for the log.
    pub fn public(&self) -> Result<RecoveryKeys, Refused> {
        let public = |label| {
            let (_, key) = self.pair(label)?;
            PublicKey::from_uncompressed(&key.to_bytes().into()).map_err(|_| Refused)
        };
        Ok(RecoveryKeys { signing_key: public(SIGNING)?, agreement_key: public(AGREEMENT)? })
    }

    pub(crate) fn sign(&self, bytes: &[u8]) -> Result<Signature, Refused> {
        let key = SigningKey::from_slice(&self.pair(SIGNING)?.0.to_bytes()).map_err(|_| Refused)?;
        let signature: p256::ecdsa::Signature = key.try_sign(bytes).map_err(|_| Refused)?;
        Ok(Signature(signature.to_bytes().into()))
    }

    pub(crate) fn open(&self, sealed: &[u8]) -> Result<Vec<OwnerSecret>, Refused> {
        open_secrets(&self.pair(AGREEMENT)?.0, sealed)
    }

    /// HPKE's own way of making a key pair from a seed, with a different seed for each use.
    fn pair(&self, label: &[u8]) -> Result<(PrivateKey, <DhP256HkdfSha256 as hpke::Kem>::PublicKey), Refused> {
        let mut seed = [0; 32];
        Hkdf::<Sha256>::new(None, &self.0).expand(label, &mut seed).map_err(|_| Refused)?;
        Ok(DhP256HkdfSha256::derive_keypair(&seed))
    }
}

const SIGNING: &[u8] = b"bound/v1/recovery/signing";
const AGREEMENT: &[u8] = b"bound/v1/recovery/agreement";

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey(hidden)")
    }
}
