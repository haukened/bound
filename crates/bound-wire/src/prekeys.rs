//! Batches of prekeys that devices publish.
use alloc::vec::Vec;

use bound_domain::{DeviceId, SealingKey, Signature};
use minicbor::Decoder;

use crate::cbor::{Malformed, encode, exact, expect_array, read_sealing_key, read_signature};

const VERSION: u8 = 2;
/// The most keys in a batch.
pub const MAX_PREKEYS: usize = 100;

/// A batch. Its signature isn't part of it, and isn't checked here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsignedPrekeys {
    /// The device whose keys they are.
    pub device: DeviceId,
    /// The only device that may use them.
    pub sender: DeviceId,
    /// When they were made, in seconds since 1970, as the device claims.
    pub time: u64,
    /// Whether this is the one key to use when the others have run out.
    pub is_fallback: bool,
    /// The keys.
    pub keys: Vec<SealingKey>,
}

/// Encodes a batch.
pub fn encode_prekeys(batch: &UnsignedPrekeys) -> Vec<u8> {
    encode(|e| {
        e.array(6)?.u8(VERSION)?.bytes(&batch.device.0)?.bytes(&batch.sender.0)?.u64(batch.time)?.bool(batch.is_fallback)?;
        e.array(batch.keys.len() as u64)?;
        batch.keys.iter().try_for_each(|key| e.bytes(key.as_bytes())?.ok())
    })
}

/// Decodes a batch.
pub fn decode_prekeys(bytes: &[u8]) -> Result<UnsignedPrekeys, Malformed> {
    let d = &mut Decoder::new(bytes);
    let length = d.array()?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    if length != Some(6) {
        return Err(Malformed::Invalid);
    }
    let (device, sender) = (DeviceId(exact(d.bytes()?)?), DeviceId(exact(d.bytes()?)?));
    let (time, is_fallback) = (d.u64()?, d.bool()?);
    let count = d.array()?.and_then(|count| usize::try_from(count).ok()).ok_or(Malformed::Invalid)?;
    let most = if is_fallback { 1 } else { MAX_PREKEYS };
    if !(1..=most).contains(&count) {
        return Err(Malformed::Invalid);
    }
    let keys = (0..count).map(|_| read_sealing_key(d)).collect::<Result<_, _>>()?;
    let batch = UnsignedPrekeys { device, sender, time, is_fallback, keys };
    if encode_prekeys(&batch) == bytes { Ok(batch) } else { Err(Malformed::NotCanonical) }
}

/// How many of another device's prekeys are left here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrekeysLeft {
    /// Unused one-time prekeys.
    pub one_time: u64,
    /// When the fallback was made, if there is one.
    pub fallback: Option<u64>,
}

/// Encodes what's left.
pub fn encode_prekeys_left(left: &PrekeysLeft) -> Vec<u8> {
    encode(|e| {
        e.array(2)?.u64(left.one_time)?;
        match left.fallback {
            Some(time) => e.u64(time)?.ok(),
            None => e.null()?.ok(),
        }
    })
}

/// Decodes what's left.
pub fn decode_prekeys_left(bytes: &[u8]) -> Result<PrekeysLeft, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let one_time = d.u64()?;
    let fallback = if d.datatype()? == minicbor::data::Type::Null {
        d.null()?;
        None
    } else {
        Some(d.u64()?)
    };
    let left = PrekeysLeft { one_time, fallback };
    if encode_prekeys_left(&left) == bytes { Ok(left) } else { Err(Malformed::NotCanonical) }
}

/// What a device signs for an encoded batch.
pub fn prekeys_to_sign(batch: &[u8]) -> Vec<u8> {
    [b"bound/v2/prekeys".as_slice(), batch].concat()
}

/// Joins an encoded batch with its signature.
pub fn encode_signed_prekeys(batch: &[u8], signature: &Signature) -> Vec<u8> {
    encode(|e| e.array(2)?.bytes(batch)?.bytes(signature.as_bytes())?.ok())
}

/// Splits a batch from its signature. Neither is checked yet.
pub fn decode_signed_prekeys(bytes: &[u8]) -> Result<(&[u8], Signature), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let (batch, signature) = (d.bytes()?, read_signature(d)?);
    if encode_signed_prekeys(batch, &signature) == bytes { Ok((batch, signature)) } else { Err(Malformed::NotCanonical) }
}
