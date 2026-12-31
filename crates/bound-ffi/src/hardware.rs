//! What the app's hardware keys and the core do together.
//!
//! Secure hardware has an ML-KEM-768 key and a P-256 key, but not the two joined. So the app does one step
//! with each, and [`open_sealed`] does the rest. It holds nothing between calls.
use bound_client::{Halves, NOTE_INFO, SECRETS_INFO, SHARE_BYTES, WRAPPING_INFO, open_with_halves};
use bound_domain::{Signature, into_signable};

use crate::{BoundError, DeviceSigner};

/// What something is encrypted for. One can't be passed off as another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SealedFor {
    /// A [`SealedOwnerSecret`](crate::SealedOwnerSecret). It has no context.
    OwnerSecret,
    /// A [`SealedFileKey`](crate::SealedFileKey).
    FileKey,
    /// A [`SealedNoteKey`](crate::SealedNoteKey).
    NoteKey,
}

/// Opens something that was encrypted for this device's agreement key.
///
/// The first 1,088 bytes of `encapsulated_key` are for its ML-KEM-768 key, which makes the 32 bytes of
/// `ml_kem` from them. The last 65 are a point for its P-256 key, and `p256` is the shared secret with that,
/// also 32 bytes. `own_point` is the public half of the P-256 key, as Apple's `x963Representation`.
///
/// `None` if it was encrypted for another key or changed, or if any of these has the wrong length.
#[uniffi::export]
pub fn open_sealed(
    purpose: SealedFor,
    encapsulated_key: Vec<u8>,
    ciphertext: Vec<u8>,
    context: Vec<u8>,
    ml_kem: Vec<u8>,
    p256: Vec<u8>,
    own_point: Vec<u8>,
) -> Option<Vec<u8>> {
    if encapsulated_key.len() != SHARE_BYTES {
        return None;
    }
    let info = match purpose {
        SealedFor::OwnerSecret => SECRETS_INFO,
        SealedFor::FileKey => WRAPPING_INFO,
        SealedFor::NoteKey => NOTE_INFO,
    };
    let halves = Halves { ml_kem: ml_kem.try_into().ok()?, p256: p256.try_into().ok()? };
    open_with_halves(&halves, &own_point.try_into().ok()?, info, &context, &[encapsulated_key, ciphertext].concat()).ok()
}

/// What's sealed is the key share, then the ciphertext.
pub(crate) fn split(sealed: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    sealed.split_at_checked(SHARE_BYTES).map(|(share, ciphertext)| (share.into(), ciphertext.into()))
}

pub(crate) fn sign(signer: &dyn DeviceSigner, message: Vec<u8>) -> Option<Signature> {
    Signature::new(&signer.sign(into_signable(message))?).ok()
}

/// A signature that the app made.
pub(crate) fn signature(bytes: &[u8]) -> Result<Signature, BoundError> {
    Signature::new(bytes).map_err(|_| BoundError::Invalid)
}
