//! Files on their way to and from the owner's other devices and people.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use bound_client::{
    AtRelay, CannotSend, Direction, DropKey, FOLDER_MEDIA_TYPE, Fate, FileInfo, Keeper, Offer, Opened, Other, PREKEY_KEPT, PREKEY_SECONDS,
    PeopleStore, Prekey, PrekeyStore, Sealing, Settled, Transfer, TransferStore, decode_offer, decode_offer_for_any, decode_person_offer,
    encode_offer,
};
use bound_domain::{DeviceId, DropId, EntryHash, IdentityLog, Outcome, Problem, TransferId, TransferState};
use bound_store::{CannotPack, FileError, FoundFolder, PartialFile, SavedAs, part_of, parts_folder};

use crate::{
    BoundError, BoundStore, DeviceSigner, Elsewhere, Identity, RelayRefusal, SealedFileKey,
    given::Given,
    hardware::{self, sign},
    nearby::unix_now,
    people::read_id,
    people_nearby::{Known, load, version},
    relay_visits::Visits,
    rng,
};

/// How many files from one person can wait for the owner's answer. More are ignored.
const MAX_WAITING: usize = 50;

/// Why a file wasn't saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TransferProblem {
    /// The receiving device no longer has the key for it. Sending the original again helps.
    CannotOpen,
    /// The file was damaged on the way or while it waited.
    Damaged,
    /// The receiving device's disk is full.
    NoSpace,
}

/// Where a transfer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TransferStatus {
    /// Sending: it hasn't arrived yet. Receiving: the owner hasn't answered yet.
    Waiting,
    /// Receiving: the owner wants it, and it isn't here yet.
    Accepted,
    /// The receiving device checked and saved it.
    Delivered,
    /// The receiving device's owner didn't want it.
    Declined,
    /// Time ran out.
    Expired,
    /// The sender stopped it.
    Cancelled,
    /// Something went wrong.
    Failed {
        /// What.
        problem: TransferProblem,
    },
}

/// What the owner's relay has of a transfer that this device sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RelayCopy {
    /// Nothing.
    Nothing,
    /// Some of it. If the transfer was cancelled, the relay hasn't heard of that yet.
    Something,
    /// Everything, so this device can go offline.
    Everything,
    /// It's over there, and the relay takes nothing more of it.
    Over,
}

/// A transfer, as the app shows it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TransferInfo {
    /// Its ID, 16 bytes.
    pub id: Vec<u8>,
    /// Whether this device sends it.
    pub is_sending: bool,
    /// The device on the other side. For a file from a person, which of their devices sent it, and for one
    /// to a person, empty. Don't show either. Also empty for one that this device sends to any other.
    pub device: Vec<u8>,
    /// The file's or folder's name, safe to show and to save under.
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
    pub status: TransferStatus,
    /// What the relay has of it, if this device sends it.
    pub relay_copy: RelayCopy,
    /// Where a small JPEG of it is, if there's one. The other device made it, so it may be anything.
    /// Never set for a file from a person.
    pub thumbnail: Option<String>,
    /// The person on the other side, if it isn't one of the owner's devices. Show their name.
    #[uniffi(default = None)]
    pub person: Option<Vec<u8>>,
    /// The same as `thumbnail`, for a file from a person. Don't even read it before the owner taps
    /// "Show preview".
    #[uniffi(default = None)]
    pub preview: Option<String>,
    /// Whether another of the owner's devices accepted a file first that both could take, while its status
    /// here is still `Waiting` or `Accepted`. If that device doesn't finish, the file can be offered again, and
    /// then this is `false`.
    #[uniffi(default = false)]
    pub is_taken: bool,
    /// What another of the owner's devices did with a file that both could take, if this one knows: "Being
    /// saved on My Mac". Once that one saved or declined it, the status here is `Cancelled`, unless this
    /// device had dealt with it as well. Also for a file that this device sends to any other: "Saved on My
    /// Mac".
    #[uniffi(default = None)]
    pub elsewhere: Option<Elsewhere>,
    /// Why the relay doesn't have it, while its status is `Waiting`. It still goes directly. Only for a file
    /// to a person or to any device.
    #[uniffi(default = None)]
    pub refusal: Option<RelayRefusal>,
    /// Whether it's a folder between the owner's own devices, which `unpack_folder` is for. Its size is
    /// that of the packed one.
    #[uniffi(default = false)]
    pub is_folder: bool,
    /// Whether it's for any of the owner's devices. Every one of them asks, and one takes it.
    #[uniffi(default = false)]
    pub is_for_any: bool,
    /// While this device sends it to any other: those that can open it. One that was added later can't, and
    /// neither can one that had left no keys here.
    #[uniffi(default = [])]
    pub openers: Vec<Vec<u8>>,
}

/// A file to send.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FileToSend {
    /// Where it is. It's only read.
    pub path: String,
    /// The name to give it.
    pub name: String,
    /// Its media type, such as `image/heic`.
    pub media_type: String,
    /// A small JPEG of it, up to 64 KiB.
    pub thumbnail: Option<Vec<u8>>,
    /// When to give up, in seconds since 1970.
    pub expires_at: u64,
}

/// A folder that the owner picked, or an app or anything else that the system keeps as a folder.
#[derive(Debug, uniffi::Object)]
pub struct FolderToSend {
    path: PathBuf,
    name: String,
    found: FoundFolder,
}

/// What the owner reads about a folder before sending it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FolderInfo {
    /// Its name, as it will arrive.
    pub name: String,
    /// How many files are in it.
    pub files: u64,
    /// How long it is once it's packed.
    pub size: u64,
    /// How many things won't be sent: links that lead outside, and what isn't a file.
    pub left_out: u64,
}

#[uniffi::export]
impl FolderToSend {
    /// Looks through a folder. That can take a while, so call it off the main thread. Fails with
    /// `TooManyItems`, `PathTooLong` or `Unreadable`.
    #[uniffi::constructor]
    pub fn find(path: &str) -> Result<Arc<Self>, BoundError> {
        let path = PathBuf::from(path);
        let name = bound_client::safe_file_name(&path.file_name().ok_or(BoundError::Invalid)?.to_string_lossy());
        let found = FoundFolder::look(&path, &name)?;
        Ok(Arc::new(Self { path, name, found }))
    }

    /// What's in it.
    pub fn info(&self) -> FolderInfo {
        let (files, left_out) = (self.found.files() as u64, self.found.left_out() as u64);
        FolderInfo { name: self.name.clone(), files, size: self.found.bytes(), left_out }
    }
}

impl From<CannotPack> for BoundError {
    fn from(error: CannotPack) -> Self {
        match error {
            CannotPack::TooManyItems => Self::TooManyItems,
            CannotPack::PathTooLong => Self::PathTooLong,
            CannotPack::Unreadable => Self::Unreadable,
        }
    }
}

/// Hears how far encrypting a file is.
#[uniffi::export(with_foreign)]
pub trait SealingProgress: Send + Sync {
    /// This many bytes are done. Returns whether to go on.
    fn sealed(&self, bytes: u64) -> bool;
}

/// A prekey that has done its work. Destroy its private half, unless it's a fallback, then call
/// `prekey_destroyed`.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SpentPrekey {
    /// The transfer it was for.
    pub transfer: Vec<u8>,
    /// The device that used it.
    pub sender: Vec<u8>,
    /// Its ID, as `find_prekey` takes it.
    pub prekey: Vec<u8>,
}

/// How much longer a file that the owner wants is kept once its time has run out: one whose parts are
/// here and only have to be put together, and one that's checked and only has to be put in its place.
const PARTS_SECONDS: u64 = 24 * 60 * 60;
const CHECKED_SECONDS: u64 = 30 * 24 * 60 * 60;

/// A file without a record is only deleted when it's this old, since another process may be making it.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 60 * 60);

/// Devices that are getting files, by [who said so](crate::settled).
type Claims = BTreeMap<u64, BTreeMap<TransferId, DeviceId>>;

/// Which files may go through relays now, for a network where that costs something. For apps in Rust: on an iPhone,
/// the system itself holds files back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayLimit {
    /// How large they may be. Without it, none may go.
    pub most: Option<u64>,
    /// Larger ones that may go all the same.
    pub except: BTreeSet<Vec<u8>>,
}

impl RelayLimit {
    /// Whether a file of this size has to wait.
    pub fn holds(&self, transfer: &[u8], size: u64) -> bool {
        self.most.is_none_or(|most| size > most && !self.except.contains(transfer))
    }
}

/// Every transfer that this device knows. Its methods can take long, so call them off the main thread.
#[derive(uniffi::Object)]
pub struct Transfers {
    pub(crate) store: Arc<BoundStore>,
    outbox: PathBuf,
    arriving: PathBuf,
    thumbnails: PathBuf,
    /// Arriving files that a connection has claimed, and those that one left halfway. Checking what's
    /// there of a large file takes long, so that's only done once.
    claims: Mutex<BTreeMap<TransferId, Option<PartialFile>>>,
    /// When prekeys were last made for a device because the relay asked. Not kept by a connection,
    /// or a relay could have more made by ending it.
    pub(crate) topped_up: Mutex<BTreeMap<DeviceId, u64>>,
    /// Which devices took the files that this one sends, where several could.
    given: Mutex<Given>,
    /// Goes up when something happens to a file that several devices could take, so that connections tell the
    /// others.
    pub(crate) changes: AtomicU64,
    /// How often the owner tried a file again.
    pub(crate) retries: AtomicU64,
    /// Which of the owner's other devices are getting which files, by who said so.
    claimed_elsewhere: Mutex<Claims>,
    /// What this process knows of other people's relays.
    pub(crate) visits: Mutex<Visits>,
    /// The people as they were saved last, and the owner's log that they were checked against. Checking
    /// everybody's log again for every message would take too long.
    known: Mutex<Option<(EntryHash, Arc<Known>)>>,
    /// What may go through relays now. `None` if everything may.
    limit: Mutex<Option<RelayLimit>>,
}

#[uniffi::export]
impl Transfers {
    /// Keeps files that wait in this folder, which must exist.
    #[uniffi::constructor]
    pub fn new(store: Arc<BoundStore>, folder: &str) -> Result<Arc<Self>, BoundError> {
        let folder = Path::new(folder);
        let new = Self {
            store,
            outbox: folder.join("Outbox"),
            arriving: folder.join("Arriving"),
            thumbnails: folder.join("Thumbnails"),
            claims: Mutex::default(),
            topped_up: Mutex::default(),
            given: Mutex::default(),
            changes: AtomicU64::default(),
            retries: AtomicU64::default(),
            claimed_elsewhere: Mutex::default(),
            visits: Mutex::default(),
            known: Mutex::default(),
            limit: Mutex::default(),
        };
        for folder in [&new.outbox, &new.arriving, &new.thumbnails] {
            fs::create_dir_all(folder).map_err(FileError::from)?;
        }
        new.delete_leftovers()?;
        Ok(Arc::new(new))
    }

    /// Every transfer, newest first. Those whose time has run out are ended first, except for one
    /// that's arriving now.
    ///
    /// Without a relay, this also forgets what one had. It deletes every file to or from somebody who was
    /// removed, and what came from a device that a person removed and isn't saved yet. If a removed
    /// person's relay still has a file, `relays_to_ask` names it once more, to delete it there.
    pub fn list(&self, identity: &Identity, now: u64) -> Result<Vec<TransferInfo>, BoundError> {
        if self.store.lock().transfers()?.iter().any(|transfer| transfer.other.person().is_some()) {
            self.forget_removed(&identity.reader())?;
        }
        let all = self.store.lock().transfers()?;
        // Nobody can get anything from a relay that the owner has removed, or tell it anything.
        if identity.relay().is_none() {
            let is_at_own = |transfer: &&Transfer| transfer.direction == Direction::Receiving || transfer.other.person().is_none();
            for transfer in all.iter().filter(|transfer| transfer.at_relay != AtRelay::Nothing).filter(is_at_own) {
                self.store.lock().note_at_relay(transfer.direction, transfer.id, AtRelay::Nothing)?;
            }
        }
        for transfer in &all {
            let is_arriving = transfer.direction == Direction::Receiving && self.is_claimed(transfer.id);
            if transfer.state.needs_file() && !is_arriving && self.has_expired(transfer, now) {
                self.end(transfer, TransferState::Expired, None)?;
            }
        }
        let elsewhere = self.elsewhere()?;
        let mut all = self.store.lock().transfers()?;
        if all.iter().any(|transfer| transfer.other.person().is_some()) {
            let known = self.known(&identity.reader())?;
            all.retain(|transfer| transfer.other.person().is_none_or(|person| known.added.contains(&person)));
        }
        Ok(all.into_iter().map(|transfer| self.describe(transfer, &elsewhere)).collect())
    }

    /// A file that another device sent, without looking through the whole list. For the process that
    /// shows a notification about it.
    pub fn received(&self, id: Vec<u8>) -> Result<Option<TransferInfo>, BoundError> {
        let id = TransferId(id.try_into().map_err(|_| BoundError::Invalid)?);
        let transfer = self.store.lock().transfer(Direction::Receiving, id)?;
        let elsewhere = self.elsewhere()?;
        Ok(transfer.map(|transfer| self.describe(transfer, &elsewhere)))
    }

    /// Encrypts a file for one of the owner's other devices, and puts it in the outbox.
    ///
    /// Fails with `NoPrekeys` if this device was never connected to the other, with `NotAllowed` if
    /// the devices may not send to each other, and with `Changed` if the file changed meanwhile.
    pub fn send(
        &self,
        identity: &Identity,
        device: Vec<u8>,
        file: FileToSend,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
    ) -> Result<TransferInfo, BoundError> {
        let other = DeviceId(device.try_into().map_err(|_| BoundError::Invalid)?);
        let expires_at = file.expires_at;
        let start = |info| self.for_device(identity, other, info, expires_at, now);
        self.seal(Other::Device(other), file, None, now, signer, progress, start)
    }

    /// Packs and encrypts a folder for one of the owner's other devices, and puts it in the outbox. There's no
    /// copy of it that isn't encrypted.
    ///
    /// Fails like `send`, with `Changed` also if anything in it came, went or changed meanwhile, or if more is
    /// left out now than `folder` said, and with `Unreadable`.
    #[expect(clippy::too_many_arguments, reason = "they're those of `send`")]
    pub fn send_folder(
        &self,
        identity: &Identity,
        device: Vec<u8>,
        folder: Arc<FolderToSend>,
        expires_at: u64,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
    ) -> Result<TransferInfo, BoundError> {
        let other = DeviceId(device.try_into().map_err(|_| BoundError::Invalid)?);
        let (found, file) = look_again(&folder, expires_at)?;
        self.seal(Other::Device(other), file, Some(&found), now, signer, progress, |info| self.for_device(identity, other, info, expires_at, now))
    }

    /// Encrypts a file for all of the owner's other devices, so that any of them can take it, and puts it in
    /// the outbox. Each asks the owner, whatever it saves by itself, and only one gets it. Devices that may
    /// not receive or have left no keys here are left out, and so are those that are added later.
    ///
    /// Call `update_transfers` on every connection to an own device and to the owner's relay afterwards. If
    /// the relay is too old for such files, `TransferInfo::refusal` says so.
    ///
    /// Fails with `NoPrekeys` if no device has left a key: "Not sent, no device nearby". Fails with
    /// `NotAllowed` if this device may not send, if no other may receive, or during a conflict.
    pub fn send_to_any(
        &self,
        identity: &Identity,
        file: FileToSend,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
    ) -> Result<TransferInfo, BoundError> {
        let expires_at = file.expires_at;
        self.seal(Other::Any { device: None }, file, None, now, signer, progress, |info| self.for_any(identity, info, expires_at, now))
    }

    /// Packs and encrypts a folder like `send_folder`, for all of the owner's other devices like
    /// `send_to_any`.
    pub fn send_folder_to_any(
        &self,
        identity: &Identity,
        folder: Arc<FolderToSend>,
        expires_at: u64,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
    ) -> Result<TransferInfo, BoundError> {
        let (found, file) = look_again(&folder, expires_at)?;
        self.seal(Other::Any { device: None }, file, Some(&found), now, signer, progress, |info| self.for_any(identity, info, expires_at, now))
    }

    /// Encrypts a file for a person, so that any of their devices can take it, and puts it in the outbox.
    /// Connections with them offer it after `update_transfers`, and `relays_to_ask` then names their relay.
    /// If `PersonInfo::relay` is `None` and they aren't near, say so before calling this: the file waits
    /// here until they are, until they have a relay, or until it expires.
    ///
    /// Fails with `NotAllowed` if the person was removed, if their status isn't `Ready`, or if this device
    /// may not send, and with `NoPrekeys` if none of their devices has left a key: "Not sent, waiting for
    /// Sam's devices". Try again after `ReadyWithPerson`, or after `PeopleChanged` from a relay.
    pub fn send_to_person(
        &self,
        identity: &Identity,
        person: Vec<u8>,
        file: FileToSend,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
    ) -> Result<TransferInfo, BoundError> {
        let person = read_id(person)?;
        if identity.conflicting.is_some() {
            return Err(BoundError::NotAllowed);
        }
        let known = self.known(&identity.reader())?;
        let to = known.reachable.get(&person).ok_or(BoundError::NotAllowed)?;
        let log = to.log.as_ref().ok_or(BoundError::NoPrekeys)?;
        let expires_at = file.expires_at;
        let start = |info| {
            let mut prekeys = BTreeMap::new();
            for (device, _) in log.devices().filter(|(_, record)| record.active && record.policy.may_receive) {
                let fallback =
                    || to.details.their_fallbacks.iter().find(|one| one.fallback.device == *device).map(|one| Prekey(one.fallback.key.clone()));
                let one_time = self.store.lock().take_prekey(*device, now.saturating_sub(PREKEY_SECONDS))?;
                prekeys.extend(one_time.or_else(fallback).map(|prekey| (*device, prekey)));
            }
            let drop = DropKey::new(&to.details.their_drop.seed).id()?;
            Sealing::for_person(&identity.log, identity.me, (drop, log), &prekeys, info, expires_at, &mut rng()).map_err(no_prekeys)
        };
        let sent = self.seal(Other::Person { person, device: None }, file, None, now, signer, progress, start)?;
        // Their relay only takes it with this drop's key, also once they have another.
        let id = TransferId(sent.id.as_slice().try_into().map_err(|_| BoundError::Damaged)?);
        let sent_to = identity.reader().seal_sent_to(id, &to.details.their_drop, &mut rng())?;
        self.store.lock().note_sent_to(id, &sent_to)?;
        Ok(sent)
    }

    /// Stops sending a file. Fails with `Changed` if it's too late. For one that several devices can take and
    /// that's at a relay, only the connection there finds out, and says `TooLate`.
    pub fn cancel(&self, id: Vec<u8>) -> Result<(), BoundError> {
        self.end(&self.find(Direction::Sending, id)?, TransferState::Cancelled, None)
    }

    /// Sends a file again that failed.
    pub fn retry(&self, id: Vec<u8>) -> Result<(), BoundError> {
        let transfer = self.find(Direction::Sending, id)?;
        self.store.lock().move_transfer(transfer.direction, transfer.id, transfer.state, TransferState::Waiting, None)?;
        self.retries.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// The owner wants this file. If another of their devices has it already, it only comes here if that one
    /// doesn't finish.
    pub fn accept(&self, id: Vec<u8>) -> Result<(), BoundError> {
        let transfer = self.find(Direction::Receiving, id)?;
        Ok(self.store.lock().move_transfer(transfer.direction, transfer.id, transfer.state, TransferState::Accepted, None)?)
    }

    /// The owner doesn't want this file.
    pub fn decline(&self, identity: &Identity, signer: Arc<dyn DeviceSigner>, id: Vec<u8>, now: u64) -> Result<(), BoundError> {
        let transfer = self.find(Direction::Receiving, id)?;
        let offer = self.offer(&transfer)?.ok_or(BoundError::Changed)?;
        let receipt = write_receipt(&offer, identity.me, Outcome::Declined, now, &*signer).ok_or(BoundError::Unavailable)?;
        self.end(&transfer, TransferState::Declined, Some(&receipt))
    }

    /// Forgets a transfer that's over. Fails with `NotAllowed` for one that was cancelled as long as
    /// the relay has something of it, or the other device would still get it. For a person's relay, that
    /// ends when the file expires.
    pub fn forget(&self, id: Vec<u8>, is_sending: bool) -> Result<(), BoundError> {
        let direction = if is_sending { Direction::Sending } else { Direction::Receiving };
        let transfer = self.find(direction, id)?;
        let is_done = transfer.other.person().is_some() && bound_client::has_expired(transfer.expires_at, unix_now());
        if transfer.state == TransferState::Cancelled && has_copy(&transfer) && !is_done {
            return Err(BoundError::NotAllowed);
        }
        if transfer.state.is_over() {
            self.delete_file(direction, transfer.id);
            let _ = fs::remove_file(self.thumbnail(direction, transfer.id));
        }
        Ok(self.store.lock().forget_transfer(direction, transfer.id)?)
    }

    /// Forgets every transfer, finished or not, when this device leaves its identity.
    pub fn forget_all(&self) -> Result<(), BoundError> {
        let all = self.store.lock().transfers()?;
        for transfer in all {
            if !transfer.state.is_over() {
                self.end(&transfer, TransferState::Cancelled, None)?;
            }
            self.delete_file(transfer.direction, transfer.id);
            let _ = fs::remove_file(self.thumbnail(transfer.direction, transfer.id));
            self.store.lock().forget_transfer(transfer.direction, transfer.id)?;
        }
        Ok(())
    }

    /// Prekeys that nothing needs any more. Call after anything changed. Those for people aren't in the
    /// keychain, and this destroys them itself.
    pub fn spent_prekeys(&self, identity: &Identity) -> Result<Vec<SpentPrekey>, BoundError> {
        let until = self.people_read_until(identity)?;
        self.store.lock().destroy_old_person_prekeys(until.saturating_sub(PREKEY_KEPT), until.saturating_sub(PREKEY_SECONDS))?;
        let mut spent = Vec::new();
        // Not in the loop's head, where the lock would last as long as the loop.
        let all = self.store.lock().transfers()?;
        for transfer in all {
            if transfer.direction == Direction::Sending || transfer.state.needs_file() {
                continue;
            }
            let Some(offer) = self.offer(&transfer)? else { continue };
            let Some(sender) = transfer.other.device() else {
                self.destroy_person_prekey(&transfer)?;
                continue;
            };
            if let Some((prekey, _)) = bound_client::wrapped_for(&offer, identity.me) {
                spent.push(SpentPrekey { transfer: transfer.id.0.into(), sender: sender.0.into(), prekey: prekey.0.into() });
            }
        }
        Ok(spent)
    }

    /// The keychain no longer has what `spent_prekeys` named for this transfer.
    pub fn prekey_destroyed(&self, transfer: Vec<u8>) -> Result<(), BoundError> {
        let id = TransferId(transfer.try_into().map_err(|_| BoundError::Invalid)?);
        Ok(self.store.lock().drop_offer(Direction::Receiving, id)?)
    }
}

impl Transfers {
    fn for_device(&self, identity: &Identity, other: DeviceId, info: FileInfo, expires_at: u64, now: u64) -> Result<Sealing, BoundError> {
        let prekey = self.store.lock().take_prekey(other, now.saturating_sub(PREKEY_SECONDS))?.ok_or(BoundError::NoPrekeys)?;
        Ok(Sealing::new(&identity.log, identity.me, other, &prekey, info, expires_at, &mut rng())?)
    }

    fn for_any(&self, identity: &Identity, info: FileInfo, expires_at: u64, now: u64) -> Result<Sealing, BoundError> {
        if identity.conflicting.is_some() {
            return Err(BoundError::NotAllowed);
        }
        let mut prekeys = BTreeMap::new();
        for device in bound_client::any_receivers(&identity.log, identity.me) {
            let prekey = self.store.lock().take_prekey(device, now.saturating_sub(PREKEY_SECONDS))?;
            prekeys.extend(prekey.map(|prekey| (device, prekey)));
        }
        Sealing::for_any(&identity.log, identity.me, &prekeys, info, expires_at, &mut rng()).map_err(no_prekeys)
    }

    /// Encrypts a file, or this folder instead, with what `start` makes, and adds it to the list.
    #[expect(clippy::too_many_arguments, reason = "only passed on")]
    fn seal(
        &self,
        other: Other,
        file: FileToSend,
        folder: Option<&FoundFolder>,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
        start: impl FnOnce(FileInfo) -> Result<Sealing, BoundError>,
    ) -> Result<TransferInfo, BoundError> {
        let FileToSend { path, name, media_type, thumbnail, expires_at } = file;
        let size = match folder {
            Some(folder) => folder.bytes(),
            None => fs::metadata(&path).map_err(FileError::from)?.len(),
        };
        let mut sealing = start(FileInfo { name: name.clone(), media_type: media_type.clone(), size, thumbnail: thumbnail.clone() })?;
        let id = sealing.transfer();
        let sealed = self.file(Direction::Sending, id);
        let progress = |bytes| progress.sealed(bytes);
        let written = match folder {
            Some(folder) => bound_store::seal_folder(folder, &sealed, &mut sealing, progress),
            None => bound_store::seal_file(Path::new(&path), &sealed, &mut sealing, progress),
        };
        written.map_err(|error| match error {
            FileError::Damaged => BoundError::Changed,
            FileError::Unavailable if folder.is_some() => BoundError::Unreadable,
            other => other.into(),
        })?;
        let transfer = Transfer {
            id,
            direction: Direction::Sending,
            other,
            name,
            media_type,
            size,
            created_at: now,
            expires_at,
            state: TransferState::Waiting,
            at_relay: AtRelay::Nothing,
            is_taken: false,
        };
        let finish = || {
            let signature = sign(&*signer, sealing.to_sign()?).ok_or(BoundError::Unavailable)?;
            let offer = sealing.finish(&signature)?;
            let offer = encode_offer(&offer);
            fs::write(part_of(&sealed, 0), &offer).map_err(FileError::from)?;
            Ok(self.store.lock().add_transfer(&transfer, &offer)?)
        };
        // Without its record, nobody would ever delete the file.
        finish().inspect_err(|_: &BoundError| self.delete_file(Direction::Sending, id))?;
        self.keep_thumbnail(&transfer, thumbnail.as_deref());
        Ok(self.describe(transfer, &BTreeMap::new()))
    }

    /// Deletes files that a crash left without a record.
    fn delete_leftovers(&self) -> Result<(), BoundError> {
        let all = self.store.lock().transfers()?;
        for (folder, direction) in [(&self.outbox, Direction::Sending), (&self.arriving, Direction::Receiving)] {
            for file in fs::read_dir(folder).map_err(FileError::from)?.flatten() {
                let name = file.file_name();
                let is_known = all.iter().any(|t| t.direction == direction && name.to_string_lossy().starts_with(&hex(t.id)));
                let changed = file.metadata().and_then(|about| about.modified()).unwrap_or_else(|_| SystemTime::now());
                if !is_known && changed.elapsed().is_ok_and(|age| age > LEFT_BEHIND) {
                    let path = file.path();
                    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
                }
            }
        }
        Ok(())
    }

    /// Up to when this device has everything that people left at the owner's relay. Until it has read a
    /// file there, it needs the prekeys for it.
    fn people_read_until(&self, identity: &Identity) -> Result<u64, BoundError> {
        let now = unix_now();
        let may_use_relay = identity.log.active(&identity.me).is_some_and(|me| me.policy.may_use_relay);
        let relay = bound_client::relay_address(&identity.log, &identity.secrets).filter(|_| may_use_relay);
        let Some(relay) = relay.map(|relay| bound_client::hash_of(relay.as_bytes())) else { return Ok(now) };
        let store = self.store.lock();
        let is_used = store.drops_at_relays()?.iter().any(|drop| drop.is_own && drop.relay == relay);
        Ok(if is_used { now.min(store.people_read_at()?.unwrap_or_default()) } else { now })
    }

    pub(crate) fn claimed_elsewhere(&self) -> MutexGuard<'_, Claims> {
        self.claimed_elsewhere.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn claims(&self) -> MutexGuard<'_, BTreeMap<TransferId, Option<PartialFile>>> {
        self.claims.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a connection is receiving this file.
    pub(crate) fn is_claimed(&self, id: TransferId) -> bool {
        self.claims().get(&id).is_some_and(Option::is_none)
    }

    /// Whether a connection left this file halfway, so that the next one needs no key to go on.
    pub(crate) fn is_open(&self, id: TransferId) -> bool {
        self.claims().get(&id).is_some_and(Option::is_some)
    }

    /// Whether a system has begun to download the parts of this file.
    pub(crate) fn has_parts(&self, id: TransferId) -> bool {
        parts_folder(&self.file(Direction::Receiving, id)).exists()
    }

    /// Holds files back from relays, or doesn't any more. Connections follow with their next
    /// `update_transfers`, which also stops what's on its way.
    pub fn limit_relays(&self, limit: Option<RelayLimit>) {
        *self.limit.lock().unwrap_or_else(PoisonError::into_inner) = limit;
    }

    /// Whether a file waits for a network where nothing is held back. One that's all here needs none.
    pub(crate) fn is_held(&self, transfer: &Transfer) -> bool {
        let limit = self.limit.lock().unwrap_or_else(PoisonError::into_inner);
        let is_held = limit.as_ref().is_some_and(|limit| limit.holds(&transfer.id.0, transfer.size));
        is_held && !(transfer.direction == Direction::Receiving && self.is_here(transfer))
    }

    /// Whether a file that the owner wants is all here, except for its place.
    pub(crate) fn is_here(&self, transfer: &Transfer) -> bool {
        bound_store::is_here(&self.file(Direction::Receiving, transfer.id), transfer.size)
    }

    /// Whether time has run out for a transfer. What's here already gets more of it.
    pub(crate) fn has_expired(&self, transfer: &Transfer, now: u64) -> bool {
        let more = match transfer.state {
            TransferState::Accepted if self.is_here(transfer) => CHECKED_SECONDS,
            TransferState::Accepted if self.has_parts(transfer.id) => PARTS_SECONDS,
            _ => 0,
        };
        bound_client::has_expired(transfer.expires_at.saturating_add(more), now)
    }

    /// Lets one connection receive a file. Two devices are often connected twice, and may offer the
    /// same file on both.
    pub(crate) fn claim(self: &Arc<Self>, id: TransferId) -> Option<Claim> {
        let mut claims = self.claims();
        let file = match claims.get_mut(&id) {
            Some(free) => Some(free.take()?),
            None => None,
        };
        claims.insert(id, None);
        self.changes.fetch_add(1, Ordering::Relaxed);
        Some(Claim { transfers: self.clone(), id, file })
    }

    /// Whether an offer is the one that a known transfer began with. The same name for something
    /// else could replace what the owner said yes to.
    pub(crate) fn is_same(&self, known: &Transfer, offer: &Offer) -> Result<bool, BoundError> {
        let sender = &offer.preamble.sender;
        let is_theirs = sender.device() == known.other.device() && sender.is_for_any() == known.other.is_any();
        Ok(is_theirs && self.offer(known)?.is_none_or(|first| first == *offer))
    }

    fn find(&self, direction: Direction, id: Vec<u8>) -> Result<Transfer, BoundError> {
        let id = TransferId(id.try_into().map_err(|_| BoundError::Invalid)?);
        self.store.lock().transfer(direction, id)?.ok_or(BoundError::Changed)
    }

    pub(crate) fn offer(&self, transfer: &Transfer) -> Result<Option<Offer>, BoundError> {
        let bytes = self.store.lock().offer(transfer.direction, transfer.id)?;
        let decode = match transfer.other {
            Other::Device(_) => decode_offer,
            Other::Any { .. } => decode_offer_for_any,
            Other::Person { .. } => decode_person_offer,
        };
        bytes.map(|bytes| decode(&bytes).map_err(|_| BoundError::Damaged)).transpose()
    }

    /// Every transfer that the owner's own relay may have, newest first: those between own devices, and
    /// from people.
    pub(crate) fn at_own_relay(&self) -> Result<Vec<Transfer>, BoundError> {
        let mut all = self.store.lock().transfers()?;
        all.retain(|transfer| transfer.other.person().is_none() || transfer.direction == Direction::Receiving);
        Ok(all)
    }

    /// Opens a person's offer with the prekey that this device made for them, given the drops that only
    /// they have. Returns the device that sent it.
    pub(crate) fn open_from(
        &self,
        keeper: &Keeper,
        (person, log, drops): (EntryHash, &IdentityLog, &[DropId]),
        offer: &Offer,
        inner: &[u8],
    ) -> Result<(Opened, DeviceId), CannotOpen> {
        let (prekey, _) = bound_client::wrapped_for(offer, keeper.me).ok_or(CannotOpen::NoKey)?;
        let prekey = self.store.lock().person_prekey(person, prekey).ok().flatten().ok_or(CannotOpen::NoKey)?;
        let opened = || {
            let secret = keeper.open_prekey(person, &prekey).ok()?;
            let drop = drops.iter().find(|drop| offer.preamble.sender.bytes() == drop.0)?;
            let (opened, by) = Opened::from_person((*drop, log), keeper.log.id(), offer, inner, &secret).ok()?;
            let is_theirs = prekey.sender.is_none_or(|sender| sender == by) && bound_client::may_send(log, by);
            is_theirs.then_some((opened, by))
        };
        opened().ok_or(CannotOpen::NotTheirs)
    }

    /// How many files from this person wait for the owner's answer, and whether that's all there can be.
    pub(crate) fn is_full(&self, person: EntryHash) -> Result<bool, BoundError> {
        let all = self.store.lock().transfers()?;
        let waits = |transfer: &&Transfer| {
            transfer.direction == Direction::Receiving && transfer.state == TransferState::Waiting && transfer.other.person() == Some(person)
        };
        Ok(all.iter().filter(waits).count() >= MAX_WAITING)
    }

    /// The people as they're saved now.
    pub(crate) fn known(&self, keeper: &Keeper) -> Result<Arc<Known>, BoundError> {
        let (head, version) = (keeper.log.head(), version(&self.store)?);
        let mut last = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, known)) = last.as_ref().filter(|(other, known)| *other == head && known.version == version) {
            return Ok(known.clone());
        }
        let known = Arc::new(load(&self.store, keeper)?);
        *last = Some((head, known.clone()));
        Ok(known)
    }

    /// Notes what a connection just saved.
    pub(crate) fn note_known(&self, keeper: &Keeper, known: Known) -> Arc<Known> {
        let known = Arc::new(known);
        *self.known.lock().unwrap_or_else(PoisonError::into_inner) = Some((keeper.log.head(), known.clone()));
        known
    }

    /// Forgets every file to and from people who were removed, and those that a removed device of a person
    /// sent, unless they're saved already.
    pub(crate) fn forget_removed(&self, keeper: &Keeper) -> Result<bool, BoundError> {
        let known = self.known(keeper)?;
        let all = self.store.lock().transfers()?;
        let mut has_changed = false;
        for transfer in all {
            let Other::Person { person, device } = transfer.other else { continue };
            let log = known.reachable.get(&person).and_then(|person| person.log.as_ref());
            let is_by_removed = device.zip(log).is_some_and(|(device, log)| log.active(&device).is_none());
            if known.added.contains(&person) && !(is_by_removed && transfer.state.needs_file()) {
                continue;
            }
            if transfer.state.needs_file() {
                self.end(&transfer, TransferState::Cancelled, None)?;
                has_changed = true;
            }
            // Their relay still has to hear of it. The list doesn't show it meanwhile.
            if transfer.direction == Direction::Sending && has_copy(&transfer) && !bound_client::has_expired(transfer.expires_at, unix_now()) {
                continue;
            }
            self.delete_file(transfer.direction, transfer.id);
            let _ = fs::remove_file(self.thumbnail(transfer.direction, transfer.id));
            self.store.lock().forget_transfer(transfer.direction, transfer.id)?;
            has_changed = true;
        }
        Ok(has_changed)
    }

    /// Destroys the private half of the one-time prekey that a person used for this file.
    fn destroy_person_prekey(&self, transfer: &Transfer) -> Result<(), BoundError> {
        let (Some(person), Some(offer)) = (transfer.other.person(), self.offer(transfer)?) else { return Ok(()) };
        let mut store = self.store.lock();
        // Only one of these keys is this device's.
        for key in &offer.keys {
            store.destroy_person_prekey(person, key.prekey)?;
        }
        Ok(store.drop_offer(transfer.direction, transfer.id)?)
    }

    pub(crate) fn given(&self) -> MutexGuard<'_, Given> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives a file that several devices could take to this one. Not if another has it, or if it's over.
    pub(crate) fn give(&self, id: TransferId, device: DeviceId, connection: u64) -> Result<bool, BoundError> {
        if !self.given().give(id, device, connection, Instant::now()) {
            return Ok(false);
        }
        // Another connection ends the transfer before it releases the file. So only look after taking it.
        let known = self.store.lock().transfer(Direction::Sending, id)?;
        let is_waiting = known.is_some_and(|known| known.state == TransferState::Waiting);
        if !is_waiting {
            self.given().release(id);
        }
        Ok(is_waiting)
    }

    /// Changes whenever a connection may have something to say about a file that several devices could take.
    pub(crate) fn news(&self) -> (u64, u64) {
        (self.given().changes(Instant::now()), self.changes.load(Ordering::Relaxed))
    }

    /// Keeps an offer that the app has opened, or found that it can't.
    pub(crate) fn take_in(
        &self,
        offer: &Offer,
        other: Other,
        open: impl FnOnce() -> Option<Opened>,
        wanted: TransferState,
        now: u64,
    ) -> Result<TakenIn, BoundError> {
        let id = offer.preamble.transfer;
        // Opening it took a while, and the same file can have come another way.
        let known = self.store.lock().transfer(Direction::Receiving, id)?;
        if let Some(known) = &known {
            let is_same = known.other == other && self.is_same(known, offer)?;
            if !is_same || known.state.is_over() && !matches!(known.state, TransferState::Failed(_)) {
                let is_answered = is_same && matches!(known.state, TransferState::Delivered | TransferState::Declined);
                return Ok(TakenIn::Over(is_answered.then(|| known.clone())));
            }
        }
        let Some(opened) = open() else { return Ok(TakenIn::CannotOpen(known)) };
        match known {
            None => {
                if let Some(person) = other.person()
                    && self.is_full(person)?
                {
                    return Ok(TakenIn::Over(None));
                }
                let transfer = Transfer {
                    id,
                    direction: Direction::Receiving,
                    other,
                    name: opened.manifest.name.clone(),
                    media_type: opened.manifest.media_type.clone(),
                    size: opened.manifest.size,
                    created_at: now,
                    expires_at: offer.preamble.expires_at,
                    state: wanted,
                    at_relay: AtRelay::Nothing,
                    is_taken: false,
                };
                self.store.lock().add_transfer(&transfer, &encode_offer(offer))?;
                self.keep_thumbnail(&transfer, opened.manifest.thumbnail.as_deref());
                Ok(TakenIn::Kept { state: wanted, is_new: true, opened })
            }
            Some(known) if matches!(known.state, TransferState::Failed(_)) => {
                self.store.lock().move_transfer(Direction::Receiving, id, known.state, wanted, None)?;
                Ok(TakenIn::Kept { state: wanted, is_new: true, opened })
            }
            Some(known) => Ok(TakenIn::Kept { state: known.state, is_new: false, opened }),
        }
    }

    pub(crate) fn delete_file(&self, direction: Direction, id: TransferId) {
        let path = self.file(direction, id);
        match direction {
            Direction::Sending => drop(fs::remove_dir_all(path)),
            Direction::Receiving => {
                // Or the next try would go on in the file that's deleted here.
                self.claims().retain(|other, file| *other != id || file.is_none());
                PartialFile::delete(&path);
            }
        }
    }

    /// Where a transfer's file is: the folder with its encrypted parts if it's sent, and as far as
    /// it's here if it's received.
    pub(crate) fn file(&self, direction: Direction, id: TransferId) -> PathBuf {
        match direction {
            Direction::Sending => self.outbox.join(hex(id)),
            Direction::Receiving => self.arriving.join(hex(id)),
        }
    }

    fn thumbnail(&self, direction: Direction, id: TransferId) -> PathBuf {
        let kind = if direction == Direction::Sending { "sent" } else { "received" };
        self.thumbnails.join(format!("{kind}-{}.jpg", hex(id)))
    }

    /// Keeps a small picture. It's no loss if that fails.
    pub(crate) fn keep_thumbnail(&self, transfer: &Transfer, picture: Option<&[u8]>) {
        if let Some(picture) = picture {
            let _ = fs::write(self.thumbnail(transfer.direction, transfer.id), picture);
        }
    }

    fn describe(&self, transfer: Transfer, elsewhere: &BTreeMap<TransferId, Settled>) -> TransferInfo {
        let refusal = self.refusal(&transfer);
        let is_folder = is_folder(&transfer);
        let taken_by = self.taken_by(&transfer);
        let is_to_any = transfer.direction == Direction::Sending && transfer.other.is_any() && transfer.state.needs_file();
        let offer = is_to_any.then(|| self.offer(&transfer).ok().flatten()).flatten();
        let Transfer { id, direction, other, name, media_type, size, created_at, expires_at, state, at_relay, is_taken } = transfer;
        let is_sending = direction == Direction::Sending;
        let picture = Some(self.thumbnail(direction, id)).filter(|path| path.exists()).map(|path| path.to_string_lossy().into_owned());
        let is_from_person = !is_sending && other.person().is_some();
        let elsewhere = elsewhere.get(&id).filter(|_| !is_sending && other.has_several()).copied();
        let is_taken = is_taken || elsewhere.is_some_and(|other| other.fate == Fate::Claimed);
        let (preview, thumbnail) = if is_from_person { (picture, None) } else { (None, picture) };
        let name = if is_folder { name.strip_suffix(ZIP).unwrap_or(&name).into() } else { name };
        TransferInfo {
            id: id.0.into(),
            is_sending,
            device: match other {
                Other::Device(device) | Other::Any { device: Some(device) } | Other::Person { device: Some(device), .. } => device.0.into(),
                Other::Any { device: None } | Other::Person { device: None, .. } => Vec::new(),
            },
            name: if is_sending { name } else { bound_client::safe_file_name(&name) },
            media_type,
            size,
            created_at,
            expires_at,
            status: state.into(),
            relay_copy: match at_relay {
                AtRelay::Nothing => RelayCopy::Nothing,
                AtRelay::Something => RelayCopy::Something,
                AtRelay::Everything => RelayCopy::Everything,
                AtRelay::Over => RelayCopy::Over,
            },
            thumbnail,
            person: other.person().map(|person| person.0.into()),
            preview,
            is_taken: is_taken && !state.is_over(),
            elsewhere: elsewhere.or(taken_by).map(Into::into),
            refusal,
            is_folder,
            is_for_any: other.is_any(),
            openers: offer.map(|offer| offer.keys.iter().map(|key| key.device.0.into()).collect()).unwrap_or_default(),
        }
    }

    /// Ends a transfer, and deletes its file unless it can be tried again.
    pub(crate) fn end(&self, transfer: &Transfer, state: TransferState, receipt: Option<&[u8]>) -> Result<(), BoundError> {
        // Only a sender can learn that somebody saved what somebody else declined.
        if transfer.direction == Direction::Receiving && transfer.state == TransferState::Declined {
            return Err(BoundError::Changed);
        }
        let has_several = transfer.other.has_several();
        let mut store = self.store.lock();
        store.move_transfer(transfer.direction, transfer.id, transfer.state, state, receipt)?;
        // Another device can still say that it saved the file, and that takes the offer.
        let is_final = state == TransferState::Delivered || state == TransferState::Declined && !has_several;
        if transfer.direction == Direction::Sending && is_final {
            store.drop_offer(transfer.direction, transfer.id)?;
        }
        drop(store);
        if has_several {
            match transfer.direction {
                Direction::Sending => self.given().release(transfer.id),
                Direction::Receiving if !state.needs_file() && transfer.other.person().is_some() => self.destroy_person_prekey(transfer)?,
                Direction::Receiving => {}
            }
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
        if !state.needs_file() {
            self.delete_file(transfer.direction, transfer.id);
        }
        // Nobody needs to see again what they didn't want or never got.
        if matches!(state, TransferState::Declined | TransferState::Expired | TransferState::Cancelled) {
            let _ = fs::remove_file(self.thumbnail(transfer.direction, transfer.id));
        }
        Ok(())
    }
}

/// What came of an offer that the app has opened.
pub(crate) enum TakenIn {
    /// It's in the list of transfers.
    Kept {
        state: TransferState,
        is_new: bool,
        opened: Opened,
    },
    /// It ended before. The transfer is there if its receipt should be repeated.
    Over(Option<Transfer>),
    CannotOpen(Option<Transfer>),
}

/// Why a person's file can't be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CannotOpen {
    /// This device has no prekey for it, or not any more.
    NoKey,
    /// It isn't from a device that this person is known to have.
    NotTheirs,
}

/// What a packed folder's name ends with. Where it can't be unpacked, it's saved as a file that other programs
/// open.
const ZIP: &str = ".zip";

/// The folder as it is now, as the owner may have worked in it since.
fn look_again(folder: &FolderToSend, expires_at: u64) -> Result<(FoundFolder, FileToSend), BoundError> {
    let found = FoundFolder::look(&folder.path, &folder.name)?;
    if found.left_out() > folder.found.left_out() {
        return Err(BoundError::Changed);
    }
    let name = format!("{}{ZIP}", folder.name);
    Ok((found, FileToSend { path: String::new(), name, media_type: FOLDER_MEDIA_TYPE.into(), thumbnail: None, expires_at }))
}

/// Whether it's a folder, and not just a file. A person's never is, whatever it says.
pub(crate) fn is_folder(transfer: &Transfer) -> bool {
    transfer.other.person().is_none() && transfer.media_type == FOLDER_MEDIA_TYPE && transfer.name.ends_with(ZIP)
}

/// Whether a relay may still give the file to somebody.
pub(crate) fn has_copy(transfer: &Transfer) -> bool {
    matches!(transfer.at_relay, AtRelay::Something | AtRelay::Everything)
}

/// What the app needs to open an offer. `from` is the device that sends it, if it's a person's and known.
pub(crate) fn sealed_key(offer: &Offer, me: DeviceId, from: Option<DeviceId>) -> Option<SealedFileKey> {
    let (prekey, sealed) = bound_client::wrapped_for(offer, me)?;
    let (encapsulated_key, ciphertext) = hardware::split(sealed)?;
    Some(SealedFileKey {
        transfer: offer.preamble.transfer.0.into(),
        sender: from.or(offer.preamble.sender.device()).map(|sender| sender.0.into()).unwrap_or_default(),
        prekey: prekey.0.into(),
        encapsulated_key,
        ciphertext,
        context: bound_client::wrapping_context(offer),
        is_from_person: offer.preamble.sender.device().is_none(),
    })
}

/// One connection's right to receive a file. Ends when it's dropped.
pub(crate) struct Claim {
    transfers: Arc<Transfers>,
    id: TransferId,
    file: Option<PartialFile>,
}

impl Claim {
    /// The transfer.
    pub fn id(&self) -> TransferId {
        self.id
    }

    /// The file, which starts with what was there before.
    pub fn open(&mut self, opened: Opened) -> Result<&mut PartialFile, FileError> {
        let file = match self.file.take() {
            Some(file) => file,
            None => PartialFile::open(&self.transfers.file(Direction::Receiving, self.id), opened.receive())?,
        };
        Ok(self.file.insert(file))
    }

    /// The file, once it's open.
    pub fn file(&mut self) -> Option<&mut PartialFile> {
        self.file.as_mut()
    }

    /// Takes the file out, so that whoever claims it next checks it again.
    pub fn take(&mut self) -> Option<PartialFile> {
        self.file.take()
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut claims = self.transfers.claims();
        match self.file.take() {
            // Unless the transfer ended meanwhile.
            Some(file) if file.is_there() => claims.insert(self.id, Some(file)),
            _ => claims.remove(&self.id),
        };
        self.transfers.changes.fetch_add(1, Ordering::Relaxed);
    }
}

/// Finds a prekey by its ID among a batch of private halves, as they came in `SavePrekeys`.
/// Returns its place, counted in keys of 32 bytes.
#[uniffi::export]
pub fn find_prekey(keys: &[u8], prekey: &[u8]) -> Option<u32> {
    let place = keys.as_chunks::<32>().0.iter().position(|key| {
        let public = bound_client::PrekeySecret(*key).public();
        public.is_ok_and(|public| public.id().0 == *prekey)
    });
    place.map(crate::number)
}

/// Moves a file that arrived into the folder where the owner keeps them, and returns where it is
/// now. If the name is taken, it gets a number.
#[uniffi::export]
pub fn place_file(path: &str, folder: &str, name: &str) -> Result<String, BoundError> {
    let place = bound_store::place_file(Path::new(path), Path::new(folder), name)?;
    Ok(place.to_string_lossy().into_owned())
}

/// The same where that folder is on another disk, for apps in Rust. `copy` is a hidden name there that nobody has. Note
/// it first: if the app is stopped, delete what's there, and look with [`find_placed`] before doing it again. The file
/// itself stays where it is.
pub fn place_copy(path: &Path, copy: &Path, folder: &Path, name: &str) -> Result<PathBuf, BoundError> {
    bound_store::copy_file(path, copy)?;
    let place = bound_store::place_file(copy, folder, name);
    if place.is_err() {
        let _ = fs::remove_file(copy);
    }
    Ok(place?)
}

/// Where [`place_copy`] put a file, if it did, by what's in it.
pub fn find_placed(path: &Path, folder: &Path, name: &str) -> Option<PathBuf> {
    bound_store::find_placed(path, folder, name)
}

/// Where a folder is that was saved.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SavedFolder {
    /// Its name there.
    pub name: String,
    /// Whether it's the ZIP, because this device can't hold some of its names or links.
    pub is_zip: bool,
}

impl From<(String, SavedAs)> for SavedFolder {
    fn from((name, what): (String, SavedAs)) -> Self {
        Self { name, is_zip: what == SavedAs::Zip }
    }
}

/// Hears of each folder and file that's unpacked.
#[uniffi::export(with_foreign)]
pub trait UnpackingProgress: Send + Sync {
    /// This one is written, and nobody can see it yet. Returns whether to go on.
    fn made(&self, path: String) -> bool;
}

/// Unpacks a folder that arrived, as [`TransferInfo::is_folder`] says, into a new private folder, which must be
/// on the disk where it's going. `name` is the one in `TransferInfo`. If this disk can't hold the folder
/// exactly, the ZIP is there instead.
///
/// Fails with `Damaged` if no honest Bound sends such a folder. Then nothing was written. After any other
/// problem, nothing is left of the private folder.
#[uniffi::export]
pub fn unpack_folder(path: &str, name: &str, private: &str, progress: Option<Arc<dyn UnpackingProgress>>) -> Result<(), BoundError> {
    let made = |path: &Path| progress.as_ref().is_none_or(|progress| progress.made(path.to_string_lossy().into_owned()));
    bound_store::unpack_folder(Path::new(path), name, Path::new(private), made)?;
    Ok(())
}

/// Moves what `unpack_folder` made to where the owner keeps it, in one step. If the name is taken, it gets
/// a number. Note where it is, and only then delete the private folder. After a problem, nothing is left of it.
#[uniffi::export]
pub fn leave_private(private: &str, folder: &str, name: &str) -> Result<SavedFolder, BoundError> {
    Ok(bound_store::leave_private(Path::new(private), Path::new(folder), name)?.into())
}

/// Looks at a private folder that Bound left when it was stopped, if there's one. If what was in it had moved
/// to `folder` already, returns where, as `leave_private` does. Otherwise deletes it, to begin again.
#[uniffi::export]
pub fn settle_private(private: &str, folder: &str) -> Option<SavedFolder> {
    bound_store::settle_private(Path::new(private), Path::new(folder)).map(Into::into)
}

pub(crate) fn write_receipt(offer: &Offer, me: DeviceId, outcome: Outcome, now: u64, signer: &dyn DeviceSigner) -> Option<Vec<u8>> {
    let (receipt, to_sign) = bound_client::write_receipt(offer, me, outcome, now);
    Some(bound_client::encode_signed_receipt(&receipt, &sign(signer, to_sign)?))
}

fn hex(id: TransferId) -> String {
    id.0.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl From<Problem> for TransferProblem {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::CannotOpen => Self::CannotOpen,
            Problem::Damaged => Self::Damaged,
            Problem::NoSpace => Self::NoSpace,
        }
    }
}

impl From<TransferState> for TransferStatus {
    fn from(state: TransferState) -> Self {
        match state {
            TransferState::Waiting => Self::Waiting,
            TransferState::Accepted => Self::Accepted,
            TransferState::Delivered => Self::Delivered,
            TransferState::Declined => Self::Declined,
            TransferState::Expired => Self::Expired,
            TransferState::Cancelled => Self::Cancelled,
            TransferState::Failed(problem) => Self::Failed { problem: problem.into() },
        }
    }
}

/// Where several devices could have left a key, it's worth saying that none has.
fn no_prekeys(error: CannotSend) -> BoundError {
    if error == CannotSend::NoPrekeys { BoundError::NoPrekeys } else { error.into() }
}

impl From<CannotSend> for BoundError {
    fn from(error: CannotSend) -> Self {
        match error {
            CannotSend::NotAllowed | CannotSend::NoPrekeys => Self::NotAllowed,
            CannotSend::Unsuitable => Self::Invalid,
        }
    }
}

impl From<FileError> for BoundError {
    fn from(error: FileError) -> Self {
        match error {
            FileError::NoSpace => Self::DiskFull,
            FileError::Damaged => Self::Damaged,
            FileError::Unavailable => Self::Unavailable,
        }
    }
}
