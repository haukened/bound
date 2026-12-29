use alloc::{string::String, vec::Vec};

use bound_domain::{Change, DeviceId, EntryHash, IdentityLog, MergeOutcome, TransferId, TransferState};
use bound_wire::{PrekeysLeft, decode_log, encode_log};

use crate::prekeys::{Prekey, PrekeyBatch};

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

/// Keeps the prekeys that other devices made for this one.
pub trait PrekeyStore {
    /// What's left of this device's prekeys.
    fn prekeys_left(&self, device: DeviceId) -> Result<PrekeysLeft, StoreError>;

    /// Keeps a batch. A new fallback replaces the one before. A relay can hand out the same batch
    /// again, so one that was kept before is ignored.
    fn keep_prekeys(&mut self, device: DeviceId, batch: &PrekeyBatch) -> Result<(), StoreError>;

    /// Takes one to use. A one-time prekey is never returned again, not even to another process.
    /// The fallback is, but only when nothing else is left. One-time prekeys made before `oldest` are
    /// dropped, as the other device may soon destroy their private halves.
    fn take_prekey(&mut self, device: DeviceId, oldest: u64) -> Result<Option<Prekey>, StoreError>;
}

/// Whether this device sends or receives a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    /// It sends it.
    Sending,
    /// It receives it.
    Receiving,
}

/// What the owner's relay has of a transfer, as far as this device knows. For one that this device
/// receives, only whether it's there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AtRelay {
    /// Nothing.
    #[default]
    Nothing,
    /// Maybe some of it, or all.
    Something,
    /// Everything. This device isn't needed any more.
    Everything,
    /// It's over there, and the relay takes nothing more of it.
    Over,
}

/// A transfer as its owner sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// Names it. One device could give a transfer the name of another's, so the direction and the
    /// other device count too.
    pub id: TransferId,
    /// Whether this device sends it.
    pub direction: Direction,
    /// The device on the other side.
    pub other: DeviceId,
    /// The file's name, as the sender had it.
    pub name: String,
    /// The file's media type.
    pub media_type: String,
    /// The file's length.
    pub size: u64,
    /// When it was sent or first offered, in seconds since 1970.
    pub created_at: u64,
    /// When it ends, in seconds since 1970.
    pub expires_at: u64,
    /// Where it is.
    pub state: TransferState,
    /// What the relay has of it.
    pub at_relay: AtRelay,
}

/// Remembers transfers. The files themselves are kept elsewhere.
pub trait TransferStore {
    /// Every transfer, newest first.
    fn transfers(&self) -> Result<Vec<Transfer>, StoreError>;

    /// One transfer, if it's known.
    fn transfer(&self, direction: Direction, id: TransferId) -> Result<Option<Transfer>, StoreError>;

    /// Adds one, with its encoded offer. If there's one like it, changes nothing and returns
    /// [`StoreError::Changed`].
    fn add_transfer(&mut self, transfer: &Transfer, offer: &[u8]) -> Result<(), StoreError>;

    /// Its encoded offer. `None` once it was dropped, or if the transfer isn't known.
    fn offer(&self, direction: Direction, id: TransferId) -> Result<Option<Vec<u8>>, StoreError>;

    /// The signed receipt, if there is one.
    fn receipt(&self, direction: Direction, id: TransferId) -> Result<Option<Vec<u8>>, StoreError>;

    /// Moves it from one state to another, with the receipt if there is one. If it isn't in the
    /// first state any more, or the rules don't allow it, changes nothing and returns
    /// [`StoreError::Changed`].
    fn move_transfer(
        &mut self,
        direction: Direction,
        id: TransferId,
        from: TransferState,
        to: TransferState,
        receipt: Option<&[u8]>,
    ) -> Result<(), StoreError>;

    /// Notes what the relay has of it.
    fn note_at_relay(&mut self, direction: Direction, id: TransferId, at_relay: AtRelay) -> Result<(), StoreError>;

    /// Drops the offer of one that's over, once nothing needs it.
    fn drop_offer(&mut self, direction: Direction, id: TransferId) -> Result<(), StoreError>;

    /// Forgets one that's over.
    fn forget_transfer(&mut self, direction: Direction, id: TransferId) -> Result<(), StoreError>;
}

/// Remembers another version of the log, until the owner settles which is right.
pub trait ConflictStore {
    /// The last one noted.
    fn conflicting(&self) -> Result<Option<Vec<u8>>, StoreError>;

    /// Notes one, instead of any before.
    fn note_conflicting(&mut self, log: Vec<u8>) -> Result<(), StoreError>;
}

/// Notes the other version of the log.
pub fn save_conflicting(store: &mut impl ConflictStore, other: &IdentityLog) -> Result<(), StoreError> {
    store.note_conflicting(encode_log(other.entries()))
}

/// The version of the log that still conflicts with this one. One that has been settled, here or
/// on another device, no longer does.
pub fn load_conflicting(store: &impl ConflictStore, log: &IdentityLog) -> Result<Option<IdentityLog>, StoreError> {
    let Some(bytes) = store.conflicting()? else { return Ok(None) };
    let other = decode_log(&bytes).ok().and_then(|entries| IdentityLog::from_entries(entries).ok());
    Ok(other.filter(|other| log.clone().merge(other) == MergeOutcome::Conflict))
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
