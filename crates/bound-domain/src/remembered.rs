//! Remembers which signatures were right, until the app ends. A list of hundreds of people has thousands,
//! and is read again for everything that has to do with people. Checking them all takes seconds.
extern crate std;

use std::{
    collections::HashSet,
    sync::{Mutex, PoisonError},
};

use sha2::{Digest, Sha256};

use crate::{Signature, VerifyingKey};

/// Enough for 500 people with several devices each. Takes about 2 MB.
const MOST: usize = 28_000;

static RIGHT: Mutex<Option<HashSet<[u8; 32]>>> = Mutex::new(None);

pub(crate) fn verifies(key: &VerifyingKey, message: &[u8], signature: &Signature) -> bool {
    // The first two always have the same length, so no two checks look the same.
    let check = Sha256::new().chain_update(key.as_bytes()).chain_update(signature.as_bytes()).chain_update(message).finalize().into();
    if RIGHT.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(|right| right.contains(&check)) {
        return true;
    }
    let is_right = key.check(message, signature);
    if is_right {
        let mut right = RIGHT.lock().unwrap_or_else(PoisonError::into_inner);
        let right = right.get_or_insert_default();
        if right.len() >= MOST {
            right.clear();
        }
        right.insert(check);
    }
    is_right
}
