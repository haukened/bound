use alloc::vec::Vec;

use bound_domain::{Change, DeviceId, EntryHash, IdentityLog};
use bound_wire::{decode_log, encode_log};

/// Why a store couldn't do its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Someone else saved first. Load again and decide again.
    Changed,
    /// The disk is full.
    Full,
    /// The data can't be reached now, for example before the first unlock. Try later.
    Unavailable,
    /// The data can't be read and trying again won't help.
    Damaged,
}

/// An identity log as a store keeps it. The store doesn't look inside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedLog {
    /// The hash of the newest entry.
    pub head: EntryHash,
    /// The encoded log.
    pub bytes: Vec<u8>,
}

/// Keeps this device's copy of its owner's log. Several processes may use the same one at once,
/// such as the app and its share extension.
pub trait IdentityStore {
    /// The saved log, or `None` on a device that isn't set up.
    fn load(&self) -> Result<Option<SavedLog>, StoreError>;

    /// Replaces the saved log if its head is still `expected`, or if there is none and `expected`
    /// is `None`. Otherwise changes nothing and returns [`StoreError::Changed`]. Once this returns,
    /// the log survives a crash or power loss.
    fn save(&mut self, expected: Option<EntryHash>, log: SavedLog) -> Result<(), StoreError>;
}

/// What's known about another device from the last connection to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    /// When it was, in seconds since 1970.
    pub time: u64,
    /// The newest log entry it's known to have saved, if any.
    pub head: Option<EntryHash>,
}

/// Remembers the last contact with each device.
pub trait ContactStore {
    /// Every device contacted so far.
    fn contacts(&self) -> Result<Vec<(DeviceId, Contact)>, StoreError>;

    /// Notes a contact. Without a head, what was known about it stays.
    fn note_contact(&mut self, device: DeviceId, contact: Contact) -> Result<(), StoreError>;
}

/// Whether a device whose newest known entry is `head` may not have heard of a removal yet.
pub fn may_miss_a_removal(log: &IdentityLog, head: Option<EntryHash>) -> bool {
    let known = head.and_then(|head| log.entries().iter().position(|entry| entry.hash() == head));
    let removal = log.entries().iter().rposition(|entry| matches!(entry.content().change, Change::Revoke { .. }));
    removal.is_some_and(|removal| known.is_none_or(|known| known < removal))
}

/// Why there's no usable identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// The store failed.
    Store(StoreError),
    /// The saved log doesn't pass its own checks.
    Invalid,
}

/// Loads this device's log and checks all of it.
pub fn load_identity(store: &impl IdentityStore) -> Result<Option<IdentityLog>, LoadError> {
    let Some(saved) = store.load().map_err(LoadError::Store)? else { return Ok(None) };
    let log = decode_log(&saved.bytes).ok().and_then(|entries| IdentityLog::from_entries(entries).ok());
    log.filter(|log| log.head() == saved.head).map(Some).ok_or(LoadError::Invalid)
}

/// Saves a log made from `before`, which is `None` when the device is being set up.
pub fn save_identity(store: &mut impl IdentityStore, before: Option<&IdentityLog>, after: &IdentityLog) -> Result<(), StoreError> {
    store.save(before.map(IdentityLog::head), SavedLog { head: after.head(), bytes: encode_log(after.entries()) })
}
