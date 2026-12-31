//! What two people who added each other know about one another.
use alloc::string::String;
use core::fmt;

use sha2::{Digest, Sha256};

use crate::{Change, DeviceId, EntryHash, IdentityLog, SealingKey, Signature, VerifyingKey};

/// Names the place at somebody's relay where one other person can leave files and notes: the hash of
/// the key that signs them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DropId(pub [u8; 32]);

impl DropId {
    /// The ID of the drop with this key.
    pub fn of(key: &VerifyingKey) -> Self {
        Self(Sha256::digest(key.as_bytes()).into())
    }
}

impl fmt::Debug for DropId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DropId({:02x?}…)", self.0.first_chunk::<4>())
    }
}

/// What a drop's key pair is made from. Whoever has it can upload there. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct DropSeed(pub [u8; 32]);

/// Lets one other person recognize this owner's devices nearby. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct NearbyKey(pub [u8; 32]);

impl fmt::Debug for DropSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DropSeed(hidden)")
    }
}
impl fmt::Debug for NearbyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NearbyKey(hidden)")
    }
}

/// Where to leave files and notes for somebody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropAt {
    /// Their relay's address, or `None` if they have none.
    pub relay: Option<String>,
    /// What their drop's key is made from.
    pub seed: DropSeed,
}

/// Says which of two versions is newer: first how many devices the owner had removed, then a count.
///
/// A device can't use a number for more removals than its owner's log has. So a stolen one can't
/// take the highest number for itself: removing it makes room above.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Number(u64);

impl Number {
    /// Reads one. `None` for a count of 0, which would be before the first.
    pub fn new(number: u64) -> Option<Self> {
        (number as u32 != 0).then_some(Self(number))
    }

    /// As it's written.
    pub fn get(self) -> u64 {
        self.0
    }

    /// The number after this one, given the owner's log. `None` if the count is used up, which only
    /// a changed app does. Removing its device makes room.
    pub fn next(previous: Option<Self>, log: &IdentityLog) -> Option<Self> {
        let removals = removals(log);
        let before = previous.map_or(0, |number| number.0 as u32);
        // The count goes on after a removal, so that who knew more then still does. Half of the
        // range is far more than anybody needs.
        let is_same = previous.is_some_and(|number| number.removals() == removals);
        let count = if is_same { before.checked_add(1)? } else { before.min(1 << 31) + 1 };
        Some(Self(removals << 32 | u64::from(count)))
    }

    /// The lowest number of a nearby key that was made after the owner's last change of relay. Each change
    /// leaves room for 2^16 more keys, so that the log alone tells whether one is missing, and no clock.
    pub fn first_since_relay(log: &IdentityLog) -> Self {
        let changes = log.entries().iter().filter(|entry| matches!(entry.content().change, Change::SetRelay { .. })).count() as u64;
        Self((removals(log) << 32) | (changes * KEYS_PER_RELAY) | 1)
    }

    /// The same as [`Number::next`] for a nearby key.
    pub fn next_nearby(previous: Option<Self>, log: &IdentityLog) -> Option<Self> {
        let (first, next) = (Self::first_since_relay(log), Self::next(previous, log)?);
        // A device that was removed since may have left a count that no change of relay would ever reach.
        let is_after_removal = previous.is_some_and(|number| number.removals() < next.removals());
        let is_too_far = is_after_removal && next.0.saturating_sub(first.0) >= KEYS_PER_RELAY;
        Some(if is_too_far { first } else { next.max(first) })
    }

    /// How many devices the owner had removed by then.
    pub fn removals(self) -> u64 {
        self.0 >> 32
    }

    /// Whether a device with this log could have used it.
    pub fn fits(self, log: &IdentityLog) -> bool {
        self.removals() <= removals(log)
    }
}

/// How far a change of relay moves the count of nearby keys.
const KEYS_PER_RELAY: u64 = 1 << 16;

fn removals(log: &IdentityLog) -> u64 {
    log.secret_number(log.entries().len()) as u64
}

/// A nearby key, and how new it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumberedKey {
    /// The highest is the newest.
    pub number: Number,
    /// The key.
    pub key: NearbyKey,
}

/// A prekey that any device of one other person may use, when it has no other of this device's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallback {
    /// The device whose key it is.
    pub device: DeviceId,
    /// The identity whose devices may use it.
    pub reader: EntryHash,
    /// When it was made, in seconds since 1970, as the device claims.
    pub time: u64,
    /// The key.
    pub key: SealingKey,
}

/// A fallback with its device's signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedFallback {
    /// The fallback.
    pub fallback: Fallback,
    /// By the device's signing key. Checked when it arrives in a note.
    pub signature: Signature,
}
