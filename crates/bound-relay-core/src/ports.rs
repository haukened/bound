//! What the relay needs from the place where it keeps its data.
use alloc::{sync::Arc, vec::Vec};

use bound_domain::{DeviceId, DropId, EntryHash, IdentityLog, Preamble, Sender, TransferId, VerifyingKey};
use bound_wire::NoteSlot;

/// The data can't be read or saved. The operator has to look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreError;

/// One part that's safely stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// Its number.
    pub number: u64,
    /// Its length.
    pub bytes: u64,
    /// Its SHA-256.
    pub hash: [u8; 32],
}

/// A device's right to get a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claim {
    /// The device.
    pub device: DeviceId,
    /// When it lapses.
    pub until: u64,
}

/// How a transfer ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    /// Time ran out.
    Expired,
    /// The sender stopped it.
    Cancelled,
    /// The recipient's signed receipt.
    Answered(Vec<u8>),
}

/// The end of a transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    /// When.
    pub at: u64,
    /// How.
    pub how: How,
}

/// What the relay knows about a transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// What the sender said about it.
    pub preamble: Preamble,
    /// When it ends here, which can be earlier than the sender said.
    pub expires_at: u64,
    /// The devices that it's for. Empty until part 0 is here.
    pub recipients: Vec<DeviceId>,
    /// The parts that are here, in order of their numbers. Kept after the end, though the parts
    /// themselves aren't.
    pub parts: Vec<Part>,
    /// Its place in the order of complete transfers, once it's one of them.
    pub stored: Option<u64>,
    /// Who's getting it.
    pub claim: Option<Claim>,
    /// Set once it's over.
    pub end: Option<End>,
}

/// Prekeys that one device published for another, as it signed them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prekeys {
    /// The signed batch.
    pub signed: Vec<u8>,
    /// When it was made, as the device claims.
    pub time: u64,
    /// How many keys it has.
    pub keys: u64,
    /// Whether the other device got it already.
    pub fetched: bool,
}

/// The two sorts of batches. The relay keeps the newest of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrekeyKind {
    /// Each key works once.
    OneTime,
    /// One key for when the others have run out.
    Fallback,
}

/// Which batch of prekeys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PrekeysOf {
    /// The identity of both devices.
    pub identity: EntryHash,
    /// The device that made it, and receives.
    pub from: DeviceId,
    /// The device that sends with it.
    pub sender: DeviceId,
    /// Which sort.
    pub kind: PrekeyKind,
}

/// Who brings pushes to a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Service {
    /// To iPhones.
    Apple,
    /// To phones with Android.
    Google,
}

impl Service {
    /// Its name for the operator.
    pub fn name(self) -> &'static str {
        match self {
            Self::Apple => "apple",
            Self::Google => "google",
        }
    }
}

/// What a service needs to reach a device.
#[derive(Clone, PartialEq, Eq)]
pub struct PushToken {
    /// The service.
    pub service: Service,
    /// The bytes that it gave the app.
    pub token: Vec<u8>,
    /// When the app last sent it.
    pub saved_at: u64,
}

/// A device that may have to be told about a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Push {
    /// The transfer.
    pub transfer: TransferId,
    /// Whose device it is.
    pub identity: EntryHash,
    /// The device.
    pub device: DeviceId,
    /// How to reach it.
    pub service: Service,
    /// Not before this time.
    pub due: u64,
    /// How often it didn't work.
    pub tries: u64,
    /// When the service took it. Kept for a while, to count them.
    pub sent_at: Option<u64>,
}

/// A place where one other person can leave files and notes for an identity. What the relay knows of
/// them is the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropBox {
    /// Its name, which follows from the key.
    pub id: DropId,
    /// The identity that made it.
    pub owner: EntryHash,
    /// What the other person signs with.
    pub key: VerifyingKey,
    /// Goes up when a note is left, or a file that was sent here ends.
    pub newest: u64,
    /// When the owner deleted it. It's remembered for a while, to tell the other person's app.
    pub deleted_at: Option<u64>,
}

/// What the relay knows about an encrypted note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    /// Whether the drop's owner left it, or else the other person.
    pub is_owners: bool,
    /// Which device left it, without saying more about it.
    pub slot: NoteSlot,
    /// Higher than that of any note left at the drop before.
    pub number: u64,
    /// Its length.
    pub bytes: u64,
}

/// Keeps the relay's records. Each call either happens as a whole and survives a power loss, or
/// changes nothing.
pub trait RelayStore {
    /// An identity's log. It's needed for every request, and checking one takes long, so keep some
    /// that were checked.
    fn log(&self, identity: EntryHash) -> Result<Option<Arc<IdentityLog>>, StoreError>;

    /// Replaces an identity's log, which must be there already. `recovery` is the hash to find it by.
    fn save_log(&mut self, log: &IdentityLog, recovery: [u8; 32]) -> Result<(), StoreError>;

    /// The identity whose current recovery key has this hash.
    fn identity_with(&self, recovery: [u8; 32]) -> Result<Option<EntryHash>, StoreError>;

    /// Keeps the hash of an invite's code.
    fn add_invite(&mut self, code: [u8; 32], expires_at: u64) -> Result<(), StoreError>;

    /// Whether an invite is there and valid.
    fn has_invite(&self, code: [u8; 32], now: u64) -> Result<bool, StoreError>;

    /// Uses up an invite and adds an identity, both or neither. Returns whether the invite was
    /// there and valid.
    fn register(&mut self, code: [u8; 32], now: u64, log: &IdentityLog, recovery: [u8; 32]) -> Result<bool, StoreError>;

    /// Forgets an identity and everything about it: its log, prekeys, tokens, people, drops and notes, and
    /// its transfers, which it returns.
    fn remove_identity(&mut self, identity: EntryHash) -> Result<Vec<TransferId>, StoreError>;

    /// Makes sure that nobody can read what [`RelayStore::remove_identity`] removed, by looking at the disk.
    fn overwrite_removed(&mut self) -> Result<(), StoreError>;

    /// One transfer, over or not.
    fn transfer(&self, id: TransferId) -> Result<Option<Transfer>, StoreError>;

    /// Every transfer that isn't over.
    fn open_transfers(&self) -> Result<Vec<Transfer>, StoreError>;

    /// The transfers from people to this identity that were answered after this time. The last ones
    /// first, and at most this many.
    fn answered_from_people(&self, identity: EntryHash, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError>;

    /// The same for transfers to any device of this identity.
    fn answered_for_any(&self, identity: EntryHash, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError>;

    /// How many transfers of this sender, whether a device or a drop, are over and not forgotten yet.
    fn ended_of(&self, sender: Sender) -> Result<u64, StoreError>;

    /// Forgets a transfer at once.
    fn forget_transfer(&mut self, id: TransferId) -> Result<(), StoreError>;

    /// Adds or replaces a transfer.
    fn save_transfer(&mut self, transfer: &Transfer) -> Result<(), StoreError>;

    /// A number larger than any before.
    fn next_number(&mut self) -> Result<u64, StoreError>;

    /// Forgets transfers that ended before `ended`, if their own time was up before `now`, drops
    /// that were deleted before `ended`, and invites that no longer work.
    fn forget(&mut self, ended: u64, now: u64) -> Result<(), StoreError>;

    /// Keeps a batch from one device for another, instead of the one before. Both belong to this
    /// identity. Another identity can claim to have the same devices, so keep the two apart.
    fn save_prekeys(&mut self, whose: &PrekeysOf, prekeys: &Prekeys) -> Result<(), StoreError>;

    /// The batch from one device for another.
    fn prekeys(&self, whose: &PrekeysOf) -> Result<Option<Prekeys>, StoreError>;

    /// Deletes all batches from or for a device of this identity.
    fn remove_prekeys(&mut self, identity: EntryHash, device: DeviceId) -> Result<(), StoreError>;

    /// Keeps a device's token instead of the one before. As with prekeys, another identity can claim
    /// to have the same device.
    fn save_push_token(&mut self, identity: EntryHash, device: DeviceId, token: &PushToken) -> Result<(), StoreError>;

    /// A device's token.
    fn push_token(&self, identity: EntryHash, device: DeviceId) -> Result<Option<PushToken>, StoreError>;

    /// Deletes a device's token, if there is one.
    fn remove_push_token(&mut self, identity: EntryHash, device: DeviceId) -> Result<(), StoreError>;

    /// Adds or replaces the push for this transfer and device. The transfer must be there.
    fn save_push(&mut self, push: &Push) -> Result<(), StoreError>;

    /// The push for this transfer and device, sent or not.
    fn push(&self, transfer: TransferId, device: DeviceId) -> Result<Option<Push>, StoreError>;

    /// The one that's due first, of those for this service that weren't sent.
    fn next_push(&self, service: Service) -> Result<Option<Push>, StoreError>;

    /// How many were sent to a device after this time.
    fn pushes_sent(&self, identity: EntryHash, device: DeviceId, after: u64) -> Result<u64, StoreError>;

    /// For how many of this sender's transfers, apart from one, a push was sent after this time.
    fn transfers_pushed(&self, sender: Sender, except: TransferId, after: u64) -> Result<u64, StoreError>;

    /// Deletes a push, if there is one.
    fn remove_push(&mut self, transfer: TransferId, device: DeviceId) -> Result<(), StoreError>;

    /// Forgets tokens that were saved before `saved`, and pushes that were sent before `sent`.
    fn forget_pushes(&mut self, saved: u64, sent: u64) -> Result<(), StoreError>;

    /// The SHA-256 of an identity's encrypted list of people, if it has one.
    fn people_hash(&self, identity: EntryHash) -> Result<Option<[u8; 32]>, StoreError>;

    /// An identity's encrypted list of people.
    fn people(&self, identity: EntryHash) -> Result<Option<Vec<u8>>, StoreError>;

    /// Keeps a list, which has this hash, instead of the one before.
    fn save_people(&mut self, identity: EntryHash, hash: [u8; 32], list: &[u8]) -> Result<(), StoreError>;

    /// A drop, deleted or not.
    fn drop_box(&self, id: DropId) -> Result<Option<DropBox>, StoreError>;

    /// Every drop of an identity that isn't deleted, in order of their IDs.
    fn drops_of(&self, identity: EntryHash) -> Result<Vec<DropBox>, StoreError>;

    /// Adds or replaces a drop. If it's now deleted, its notes go as well.
    fn save_drop(&mut self, drop: &DropBox) -> Result<(), StoreError>;

    /// The notes at a drop from both sides, in order of their slots.
    fn notes(&self, drop: DropId) -> Result<Vec<Note>, StoreError>;

    /// How much the notes take at each drop that has some, and whose drop it is.
    fn note_bytes(&self) -> Result<Vec<(EntryHash, DropId, u64)>, StoreError>;

    /// The encrypted note that one side left in this slot.
    fn note(&self, drop: DropId, is_owners: bool, slot: NoteSlot) -> Result<Option<Vec<u8>>, StoreError>;

    /// Keeps a note instead of the one before in its slot. Its number is now the drop's newest.
    fn save_note(&mut self, drop: DropId, note: &Note, sealed: &[u8]) -> Result<(), StoreError>;
}

/// Keeps the parts. Writing and reading them is up to the adapters, as they're too large to pass
/// through here.
pub trait PartStore {
    /// How much room there is.
    fn free_bytes(&self) -> Result<u64, StoreError>;

    /// Whether a part is there with its full length.
    fn has(&self, transfer: TransferId, part: &Part) -> Result<bool, StoreError>;

    /// Deletes a transfer's parts, if there are any.
    fn remove(&mut self, transfer: TransferId) -> Result<(), StoreError>;

    /// The transfers that have parts, or once had some.
    fn transfers(&self) -> Result<Vec<TransferId>, StoreError>;
}
