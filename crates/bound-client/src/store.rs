use alloc::{string::String, vec::Vec};

use bound_domain::{Change, DeviceId, DeviceName, DropId, EntryHash, IdentityLog, MergeOutcome, Number, PrekeyId, TransferId, TransferState};
use bound_wire::{LogHead, NoteSlot, PrekeysLeft, Settled, decode_log, encode_log};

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

    /// Only the hash of the newest entry.
    fn head(&self) -> Result<Option<EntryHash>, StoreError> {
        Ok(self.load()?.map(|saved| saved.head))
    }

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

/// Remembers since when this device knows of each removal of an own device.
pub trait RemovalStore {
    /// Each entry that removed a device, and the time in seconds since 1970.
    fn removals_learned(&self) -> Result<Vec<(EntryHash, u64)>, StoreError>;

    /// Notes these. If there's an earlier time for one, that stays.
    fn note_removals_learned(&mut self, removals: &[(EntryHash, u64)]) -> Result<(), StoreError>;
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

/// Who is on the other side of a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Other {
    /// Another of the owner's devices.
    Device(DeviceId),
    /// Another person.
    Person {
        /// Their identity.
        person: EntryHash,
        /// Which of their devices sends it. `None` if it goes to them, as any of their devices may take it.
        device: Option<DeviceId>,
    },
    /// The owner's other devices, one of which takes it.
    Any {
        /// Which of them sends it. `None` if this device does.
        device: Option<DeviceId>,
    },
}

impl Other {
    /// The owner's device on the other side. `None` for a person, and for a file that goes to any device.
    pub fn device(self) -> Option<DeviceId> {
        match self {
            Self::Device(device) => Some(device),
            Self::Any { device } => device,
            Self::Person { .. } => None,
        }
    }

    /// The person, unless it's one of the owner's devices.
    pub fn person(self) -> Option<EntryHash> {
        match self {
            Self::Device(_) | Self::Any { .. } => None,
            Self::Person { person, .. } => Some(person),
        }
    }

    /// Whether it's for any of the owner's devices.
    pub fn is_any(self) -> bool {
        matches!(self, Self::Any { .. })
    }

    /// Whether one of several devices takes the file, so that each has to hear what the others did.
    pub fn has_several(self) -> bool {
        !matches!(self, Self::Device(_))
    }
}

/// A transfer as its owner sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// Names it. One device could give a transfer the name of another's, so the direction and the
    /// other device count too.
    pub id: TransferId,
    /// Whether this device sends it.
    pub direction: Direction,
    /// Who is on the other side.
    pub other: Other,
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
    /// Whether the file went to another of the owner's devices first.
    pub is_taken: bool,
}

/// The drop that a file for a person is for, and the relay where it is or was, encrypted with an owner
/// secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentTo {
    /// The number of the owner secret.
    pub secret: usize,
    /// The encrypted drop.
    pub sealed: Vec<u8>,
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

    /// Notes whether a file that this device could receive went to another of the owner's devices.
    fn note_taken(&mut self, id: TransferId, is_taken: bool) -> Result<(), StoreError>;

    /// Keeps the drop that a file for a person is for, instead of any before.
    fn note_sent_to(&mut self, id: TransferId, to: &SentTo) -> Result<(), StoreError>;

    /// That drop. `None` if it was never noted, or the transfer was forgotten.
    fn sent_to(&self, id: TransferId) -> Result<Option<SentTo>, StoreError>;

    /// Notes what another of the owner's devices did with a file that this one could receive too, instead
    /// of what was noted before.
    fn note_settled(&mut self, settled: &Settled) -> Result<(), StoreError>;

    /// All of those whose transfers aren't forgotten.
    fn settled(&self) -> Result<Vec<Settled>, StoreError>;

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

/// The list of people as a store keeps it: encrypted, like the copies that go to the owner's other
/// devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPeople {
    /// The number of the owner secret it's encrypted with.
    pub secret: usize,
    /// The encrypted list.
    pub sealed: Vec<u8>,
    /// Whether the owner still has to look through it.
    pub check: PeopleCheck,
}

/// Whether the owner has to look through the people after a recovery. The list that a relay has may be
/// an old one, and nothing shows that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeopleCheck {
    /// Nothing to ask, or it's answered.
    #[default]
    Done,
    /// This device came with the recovery key, and no relay has given it earlier people yet.
    Due,
    /// The owner hasn't answered. Nothing goes to people or comes from them until then.
    Open,
}

/// What's remembered of the last note from one of a person's devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastNote {
    /// The device that wrote it.
    pub device: DeviceId,
    /// The device's number for it. Older notes are ignored.
    pub number: u64,
    /// When it was written, in seconds since 1970, as that device claims.
    pub time: u64,
    /// When it was read, in seconds since 1970.
    pub read_at: u64,
    /// What the person was called.
    pub name: DeviceName,
    /// The newest entry of this owner's log that the device had.
    pub seen_log: LogHead,
    /// The newest nearby key from this owner that the device had.
    pub seen_nearby: Option<Number>,
}

/// The private half of a prekey that this device made for a person, encrypted with an owner secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedPrekey {
    /// The prekey's name.
    pub id: PrekeyId,
    /// The person's device that may use it, or `None` for a fallback, which all of them may.
    pub sender: Option<DeviceId>,
    /// When it was made, in seconds since 1970.
    pub time: u64,
    /// The number of the owner secret.
    pub secret: usize,
    /// The encrypted key.
    pub sealed: Vec<u8>,
}

/// What this device and a person's told each other, apart from what's in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonChange {
    /// The person.
    pub person: EntryHash,
    /// The note that arrived, if one did, and the prekeys in it for this device.
    pub heard: Option<(LastNote, Option<PrekeyBatch>)>,
    /// The number of this device's newest note to them.
    pub sent: u64,
    /// The prekeys that this device's note brought them.
    pub own_prekeys: Vec<SealedPrekey>,
}

/// The people that a device knows were removed, with the number of each removal.
pub type Removals = Vec<(EntryHash, Number)>;

/// What this device knows of a drop at a relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropAtRelay {
    /// The drop.
    pub drop: DropId,
    /// Who was given it, or whose it is.
    pub person: EntryHash,
    /// Whether this device's owner made it.
    pub is_own: bool,
    /// The SHA-256 of the relay's address.
    pub relay: [u8; 32],
    /// Where this device leaves its notes.
    pub slot: NoteSlot,
    /// Stands for what its last note there says, if it left one.
    pub said: Option<[u8; 32]>,
    /// The number of the newest note that was read there.
    pub read: u64,
    /// When the relay last answered about this drop, in seconds since 1970. For an own one, when it was
    /// made or its making was repeated.
    pub time: u64,
    /// Whether the relay said that it's deleted.
    pub is_gone: bool,
}

/// The list of people at the owner's relay, as this device last saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListAtRelay {
    /// The SHA-256 of the encrypted list.
    pub hash: [u8; 32],
    /// Stands for what's in it.
    pub digest: [u8; 32],
}

/// Keeps the list of people, and what only this device has to know about each. Several processes may
/// use it at once.
pub trait PeopleStore {
    /// The list and its version, or `None` before anything was saved.
    fn people(&self) -> Result<Option<(u64, SavedPeople)>, StoreError>;

    /// Only the version of the list, which changes with every change to anybody.
    fn people_version(&self) -> Result<Option<u64>, StoreError>;

    /// Replaces the list, if its version is still `expected`, and returns the new version. In the
    /// same step it takes in `change`, and forgets everything else about the people in `removed`,
    /// also what their devices made for this one. Otherwise it changes nothing and returns
    /// [`StoreError::Changed`].
    fn save_people(
        &mut self,
        expected: Option<u64>,
        people: &SavedPeople,
        removed: &[EntryHash],
        change: Option<&PersonChange>,
    ) -> Result<u64, StoreError>;

    /// The last note from each of a person's devices, in order of their IDs.
    fn last_notes(&self, person: EntryHash) -> Result<Vec<LastNote>, StoreError>;

    /// The number of this device's newest note to each person. It outlives a removal, because the
    /// other side ignores older ones.
    fn notes_sent(&self) -> Result<Vec<(EntryHash, u64)>, StoreError>;

    /// The private half of a prekey that was made for this person.
    fn person_prekey(&self, person: EntryHash, id: PrekeyId) -> Result<Option<SealedPrekey>, StoreError>;

    /// The private halves of every prekey that was made for this person, in any order.
    fn person_prekeys(&self, person: EntryHash) -> Result<Vec<SealedPrekey>, StoreError>;

    /// Destroys a prekey that has done its work, unless it's a fallback.
    fn destroy_person_prekey(&mut self, person: EntryHash, id: PrekeyId) -> Result<(), StoreError>;

    /// Destroys every one-time prekey that was made before `one_time`, and every fallback that a newer one
    /// for the same person replaced before `replaced`.
    fn destroy_old_person_prekeys(&mut self, one_time: u64, replaced: u64) -> Result<(), StoreError>;

    /// Every drop that this device uses at a relay, in order of their IDs.
    fn drops_at_relays(&self) -> Result<Vec<DropAtRelay>, StoreError>;

    /// Notes one, instead of what was known of it.
    fn note_drop(&mut self, drop: &DropAtRelay) -> Result<(), StoreError>;

    /// Forgets one.
    fn forget_drop(&mut self, drop: DropId) -> Result<(), StoreError>;

    /// The list at the owner's relay, if this device has seen it.
    fn list_at_relay(&self) -> Result<Option<ListAtRelay>, StoreError>;

    /// Notes the list at the owner's relay.
    fn note_list_at_relay(&mut self, list: &ListAtRelay) -> Result<(), StoreError>;

    /// When everything was last read that people had left at the owner's relay, in seconds since 1970.
    fn people_read_at(&self) -> Result<Option<u64>, StoreError>;

    /// Notes that everything was read.
    fn note_people_read(&mut self, time: u64) -> Result<(), StoreError>;

    /// The removals that each of the owner's other devices knew of when it last sent its list.
    fn known_removals(&self) -> Result<Vec<(DeviceId, Removals)>, StoreError>;

    /// Notes which removals one of the owner's other devices knows of.
    fn note_known_removals(&mut self, device: DeviceId, removals: &Removals) -> Result<(), StoreError>;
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

/// How long an owner secret still counts nearby after this device learned of the removal that replaced it.
const OLD_SECRET_LASTS: u64 = 90 * 24 * 60 * 60;

/// Since when this device knows that each of the owner's secrets was replaced, oldest first. Notes what's
/// new. Call it whenever the log was loaded or saved.
///
/// Only this device's clock counts, as a thief could sign a removal with any time. If the clock was ahead
/// back then, the time is put right here. A device that joined after a removal takes the time in the entry
/// instead, if that's earlier, or every new device would let old secrets count again.
pub fn secrets_replaced(store: &mut impl RemovalStore, log: &IdentityLog, me: DeviceId, now: u64) -> Result<Vec<u64>, StoreError> {
    let known = store.removals_learned()?;
    let is_joining = |change: &Change| matches!(change, Change::Enroll { device, .. } if device.id() == me);
    let joined = log.entries().iter().position(|entry| is_joining(&entry.content().change)).unwrap_or_default();
    let (mut times, mut new) = (Vec::new(), Vec::new());
    for (at, entry) in log.entries().iter().enumerate().filter(|(_, entry)| matches!(entry.content().change, Change::Revoke { .. })) {
        let before = known.iter().find(|(hash, _)| *hash == entry.hash()).map(|(_, time)| *time);
        let time = match before {
            None if at < joined => now.min(entry.content().claimed_time),
            None => now,
            Some(time) => time.min(now),
        };
        if before != Some(time) {
            new.push((entry.hash(), time));
        }
        times.push(time);
    }
    if !new.is_empty() {
        // If that fails, such as on a full disk, it's noted the next time.
        let _ = store.note_removals_learned(&new);
    }
    Ok(times)
}

/// The first of the owner's secrets that still counts nearby, given what [`secrets_replaced`] returned.
/// The newest always does.
pub fn oldest_secret(replaced: &[u64], now: u64) -> usize {
    replaced.iter().rposition(|time| now.saturating_sub(*time) >= OLD_SECRET_LASTS).map_or(0, |last| last + 1)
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
