//! What a device says to another person's relay, and to its own about people.
use alloc::{format, string::String, vec::Vec};

use bound_domain::DropId;
use bound_wire::{DropCaller, NoteSlot, Request, drop_request_to_sign, encode_drop_caller, write_header};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{channel::Refused, notes::DropKey, pairing::random, relay::hex};

/// Where the owner's relay keeps the list of people.
pub const PEOPLE_PATH: &str = "/v2/people";

/// A signed request by whoever was given a drop. Its key isn't in secure hardware, so it's signed
/// here.
pub struct DropRequest {
    /// The other person's relay, without a slash at the end.
    pub relay: String,
    /// The HTTP method.
    pub method: &'static str,
    /// The path and query. Send exactly these, as they're signed.
    pub path: String,
    /// The body, which can be empty.
    pub body: Vec<u8>,
    /// The value of the header `Bound-Drop`.
    pub header: String,
}

impl DropRequest {
    /// Makes one. `now` is in seconds since 1970.
    pub fn new(
        relay: &str,
        key: &DropKey,
        (method, path, body): (&'static str, String, Vec<u8>),
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Self, Refused> {
        let caller = DropCaller { drop: key.id()?, time: now, nonce: random(rng) };
        let to_sign = drop_request_to_sign(&Request { relay, method, path: &path, body: Sha256::digest(&body).into() }, &caller);
        let header = write_header(&encode_drop_caller(&caller, &key.sign(&to_sign)?));
        Ok(Self { relay: relay.into(), method, path, body, header })
    }
}

/// The SHA-256 of a relay's address or of an encrypted list, to compare it with one seen before.
pub fn hash_of(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The path of a drop at a relay.
pub fn drop_path(drop: DropId) -> String {
    format!("/v2/drops/{}", hex(&drop.0))
}

/// The path of one device's note at a drop.
pub fn note_path(drop: DropId, slot: NoteSlot) -> String {
    format!("{}/notes/{}", drop_path(drop), hex(&slot.0))
}

/// Picks where a device keeps its note at a drop.
pub fn new_note_slot(rng: &mut impl CryptoRng) -> NoteSlot {
    NoteSlot(random(rng))
}
