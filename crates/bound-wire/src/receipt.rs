//! Offers, answers and receipts.
use alloc::vec::Vec;

use bound_domain::{DeviceId, Outcome, Preamble, Problem, Receipt, Signature, TransferId, WrappedKey};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, encode, exact, expect_array, read_signature},
    transfer::{decode_person_preamble, decode_preamble, decode_preamble_for_any, decode_wrapped_keys, encode_preamble, encode_wrapped_keys},
};

const VERSION: u8 = 2;

/// Everything about a transfer except the file itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// What a relay may read.
    pub preamble: Preamble,
    /// The file key's copies.
    pub keys: Vec<WrappedKey>,
    /// The encrypted manifest.
    pub manifest: Vec<u8>,
}

/// Encodes an offer.
pub fn encode_offer(offer: &Offer) -> Vec<u8> {
    encode(|e| e.array(3)?.bytes(&encode_preamble(&offer.preamble))?.bytes(&encode_wrapped_keys(&offer.keys))?.bytes(&offer.manifest)?.ok())
}

/// Decodes an offer from another of the owner's devices to this one.
pub fn decode_offer(bytes: &[u8]) -> Result<Offer, Malformed> {
    read_offer(bytes, decode_preamble)
}

/// Decodes an offer from another person.
pub fn decode_person_offer(bytes: &[u8]) -> Result<Offer, Malformed> {
    read_offer(bytes, decode_person_preamble)
}

/// Decodes an offer from another of the owner's devices to any of them.
pub fn decode_offer_for_any(bytes: &[u8]) -> Result<Offer, Malformed> {
    read_offer(bytes, decode_preamble_for_any)
}

fn read_offer(bytes: &[u8], decode_preamble: fn(&[u8]) -> Result<Preamble, Malformed>) -> Result<Offer, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 3)?;
    let offer = Offer { preamble: decode_preamble(d.bytes()?)?, keys: decode_wrapped_keys(d.bytes()?)?, manifest: d.bytes()?.into() };
    if offer.manifest.len() as u64 != u64::from(offer.preamble.manifest_bytes) {
        return Err(Malformed::Invalid);
    }
    if encode_offer(&offer) == bytes { Ok(offer) } else { Err(Malformed::NotCanonical) }
}

/// Encodes which chunk of which transfer to send first.
pub fn encode_accept(transfer: TransferId, first: u64) -> Vec<u8> {
    encode(|e| e.array(2)?.bytes(&transfer.0)?.u64(first)?.ok())
}

/// Decodes which chunk of which transfer to send first.
pub fn decode_accept(bytes: &[u8]) -> Result<(TransferId, u64), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let (transfer, first) = (TransferId(exact(d.bytes()?)?), d.u64()?);
    if encode_accept(transfer, first) == bytes { Ok((transfer, first)) } else { Err(Malformed::NotCanonical) }
}

/// Encodes which transfer the sender stopped.
pub fn encode_cancel(transfer: TransferId) -> Vec<u8> {
    encode(|e| e.bytes(&transfer.0)?.ok())
}

/// Decodes which transfer the sender stopped.
pub fn decode_cancel(bytes: &[u8]) -> Result<TransferId, Malformed> {
    let transfer = TransferId(exact(Decoder::new(bytes).bytes()?)?);
    if encode_cancel(transfer) == bytes { Ok(transfer) } else { Err(Malformed::NotCanonical) }
}

/// Encodes what a receiving device signs.
pub fn encode_receipt(receipt: &Receipt) -> Vec<u8> {
    let (outcome, problem) = match receipt.outcome {
        Outcome::Delivered => (0, None),
        Outcome::Declined => (1, None),
        Outcome::Failed(Problem::CannotOpen) => (2, Some(1)),
        Outcome::Failed(Problem::Damaged) => (2, Some(2)),
        Outcome::Failed(Problem::NoSpace) => (2, Some(3)),
    };
    encode(|e| {
        e.array(7)?.u8(VERSION)?.bytes(&receipt.transfer.0)?.bytes(&receipt.offer)?.u8(outcome)?;
        match problem {
            Some(problem) => e.u8(problem)?,
            None => e.null()?,
        };
        e.u64(receipt.time)?.bytes(&receipt.device.0)?.ok()
    })
}

/// Decodes a receipt. Its signature is checked elsewhere.
pub fn decode_receipt(bytes: &[u8]) -> Result<Receipt, Malformed> {
    let d = &mut Decoder::new(bytes);
    let length = d.array()?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    if length != Some(7) {
        return Err(Malformed::Invalid);
    }
    let (transfer, offer) = (TransferId(exact(d.bytes()?)?), exact(d.bytes()?)?);
    let kind = d.u8()?;
    let problem = if d.datatype()? == minicbor::data::Type::Null {
        d.null()?;
        None
    } else {
        Some(d.u8()?)
    };
    let outcome = match (kind, problem) {
        (0, None) => Outcome::Delivered,
        (1, None) => Outcome::Declined,
        (2, Some(1)) => Outcome::Failed(Problem::CannotOpen),
        (2, Some(2)) => Outcome::Failed(Problem::Damaged),
        (2, Some(3)) => Outcome::Failed(Problem::NoSpace),
        _ => return Err(Malformed::Invalid),
    };
    let receipt = Receipt { transfer, offer, outcome, time: d.u64()?, device: DeviceId(exact(d.bytes()?)?) };
    if encode_receipt(&receipt) == bytes { Ok(receipt) } else { Err(Malformed::NotCanonical) }
}

/// What a receiving device signs for an encoded receipt.
pub fn receipt_to_sign(receipt: &[u8]) -> Vec<u8> {
    [b"bound/v2/transfer/receipt".as_slice(), receipt].concat()
}

/// Joins a receipt with its signature.
pub fn encode_signed_receipt(receipt: &[u8], signature: &Signature) -> Vec<u8> {
    encode(|e| e.array(2)?.bytes(receipt)?.bytes(signature.as_bytes())?.ok())
}

/// Splits a receipt from its signature.
pub fn decode_signed_receipt(bytes: &[u8]) -> Result<(&[u8], Signature), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let (receipt, signature) = (d.bytes()?, read_signature(d)?);
    if encode_signed_receipt(receipt, &signature) == bytes { Ok((receipt, signature)) } else { Err(Malformed::NotCanonical) }
}
