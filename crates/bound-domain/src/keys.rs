use alloc::sync::Arc;
use core::fmt;

use ml_dsa::{MlDsa65, signature::Verifier};
use p256::elliptic_curve::sec1::ToSec1Point;
use sha2::{Digest, Sha256};

use crate::signable;

/// The bytes aren't a valid public key of this kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidKey;

/// The bytes have another length than a signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotASignature;

/// The public half of a key that signs, with ML-DSA-65. Cheap to clone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct VerifyingKey(Arc<[u8; Self::BYTES]>);

impl VerifyingKey {
    /// How long one is.
    pub const BYTES: usize = 1952;

    /// Accepts the encoding of FIPS 204. Any bytes of the right length are a key.
    pub fn new(bytes: &[u8]) -> Result<Self, InvalidKey> {
        Arc::try_from(Arc::<[u8]>::from(bytes)).map(Self).map_err(|_| InvalidKey)
    }

    /// The encoding of FIPS 204.
    pub fn as_bytes(&self) -> &[u8; Self::BYTES] {
        &self.0
    }

    pub(crate) fn verifies(&self, message: &[u8], signature: &Signature) -> bool {
        #[cfg(feature = "remember-signatures")]
        return crate::remembered::verifies(self, message, signature);
        #[cfg(not(feature = "remember-signatures"))]
        self.check(message, signature)
    }

    pub(crate) fn check(&self, message: &[u8], signature: &Signature) -> bool {
        let key = ml_dsa::VerifyingKey::<MlDsa65>::decode(&(*self.0).into());
        let Ok(signature) = ml_dsa::Signature::try_from(signature.0.as_slice()) else { return false };
        let signed = signable(message);
        // The first test version of 0.5.0 signed long messages whole, and some of those are still in use.
        // TODO: accept only the hash before the public release.
        key.verify(&signed, &signature).is_ok() || (signed.len() != message.len() && key.verify(message, &signature).is_ok())
    }
}

/// The public half of a key that opens what's encrypted, with MLKEM768-P256: 1,184 bytes of ML-KEM-768,
/// then an uncompressed point. Both are known to be valid. Cheap to clone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SealingKey(Arc<[u8; Self::BYTES]>);

impl SealingKey {
    /// How long one is.
    pub const BYTES: usize = 1184 + 65;

    /// Accepts the encoding of draft-ietf-hpke-pq.
    pub fn new(bytes: &[u8]) -> Result<Self, InvalidKey> {
        let (ml_kem, point) = bytes.split_at_checked(1184).ok_or(InvalidKey)?;
        // What FIPS 203 wants to be checked: each 12 bits are a number below q. The last 32 bytes are a seed.
        let (numbers, _) = ml_kem.split_at_checked(1152).ok_or(InvalidKey)?;
        let is_reduced = |&[a, b, c]: &[u8; 3]| {
            let pair = u32::from_le_bytes([a, b, c, 0]);
            pair & 0xfff < 3329 && pair >> 12 < 3329
        };
        if !numbers.as_chunks().0.iter().all(is_reduced) {
            return Err(InvalidKey);
        }
        // The library also reads other encodings. Accepting them would give one key two forms.
        if point.first() != Some(&4) || p256::PublicKey::from_sec1_bytes(point).is_err() {
            return Err(InvalidKey);
        }
        Arc::try_from(Arc::<[u8]>::from(bytes)).map(Self).map_err(|_| InvalidKey)
    }

    /// The encoding of draft-ietf-hpke-pq.
    pub fn as_bytes(&self) -> &[u8; Self::BYTES] {
        &self.0
    }

    /// What tells each half from others: the whole ML-KEM key, and the point's x coordinate. Two points with
    /// the same one belong to whoever can use either.
    pub(crate) fn halves(&self) -> [&[u8]; 2] {
        let (ml_kem, point) = self.0.split_at(1184);
        [ml_kem, point.get(1..33).unwrap_or(point)]
    }
}

/// The P-256 public key in a QR code, known to be a valid point. It's used for one session only.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CodeKey([u8; 33]);

impl CodeKey {
    /// Accepts the 33-byte compressed form.
    pub fn from_compressed(bytes: [u8; 33]) -> Result<Self, InvalidKey> {
        // The library also reads the "compact" form, tag 5. Accepting it would give one key two codes.
        if !matches!(bytes, [2 | 3, ..]) {
            return Err(InvalidKey);
        }
        p256::PublicKey::from_sec1_bytes(&bytes).map_err(|_| InvalidKey)?;
        Ok(Self(bytes))
    }

    /// Accepts the 65-byte uncompressed form that key agreement libraries use.
    pub fn from_uncompressed(bytes: &[u8; 65]) -> Result<Self, InvalidKey> {
        let point = p256::PublicKey::from_sec1_bytes(bytes).map_err(|_| InvalidKey)?.to_sec1_point(true);
        Self::from_compressed(point.as_bytes().try_into().map_err(|_| InvalidKey)?)
    }

    /// The 65-byte uncompressed form.
    pub fn to_uncompressed(&self) -> [u8; 65] {
        let mut bytes = [0; 65];
        if let Ok(key) = p256::PublicKey::from_sec1_bytes(&self.0) {
            bytes.copy_from_slice(key.to_sec1_point(false).as_bytes());
        }
        bytes
    }

    /// The 33-byte compressed form.
    pub fn as_bytes(&self) -> &[u8; 33] {
        &self.0
    }
}

/// An unchecked ML-DSA-65 signature. Cheap to clone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Signature(Arc<[u8; Self::BYTES]>);

impl Signature {
    /// How long one is.
    pub const BYTES: usize = 3309;

    /// Accepts the encoding of FIPS 204.
    pub fn new(bytes: &[u8]) -> Result<Self, NotASignature> {
        Arc::try_from(Arc::<[u8]>::from(bytes)).map(Self).map_err(|_| NotASignature)
    }

    /// The encoding of FIPS 204.
    pub fn as_bytes(&self) -> &[u8; Self::BYTES] {
        &self.0
    }
}

/// Names a device: the hash of its signing key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 32]);

impl DeviceId {
    /// The ID of the device with this signing key.
    pub fn of(signing_key: &VerifyingKey) -> Self {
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
debug_as_hex!(VerifyingKey, SealingKey, CodeKey, Signature, DeviceId, EntryHash);
