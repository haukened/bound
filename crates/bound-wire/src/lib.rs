//! The only way bytes from outside become Bound's domain types, and the only way back.
//!
//! Decoding is strict: every value has exactly one accepted encoding, so the bytes that were
//! signed are always the bytes that would be produced again.
#![no_std]

extern crate alloc;

mod base45;
mod cbor;
mod enrollment;
mod frame;
mod log;
mod pairing;
mod sync;

pub use cbor::Malformed;
pub use enrollment::{EnrollmentMessage, MAX_ENROLLMENT_BYTES, decode_enrollment, encode_enrollment};
pub use frame::{Frame, FrameReader, TooLong, write_frame};
pub use log::{MAX_ENTRY_BYTES, MAX_LOG_ENTRIES, UnsignedEntry, decode_entry, decode_log, encode_entry, encode_log};
pub use pairing::{MAX_CODE_CHARACTERS, UnreadableCode, read_device_code, read_person_code, write_device_code, write_person_code};
pub use sync::{LogEntries, LogHead, decode_log_entries, decode_log_head, encode_log_entries, encode_log_head};
