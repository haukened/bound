//! How one person's device tells another person's what they need to know.
use alloc::{string::String, vec::Vec};

use bound_domain::{
    DeviceId, DeviceName, DropAt, DropSeed, Entry, EntryHash, Fallback, IdentityLog, NearbyKey, Number, NumberedKey, Signature, SignedFallback,
};
use minicbor::{Decoder, data::Type};

use crate::{
    cbor::{Malformed, Writer, Written, encode, exact, expect_array, read_key, read_name},
    decode_log, encode_log,
    padding::{pad, unpad},
    prekeys::{UnsignedPrekeys, decode_prekeys, encode_prekeys},
    relay::{MAX_RELAY_ADDRESS_BYTES, is_relay_address},
    sync::{LogHead, decode_log_head, encode_log_head},
};

const VERSION: u8 = 1;
/// Tells a fallback for a person from a batch of prekeys.
const FALLBACK_VERSION: u8 = 2;
/// The largest log in a note. A longer one only travels directly.
pub const MAX_NOTE_LOG_BYTES: usize = 512 * 1024;
/// The largest sealed note.
pub const MAX_NOTE_BYTES: usize = 1024 * 1024;
/// The largest contents. Sealed for the most devices, they still fit in a note.
pub const MAX_NOTE_CONTENTS_BYTES: usize = MAX_NOTE_BYTES - 8 * 1024 - 128;
/// The most devices a log can have at once.
const MAX_READERS: usize = 32;
/// Sealed notes are for a multiple of this many devices, so that the number says less.
const READERS_STEP: usize = 4;
const PADDING: usize = 4096;
/// A key share, a key and a tag.
const SEALED_KEY_BYTES: usize = 65 + 32 + 16;

/// A batch with its device's signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedPrekeys {
    /// The batch.
    pub batch: UnsignedPrekeys,
    /// By the device's signing key. It isn't checked yet.
    pub signature: Signature,
}

/// What a note says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteContents {
    /// The device that wrote it.
    pub device: DeviceId,
    /// Goes up with every note of this device.
    pub number: u64,
    /// When it was written, in seconds since 1970, as the device claims. Only for display.
    pub time: u64,
    /// What the writer's owner is called.
    pub name: DeviceName,
    /// Their log, unless it's too large. Nothing in it is checked yet.
    pub log: Option<Vec<Entry>>,
    /// Where to leave files and notes for them.
    pub drop: DropAt,
    /// How to recognize their devices nearby.
    pub nearby: NumberedKey,
    /// Prekeys of this device, at most one batch for each of the reader's devices, in order of their
    /// IDs.
    pub prekeys: Vec<SignedPrekeys>,
    /// Prekeys for any of the reader's devices, at most one for each of the writer's, in order of
    /// their IDs.
    pub fallbacks: Vec<SignedFallback>,
    /// The newest entry of the reader's log that has arrived.
    pub seen_log: LogHead,
    /// The newest of the reader's nearby keys that has arrived, if any.
    pub seen_nearby: Option<Number>,
}

/// The log as it goes into a note, or `None` if it's too large for one.
pub fn log_for_note(log: &IdentityLog) -> Option<Vec<Entry>> {
    (encode_log(log.entries()).len() <= MAX_NOTE_LOG_BYTES).then(|| log.entries().to_vec())
}

/// Encodes what a note says.
pub fn encode_note_contents(note: &NoteContents) -> Vec<u8> {
    encode(|e| {
        e.array(11)?.u8(VERSION)?.bytes(&note.device.0)?.u64(note.number)?.u64(note.time)?.str(note.name.as_str())?;
        match &note.log {
            Some(log) => e.bytes(&encode_log(log))?,
            None => e.null()?,
        };
        write_drop(e, &note.drop)?;
        write_numbered(e, &note.nearby)?;
        e.array(note.prekeys.len() as u64)?;
        for SignedPrekeys { batch, signature } in &note.prekeys {
            e.array(2)?.bytes(&encode_prekeys(batch))?.bytes(&signature.0)?;
        }
        write_fallbacks(e, &note.fallbacks)?;
        e.array(2)?.bytes(&encode_log_head(&note.seen_log))?.u64(note.seen_nearby.map_or(0, Number::get))?.ok()
    })
}

/// Decodes what a note says. No signature in it is checked here.
pub fn decode_note_contents(bytes: &[u8]) -> Result<NoteContents, Malformed> {
    if bytes.len() > MAX_NOTE_CONTENTS_BYTES {
        return Err(Malformed::TooLarge);
    }
    let d = &mut Decoder::new(bytes);
    let length = d.array()?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    if length != Some(11) {
        return Err(Malformed::Invalid);
    }
    let device = DeviceId(exact(d.bytes()?)?);
    let (number, time, name) = (d.u64()?, d.u64()?, read_name(d)?);
    let log = match read_optional(d, |d| Ok(d.bytes()?))? {
        Some(log) if log.len() > MAX_NOTE_LOG_BYTES => return Err(Malformed::TooLarge),
        log => log.map(decode_log).transpose()?,
    };
    let (drop, nearby) = (read_drop(d)?, read_numbered(d)?);
    // Not in `read_drop`: a list from before this rule must stay readable.
    if drop.relay.as_ref().is_some_and(|relay| !is_relay_address(relay)) {
        return Err(Malformed::Invalid);
    }
    let prekeys = read_up_to(d, MAX_READERS, |d| {
        expect_array(d, 2)?;
        Ok(SignedPrekeys { batch: decode_prekeys(d.bytes()?)?, signature: Signature(exact(d.bytes()?)?) })
    })?;
    let fits = |signed: &SignedPrekeys| signed.batch.device == device && !signed.batch.is_fallback;
    if !prekeys.iter().all(fits) || !prekeys.is_sorted_by(|a, b| a.batch.sender < b.batch.sender) {
        return Err(Malformed::Invalid);
    }
    let fallbacks = read_fallbacks(d)?;
    expect_array(d, 2)?;
    let seen_log = decode_log_head(d.bytes()?)?;
    let seen_nearby = match d.u64()? {
        0 => None,
        number => Some(Number::new(number).ok_or(Malformed::Invalid)?),
    };
    let note = NoteContents { device, number, time, name, log, drop, nearby, prekeys, fallbacks, seen_log, seen_nearby };
    if encode_note_contents(&note) == bytes { Ok(note) } else { Err(Malformed::NotCanonical) }
}

/// What the writing device signs, given whom the note is from and for, and its encoded contents.
pub fn note_to_sign(writer: EntryHash, reader: EntryHash, contents: &[u8]) -> Vec<u8> {
    let fields = encode(|e| e.array(3)?.bytes(&writer.0)?.bytes(&reader.0)?.bytes(contents)?.ok());
    [b"bound/v1/person/note".as_slice(), &fields].concat()
}

/// Joins a note's encoded contents with the signature.
pub fn encode_signed_note(contents: &[u8], signature: &Signature) -> Vec<u8> {
    encode(|e| e.array(2)?.bytes(contents)?.bytes(&signature.0)?.ok())
}

/// Splits a note into its contents and the signature. Neither is checked yet.
pub fn decode_signed_note(bytes: &[u8]) -> Result<(&[u8], Signature), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let (contents, signature) = (d.bytes()?, Signature(exact(d.bytes()?)?));
    if contents.len() > MAX_NOTE_CONTENTS_BYTES {
        return Err(Malformed::TooLarge);
    }
    if encode_signed_note(contents, &signature) == bytes { Ok((contents, signature)) } else { Err(Malformed::NotCanonical) }
}

/// What a fallback's device signs.
pub fn fallback_to_sign(fallback: &Fallback) -> Vec<u8> {
    [b"bound/v1/person/fallback".as_slice(), &encode(|e| write_fallback(e, fallback))].concat()
}

/// A note as a relay keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedNote {
    /// The note's key, sealed for each device. They don't say which is whose, and some are for nobody.
    pub keys: Vec<Vec<u8>>,
    /// The encrypted note.
    pub ciphertext: Vec<u8>,
}

impl SealedNote {
    /// How many keys a note for this many devices has.
    pub fn keys_for(devices: usize) -> usize {
        devices.next_multiple_of(READERS_STEP).max(READERS_STEP)
    }
}

/// Encodes a sealed note.
pub fn encode_sealed_note(note: &SealedNote) -> Vec<u8> {
    encode(|e| {
        e.array(3)?.u8(VERSION)?.array(note.keys.len() as u64)?;
        note.keys.iter().try_for_each(|key| e.bytes(key)?.ok())?;
        e.bytes(&note.ciphertext)?.ok()
    })
}

/// Decodes a sealed note.
pub fn decode_sealed_note(bytes: &[u8]) -> Result<SealedNote, Malformed> {
    if bytes.len() > MAX_NOTE_BYTES {
        return Err(Malformed::TooLarge);
    }
    let d = &mut Decoder::new(bytes);
    let length = d.array()?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    if length != Some(3) {
        return Err(Malformed::Invalid);
    }
    let keys = read_up_to(d, MAX_READERS, |d| Ok(exact::<SEALED_KEY_BYTES>(d.bytes()?)?.to_vec()))?;
    let note = SealedNote { keys, ciphertext: d.bytes()?.into() };
    let padded = note.ciphertext.len().checked_sub(16).ok_or(Malformed::Invalid)?;
    if note.keys.len() != SealedNote::keys_for(note.keys.len()) || padded == 0 || !padded.is_multiple_of(PADDING) {
        return Err(Malformed::Invalid);
    }
    if encode_sealed_note(&note) == bytes { Ok(note) } else { Err(Malformed::NotCanonical) }
}

/// Pads a signed note before it's encrypted.
pub fn pad_note(signed: &[u8]) -> Result<Vec<u8>, Malformed> {
    pad(signed, PADDING)
}

/// Finds the signed note in what was encrypted.
pub fn unpad_note(padded: &[u8]) -> Result<&[u8], Malformed> {
    unpad(padded, PADDING)
}

pub(crate) fn write_drop(e: &mut Writer, drop: &DropAt) -> Written {
    e.array(2)?;
    match &drop.relay {
        Some(relay) => e.str(relay)?,
        None => e.null()?,
    };
    e.bytes(&drop.seed.0)?.ok()
}

pub(crate) fn read_drop(d: &mut Decoder) -> Result<DropAt, Malformed> {
    expect_array(d, 2)?;
    let relay: Option<String> = read_optional(d, |d| Ok(d.str()?.into()))?;
    if relay.as_ref().is_some_and(|relay| relay.len() > MAX_RELAY_ADDRESS_BYTES || !relay.starts_with("https://")) {
        return Err(Malformed::Invalid);
    }
    Ok(DropAt { relay, seed: DropSeed(exact(d.bytes()?)?) })
}

pub(crate) fn write_numbered(e: &mut Writer, key: &NumberedKey) -> Written {
    e.array(2)?.u64(key.number.get())?.bytes(&key.key.0)?.ok()
}

pub(crate) fn read_numbered(d: &mut Decoder) -> Result<NumberedKey, Malformed> {
    expect_array(d, 2)?;
    Ok(NumberedKey { number: read_number(d)?, key: NearbyKey(exact(d.bytes()?)?) })
}

pub(crate) fn read_number(d: &mut Decoder) -> Result<Number, Malformed> {
    Number::new(d.u64()?).ok_or(Malformed::Invalid)
}

pub(crate) fn write_fallbacks(e: &mut Writer, fallbacks: &[SignedFallback]) -> Written {
    e.array(fallbacks.len() as u64)?;
    fallbacks.iter().try_for_each(|signed| e.array(2)?.bytes(&encode(|e| write_fallback(e, &signed.fallback)))?.bytes(&signed.signature.0)?.ok())
}

/// At most one for each device, in order of their IDs.
pub(crate) fn read_fallbacks(d: &mut Decoder) -> Result<Vec<SignedFallback>, Malformed> {
    let fallbacks = read_up_to(d, MAX_READERS, |d| {
        expect_array(d, 2)?;
        Ok(SignedFallback { fallback: read_fallback(d.bytes()?)?, signature: Signature(exact(d.bytes()?)?) })
    })?;
    if fallbacks.is_sorted_by(|a, b| a.fallback.device < b.fallback.device) { Ok(fallbacks) } else { Err(Malformed::Invalid) }
}

fn write_fallback(e: &mut Writer, fallback: &Fallback) -> Written {
    e.array(5)?.u8(FALLBACK_VERSION)?.bytes(&fallback.device.0)?.bytes(&fallback.reader.0)?;
    e.u64(fallback.time)?.bytes(fallback.key.as_bytes())?.ok()
}

/// What follows it is found when everything around it is encoded again.
fn read_fallback(bytes: &[u8]) -> Result<Fallback, Malformed> {
    let d = &mut Decoder::new(bytes);
    let length = d.array()?;
    if d.u8()? != FALLBACK_VERSION {
        return Err(Malformed::UnknownVersion);
    }
    if length != Some(5) {
        return Err(Malformed::Invalid);
    }
    Ok(Fallback { device: DeviceId(exact(d.bytes()?)?), reader: EntryHash(exact(d.bytes()?)?), time: d.u64()?, key: read_key(d)? })
}

pub(crate) fn read_optional<'b, T>(d: &mut Decoder<'b>, read: impl FnOnce(&mut Decoder<'b>) -> Result<T, Malformed>) -> Result<Option<T>, Malformed> {
    if d.datatype()? == Type::Null {
        d.null()?;
        return Ok(None);
    }
    read(d).map(Some)
}

/// Reads a list, after checking how long it says it is.
pub(crate) fn read_up_to<T>(d: &mut Decoder, most: usize, mut read: impl FnMut(&mut Decoder) -> Result<T, Malformed>) -> Result<Vec<T>, Malformed> {
    let count = d.array()?.ok_or(Malformed::NotCanonical)?;
    if count > most as u64 {
        return Err(Malformed::TooLarge);
    }
    (0..count).map(|_| read(d)).collect()
}
