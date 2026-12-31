//! From an offer to a checked file.
use alloc::vec::Vec;

use bound_domain::{
    DeviceId, DropId, EntryHash, IdentityLog, Manifest, Outcome, PrekeyId, Problem, Receipt, Sender, Signature, TransferState, is_signed_by,
};
use bound_wire::{Offer, decode_receipt, decode_signed_receipt, encode_offer, encode_preamble, encode_receipt};
use sha2::{Digest, Sha256};

use crate::{
    channel::Refused,
    prekeys::{PrekeySecret, unwrap_key},
    sending::may_transfer,
    transfer::{Payload, open_manifest, open_person_manifest},
};

/// How far apart two devices' clocks may be, in seconds.
const CLOCK_DIFFERENCE: u64 = 5 * 60;

/// Identifies an offer in receipts.
pub fn offer_hash(offer: &Offer) -> [u8; 32] {
    Sha256::digest(encode_offer(offer)).into()
}

/// Whether time has run out for a transfer.
pub fn has_expired(expires_at: u64, now: u64) -> bool {
    now > expires_at.saturating_add(CLOCK_DIFFERENCE)
}

/// What to do about an offer from the device that's connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnOffer {
    /// It's new, or failed before: open it.
    Open,
    /// The owner was already asked.
    KeepAsking,
    /// The owner wants it already.
    Accept,
    /// It's over. Send the same receipt again.
    Repeat,
    /// It isn't for this device, isn't allowed, or its time has run out. Say nothing.
    Ignore,
}

/// Decides about an offer, given what's known of the same transfer from the same device.
pub fn on_offer(log: &IdentityLog, me: DeviceId, from: DeviceId, offer: &Offer, known: Option<TransferState>, now: u64) -> OnOffer {
    let is_theirs = offer.preamble.sender.device() == Some(from);
    decide(log, me, offer, is_theirs, || may_transfer(log, from, me).is_some(), known, now)
}

/// Decides about an offer from another person's device, given the person's log and the drops that only
/// they were given. `log` is this owner's. A relay can't say which device it's from. [`Opened`] can,
/// and [`may_send`] has to be asked then.
pub fn on_person_offer(
    log: &IdentityLog,
    me: DeviceId,
    (person, from): (&IdentityLog, Option<DeviceId>),
    drops: &[DropId],
    offer: &Offer,
    known: Option<TransferState>,
    now: u64,
) -> OnOffer {
    let is_theirs = drops.iter().any(|drop| offer.preamble.sender == Sender::Drop(*drop));
    let is_allowed = || from.is_none_or(|from| may_send(person, from)) && log.active(&me).is_some_and(|record| record.policy.may_receive);
    decide(log, me, offer, is_theirs, is_allowed, known, now)
}

/// Whether this device of a person may send files.
pub fn may_send(person: &IdentityLog, device: DeviceId) -> bool {
    person.active(&device).is_some_and(|record| record.policy.may_send)
}

fn decide(
    log: &IdentityLog,
    me: DeviceId,
    offer: &Offer,
    is_theirs: bool,
    is_allowed: impl FnOnce() -> bool,
    known: Option<TransferState>,
    now: u64,
) -> OnOffer {
    let Offer { preamble, keys, .. } = offer;
    let is_for_me = is_theirs && preamble.recipient == log.id() && keys.iter().any(|key| key.device == me);
    // A receipt is repeated even after the end, or the sender would never learn.
    if is_for_me && matches!(known, Some(TransferState::Delivered | TransferState::Declined)) {
        return OnOffer::Repeat;
    }
    if !is_for_me || !is_allowed() || has_expired(preamble.expires_at, now) {
        return OnOffer::Ignore;
    }
    match known {
        None | Some(TransferState::Failed(_)) => OnOffer::Open,
        Some(TransferState::Waiting) => OnOffer::KeepAsking,
        Some(TransferState::Accepted) => OnOffer::Accept,
        Some(_) => OnOffer::Ignore,
    }
}

/// What this device needs to open an offer: which prekey, and the part that its hardware key opens.
pub fn wrapped_for(offer: &Offer, me: DeviceId) -> Option<(PrekeyId, &[u8])> {
    offer.keys.iter().find(|key| key.device == me).map(|key| (key.prekey, key.sealed.as_slice()))
}

/// The associated data of the outer seal.
pub fn wrapping_context(offer: &Offer) -> Vec<u8> {
    encode_preamble(&offer.preamble)
}

/// An offer that this device has opened.
pub struct Opened {
    /// What the sender says about the file.
    pub manifest: Manifest,
    payload: Payload,
}

impl Opened {
    /// Opens the offer, given what the hardware key found inside the outer seal. Everything the
    /// sender said about the file is checked here, before anyone sees it.
    pub fn new(log: &IdentityLog, offer: &Offer, inner: &[u8], prekey: &PrekeySecret) -> Result<Self, Refused> {
        let sender = offer.preamble.sender.device().and_then(|sender| log.active(&sender)).ok_or(Refused)?;
        let key = unwrap_key(inner, &offer.preamble, prekey)?;
        let manifest = open_manifest(&key, &offer.preamble, &offer.keys, &sender.device.signing_key, &offer.manifest)?;
        let payload = Payload::new(&key, manifest.size)?;
        Ok(Self { manifest, payload })
    }

    /// Opens an offer from another person, given the drop that they alone were given, and their log.
    /// `me` is the owner's identity. Also returns which of the person's devices sent it.
    pub fn from_person(
        person: (DropId, &IdentityLog),
        me: EntryHash,
        offer: &Offer,
        inner: &[u8],
        prekey: &PrekeySecret,
    ) -> Result<(Self, DeviceId), Refused> {
        let key = unwrap_key(inner, &offer.preamble, prekey)?;
        let (manifest, device) = open_person_manifest(&key, &offer.preamble, &offer.keys, person, me, &offer.manifest)?;
        let payload = Payload::new(&key, manifest.size)?;
        Ok((Self { manifest, payload }, device))
    }

    #[cfg(feature = "store-tests")]
    pub(crate) fn for_tests(manifest: Manifest, payload: Payload) -> Self {
        Self { manifest, payload }
    }

    /// Starts receiving the file.
    pub fn receive(self) -> Unsealing {
        Unsealing { manifest: self.manifest, payload: self.payload, hasher: Sha256::new(), next: 0 }
    }
}

/// Decrypts and checks one file, chunk by chunk.
pub struct Unsealing {
    manifest: Manifest,
    payload: Payload,
    hasher: Sha256,
    next: u64,
}

impl Unsealing {
    /// The first chunk that isn't here yet.
    pub fn next_chunk(&self) -> u64 {
        self.next
    }

    /// Whether every chunk is here.
    pub fn is_complete(&self) -> bool {
        self.next == self.payload.chunks()
    }

    /// Takes a chunk that was saved before the connection broke. The caller has compared its hash.
    pub fn resume(&mut self, plain: &[u8]) {
        self.hasher.update(plain);
        self.next += 1;
    }

    /// Decrypts the next chunk.
    pub fn open(&mut self, sealed: &[u8]) -> Result<Vec<u8>, Refused> {
        let plain = self.payload.open(self.next, sealed)?;
        self.resume(&plain);
        Ok(plain)
    }

    /// Whether the whole file is the one that the sender signed.
    pub fn is_genuine(&self) -> bool {
        self.is_complete() && <[u8; 32]>::from(self.hasher.clone().finalize()) == self.manifest.hash
    }
}

/// Makes a receipt, and what the signing key must sign.
pub fn write_receipt(offer: &Offer, me: DeviceId, outcome: Outcome, time: u64) -> (Vec<u8>, Vec<u8>) {
    let receipt = encode_receipt(&Receipt { transfer: offer.preamble.transfer, offer: offer_hash(offer), outcome, time, device: me });
    let to_sign = receipt_to_sign(&receipt);
    (receipt, to_sign)
}

/// Checks a signed receipt for an offer that this device made.
pub fn read_receipt(log: &IdentityLog, offer: &Offer, signed: &[u8]) -> Result<Receipt, Refused> {
    let (encoded, signature): (_, Signature) = decode_signed_receipt(signed).map_err(|_| Refused)?;
    let receipt = decode_receipt(encoded).map_err(|_| Refused)?;
    let device = log.active(&receipt.device).ok_or(Refused)?;
    let is_right = receipt.transfer == offer.preamble.transfer
        && receipt.offer == offer_hash(offer)
        && offer.keys.iter().any(|key| key.device == receipt.device)
        && is_signed_by(&device.device.signing_key, &receipt_to_sign(encoded), &signature);
    if is_right { Ok(receipt) } else { Err(Refused) }
}

/// Which device wrote this signed receipt, as it says. For one that was checked before.
pub fn receipt_device(signed: &[u8]) -> Option<DeviceId> {
    Some(decode_receipt(decode_signed_receipt(signed).ok()?.0).ok()?.device)
}

/// What to do after a failure: sending the same encrypted file again is only of use for some.
pub fn can_retry(problem: Problem) -> bool {
    problem != Problem::CannotOpen
}

fn receipt_to_sign(receipt: &[u8]) -> Vec<u8> {
    bound_wire::receipt_to_sign(receipt)
}
