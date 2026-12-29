//! What two of an owner's devices say to compare and update their logs.
use alloc::vec::Vec;

use bound_domain::{Entry, EntryHash};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, encode, exact, expect_array},
    log::{decode_log, encode_log},
};

/// The newest entry a device has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogHead {
    /// Its sequence number.
    pub sequence: u64,
    /// Its hash.
    pub hash: EntryHash,
}

/// A run of entries. A long run takes several of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntries {
    /// The sequence number of the first one.
    pub first: u64,
    /// Whether nothing follows.
    pub is_last: bool,
    /// The entries. Neither their signatures nor their order is checked yet.
    pub entries: Vec<Entry>,
}

/// Encodes a log's head.
pub fn encode_log_head(head: &LogHead) -> Vec<u8> {
    encode(|e| e.array(2)?.u64(head.sequence)?.bytes(&head.hash.0)?.ok())
}

/// Decodes a log's head.
pub fn decode_log_head(bytes: &[u8]) -> Result<LogHead, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 2)?;
    let head = LogHead { sequence: d.u64()?, hash: EntryHash(exact(d.bytes()?)?) };
    if encode_log_head(&head) == bytes { Ok(head) } else { Err(Malformed::NotCanonical) }
}

/// Encodes a run of entries.
pub fn encode_log_entries(run: &LogEntries) -> Vec<u8> {
    encode(|e| e.array(3)?.u64(run.first)?.bool(run.is_last)?.bytes(&encode_log(&run.entries))?.ok())
}

/// Decodes a run of entries.
pub fn decode_log_entries(bytes: &[u8]) -> Result<LogEntries, Malformed> {
    let d = &mut Decoder::new(bytes);
    expect_array(d, 3)?;
    let run = LogEntries { first: d.u64()?, is_last: d.bool()?, entries: decode_log(d.bytes()?)? };
    if encode_log_entries(&run) == bytes { Ok(run) } else { Err(Malformed::NotCanonical) }
}
