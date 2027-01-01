use alloc::{borrow::Cow, vec::Vec};

use sha2::{Digest, Sha512};

/// The longest message that's signed as it is. Windows signs at most 32,767 bytes with a key that it keeps
/// isolated.
pub const MAX_SIGNED_BYTES: usize = 16 * 1024;

const LABEL: &[u8] = b"bound/v2/long-message";

/// What a key signs for this message: a longer one's hash, after a label that no message begins with.
/// The hash is SHA-512, as FIPS 204 wants one at least as strong as the key. Doing this twice changes nothing.
pub fn signable(message: &[u8]) -> Cow<'_, [u8]> {
    if message.len() <= MAX_SIGNED_BYTES {
        return Cow::Borrowed(message);
    }
    Cow::Owned([LABEL, &Sha512::digest(message)].concat())
}

/// The same for bytes that something else signs.
pub fn into_signable(message: Vec<u8>) -> Vec<u8> {
    if message.len() <= MAX_SIGNED_BYTES { message } else { signable(&message).into_owned() }
}
