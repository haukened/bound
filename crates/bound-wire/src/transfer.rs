//! A transfer's header and manifest.
use alloc::{string::String, vec, vec::Vec};
use core::num::NonZeroU64;

use bound_domain::{DeviceId, DropId, EntryHash, Manifest, Preamble, PrekeyId, Sender, SentBy, Signature, TransferId, WrappedKey};
use minicbor::Decoder;

use crate::cbor::{Malformed, encode, exact, expect_array};

const VERSION: u8 = 2;
/// HPKE with MLKEM768-P256, HKDF-SHA256 and AES-256-GCM, then AES-256-GCM chunks.
const SUITE: u8 = 2;
/// Between devices of one owner.
const FOR_DEVICE: u8 = 0;
/// From one person to another.
const FOR_PERSON: u8 = 1;
/// For any of the owner's devices.
const FOR_ANY: u8 = 2;
/// The recipient is one device. 1 is reserved for a key that all of a person's devices share.
const TO_DEVICE: u8 = 0;

/// The most devices one transfer can be for.
pub const MAX_WRAPPED_KEYS: usize = 256;
/// The longest name, in bytes. No file system allows more.
pub const MAX_FILE_NAME_BYTES: usize = 1024;
const MAX_MEDIA_TYPE_BYTES: usize = 255;
/// The largest thumbnail.
pub const MAX_THUMBNAIL_BYTES: usize = 64 * 1024;
/// Manifests are padded to a multiple of this, so that their length doesn't tell the name's.
const PADDING: usize = 1024;

/// Encodes what comes first in a transfer.
pub fn encode_preamble(preamble: &Preamble) -> Vec<u8> {
    let (kind, sender) = match &preamble.sender {
        Sender::Device(device) => (FOR_DEVICE, &device.0),
        Sender::Drop(drop) => (FOR_PERSON, &drop.0),
        Sender::ForAny(device) => (FOR_ANY, &device.0),
    };
    encode(|e| {
        e.array(10)?.u8(VERSION)?.u8(SUITE)?.u8(kind)?.bytes(&preamble.transfer.0)?.bytes(sender)?;
        e.bytes(&preamble.recipient.0)?.u64(preamble.expires_at)?.u64(preamble.payload_bytes)?;
        e.u32(preamble.manifest_bytes)?.u64(preamble.part_bytes.get())?.ok()
    })
}

/// Decodes the preamble of a transfer from one of an owner's devices to another.
pub fn decode_preamble(bytes: &[u8]) -> Result<Preamble, Malformed> {
    read_preamble(bytes, FOR_DEVICE, |sender| Sender::Device(DeviceId(sender)))
}

/// Decodes the preamble of a transfer from another person.
pub fn decode_person_preamble(bytes: &[u8]) -> Result<Preamble, Malformed> {
    read_preamble(bytes, FOR_PERSON, |sender| Sender::Drop(DropId(sender)))
}

/// Decodes the preamble of a transfer for any of the owner's devices.
pub fn decode_preamble_for_any(bytes: &[u8]) -> Result<Preamble, Malformed> {
    read_preamble(bytes, FOR_ANY, |sender| Sender::ForAny(DeviceId(sender)))
}

fn read_preamble(bytes: &[u8], kind: u8, sender: fn([u8; 32]) -> Sender) -> Result<Preamble, Malformed> {
    let d = &mut Decoder::new(bytes);
    let length = d.array()?;
    if (d.u8()?, d.u8()?) != (VERSION, SUITE) {
        return Err(Malformed::UnknownVersion);
    }
    if length != Some(10) || d.u8()? != kind {
        return Err(Malformed::Invalid);
    }
    let preamble = Preamble {
        transfer: TransferId(exact(d.bytes()?)?),
        sender: sender(exact(d.bytes()?)?),
        recipient: EntryHash(exact(d.bytes()?)?),
        expires_at: d.u64()?,
        payload_bytes: d.u64()?,
        manifest_bytes: d.u32()?,
        part_bytes: NonZeroU64::new(d.u64()?).ok_or(Malformed::Invalid)?,
    };
    if encode_preamble(&preamble) == bytes { Ok(preamble) } else { Err(Malformed::NotCanonical) }
}

/// Encodes the file key's copies.
pub fn encode_wrapped_keys(keys: &[WrappedKey]) -> Vec<u8> {
    encode(|e| {
        e.array(keys.len() as u64)?;
        keys.iter().try_for_each(|key| e.array(4)?.u8(TO_DEVICE)?.bytes(&key.device.0)?.bytes(&key.prekey.0)?.bytes(&key.sealed)?.ok())
    })
}

/// Decodes the file key's copies. There's at least one, and none is for the same device as another.
pub fn decode_wrapped_keys(bytes: &[u8]) -> Result<Vec<WrappedKey>, Malformed> {
    let d = &mut Decoder::new(bytes);
    let count = d.array()?.and_then(|count| usize::try_from(count).ok()).ok_or(Malformed::Invalid)?;
    if count > MAX_WRAPPED_KEYS {
        return Err(Malformed::TooLarge);
    }
    let mut keys = Vec::new();
    for _ in 0..count {
        expect_array(d, 4)?;
        if d.u8()? != TO_DEVICE {
            return Err(Malformed::UnknownVersion);
        }
        keys.push(WrappedKey { device: DeviceId(exact(d.bytes()?)?), prekey: PrekeyId(exact(d.bytes()?)?), sealed: d.bytes()?.into() });
    }
    // One order, so that the same keys always have the same encoding.
    if keys.is_empty() || !keys.is_sorted_by(|a, b| a.device < b.device) {
        return Err(Malformed::Invalid);
    }
    if encode_wrapped_keys(&keys) == bytes { Ok(keys) } else { Err(Malformed::NotCanonical) }
}

/// Encodes what the sender signs about the file.
pub fn encode_manifest(manifest: &Manifest) -> Result<Vec<u8>, Malformed> {
    write_manifest(manifest, None)
}

/// Encodes what the sender signs about a file for another person.
pub fn encode_person_manifest(manifest: &Manifest, by: &SentBy) -> Result<Vec<u8>, Malformed> {
    write_manifest(manifest, Some(by))
}

fn write_manifest(manifest: &Manifest, by: Option<&SentBy>) -> Result<Vec<u8>, Malformed> {
    let thumbnail = manifest.thumbnail.as_deref();
    if manifest.name.len() > MAX_FILE_NAME_BYTES
        || manifest.media_type.len() > MAX_MEDIA_TYPE_BYTES
        || thumbnail.is_some_and(|picture| picture.len() > MAX_THUMBNAIL_BYTES)
    {
        return Err(Malformed::TooLarge);
    }
    Ok(encode(|e| {
        e.array(if by.is_some() { 7 } else { 5 })?.str(&manifest.name)?.str(&manifest.media_type)?.u64(manifest.size)?.bytes(&manifest.hash)?;
        match thumbnail {
            Some(picture) => e.bytes(picture)?,
            None => e.null()?,
        };
        by.map_or(Ok(()), |by| e.bytes(&by.identity.0)?.bytes(&by.device.0)?.ok())
    }))
}

/// Decodes what the sender signed about the file.
pub fn decode_manifest(bytes: &[u8]) -> Result<Manifest, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 5)?;
    let manifest = read_manifest(d)?;
    if encode_manifest(&manifest)? == bytes { Ok(manifest) } else { Err(Malformed::NotCanonical) }
}

/// Decodes what another person signed about a file.
pub fn decode_person_manifest(bytes: &[u8]) -> Result<(Manifest, SentBy), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 7)?;
    let manifest = read_manifest(d)?;
    let by = SentBy { identity: EntryHash(exact(d.bytes()?)?), device: DeviceId(exact(d.bytes()?)?) };
    if encode_person_manifest(&manifest, &by)? == bytes { Ok((manifest, by)) } else { Err(Malformed::NotCanonical) }
}

fn read_manifest(d: &mut Decoder) -> Result<Manifest, Malformed> {
    let (name, media_type): (String, String) = (d.str()?.into(), d.str()?.into());
    let (size, hash) = (d.u64()?, exact(d.bytes()?)?);
    let thumbnail = if d.datatype()? == minicbor::data::Type::Null {
        d.null()?;
        None
    } else {
        Some(d.bytes()?.into())
    };
    Ok(Manifest { name, media_type, size, hash, thumbnail })
}

/// How long a manifest is once it's signed and padded, given its encoded length.
pub fn signed_manifest_bytes(encoded: usize) -> usize {
    // The length, the signature, the manifest.
    (4 + Signature::BYTES + encoded).next_multiple_of(PADDING)
}

/// Joins an encoded manifest with its signature, and pads it.
pub fn write_signed_manifest(encoded: &[u8], signature: &Signature) -> Result<Vec<u8>, Malformed> {
    let length = u32::try_from(encoded.len()).map_err(|_| Malformed::TooLarge)?;
    let mut bytes = [length.to_be_bytes().as_slice(), signature.as_bytes(), encoded].concat();
    bytes.extend(vec![0; signed_manifest_bytes(encoded.len()) - bytes.len()]);
    Ok(bytes)
}

/// Splits what [`write_signed_manifest`] made. The signature isn't checked yet.
pub fn read_signed_manifest(bytes: &[u8]) -> Result<(&[u8], Signature), Malformed> {
    let (length, rest) = bytes.split_first_chunk::<4>().ok_or(Malformed::Invalid)?;
    let (signature, rest) = rest.split_at_checked(Signature::BYTES).ok_or(Malformed::Invalid)?;
    let length = usize::try_from(u32::from_be_bytes(*length)).map_err(|_| Malformed::TooLarge)?;
    let (encoded, padding) = rest.split_at_checked(length).ok_or(Malformed::Invalid)?;
    if bytes.len() != signed_manifest_bytes(length) || padding.iter().any(|byte| *byte != 0) {
        return Err(Malformed::NotCanonical);
    }
    Ok((encoded, Signature::new(signature).map_err(|_| Malformed::Invalid)?))
}
