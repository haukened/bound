//! Proving who's at the other end while two people add each other.
use alloc::vec::Vec;

use bound_domain::{DeviceId, EntryHash, IdentityLog, Signature, is_signed_by};
use bound_wire::{PersonProof, person_proof_to_sign};

use crate::channel::{Channel, Refused};

/// What this device must sign with its signing key, to prove to the person at the other end that it
/// belongs to its owner's identity. `showed_code` is about this device.
pub fn prove_to_person(channel: &Channel, showed_code: bool, me: (EntryHash, DeviceId), other: EntryHash) -> Vec<u8> {
    proof(channel, showed_code, me, other)
}

/// Checks the other device's proof, given the log it presented. `showed_code` is about this device,
/// whose owner has the identity `me`.
pub fn check_person(
    channel: &Channel,
    showed_code: bool,
    me: EntryHash,
    log: &IdentityLog,
    device: DeviceId,
    signature: &Signature,
) -> Result<(), Refused> {
    let key = log.active(&device).filter(|_| log.id() != me).ok_or(Refused)?.device.signing_key;
    let signed = proof(channel, !showed_code, (log.id(), device), me);
    if is_signed_by(&key, &signed, signature) { Ok(()) } else { Err(Refused) }
}

fn proof(channel: &Channel, by_showing: bool, (identity, device): (EntryHash, DeviceId), other: EntryHash) -> Vec<u8> {
    let (showing, joining) = if by_showing { (identity, other) } else { (other, identity) };
    person_proof_to_sign(&PersonProof { binding: *channel.binding(), by_showing, showing, joining, device })
}
