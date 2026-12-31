use alloc::vec::Vec;

use bound_domain::{
    Change, Device, DeviceId, Entry, EntryContent, EntryHash, KeyProtection, MAX_LOG_ENTRIES, Policy, RecoveryKeys, SealedSecret, Signed, Signer,
    new_device_to_sign,
};
use minicbor::{Decoder, data::Type};

use crate::cbor::{
    Malformed, SEALED_SECRET_BYTES, Writer, Written, encode, exact, expect_array, read_sealing_key, read_signature, read_verifying_key,
};

const VERSION: u8 = 2;
const LABEL: &[u8] = b"bound/v2/log-entry";

/// The largest list of entries. Every log that the rules allow is shorter: 128 entries that add or
/// remove one of 16 devices in turn, then as many that remove one of 32.
pub const MAX_LOG_BYTES: usize = 8 * 1024 * 1024;
/// The largest entry accepted.
pub const MAX_ENTRY_BYTES: usize = 64 * 1024;
/// The longest encrypted name or relay address. Real ones are at most 284 bytes.
const MAX_SEALED_TEXT_BYTES: usize = 512;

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

    /// What every signer signs, with ML-DSA-65.
    pub fn signed_bytes(&self) -> &[u8] {
        &self.signed_bytes
    }

    /// What a device that this entry adds also signs, with its signing key.
    pub fn device_to_sign(&self) -> Vec<u8> {
        new_device_to_sign(&self.signed_bytes)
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
        write_signer(e, signed.by)?;
        e.bytes(signed.signature.as_bytes())?;
    }
    Ok(())
}

fn write_signer(e: &mut Writer, signer: Signer) -> Written {
    match signer {
        Signer::Device(id) => e.bytes(&id.0)?,
        Signer::Recovery => e.null()?,
        Signer::NewRecovery => e.bool(true)?,
        Signer::NewDevice => e.bool(false)?,
    };
    Ok(())
}

fn write_recovery(e: &mut Writer, recovery: &RecoveryKeys, sealed_secrets: &[u8]) -> Written {
    e.bytes(recovery.signing_key.as_bytes())?.bytes(recovery.agreement_key.as_bytes())?.bytes(sealed_secrets)?;
    Ok(())
}

fn write_content(e: &mut Writer, content: &EntryContent) -> Written {
    e.array(6)?.u8(VERSION)?.u64(content.sequence)?.bytes(&content.previous.0)?.u64(content.claimed_time)?;
    match &content.change {
        Change::Create { device, recovery, sealed_secrets } => {
            e.u8(0)?.array(4)?;
            write_device(e, device)?;
            write_recovery(e, recovery, sealed_secrets)?;
        }
        Change::Enroll { device, policy } => {
            e.u8(1)?.array(2)?;
            write_device(e, device)?;
            write_policy(e, policy)?;
        }
        Change::Revoke { device, sealed_secrets } => {
            e.u8(2)?.array(2)?.bytes(&device.0)?.array(sealed_secrets.len() as u64)?;
            for secret in sealed_secrets {
                e.array(2)?;
                write_signer(e, secret.to)?;
                e.bytes(&secret.sealed)?;
            }
        }
        Change::SetPolicy { device, policy } => {
            e.u8(3)?.array(2)?.bytes(&device.0)?;
            write_policy(e, policy)?;
        }
        Change::ReplaceRecoveryKey { recovery, sealed_secrets } => {
            e.u8(4)?.array(3)?;
            write_recovery(e, recovery, sealed_secrets)?;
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
    // Adding a device needs the most, and replacing the recovery key as many.
    if count > 3 {
        return Err(Malformed::Invalid);
    }
    let mut signatures = Vec::new();
    for _ in 0..count {
        expect_array(d, 2)?;
        signatures.push(Signed { by: read_signer(d)?, signature: read_signature(d)? });
    }
    let signed_bytes = signed_bytes(&content);
    Ok(Entry::from_encoded(content, signed_bytes, signatures))
}

fn read_content(d: &mut Decoder) -> Result<EntryContent, Malformed> {
    expect_array(d, 6)?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    Ok(EntryContent { sequence: d.u64()?, previous: EntryHash(exact(d.bytes()?)?), claimed_time: d.u64()?, change: read_change(d)? })
}

fn read_change(d: &mut Decoder) -> Result<Change, Malformed> {
    let kind = d.u8()?;
    let fields = match kind {
        0 => 4,
        4 => 3,
        5 => 1,
        _ => 2,
    };
    expect_array(d, fields)?;
    Ok(match kind {
        0 => Change::Create { device: read_device(d)?, recovery: read_recovery(d)?, sealed_secrets: read_all_secrets(d)? },
        1 => Change::Enroll { device: read_device(d)?, policy: read_policy(d)? },
        2 => Change::Revoke { device: DeviceId(exact(d.bytes()?)?), sealed_secrets: read_sealed_secrets(d)? },
        3 => Change::SetPolicy { device: DeviceId(exact(d.bytes()?)?), policy: read_policy(d)? },
        4 => Change::ReplaceRecoveryKey { recovery: read_recovery(d)?, sealed_secrets: read_all_secrets(d)? },
        5 => Change::SetRelay { sealed_relay: read_optional(d)?.map(sealed_text).transpose()? },
        _ => return Err(Malformed::Invalid),
    })
}

fn read_signer(d: &mut Decoder) -> Result<Signer, Malformed> {
    if d.datatype()? == Type::Bool {
        return Ok(if d.bool()? { Signer::NewRecovery } else { Signer::NewDevice });
    }
    Ok(match read_optional(d)? {
        Some(id) => Signer::Device(DeviceId(exact(id)?)),
        None => Signer::Recovery,
    })
}

fn read_recovery(d: &mut Decoder) -> Result<RecoveryKeys, Malformed> {
    Ok(RecoveryKeys { signing_key: read_verifying_key(d)?, agreement_key: read_sealing_key(d)? })
}

/// One or more owner secrets, sealed together for the recovery key.
fn read_all_secrets(d: &mut Decoder) -> Result<Vec<u8>, Malformed> {
    let sealed = d.bytes()?;
    let more = sealed.len().checked_sub(SEALED_SECRET_BYTES).ok_or(Malformed::Invalid)?;
    if more.is_multiple_of(32) { Ok(sealed.to_vec()) } else { Err(Malformed::Invalid) }
}

fn read_sealed_secrets(d: &mut Decoder) -> Result<Vec<SealedSecret>, Malformed> {
    let count = d.array()?.ok_or(Malformed::NotCanonical)?;
    let mut secrets = Vec::new();
    // The entry's size limits how many there can be.
    for _ in 0..count {
        expect_array(d, 2)?;
        let secret = SealedSecret { to: read_signer(d)?, sealed: d.bytes()?.to_vec() };
        if secret.sealed.len() != SEALED_SECRET_BYTES {
            return Err(Malformed::Invalid);
        }
        secrets.push(secret);
    }
    Ok(secrets)
}

fn read_device(d: &mut Decoder) -> Result<Device, Malformed> {
    expect_array(d, 5)?;
    Ok(Device {
        signing_key: read_verifying_key(d)?,
        agreement_key: read_sealing_key(d)?,
        admin_key: read_verifying_key(d)?,
        protection: match d.u8()? {
            0 => KeyProtection::Hardware,
            1 => KeyProtection::Software,
            _ => return Err(Malformed::Invalid),
        },
        sealed_name: sealed_text(d.bytes()?)?,
    })
}

fn sealed_text(bytes: &[u8]) -> Result<Vec<u8>, Malformed> {
    if bytes.len() > MAX_SEALED_TEXT_BYTES { Err(Malformed::TooLarge) } else { Ok(bytes.to_vec()) }
}

fn read_policy(d: &mut Decoder) -> Result<Policy, Malformed> {
    expect_array(d, 3)?;
    Ok(Policy { may_send: d.bool()?, may_receive: d.bool()?, may_use_relay: d.bool()? })
}

fn read_optional<'b>(d: &mut Decoder<'b>) -> Result<Option<&'b [u8]>, Malformed> {
    if d.datatype()? == Type::Null {
        d.null()?;
        return Ok(None);
    }
    Ok(Some(d.bytes()?))
}
