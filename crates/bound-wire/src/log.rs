use alloc::vec::Vec;
use core::convert::Infallible;

use bound_domain::{
    Change, Device, DeviceId, Entry, EntryContent, EntryHash, KeyProtection, Policy, PublicKey, Signature, Signed, Signer,
};
use minicbor::{Decoder, Encoder, data::Type};

const VERSION: u8 = 1;
const LABEL: &[u8] = b"bound/v1/log-entry";

/// The largest entry accepted.
pub const MAX_ENTRY_BYTES: usize = 64 * 1024;
/// The most entries accepted in one log.
pub const MAX_LOG_ENTRIES: usize = 4096;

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

/// A new entry, ready to be signed.
pub struct UnsignedEntry {
    content: EntryContent,
    signed_bytes: Vec<u8>,
}

impl UnsignedEntry {
    /// Encodes the content.
    pub fn new(content: EntryContent) -> Self {
        let signed_bytes = signed_bytes(&content);
        Self { content, signed_bytes }
    }

    /// What every signer signs, with ECDSA P-256 and SHA-256.
    pub fn signed_bytes(&self) -> &[u8] {
        &self.signed_bytes
    }

    /// Adds the signatures. They're checked when the entry joins a log.
    pub fn with_signatures(self, signatures: Vec<Signed>) -> Entry {
        Entry::from_encoded(self.content, self.signed_bytes, signatures)
    }
}

/// Encodes one entry.
pub fn encode_entry(entry: &Entry) -> Vec<u8> {
    encode(|e| write_entry(e, entry))
}

/// Decodes one entry. Signatures aren't checked here, but when it joins a log.
pub fn decode_entry(bytes: &[u8]) -> Result<Entry, Malformed> {
    if bytes.len() > MAX_ENTRY_BYTES {
        return Err(Malformed::TooLarge);
    }
    let entry = read_entry(&mut Decoder::new(bytes))?;
    // Comparing the whole input also rejects anything left over at the end.
    if encode_entry(&entry) != bytes {
        return Err(Malformed::NotCanonical);
    }
    Ok(entry)
}

/// Encodes a list of entries.
pub fn encode_log(entries: &[Entry]) -> Vec<u8> {
    encode(|e| {
        e.array(entries.len() as u64)?;
        entries.iter().try_for_each(|entry| write_entry(e, entry))
    })
}

/// Decodes a list of entries. Neither their signatures nor their order is checked here.
pub fn decode_log(bytes: &[u8]) -> Result<Vec<Entry>, Malformed> {
    let mut d = Decoder::new(bytes);
    let count = d.array()?.ok_or(Malformed::NotCanonical)?;
    if count > MAX_LOG_ENTRIES as u64 {
        return Err(Malformed::TooLarge);
    }
    let mut entries = Vec::new();
    for _ in 0..count {
        let start = d.position();
        // Finds where the entry ends without building anything from it.
        d.skip()?;
        entries.push(decode_entry(bytes.get(start..d.position()).ok_or(Malformed::Invalid)?)?);
    }
    if encode_log(&entries) != bytes {
        return Err(Malformed::NotCanonical);
    }
    Ok(entries)
}

type Writer<'a> = Encoder<&'a mut Vec<u8>>;
type Written = Result<(), minicbor::encode::Error<Infallible>>;

fn encode(write: impl FnOnce(&mut Writer) -> Written) -> Vec<u8> {
    let mut bytes = Vec::new();
    let result = write(&mut Encoder::new(&mut bytes));
    debug_assert!(result.is_ok(), "writing to memory can't fail");
    bytes
}

fn signed_bytes(content: &EntryContent) -> Vec<u8> {
    let mut bytes = LABEL.to_vec();
    bytes.extend(encode(|e| write_content(e, content)));
    bytes
}

fn write_entry(e: &mut Writer, entry: &Entry) -> Written {
    e.array(2)?;
    write_content(e, entry.content())?;
    e.array(entry.signatures().len() as u64)?;
    for signed in entry.signatures() {
        e.array(2)?;
        match signed.by {
            Signer::Device(id) => e.bytes(&id.0)?,
            Signer::Recovery => e.null()?,
        };
        e.bytes(&signed.signature.0)?;
    }
    Ok(())
}

fn write_content(e: &mut Writer, content: &EntryContent) -> Written {
    e.array(6)?.u8(VERSION)?.u64(content.sequence)?.bytes(&content.previous.0)?.u64(content.claimed_time)?;
    match &content.change {
        Change::Create { device, recovery_key } => {
            e.u8(0)?.array(2)?;
            write_device(e, device)?;
            e.bytes(recovery_key.as_bytes())?;
        }
        Change::Enroll { device, policy } => {
            e.u8(1)?.array(2)?;
            write_device(e, device)?;
            write_policy(e, policy)?;
        }
        Change::Revoke { device, sealed_discovery_key } => {
            e.u8(2)?.array(2)?.bytes(&device.0)?.bytes(sealed_discovery_key)?;
        }
        Change::SetPolicy { device, policy } => {
            e.u8(3)?.array(2)?.bytes(&device.0)?;
            write_policy(e, policy)?;
        }
        Change::ReplaceRecoveryKey { recovery_key } => {
            e.u8(4)?.array(1)?.bytes(recovery_key.as_bytes())?;
        }
        Change::SetRelay { sealed_relay } => {
            e.u8(5)?.array(1)?;
            match sealed_relay {
                Some(sealed) => e.bytes(sealed)?,
                None => e.null()?,
            };
        }
    }
    Ok(())
}

fn write_device(e: &mut Writer, device: &Device) -> Written {
    e.array(5)?
        .bytes(device.signing_key.as_bytes())?
        .bytes(device.agreement_key.as_bytes())?
        .bytes(device.admin_key.as_bytes())?
        .u8(match device.protection {
            KeyProtection::Hardware => 0,
            KeyProtection::Software => 1,
        })?
        .bytes(&device.sealed_name)?;
    Ok(())
}

fn write_policy(e: &mut Writer, policy: &Policy) -> Written {
    e.array(3)?.bool(policy.may_send)?.bool(policy.may_receive)?.bool(policy.may_use_relay)?;
    Ok(())
}

fn read_entry(d: &mut Decoder) -> Result<Entry, Malformed> {
    expect_array(d, 2)?;
    let content = read_content(d)?;
    let count = d.array()?.ok_or(Malformed::NotCanonical)?;
    // No entry type needs more than two.
    if count > 2 {
        return Err(Malformed::Invalid);
    }
    let mut signatures = Vec::new();
    for _ in 0..count {
        expect_array(d, 2)?;
        let by = match read_optional(d)? {
            Some(id) => Signer::Device(DeviceId(exact(id)?)),
            None => Signer::Recovery,
        };
        signatures.push(Signed { by, signature: Signature(exact(d.bytes()?)?) });
    }
    let signed_bytes = signed_bytes(&content);
    Ok(Entry::from_encoded(content, signed_bytes, signatures))
}

fn read_content(d: &mut Decoder) -> Result<EntryContent, Malformed> {
    expect_array(d, 6)?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    Ok(EntryContent {
        sequence: d.u64()?,
        previous: EntryHash(exact(d.bytes()?)?),
        claimed_time: d.u64()?,
        change: read_change(d)?,
    })
}

fn read_change(d: &mut Decoder) -> Result<Change, Malformed> {
    let kind = d.u8()?;
    expect_array(d, if kind < 4 { 2 } else { 1 })?;
    Ok(match kind {
        0 => Change::Create { device: read_device(d)?, recovery_key: read_key(d)? },
        1 => Change::Enroll { device: read_device(d)?, policy: read_policy(d)? },
        2 => Change::Revoke { device: DeviceId(exact(d.bytes()?)?), sealed_discovery_key: d.bytes()?.to_vec() },
        3 => Change::SetPolicy { device: DeviceId(exact(d.bytes()?)?), policy: read_policy(d)? },
        4 => Change::ReplaceRecoveryKey { recovery_key: read_key(d)? },
        5 => Change::SetRelay { sealed_relay: read_optional(d)?.map(<[u8]>::to_vec) },
        _ => return Err(Malformed::Invalid),
    })
}

fn read_device(d: &mut Decoder) -> Result<Device, Malformed> {
    expect_array(d, 5)?;
    Ok(Device {
        signing_key: read_key(d)?,
        agreement_key: read_key(d)?,
        admin_key: read_key(d)?,
        protection: match d.u8()? {
            0 => KeyProtection::Hardware,
            1 => KeyProtection::Software,
            _ => return Err(Malformed::Invalid),
        },
        sealed_name: d.bytes()?.to_vec(),
    })
}

fn read_policy(d: &mut Decoder) -> Result<Policy, Malformed> {
    expect_array(d, 3)?;
    Ok(Policy { may_send: d.bool()?, may_receive: d.bool()?, may_use_relay: d.bool()? })
}

fn read_key(d: &mut Decoder) -> Result<PublicKey, Malformed> {
    PublicKey::from_compressed(exact(d.bytes()?)?).map_err(|_| Malformed::Invalid)
}

fn read_optional<'b>(d: &mut Decoder<'b>) -> Result<Option<&'b [u8]>, Malformed> {
    if d.datatype()? == Type::Null {
        d.null()?;
        return Ok(None);
    }
    Ok(Some(d.bytes()?))
}

fn expect_array(d: &mut Decoder, length: u64) -> Result<(), Malformed> {
    if d.array()? == Some(length) { Ok(()) } else { Err(Malformed::Invalid) }
}

fn exact<const N: usize>(bytes: &[u8]) -> Result<[u8; N], Malformed> {
    bytes.try_into().map_err(|_| Malformed::Invalid)
}
