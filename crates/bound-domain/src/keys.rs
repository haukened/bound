use core::fmt;

use p256::ecdsa::{VerifyingKey, signature::Verifier};
use sha2::{Digest, Sha256};

/// A P-256 public key that is known to be a valid point.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PublicKey([u8; 33]);

/// The bytes aren't a valid compressed P-256 public key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidKey;

impl PublicKey {
    /// Accepts the 33-byte compressed form.
    pub fn from_compressed(bytes: [u8; 33]) -> Result<Self, InvalidKey> {
        // The library also reads the "compact" form, tag 5. Accepting it would give one key two device IDs.
        if !matches!(bytes, [2 | 3, ..]) {
            return Err(InvalidKey);
        }
        VerifyingKey::from_sec1_bytes(&bytes).map_err(|_| InvalidKey)?;
        Ok(Self(bytes))
    }

    /// Accepts the 65-byte uncompressed form that key agreement libraries use.
    pub fn from_uncompressed(bytes: &[u8; 65]) -> Result<Self, InvalidKey> {
        let point = VerifyingKey::from_sec1_bytes(bytes).map_err(|_| InvalidKey)?.to_sec1_point(true);
        Self::from_compressed(point.as_bytes().try_into().map_err(|_| InvalidKey)?)
    }

    /// The 65-byte uncompressed form.
    pub fn to_uncompressed(&self) -> [u8; 65] {
        let mut bytes = [0; 65];
        if let Ok(key) = VerifyingKey::from_sec1_bytes(&self.0) {
            bytes.copy_from_slice(key.to_sec1_point(false).as_bytes());
        }
        bytes
    }

    /// The 33-byte compressed form.
    pub fn as_bytes(&self) -> &[u8; 33] {
        &self.0
    }

    pub(crate) fn verifies(&self, message: &[u8], signature: &Signature) -> bool {
        #[cfg(feature = "remember-signatures")]
        return crate::remembered::verifies(self, message, signature);
        #[cfg(not(feature = "remember-signatures"))]
        self.check(message, signature)
    }

    pub(crate) fn check(&self, message: &[u8], signature: &Signature) -> bool {
        let Ok(key) = VerifyingKey::from_sec1_bytes(&self.0) else {
            return false;
        };
        let Ok(signature) = p256::ecdsa::Signature::from_slice(&signature.0) else {
            return false;
        };
        key.verify(message, &signature).is_ok()
    }
}

/// An unchecked ECDSA P-256 signature over SHA-256: `r` then `s`, 32 bytes each.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Signature(pub [u8; 64]);

/// Names a device: the hash of its signing key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 32]);

impl DeviceId {
    /// The ID of the device with this signing key.
    pub fn of(signing_key: &PublicKey) -> Self {
        Self(Sha256::digest(signing_key.as_bytes()).into())
    }
}

/// The hash of a log entry, not counting its signatures.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntryHash(pub [u8; 32]);

impl EntryHash {
    /// What the first entry gives as its predecessor.
    pub const NONE: Self = Self([0; 32]);

    pub(crate) fn of(signed_bytes: &[u8]) -> Self {
        Self(Sha256::digest(signed_bytes).into())
    }
}

macro_rules! debug_as_hex {
    ($($type:ident),*) => {$(
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                // Eight characters are enough to tell values apart in a test or log.
                f.write_str(concat!(stringify!($type), "("))?;
                for byte in self.0.iter().take(4) {
                    write!(f, "{byte:02x}")?;
                }
                f.write_str("…)")
            }
        }
    )*};
}
debug_as_hex!(PublicKey, Signature, DeviceId, EntryHash);
