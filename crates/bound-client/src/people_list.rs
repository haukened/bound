//! Encrypting the list of people for the owner's devices.
use alloc::vec::Vec;

use bound_domain::{EntryHash, IdentityLog, OwnerSecret, People, UncheckedPeople};
use bound_wire::{MAX_PEOPLE_BYTES, decode_people, encode_people, pad_people, unpad_people};
use rand_core::CryptoRng;

use crate::{
    channel::Refused,
    secrets::{open, seal},
};

const KEY: &[u8] = b"bound/v2/people";

/// Encrypts the list with the newest owner secret, which has this number, counting from 0.
pub fn seal_people(people: &People, secret: &OwnerSecret, number: usize, rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let plain = encode_people(people).and_then(|encoded| pad_people(&encoded)).map_err(|_| Refused)?;
    seal(secret, KEY, &context(number), &plain, rng)
}

/// Decrypts a list that was encrypted with the owner secret of this number, and leaves out whatever
/// wasn't signed by a device that may change it now, going by the owner's log.
pub fn open_people(sealed: &[u8], secret: &OwnerSecret, number: usize, log: &IdentityLog) -> Result<People, Refused> {
    Ok(open_unchecked(sealed, secret, number, log.id())?.check(log))
}

/// Decrypts a list of the identity `owner`, whoever signed what's in it.
pub(crate) fn open_unchecked(sealed: &[u8], secret: &OwnerSecret, number: usize, owner: EntryHash) -> Result<UncheckedPeople, Refused> {
    if sealed.len() > MAX_PEOPLE_BYTES {
        return Err(Refused);
    }
    let plain = open(secret, KEY, &context(number), sealed)?;
    unpad_people(&plain).and_then(|encoded| decode_people(encoded, owner)).map_err(|_| Refused)
}

fn context(number: usize) -> Vec<u8> {
    [b"people".as_slice(), &(number as u64).to_be_bytes()].concat()
}
