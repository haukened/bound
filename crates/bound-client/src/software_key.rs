//! Signing keys that are kept as a seed: the recovery key's, and those of drops at relays.
use alloc::boxed::Box;

use bound_domain::{Signature, VerifyingKey};
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair, Signer},
};

use crate::channel::Refused;

/// An ML-DSA-65 key.
pub(crate) struct SoftwareKey(Box<SigningKey<MlDsa65>>);

impl SoftwareKey {
    /// Makes the key from its seed, as FIPS 204 does.
    pub(crate) fn new(seed: &[u8; 32]) -> Self {
        Self(Box::new(SigningKey::from_seed(&(*seed).into())))
    }

    pub(crate) fn public(&self) -> Result<VerifyingKey, Refused> {
        VerifyingKey::new(&self.0.verifying_key().encode()).map_err(|_| Refused)
    }

    pub(crate) fn sign(&self, bytes: &[u8]) -> Result<Signature, Refused> {
        let signature = self.0.try_sign(&bound_domain::signable(bytes)).map_err(|_| Refused)?;
        Signature::new(&signature.encode()).map_err(|_| Refused)
    }
}
