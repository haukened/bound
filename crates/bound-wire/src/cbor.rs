//! What every encoding shares.
use alloc::vec::Vec;
use core::convert::Infallible;

use bound_domain::{CodeKey, DeviceName, SealingKey, Signature, VerifyingKey};
use minicbor::{Decoder, Encoder};

/// The bytes aren't a valid value of the expected kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Malformed {
    /// Larger than allowed.
    TooLarge,
    /// Made by a protocol version this code doesn't know.
    UnknownVersion,
    /// Wrong structure, an unknown type, or an invalid key.
    Invalid,
    /// Valid, but not in the one accepted encoding.
    NotCanonical,
}

impl From<minicbor::decode::Error> for Malformed {
    fn from(_: minicbor::decode::Error) -> Self {
        Self::Invalid
    }
}

/// A secret of 32 bytes, encrypted for one device: a key share of ML-KEM-768 and one of P-256, the secret
/// and a tag.
pub(crate) const SEALED_SECRET_BYTES: usize = 1088 + 65 + 32 + 16;

pub(crate) type Writer<'a> = Encoder<&'a mut Vec<u8>>;
pub(crate) type Written = Result<(), minicbor::encode::Error<Infallible>>;

pub(crate) fn encode(write: impl FnOnce(&mut Writer) -> Written) -> Vec<u8> {
    let mut bytes = Vec::new();
    let result = write(&mut Encoder::new(&mut bytes));
    debug_assert!(result.is_ok(), "writing to memory can't fail");
    bytes
}

pub(crate) fn read_verifying_key(d: &mut Decoder) -> Result<VerifyingKey, Malformed> {
    VerifyingKey::new(d.bytes()?).map_err(|_| Malformed::Invalid)
}

pub(crate) fn read_sealing_key(d: &mut Decoder) -> Result<SealingKey, Malformed> {
    SealingKey::new(d.bytes()?).map_err(|_| Malformed::Invalid)
}

pub(crate) fn read_code_key(d: &mut Decoder) -> Result<CodeKey, Malformed> {
    CodeKey::from_compressed(exact(d.bytes()?)?).map_err(|_| Malformed::Invalid)
}

/// Whether it's right is checked elsewhere.
pub(crate) fn read_signature(d: &mut Decoder) -> Result<Signature, Malformed> {
    Signature::new(d.bytes()?).map_err(|_| Malformed::Invalid)
}

pub(crate) fn read_name(d: &mut Decoder) -> Result<DeviceName, Malformed> {
    DeviceName::new(d.str()?).ok_or(Malformed::Invalid)
}

pub(crate) fn expect_array(d: &mut Decoder, length: u64) -> Result<(), Malformed> {
    if d.array()? == Some(length) { Ok(()) } else { Err(Malformed::Invalid) }
}

pub(crate) fn exact<const N: usize>(bytes: &[u8]) -> Result<[u8; N], Malformed> {
    bytes.try_into().map_err(|_| Malformed::Invalid)
}
