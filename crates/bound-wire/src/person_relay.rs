//! What devices say to a relay about people, and what somebody who was given a drop says there.
use alloc::vec::Vec;

use bound_domain::{DeviceId, DropId, Signature, TransferId, VerifyingKey};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, Writer, Written, encode, exact, expect_array, read_signature, read_verifying_key},
    note::{read_optional, read_up_to},
    people_list::MAX_PEOPLE_BYTES,
    relay::{Inbox, Request, read_inbox, read_transfers, start, write_inbox, write_transfers},
};

const VERSION: u8 = 2;
const MAX_SMALL_BYTES: usize = 4096;
/// The most drops that an identity can have at its relay.
pub const MAX_DROPS: usize = 1250;
/// The most notes that each side can leave at a drop.
pub const MAX_NOTES_AT_DROP: usize = 32;
/// The most files of one sort whose fate is told, by a relay or directly.
pub const MAX_SETTLED: usize = 100;

/// Who makes a request with a drop's key, and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropCaller {
    /// The drop.
    pub drop: DropId,
    /// In seconds since 1970.
    pub time: u64,
    /// Different for each request, so that nobody can repeat one.
    pub nonce: [u8; 16],
}

/// What the drop's key signs to make a request.
pub fn drop_request_to_sign(request: &Request, caller: &DropCaller) -> Vec<u8> {
    let fields = encode(|e| {
        e.array(7)?.str(request.relay)?.str(request.method)?.str(request.path)?.bytes(&request.body)?;
        e.bytes(&caller.drop.0)?.u64(caller.time)?.bytes(&caller.nonce)?.ok()
    });
    [b"bound/v2/relay/drop".as_slice(), &fields].concat()
}

/// Encodes who makes a request with a drop's key, for its header.
pub fn encode_drop_caller(caller: &DropCaller, signature: &Signature) -> Vec<u8> {
    encode(|e| e.array(5)?.u8(VERSION)?.bytes(&caller.drop.0)?.u64(caller.time)?.bytes(&caller.nonce)?.bytes(signature.as_bytes())?.ok())
}

/// Decodes who makes a request with a drop's key. The signature is checked elsewhere.
pub fn decode_drop_caller(bytes: &[u8]) -> Result<(DropCaller, Signature), Malformed> {
    let d = &mut start(bytes, MAX_SMALL_BYTES, 5)?;
    let caller = DropCaller { drop: DropId(exact(d.bytes()?)?), time: d.u64()?, nonce: exact(d.bytes()?)? };
    let signature = read_signature(d)?;
    if encode_drop_caller(&caller, &signature) == bytes { Ok((caller, signature)) } else { Err(Malformed::NotCanonical) }
}

/// A new version of the encrypted list of people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeopleUpdate {
    /// The SHA-256 of the list that this one replaces, or `None` if the relay had none.
    pub previous: Option<[u8; 32]>,
    /// The encrypted list.
    pub list: Vec<u8>,
}

/// Encodes a new version of the list for the relay.
pub fn encode_people_update(update: &PeopleUpdate) -> Vec<u8> {
    encode(|e| {
        e.array(3)?.u8(VERSION)?;
        match &update.previous {
            Some(hash) => e.bytes(hash)?,
            None => e.null()?,
        };
        e.bytes(&update.list)?.ok()
    })
}

/// Decodes a new version of the list. Only the owner's devices can look inside.
pub fn decode_people_update(bytes: &[u8]) -> Result<PeopleUpdate, Malformed> {
    let d = &mut start(bytes, MAX_PEOPLE_BYTES + 64, 3)?;
    let update = PeopleUpdate { previous: read_optional(d, |d| exact(d.bytes()?))?, list: read_list(d)? };
    if encode_people_update(&update) == bytes { Ok(update) } else { Err(Malformed::NotCanonical) }
}

/// Encodes what a relay answers when it's asked for the list: the encrypted list, or that there's
/// none yet.
pub fn encode_people_answer(list: Option<&[u8]>) -> Vec<u8> {
    encode(|e| {
        e.array(2)?.u8(VERSION)?;
        match list {
            Some(list) => e.bytes(list)?.ok(),
            None => e.null()?.ok(),
        }
    })
}

/// Decodes a relay's answer about the list.
pub fn decode_people_answer(bytes: &[u8]) -> Result<Option<Vec<u8>>, Malformed> {
    let list = read_optional(&mut start(bytes, MAX_PEOPLE_BYTES + 64, 2)?, read_list)?;
    if encode_people_answer(list.as_deref()) == bytes { Ok(list) } else { Err(Malformed::NotCanonical) }
}

fn read_list(d: &mut Decoder) -> Result<Vec<u8>, Malformed> {
    match d.bytes()? {
        [] => Err(Malformed::Invalid),
        list if list.len() > MAX_PEOPLE_BYTES => Err(Malformed::TooLarge),
        list => Ok(list.into()),
    }
}

/// Encodes the key of a new drop. The path has its ID.
pub fn encode_new_drop(key: &VerifyingKey) -> Vec<u8> {
    encode(|e| e.array(2)?.u8(VERSION)?.bytes(key.as_bytes())?.ok())
}

/// Decodes the key of a new drop.
pub fn decode_new_drop(bytes: &[u8]) -> Result<VerifyingKey, Malformed> {
    let key = read_verifying_key(&mut start(bytes, MAX_SMALL_BYTES, 2)?)?;
    if encode_new_drop(&key) == bytes { Ok(key) } else { Err(Malformed::NotCanonical) }
}

/// Where a device keeps its note at a drop. It picks one at random, once for each drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NoteSlot(pub [u8; 16]);

/// What a relay says about a drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropStatus {
    /// Goes up when something changes. Send it with the next request, to wait for what's newer.
    pub newest: u64,
    /// The largest file that the relay takes, in bytes.
    pub largest_file: u64,
    /// How much more fits, in bytes.
    pub room_left: u64,
    /// The notes that the other side left, in order of their slots. The number goes up when a note is
    /// replaced.
    pub notes: Vec<(NoteSlot, u64)>,
    /// How many of the files sent here are over. When it changes, ask about them.
    pub over: u64,
}

/// Encodes what a relay says about a drop.
pub fn encode_drop_status(status: &DropStatus) -> Vec<u8> {
    encode(|e| {
        e.array(6)?.u8(VERSION)?.u64(status.newest)?.u64(status.largest_file)?.u64(status.room_left)?.array(status.notes.len() as u64)?;
        status.notes.iter().try_for_each(|(slot, number)| e.array(2)?.bytes(&slot.0)?.u64(*number)?.ok())?;
        e.u64(status.over)?.ok()
    })
}

/// Decodes what a relay says about a drop.
pub fn decode_drop_status(bytes: &[u8]) -> Result<DropStatus, Malformed> {
    let d = &mut start(bytes, MAX_SMALL_BYTES, 6)?;
    let (newest, largest_file, room_left) = (d.u64()?, d.u64()?, d.u64()?);
    let notes = read_up_to(d, MAX_NOTES_AT_DROP, |d| {
        expect_array(d, 2)?;
        Ok((NoteSlot(exact(d.bytes()?)?), d.u64()?))
    })?;
    if !notes.is_sorted_by(|a, b| a.0 < b.0) {
        return Err(Malformed::Invalid);
    }
    let status = DropStatus { newest, largest_file, room_left, notes, over: d.u64()? };
    if encode_drop_status(&status) == bytes { Ok(status) } else { Err(Malformed::NotCanonical) }
}

/// What one of the owner's devices did with a file that others could have taken too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// It's getting it.
    Claimed,
    /// It has it.
    Delivered,
    /// Its user doesn't want it.
    Declined,
}

impl Fate {
    pub(crate) fn number(self) -> u8 {
        match self {
            Self::Claimed => 0,
            Self::Delivered => 1,
            Self::Declined => 2,
        }
    }

    pub(crate) fn read(d: &mut Decoder) -> Result<Self, Malformed> {
        match d.u8()? {
            0 => Ok(Self::Claimed),
            1 => Ok(Self::Delivered),
            2 => Ok(Self::Declined),
            _ => Err(Malformed::Invalid),
        }
    }
}

/// A file that several of the owner's devices could take, and what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    /// The transfer.
    pub transfer: TransferId,
    /// The owner's device that did it.
    pub device: DeviceId,
    /// What it did.
    pub fate: Fate,
}

/// What a relay has from people, or for the list of them. Only for a device that asks for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeopleInbox {
    /// The SHA-256 of the encrypted list, if there's one.
    pub list: Option<[u8; 32]>,
    /// The drops with notes from the people they were given to, in order of their IDs. The number
    /// goes up with every new note.
    pub notes: Vec<(DropId, u64)>,
    /// What this owner's devices did with files from people lately.
    pub settled: Vec<Settled>,
}

/// Encodes what a relay has for a device that knows about people.
pub fn encode_people_inbox(inbox: &Inbox, people: &PeopleInbox) -> Vec<u8> {
    encode(|e| {
        e.array(6)?;
        write_inbox(e, inbox)?;
        write_people(e, people)
    })
}

fn write_people(e: &mut Writer, people: &PeopleInbox) -> Written {
    e.array(3)?;
    match &people.list {
        Some(hash) => e.bytes(hash)?,
        None => e.null()?,
    };
    e.array(people.notes.len() as u64)?;
    people.notes.iter().try_for_each(|(drop, number)| e.array(2)?.bytes(&drop.0)?.u64(*number)?.ok())?;
    write_settled(e, &people.settled)
}

fn write_settled(e: &mut Writer, settled: &[Settled]) -> Written {
    e.array(settled.len() as u64)?;
    settled.iter().try_for_each(|one| e.array(3)?.bytes(&one.transfer.0)?.bytes(&one.device.0)?.u8(one.fate.number())?.ok())
}

/// Decodes what a relay has for a device that knows about people.
pub fn decode_people_inbox(bytes: &[u8]) -> Result<(Inbox, PeopleInbox), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 6)?;
    let (inbox, people) = (read_inbox(d)?, read_people(d)?);
    if encode_people_inbox(&inbox, &people) == bytes { Ok((inbox, people)) } else { Err(Malformed::NotCanonical) }
}

fn read_people(d: &mut Decoder) -> Result<PeopleInbox, Malformed> {
    expect_array(d, 3)?;
    let list = read_optional(d, |d| exact(d.bytes()?))?;
    let notes = read_up_to(d, MAX_DROPS, |d| {
        expect_array(d, 2)?;
        Ok((DropId(exact(d.bytes()?)?), d.u64()?))
    })?;
    if !notes.is_sorted_by(|a, b| a.0 < b.0) {
        return Err(Malformed::Invalid);
    }
    Ok(PeopleInbox { list, notes, settled: read_settled(d)? })
}

fn read_settled(d: &mut Decoder) -> Result<Vec<Settled>, Malformed> {
    read_up_to(d, MAX_SETTLED, |d| {
        expect_array(d, 3)?;
        Ok(Settled { transfer: TransferId(exact(d.bytes()?)?), device: DeviceId(exact(d.bytes()?)?), fate: Fate::read(d)? })
    })
}

/// What a relay has of files for any of the owner's devices. Only for a device that asks for it. That
/// it's there tells the device that the relay takes such files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnyInbox {
    /// Those that wait for the device, oldest first. They aren't in [`Inbox::waiting`].
    pub waiting: Vec<TransferId>,
    /// What this owner's devices did with some lately.
    pub settled: Vec<Settled>,
}

/// Encodes what a relay has for a device that knows about people and about files for any device.
pub fn encode_any_inbox(inbox: &Inbox, people: &PeopleInbox, any: &AnyInbox) -> Vec<u8> {
    encode(|e| {
        e.array(7)?;
        write_inbox(e, inbox)?;
        write_people(e, people)?;
        e.array(2)?;
        write_transfers(e, &any.waiting)?;
        write_settled(e, &any.settled)
    })
}

/// Decodes what a relay has for a device that knows about people and about files for any device.
pub fn decode_any_inbox(bytes: &[u8]) -> Result<(Inbox, PeopleInbox, AnyInbox), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 7)?;
    let (inbox, people) = (read_inbox(d)?, read_people(d)?);
    expect_array(d, 2)?;
    let any = AnyInbox { waiting: read_transfers(d)?, settled: read_settled(d)? };
    if encode_any_inbox(&inbox, &people, &any) == bytes { Ok((inbox, people, any)) } else { Err(Malformed::NotCanonical) }
}
