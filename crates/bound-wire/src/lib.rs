//! The only way bytes from outside become Bound's domain types, and the only way back.
//!
//! Decoding is strict: every value has exactly one accepted encoding, so the bytes that were
//! signed are always the bytes that would be produced again.
#![no_std]

extern crate alloc;

mod log;

pub use log::{MAX_ENTRY_BYTES, MAX_LOG_ENTRIES, Malformed, UnsignedEntry, decode_entry, decode_log, encode_entry, encode_log};
