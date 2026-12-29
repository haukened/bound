//! Bound's rules. This crate has no I/O and knows nothing about encodings, storage or platforms.
//! Every other Bound crate may depend on it; it depends on none of them.
#![no_std]

extern crate alloc;

mod entry;
mod keys;
mod log;

pub use entry::{Change, Device, Entry, EntryContent, KeyProtection, Policy, Signed, Signer};
pub use keys::{DeviceId, EntryHash, InvalidKey, PublicKey, Signature};
pub use log::{DeviceRecord, IdentityLog, MergeOutcome, RejectedEntry, RejectedLog};
