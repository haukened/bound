//! Batches of prekeys that devices publish.
use alloc::vec::Vec;

use bound_domain::{DeviceId, PublicKey};
use minicbor::Decoder;

use crate::cbor::{Malformed, encode, exact, read_key};

const VERSION: u8 = 1;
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
    pub keys: Vec<PublicKey>,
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
    let keys = (0..count).map(|_| read_key(d)).collect::<Result<_, _>>()?;
    let batch = UnsignedPrekeys { device, sender, time, is_fallback, keys };
    if encode_prekeys(&batch) == bytes { Ok(batch) } else { Err(Malformed::NotCanonical) }
}
