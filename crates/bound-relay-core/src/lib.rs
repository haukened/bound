//! What a relay accepts, keeps and hands out. It decides; the adapters around it speak HTTP and
//! keep the data.
//!
//! The time is always passed in, in seconds since 1970, and `no_std` keeps files, sockets and
//! clocks out. The encrypted files themselves never pass through here.
#![no_std]

extern crate alloc;

mod access;
mod drops;
mod identities;
mod ports;
mod push;
mod transfers;

use alloc::{collections::BTreeMap, string::String};

use access::Nonces;
use bound_domain::TransferId;
use push::Pushes;
use transfers::Progress;

pub use access::{Session, Side, Visitor};
pub use identities::{Deleted, INVITE_SECONDS, NewIdentity, Registration, are_vouched_for, check_entries, hash_invite, merge_entries};
pub use ports::{
    Claim, DropBox, End, How, Note, Part, PartStore, PrekeyKind, Prekeys, PrekeysOf, Push, PushToken, RelayStore, Service, StoreError, Transfer,
};
pub use push::{NextPush, PushAnswer, PushToSend};
pub use transfers::{Arrival, Kept, PartTicket, ROOM_SECONDS, Saved, Totals};

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It isn't a valid request.
    Malformed,
    /// No active device made it, or not in this form.
    Unauthorized,
    /// It was made too long ago or too far ahead, by this relay's clock.
    WrongTime,
    /// The same request came before.
    Replayed,
    /// The device was removed from its identity, or the drop was deleted.
    Removed,
    /// The invite is wrong, used or too old.
    BadInvite,
    /// The device, or the one it wants to reach, may not do this.
    Forbidden,
    /// There is no such thing, or it's not for this device.
    NotFound,
    /// Something else is there already, or another device has it now.
    Conflict,
    /// The transfer is over.
    Gone,
    /// It's larger than this relay allows.
    TooLarge,
    /// Too much at once. Try later.
    TooMany,
    /// There's no room now.
    Full,
    /// The relay couldn't read or save its data.
    Broken,
}

impl From<StoreError> for Refusal {
    fn from(_: StoreError) -> Self {
        Self::Broken
    }
}

/// What the operator allows. Sizes are in bytes, times in seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest file, before encryption.
    pub file_bytes: u64,
    /// What each identity may keep here.
    pub identity_bytes: u64,
    /// What all of them may keep here together.
    pub total_bytes: Option<u64>,
    /// What stays free on the disk.
    pub free_bytes: u64,
    /// How long a transfer can wait.
    pub lifetime: u64,
    /// How many unfinished uploads an identity's own devices can have.
    pub unfinished: usize,
    /// Whether other people can be given a place here.
    pub allows_people: bool,
    /// The files that one person may keep here, before encryption. There's always enough room for one
    /// of the largest size, and for that person's notes.
    pub person_bytes: u64,
    /// What an identity may keep here from all people together. Part of `identity_bytes`.
    pub people_bytes: u64,
}

/// A relay, given where it keeps its data. Calls must come one at a time.
pub struct Relay<S, P> {
    store: S,
    parts: P,
    address: String,
    limits: Limits,
    nonces: Nonces,
    visits: Nonces,
    pushes: Pushes,
    /// The uploads that aren't finished, as far as they've been seen since the start.
    uploads: BTreeMap<TransferId, Progress>,
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// A relay at this address, such as `https://relay.example`.
    pub fn new(store: S, parts: P, address: String, limits: Limits) -> Self {
        let (nonces, visits) = (Nonces::default(), Nonces::default());
        Self { store, parts, address, limits, nonces, visits, pushes: Pushes::default(), uploads: BTreeMap::new() }
    }

    /// Where the records are.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Where the parts are.
    pub fn parts(&self) -> &P {
        &self.parts
    }
}
