//! Messages on a direct connection that came with people. Notes and offers have their own files.
use alloc::vec::Vec;

use bound_domain::{DeviceId, TransferId};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, encode, exact, expect_array},
    note::read_up_to,
    people_list::MAX_PEOPLE_BYTES,
    person_relay::{Fate, MAX_SETTLED, Settled},
};

/// Encodes which transfer another device accepted first.
pub fn encode_taken(transfer: TransferId) -> Vec<u8> {
    encode(|e| e.bytes(&transfer.0)?.ok())
}

/// Decodes which transfer another device accepted first.
pub fn decode_taken(bytes: &[u8]) -> Result<TransferId, Malformed> {
    let transfer = TransferId(exact(Decoder::new(bytes).bytes()?)?);
    if encode_taken(transfer) == bytes { Ok(transfer) } else { Err(Malformed::NotCanonical) }
}

/// A run of the encrypted list of people, between an owner's devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeopleRun {
    /// Where it starts in the list.
    pub position: u64,
    /// Whether nothing follows.
    pub is_last: bool,
    /// At least one byte.
    pub bytes: Vec<u8>,
}

/// Encodes a run of the list.
pub fn encode_people_run(run: &PeopleRun) -> Vec<u8> {
    encode(|e| e.array(3)?.u64(run.position)?.bool(run.is_last)?.bytes(&run.bytes)?.ok())
}

/// Decodes a run of the list. It ends within the largest list, wherever it starts.
pub fn decode_people_run(bytes: &[u8]) -> Result<PeopleRun, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 3)?;
    let (position, is_last, part) = (d.u64()?, d.bool()?, d.bytes()?);
    if part.is_empty() {
        return Err(Malformed::Invalid);
    }
    if position.checked_add(part.len() as u64).is_none_or(|end| end > MAX_PEOPLE_BYTES as u64) {
        return Err(Malformed::TooLarge);
    }
    let run = PeopleRun { position, is_last, bytes: part.into() };
    if encode_people_run(&run) == bytes { Ok(run) } else { Err(Malformed::NotCanonical) }
}

/// Encodes what an owner's devices did with files from people.
pub fn encode_settled(settled: &[Settled]) -> Vec<u8> {
    encode(|e| {
        e.array(settled.len() as u64)?;
        settled.iter().try_for_each(|one| e.array(3)?.bytes(&one.transfer.0)?.u8(one.fate.number())?.bytes(&one.device.0)?.ok())
    })
}

/// Decodes what an owner's devices did with files from people.
pub fn decode_settled(bytes: &[u8]) -> Result<Vec<Settled>, Malformed> {
    let settled = read_up_to(&mut Decoder::new(bytes), MAX_SETTLED, |d| {
        expect_array(d, 3)?;
        let (transfer, fate) = (TransferId(exact(d.bytes()?)?), Fate::read(d)?);
        Ok(Settled { transfer, device: DeviceId(exact(d.bytes()?)?), fate })
    })?;
    if encode_settled(&settled) == bytes { Ok(settled) } else { Err(Malformed::NotCanonical) }
}
