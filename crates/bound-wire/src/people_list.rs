//! The list of people, before it's encrypted for the owner's devices.
use alloc::{collections::BTreeMap, vec::Vec};

use bound_domain::{
    Details, DeviceId, DeviceName, DropSeed, EntryHash, Histories, IdentityLog, KnownPerson, MAX_REMOVED_PEOPLE, MadeDrop, MadeKey, Number, People,
    Person, Signature, SignedPart, Standing, UncheckedPeople,
};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, Writer, Written, encode, exact, expect_array, read_name, read_signature},
    decode_log, encode_log,
    note::{read_drop, read_fallbacks, read_number, read_numbered, read_optional, read_up_to, write_drop, write_fallbacks, write_numbered},
    padding::{pad, unpad},
};

const VERSION: u8 = 2;
/// The largest encrypted list.
pub const MAX_PEOPLE_BYTES: usize = 16 * 1024 * 1024;
const PADDING: usize = 64 * 1024;
/// The largest list before padding, which adds at least 4 bytes, and encryption, which adds 28.
const MAX_ENCODED_BYTES: usize = MAX_PEOPLE_BYTES - PADDING - 4;
/// The most drops and nearby keys kept for each person: the newest and the one before it.
const MAX_KEPT: usize = 2;
const MAX_HISTORIES: usize = 2;

/// A new part of the list, ready to be signed.
#[derive(Clone)]
pub struct UnsignedPart<T> {
    number: Number,
    by: DeviceId,
    content: T,
    signed_bytes: Vec<u8>,
}

impl<T> UnsignedPart<T> {
    /// What the device signs: with its admin key to add somebody, and otherwise its signing key.
    pub fn signed_bytes(&self) -> &[u8] {
        &self.signed_bytes
    }

    /// Adds the signature.
    pub fn with_signature(self, signature: Signature) -> SignedPart<T> {
        SignedPart::from_encoded(self.number, self.by, self.content, self.signed_bytes, signature)
    }
}

/// What other people call the identity `owner`, as its device `by` says.
pub fn own_name_part(owner: EntryHash, number: Number, by: DeviceId, name: DeviceName) -> UnsignedPart<DeviceName> {
    let fields = encode(|e| e.array(4)?.bytes(&owner.0)?.u64(number.get())?.str(name.as_str())?.bytes(&by.0)?.ok());
    UnsignedPart { number, by, content: name, signed_bytes: [b"bound/v2/person/own-name".as_slice(), &fields].concat() }
}

/// That the identity `owner` added or removed `person`, as its device `by` says.
pub fn standing_part(owner: EntryHash, person: EntryHash, number: Number, by: DeviceId, standing: Standing) -> UnsignedPart<Standing> {
    let fields =
        encode(|e| e.array(6)?.bytes(&owner.0)?.bytes(&person.0)?.u64(number.get())?.bool(standing.added)?.u64(standing.time)?.bytes(&by.0)?.ok());
    UnsignedPart { number, by, content: standing, signed_bytes: [b"bound/v2/person/standing".as_slice(), &fields].concat() }
}

/// What the identity `owner` knows of `person`, as its device `by` says.
pub fn details_part(owner: EntryHash, person: EntryHash, number: Number, by: DeviceId, details: Details) -> UnsignedPart<Details> {
    let fields = encode(|e| {
        e.array(11)?.bytes(&owner.0)?.bytes(&person.0)?.u64(number.get())?;
        write_names(e, &details)?;
        write_keys(e, &details)?;
        e.bytes(&by.0)?.ok()
    });
    UnsignedPart { number, by, content: details, signed_bytes: [b"bound/v2/person/details".as_slice(), &fields].concat() }
}

/// Encodes a list. If it would be too large, the longest logs are left out until it isn't. A log
/// speaks for itself, and also comes with notes.
pub fn encode_people(people: &People) -> Result<Vec<u8>, Malformed> {
    let mut logs: BTreeMap<EntryHash, Vec<Vec<u8>>> = BTreeMap::new();
    for (identity, person) in people.iter() {
        let known = person.details.as_ref().map_or(&[][..], |known| known.log.logs());
        logs.insert(*identity, known.iter().map(|log| encode_log(log.entries())).collect());
    }
    loop {
        let bytes = encode(|e| write_people(e, people, &logs));
        if bytes.len() <= MAX_ENCODED_BYTES {
            return Ok(bytes);
        }
        let mut too_much = bytes.len() - MAX_ENCODED_BYTES;
        while too_much > 0 {
            let length = |logs: &Vec<Vec<u8>>| logs.iter().map(Vec::len).sum::<usize>();
            let longest = logs.values_mut().max_by_key(|logs| length(logs)).filter(|logs| length(logs) > 0).ok_or(Malformed::TooLarge)?;
            too_much = too_much.saturating_sub(length(longest));
            longest.clear();
        }
    }
}

/// Decodes the list of the identity `owner`. People's logs are checked here, and every other
/// signature by [`UncheckedPeople::check`].
pub fn decode_people(bytes: &[u8], owner: EntryHash) -> Result<UncheckedPeople, Malformed> {
    if bytes.len() > MAX_ENCODED_BYTES {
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
    let own_name = read_optional(d, |d| {
        expect_array(d, 4)?;
        let (number, name) = (read_number(d)?, read_name(d)?);
        read_signed(d, |by| own_name_part(owner, number, by, name))
    })?;
    let count = d.array()?.ok_or(Malformed::NotCanonical)?;
    let mut people: Vec<(EntryHash, Person)> = Vec::new();
    let mut removed = 0;
    for _ in 0..count {
        expect_array(d, 3)?;
        let identity = EntryHash(exact(d.bytes()?)?);
        if identity == owner || people.last().is_some_and(|(before, _)| *before >= identity) {
            return Err(Malformed::Invalid);
        }
        let person = read_person(d, owner, identity)?;
        if !person.standing.content().added {
            removed += 1;
            if removed > MAX_REMOVED_PEOPLE {
                return Err(Malformed::TooLarge);
            }
        }
        people.push((identity, person));
    }
    let people = People::new(own_name, people);
    if encode_people(&people)? == bytes { Ok(UncheckedPeople::new(people)) } else { Err(Malformed::NotCanonical) }
}

/// Pads an encoded list before it's encrypted.
pub fn pad_people(encoded: &[u8]) -> Result<Vec<u8>, Malformed> {
    pad(encoded, PADDING)
}

/// Finds the encoded list in what was encrypted.
pub fn unpad_people(padded: &[u8]) -> Result<&[u8], Malformed> {
    unpad(padded, PADDING)
}

fn write_people(e: &mut Writer, people: &People, logs: &BTreeMap<EntryHash, Vec<Vec<u8>>>) -> Written {
    e.array(3)?.u8(VERSION)?;
    match people.own_name() {
        Some(part) => {
            e.array(4)?.u64(part.number().get())?.str(part.content().as_str())?;
            write_signature(e, part)?;
        }
        None => e.null()?.ok()?,
    }
    e.array(people.iter().count() as u64)?;
    for (identity, Person { standing, details }) in people.iter() {
        e.array(3)?.bytes(&identity.0)?;
        e.array(5)?.u64(standing.number().get())?.bool(standing.content().added)?.u64(standing.content().time)?;
        write_signature(e, standing)?;
        let Some(KnownPerson { details, .. }) = details else {
            e.null()?;
            continue;
        };
        e.array(11)?.u64(details.number().get())?;
        write_names(e, details.content())?;
        let logs = logs.get(identity).map_or(&[][..], Vec::as_slice);
        e.array(logs.len() as u64)?;
        logs.iter().try_for_each(|log| e.bytes(log)?.ok())?;
        write_keys(e, details.content())?;
        write_signature(e, details)?;
    }
    Ok(())
}

fn write_signature<T>(e: &mut Writer, part: &SignedPart<T>) -> Written {
    e.bytes(&part.by().0)?.bytes(part.signature().as_bytes())?.ok()
}

fn write_names(e: &mut Writer, details: &Details) -> Written {
    e.str(details.name.as_str())?;
    match &details.own_name_for_them {
        Some(name) => e.str(name.as_str())?.ok(),
        None => e.null()?.ok(),
    }
}

/// Everything that follows the log.
fn write_keys(e: &mut Writer, details: &Details) -> Written {
    e.array(details.drops.len() as u64)?;
    details.drops.iter().try_for_each(|drop| e.array(2)?.u64(drop.time)?.bytes(&drop.seed.0)?.ok())?;
    e.array(details.nearby.len() as u64)?;
    details.nearby.iter().try_for_each(|made| {
        e.array(3)?;
        write_numbered(e, &made.key)?;
        e.u64(made.time)?.bool(made.confirmed)?.ok()
    })?;
    write_drop(e, &details.their_drop)?;
    e.array(details.their_nearby.len() as u64)?;
    details.their_nearby.iter().try_for_each(|key| write_numbered(e, key))?;
    write_fallbacks(e, &details.their_fallbacks)
}

/// Reads who signed a part, and the signature.
fn read_signed<T>(d: &mut Decoder, part: impl FnOnce(DeviceId) -> UnsignedPart<T>) -> Result<SignedPart<T>, Malformed> {
    let by = DeviceId(exact(d.bytes()?)?);
    Ok(part(by).with_signature(read_signature(d)?))
}

fn read_person(d: &mut Decoder, owner: EntryHash, identity: EntryHash) -> Result<Person, Malformed> {
    expect_array(d, 5)?;
    let (number, standing) = (read_number(d)?, Standing { added: d.bool()?, time: d.u64()? });
    let standing = read_signed(d, |by| standing_part(owner, identity, number, by, standing))?;
    let details = read_optional(d, |d| read_details(d, owner, identity))?;
    if details.is_some() && !standing.content().added {
        return Err(Malformed::Invalid);
    }
    Ok(Person { standing, details })
}

fn read_details(d: &mut Decoder, owner: EntryHash, identity: EntryHash) -> Result<KnownPerson, Malformed> {
    expect_array(d, 11)?;
    let (number, name, own_name_for_them) = (read_number(d)?, read_name(d)?, read_optional(d, read_name)?);
    let logs = read_up_to(d, MAX_HISTORIES, |d| {
        let log = IdentityLog::from_entries(decode_log(d.bytes()?)?).map_err(|_| Malformed::Invalid)?;
        if log.id() == identity { Ok(log) } else { Err(Malformed::Invalid) }
    })?;
    let log = Histories::from_kept(logs).ok_or(Malformed::Invalid)?;
    let details = Details {
        name,
        own_name_for_them,
        drops: read_up_to(d, MAX_KEPT, |d| {
            expect_array(d, 2)?;
            Ok(MadeDrop { time: d.u64()?, seed: DropSeed(exact(d.bytes()?)?) })
        })?,
        nearby: read_up_to(d, MAX_KEPT, |d| {
            expect_array(d, 3)?;
            Ok(MadeKey { key: read_numbered(d)?, time: d.u64()?, confirmed: d.bool()? })
        })?,
        their_drop: read_drop(d)?,
        their_nearby: read_up_to(d, MAX_KEPT, read_numbered)?,
        their_fallbacks: read_fallbacks(d)?,
    };
    let is_newest_last = details.nearby.is_sorted_by(|a, b| a.key.number < b.key.number)
        && details.their_nearby.is_sorted_by(|a, b| a.number < b.number)
        && details.drops.is_sorted_by_key(|drop| drop.time);
    if !is_newest_last || details.drops.is_empty() || details.nearby.is_empty() || details.their_nearby.is_empty() {
        return Err(Malformed::Invalid);
    }
    Ok(KnownPerson { details: read_signed(d, |by| details_part(owner, identity, number, by, details))?, log })
}
