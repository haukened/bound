//! What devices say to a relay, and what they sign.
use alloc::{string::String, vec::Vec};

use bound_domain::{DeviceId, EntryHash, Preamble, Signature, TransferId};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, Writer, Written, encode, exact, expect_array, read_signature},
    prekeys::{PrekeysLeft, decode_prekeys_left, encode_prekeys_left},
    sync::{LogHead, decode_log_head, encode_log_head},
    transfer::{decode_person_preamble, decode_preamble, decode_preamble_for_any, encode_preamble},
};

const VERSION: u8 = 2;
const MAX_PROOF_BYTES: usize = 4096;
const MAX_BATCHES_BYTES: usize = 256 * 1024;
/// The longest address of a relay.
pub const MAX_RELAY_ADDRESS_BYTES: usize = 255;
/// The first part holds everything except the encrypted file, and is at most this long.
pub const MAX_FIRST_PART_BYTES: u64 = 1024 * 1024;

/// Who makes a request, and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    /// The identity that the device belongs to.
    pub identity: EntryHash,
    /// The device.
    pub device: DeviceId,
    /// In seconds since 1970.
    pub time: u64,
    /// Different for each request, so that nobody can repeat one.
    pub nonce: [u8; 16],
}

/// What a device asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    /// The relay's address, so that another relay can't pass the request on.
    pub relay: &'a str,
    /// Such as `GET`.
    pub method: &'a str,
    /// With the query, if there is one.
    pub path: &'a str,
    /// SHA-256 of the body, which may be empty.
    pub body: [u8; 32],
}

/// What the device signs to make a request.
pub fn request_to_sign(request: &Request, caller: &Caller) -> Vec<u8> {
    let fields = encode(|e| {
        e.array(8)?.str(request.relay)?.str(request.method)?.str(request.path)?.bytes(&request.body)?;
        e.bytes(&caller.identity.0)?.bytes(&caller.device.0)?.u64(caller.time)?.bytes(&caller.nonce)?.ok()
    });
    [b"bound/v2/relay/request".as_slice(), &fields].concat()
}

/// What a device's admin key signs to have a relay delete its whole identity. The header is the same as for
/// other requests. Its label is another, as the key that signs those is used without asking the owner.
pub fn deletion_to_sign(relay: &str, caller: &Caller) -> Vec<u8> {
    let fields = encode(|e| {
        e.array(5)?.str(relay)?.bytes(&caller.identity.0)?.bytes(&caller.device.0)?;
        e.u64(caller.time)?.bytes(&caller.nonce)?.ok()
    });
    [b"bound/v2/relay/delete".as_slice(), &fields].concat()
}

/// Encodes who makes a request, for its header.
pub fn encode_caller(caller: &Caller, signature: &Signature) -> Vec<u8> {
    encode(|e| {
        e.array(6)?.u8(VERSION)?.bytes(&caller.identity.0)?.bytes(&caller.device.0)?;
        e.u64(caller.time)?.bytes(&caller.nonce)?.bytes(signature.as_bytes())?.ok()
    })
}

/// Decodes who makes a request. The signature is checked elsewhere.
pub fn decode_caller(bytes: &[u8]) -> Result<(Caller, Signature), Malformed> {
    let d = &mut start(bytes, MAX_PROOF_BYTES, 6)?;
    let caller = Caller { identity: EntryHash(exact(d.bytes()?)?), device: DeviceId(exact(d.bytes()?)?), time: d.u64()?, nonce: exact(d.bytes()?)? };
    let signature = read_signature(d)?;
    if encode_caller(&caller, &signature) == bytes { Ok((caller, signature)) } else { Err(Malformed::NotCanonical) }
}

/// What the recovery key signs to find its log at a relay, given the hash of the key, the first entry
/// wanted and the time.
pub fn recovery_to_sign(relay: &str, recovery: &[u8; 32], from: u64, time: u64) -> Vec<u8> {
    let fields = encode(|e| e.array(4)?.str(relay)?.bytes(recovery)?.u64(from)?.u64(time)?.ok());
    [b"bound/v2/relay/recovery".as_slice(), &fields].concat()
}

/// Encodes the proof that someone has the recovery key, for the request's header.
pub fn encode_recovery(time: u64, signature: &Signature) -> Vec<u8> {
    encode(|e| e.array(3)?.u8(VERSION)?.u64(time)?.bytes(signature.as_bytes())?.ok())
}

/// Decodes that proof. The signature is checked elsewhere.
pub fn decode_recovery(bytes: &[u8]) -> Result<(u64, Signature), Malformed> {
    let d = &mut start(bytes, MAX_PROOF_BYTES, 3)?;
    let (time, signature) = (d.u64()?, read_signature(d)?);
    if encode_recovery(time, &signature) == bytes { Ok((time, signature)) } else { Err(Malformed::NotCanonical) }
}

/// One part of an upload. Part 0 is the offer, the others are the encrypted file in order.
///
/// It says everything that a relay must know before it reads the part itself, and is signed while
/// the file is encrypted, so that iOS can send it when the app isn't running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadPart {
    /// The transfer that it's part of.
    pub preamble: Preamble,
    /// Its number.
    pub number: u64,
    /// Its length.
    pub bytes: u64,
    /// Its SHA-256.
    pub hash: [u8; 32],
}

impl UploadPart {
    /// Whether a transfer like this can have a part like this.
    pub fn fits(&self) -> bool {
        let Preamble { payload_bytes, part_bytes, .. } = self.preamble;
        match self.number.checked_sub(1) {
            None => (1..=MAX_FIRST_PART_BYTES).contains(&self.bytes),
            Some(before) => {
                let start = before.checked_mul(part_bytes.get());
                start.and_then(|start| payload_bytes.checked_sub(start)).is_some_and(|left| left > 0 && self.bytes == left.min(part_bytes.get()))
            }
        }
    }
}

/// What the sending device signs for each part.
pub fn part_to_sign(part: &UploadPart) -> Vec<u8> {
    [
        b"bound/v2/relay/part".as_slice(),
        &encode(|e| e.array(4)?.bytes(&encode_preamble(&part.preamble))?.u64(part.number)?.u64(part.bytes)?.bytes(&part.hash)?.ok()),
    ]
    .concat()
}

/// Encodes a part's description, for its header.
pub fn encode_upload_part(part: &UploadPart, signature: &Signature) -> Vec<u8> {
    encode(|e| {
        e.array(6)?.u8(VERSION)?.bytes(&encode_preamble(&part.preamble))?;
        e.u64(part.number)?.u64(part.bytes)?.bytes(&part.hash)?.bytes(signature.as_bytes())?.ok()
    })
}

/// Decodes a part's description, from one of the owner's devices for another. The signature is
/// checked elsewhere.
pub fn decode_upload_part(bytes: &[u8]) -> Result<(UploadPart, Signature), Malformed> {
    read_upload_part(bytes, decode_preamble)
}

/// Decodes a part's description, from another person. The signature, by the drop's key, is checked
/// elsewhere.
pub fn decode_person_part(bytes: &[u8]) -> Result<(UploadPart, Signature), Malformed> {
    read_upload_part(bytes, decode_person_preamble)
}

/// Decodes a part's description, from one of the owner's devices for any of the others. The signature
/// is checked elsewhere.
pub fn decode_part_for_any(bytes: &[u8]) -> Result<(UploadPart, Signature), Malformed> {
    read_upload_part(bytes, decode_preamble_for_any)
}

fn read_upload_part(bytes: &[u8], decode_preamble: fn(&[u8]) -> Result<Preamble, Malformed>) -> Result<(UploadPart, Signature), Malformed> {
    let d = &mut start(bytes, MAX_PROOF_BYTES, 6)?;
    let part = UploadPart { preamble: decode_preamble(d.bytes()?)?, number: d.u64()?, bytes: d.u64()?, hash: exact(d.bytes()?)? };
    let signature = read_signature(d)?;
    if !part.fits() {
        return Err(Malformed::Invalid);
    }
    if encode_upload_part(&part, &signature) == bytes { Ok((part, signature)) } else { Err(Malformed::NotCanonical) }
}

/// Permission to download one part of a transfer until some time, any number of times.
///
/// It's signed ahead, so that iOS can send it when the app isn't running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fetch {
    /// The identity that the device belongs to.
    pub identity: EntryHash,
    /// The device that has claimed the transfer.
    pub device: DeviceId,
    /// The transfer.
    pub transfer: TransferId,
    /// The part's number, from 1 on. The offer is read with an ordinary request.
    pub part: u64,
    /// The last moment that it's good for, in seconds since 1970.
    pub until: u64,
}

/// What the receiving device signs to download a part from the relay at this address.
pub fn fetch_to_sign(relay: &str, fetch: &Fetch) -> Vec<u8> {
    let fields = encode(|e| {
        e.array(6)?.str(relay)?.bytes(&fetch.identity.0)?.bytes(&fetch.device.0)?;
        e.bytes(&fetch.transfer.0)?.u64(fetch.part)?.u64(fetch.until)?.ok()
    });
    [b"bound/v2/relay/fetch".as_slice(), &fields].concat()
}

/// Encodes the permission to download a part, for its header.
pub fn encode_fetch(fetch: &Fetch, signature: &Signature) -> Vec<u8> {
    encode(|e| {
        e.array(7)?.u8(VERSION)?.bytes(&fetch.identity.0)?.bytes(&fetch.device.0)?;
        e.bytes(&fetch.transfer.0)?.u64(fetch.part)?.u64(fetch.until)?.bytes(signature.as_bytes())?.ok()
    })
}

/// Decodes the permission to download a part. The signature is checked elsewhere.
pub fn decode_fetch(bytes: &[u8]) -> Result<(Fetch, Signature), Malformed> {
    let d = &mut start(bytes, MAX_PROOF_BYTES, 7)?;
    let fetch = Fetch {
        identity: EntryHash(exact(d.bytes()?)?),
        device: DeviceId(exact(d.bytes()?)?),
        transfer: TransferId(exact(d.bytes()?)?),
        part: d.u64()?,
        until: d.u64()?,
    };
    let signature = read_signature(d)?;
    if fetch.part == 0 {
        return Err(Malformed::Invalid);
    }
    if encode_fetch(&fetch, &signature) == bytes { Ok((fetch, signature)) } else { Err(Malformed::NotCanonical) }
}

/// Lets one identity use a relay.
#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// The relay's address, such as `https://relay.example`.
    pub relay: String,
    /// Works once.
    pub code: [u8; 16],
}

/// Encodes the signed batches of prekeys that a relay hands out: at most one of each kind.
pub fn encode_batches(batches: &[Vec<u8>]) -> Vec<u8> {
    encode(|e| {
        e.array(2)?.u8(VERSION)?.array(batches.len() as u64)?;
        batches.iter().try_for_each(|batch| e.bytes(batch)?.ok())
    })
}

/// Decodes what [`encode_batches`] made. The batches themselves aren't checked.
pub fn decode_batches(bytes: &[u8]) -> Result<Vec<Vec<u8>>, Malformed> {
    let d = &mut start(bytes, MAX_BATCHES_BYTES, 2)?;
    let count = d.array()?.filter(|count| *count <= 2).ok_or(Malformed::Invalid)?;
    let batches: Vec<Vec<u8>> = (0..count).map(|_| Ok(d.bytes()?.into())).collect::<Result<_, Malformed>>()?;
    if encode_batches(&batches) == bytes { Ok(batches) } else { Err(Malformed::NotCanonical) }
}

/// The longest token that Apple may give an app. Today they have 32 bytes.
pub const MAX_PUSH_TOKEN_BYTES: usize = 200;

/// Encodes the token that a device wants to be woken with.
pub fn encode_push_token(token: &[u8]) -> Vec<u8> {
    encode(|e| e.array(2)?.u8(VERSION)?.bytes(token)?.ok())
}

/// Decodes what [`encode_push_token`] made.
pub fn decode_push_token(bytes: &[u8]) -> Result<Vec<u8>, Malformed> {
    let token: Vec<u8> = start(bytes, MAX_PROOF_BYTES, 2)?.bytes()?.into();
    if token.is_empty() || token.len() > MAX_PUSH_TOKEN_BYTES {
        return Err(Malformed::Invalid);
    }
    if encode_push_token(&token) == bytes { Ok(token) } else { Err(Malformed::NotCanonical) }
}

/// Whether this is how a relay writes its address: `https`, a host in lowercase, and a port if it's an
/// unusual one. With a path or a user name, requests could go elsewhere than the address seems to say.
pub fn is_relay_address(address: &str) -> bool {
    let is_plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-:[]".contains(&c);
    let host = address.strip_prefix("https://").filter(|_| address.len() <= MAX_RELAY_ADDRESS_BYTES);
    host.is_some_and(|host| !host.is_empty() && host.bytes().all(is_plain))
}

/// Encodes an invite.
pub fn encode_invite(invite: &Invite) -> Vec<u8> {
    encode(|e| e.array(3)?.u8(VERSION)?.str(&invite.relay)?.bytes(&invite.code)?.ok())
}

/// Decodes an invite.
pub fn decode_invite(bytes: &[u8]) -> Result<Invite, Malformed> {
    let d = &mut start(bytes, MAX_PROOF_BYTES, 3)?;
    let invite = Invite { relay: d.str()?.into(), code: exact(d.bytes()?)? };
    if !is_relay_address(&invite.relay) {
        return Err(Malformed::Invalid);
    }
    if encode_invite(&invite) == bytes { Ok(invite) } else { Err(Malformed::NotCanonical) }
}

/// Encodes a request to be let in: the invite's code, and the identity's encoded log.
pub fn encode_registration(code: &[u8; 16], log: &[u8]) -> Vec<u8> {
    encode(|e| e.array(2)?.bytes(code)?.bytes(log)?.ok())
}

/// Splits a request to be let in into the code and the encoded log.
pub fn decode_registration(bytes: &[u8]) -> Result<([u8; 16], &[u8]), Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let (code, log) = (exact(d.bytes()?)?, d.bytes()?);
    if encode_registration(&code, log) == bytes { Ok((code, log)) } else { Err(Malformed::NotCanonical) }
}

/// How much of a relay an identity uses. In bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayUse {
    /// What its transfers take.
    pub used: u64,
    /// What they may take.
    pub allowed: u64,
    /// The largest file that the relay takes.
    pub largest_file: u64,
}

/// Encodes how much of a relay an identity uses.
pub fn encode_relay_use(about: &RelayUse) -> Vec<u8> {
    encode(|e| e.array(4)?.u8(VERSION)?.u64(about.used)?.u64(about.allowed)?.u64(about.largest_file)?.ok())
}

/// Decodes how much of a relay an identity uses.
pub fn decode_relay_use(bytes: &[u8]) -> Result<RelayUse, Malformed> {
    let d = &mut start(bytes, MAX_PROOF_BYTES, 4)?;
    let about = RelayUse { used: d.u64()?, allowed: d.u64()?, largest_file: d.u64()? };
    if encode_relay_use(&about) == bytes { Ok(about) } else { Err(Malformed::NotCanonical) }
}

/// What a relay has for a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inbox {
    /// Goes up when something arrives. Send it with the next request, to wait for what's newer.
    pub newest: u64,
    /// Every transfer that waits for the device, oldest first.
    pub waiting: Vec<TransferId>,
    /// The newest entry of the identity's log at the relay.
    pub log: LogHead,
    /// The caller's prekeys that each other device could still pick up here.
    pub prekeys: Vec<(DeviceId, PrekeysLeft)>,
    /// How many of the transfers that the caller sent are over. When it changes, ask about them.
    pub over: u64,
}

/// Encodes what a relay has for a device.
pub fn encode_inbox(inbox: &Inbox) -> Vec<u8> {
    encode(|e| {
        e.array(5)?;
        write_inbox(e, inbox)
    })
}

pub(crate) fn write_inbox(e: &mut Writer, inbox: &Inbox) -> Written {
    e.u64(inbox.newest)?;
    write_transfers(e, &inbox.waiting)?;
    e.bytes(&encode_log_head(&inbox.log))?.array(inbox.prekeys.len() as u64)?;
    inbox.prekeys.iter().try_for_each(|(device, left)| e.array(2)?.bytes(&device.0)?.bytes(&encode_prekeys_left(left))?.ok())?;
    e.u64(inbox.over)?.ok()
}

pub(crate) fn write_transfers(e: &mut Writer, transfers: &[TransferId]) -> Written {
    e.array(transfers.len() as u64)?;
    transfers.iter().try_for_each(|id| e.bytes(&id.0)?.ok())
}

/// Decodes what a relay has for a device.
pub fn decode_inbox(bytes: &[u8]) -> Result<Inbox, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 5)?;
    let inbox = read_inbox(d)?;
    if encode_inbox(&inbox) == bytes { Ok(inbox) } else { Err(Malformed::NotCanonical) }
}

pub(crate) fn read_inbox(d: &mut Decoder) -> Result<Inbox, Malformed> {
    let newest = d.u64()?;
    let waiting = read_transfers(d)?;
    let log = decode_log_head(d.bytes()?)?;
    let prekeys = list(d, |d| {
        expect_array(d, 2)?;
        Ok((DeviceId(exact(d.bytes()?)?), decode_prekeys_left(d.bytes()?)?))
    })?;
    Ok(Inbox { newest, waiting, log, prekeys, over: d.u64()? })
}

pub(crate) fn read_transfers(d: &mut Decoder) -> Result<Vec<TransferId>, Malformed> {
    list(d, |d| Ok(TransferId(exact(d.bytes()?)?)))
}

/// Where a transfer is, as a relay tells its sender.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayStatus {
    /// These parts are missing.
    Uploading(Vec<u64>),
    /// All of it is there, waiting for the recipient.
    Stored,
    /// The recipient is getting it now.
    Claimed,
    /// Time ran out.
    Expired,
    /// The sender stopped it.
    Cancelled,
    /// The recipient's signed receipt. Only its signature shows that it's true.
    Answered(Vec<u8>),
}

/// Encodes where a transfer is.
pub fn encode_relay_status(status: &RelayStatus) -> Vec<u8> {
    encode(|e| {
        e.array(2)?;
        match status {
            RelayStatus::Uploading(missing) => {
                e.u8(0)?.array(missing.len() as u64)?;
                missing.iter().try_for_each(|number| e.u64(*number)?.ok())
            }
            RelayStatus::Stored => e.u8(1)?.null()?.ok(),
            RelayStatus::Claimed => e.u8(2)?.null()?.ok(),
            RelayStatus::Expired => e.u8(3)?.null()?.ok(),
            RelayStatus::Cancelled => e.u8(4)?.null()?.ok(),
            RelayStatus::Answered(receipt) => e.u8(5)?.bytes(receipt)?.ok(),
        }
    })
}

/// Decodes where a transfer is.
pub fn decode_relay_status(bytes: &[u8]) -> Result<RelayStatus, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let status = match d.u8()? {
        0 => RelayStatus::Uploading(list(d, |d| Ok(d.u64()?))?),
        1 => RelayStatus::Stored,
        2 => RelayStatus::Claimed,
        3 => RelayStatus::Expired,
        4 => RelayStatus::Cancelled,
        5 => RelayStatus::Answered(d.bytes()?.into()),
        _ => return Err(Malformed::Invalid),
    };
    if encode_relay_status(&status) == bytes { Ok(status) } else { Err(Malformed::NotCanonical) }
}

/// Reads a list without trusting its length to reserve memory.
fn list<T>(d: &mut Decoder, mut read: impl FnMut(&mut Decoder) -> Result<T, Malformed>) -> Result<Vec<T>, Malformed> {
    let count = d.array()?.ok_or(Malformed::Invalid)?;
    let mut items = Vec::new();
    for _ in 0..count {
        items.push(read(d)?);
    }
    Ok(items)
}

/// Checks the length and version, and returns what reads the rest.
pub(crate) fn start(bytes: &[u8], most: usize, fields: u64) -> Result<Decoder<'_>, Malformed> {
    if bytes.len() > most {
        return Err(Malformed::TooLarge);
    }
    let mut d = Decoder::new(bytes);
    let length = d.array()?;
    if d.u8()? != VERSION {
        return Err(Malformed::UnknownVersion);
    }
    if length == Some(fields) { Ok(d) } else { Err(Malformed::Invalid) }
}
