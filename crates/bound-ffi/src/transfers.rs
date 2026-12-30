//! Files on their way to and from the owner's other devices.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use bound_client::{
    AtRelay, CannotSend, Direction, FileInfo, Offer, Opened, PrekeySecret, PrekeyStore, Sealing, Transfer, TransferStore, decode_offer, encode_offer,
};
use bound_domain::{DeviceId, IdentityLog, Outcome, Problem, Signature, TransferId, TransferState};
use bound_store::{FileError, PartialFile, part_of, parts_folder};

use crate::{BoundError, BoundStore, DeviceSigner, Identity, SealedFileKey, rng};

/// How long a one-time prekey is used, 30 days. The device that made it destroys the private half after
/// 90, when nothing that was sent with it can still be on its way.
const PREKEY_SECONDS: u64 = 30 * 24 * 60 * 60;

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
    /// The device on the other side.
    pub device: Vec<u8>,
    /// The file's name, safe to show and to save under.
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
    pub thumbnail: Option<String>,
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
    /// Without a relay, this also forgets what one had.
    pub fn list(&self, identity: &Identity, now: u64) -> Result<Vec<TransferInfo>, BoundError> {
        let all = self.store.lock().transfers()?;
        // Nobody can get anything from a relay that the owner has removed, or tell it anything.
        if identity.relay().is_none() {
            for transfer in all.iter().filter(|transfer| transfer.at_relay != AtRelay::Nothing) {
                self.store.lock().note_at_relay(transfer.direction, transfer.id, AtRelay::Nothing)?;
            }
        }
        for transfer in &all {
            let is_arriving = transfer.direction == Direction::Receiving && self.is_claimed(transfer.id);
            if transfer.state.needs_file() && !is_arriving && self.has_expired(transfer, now) {
                self.end(transfer, TransferState::Expired, None)?;
            }
        }
        Ok(self.store.lock().transfers()?.into_iter().map(|transfer| self.describe(transfer)).collect())
    }

    /// A file that another device sent, without looking through the whole list. For the process that
    /// shows a notification about it.
    pub fn received(&self, id: Vec<u8>) -> Result<Option<TransferInfo>, BoundError> {
        let id = TransferId(id.try_into().map_err(|_| BoundError::Invalid)?);
        let transfer = self.store.lock().transfer(Direction::Receiving, id)?;
        Ok(transfer.map(|transfer| self.describe(transfer)))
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
        let FileToSend { path, name, media_type, thumbnail, expires_at } = file;
        let size = fs::metadata(&path).map_err(FileError::from)?.len();
        let prekey = self.store.lock().take_prekey(other, now.saturating_sub(PREKEY_SECONDS))?.ok_or(BoundError::NoPrekeys)?;
        let info = FileInfo { name: name.clone(), media_type: media_type.clone(), size, thumbnail: thumbnail.clone() };
        let mut sealing = Sealing::new(&identity.log, identity.me, other, &prekey, info, expires_at, &mut rng()).map_err(|error| match error {
            CannotSend::NotAllowed | CannotSend::NoPrekeys => BoundError::NotAllowed,
            CannotSend::Unsuitable => BoundError::Invalid,
        })?;
        let id = sealing.transfer();
        let sealed = self.file(Direction::Sending, id);
        bound_store::seal_file(Path::new(&path), &sealed, &mut sealing, |bytes| progress.sealed(bytes)).map_err(|error| match error {
            FileError::Damaged => BoundError::Changed,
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
        Ok(self.describe(transfer))
    }

    /// Stops sending a file. Fails with `Changed` if it's too late.
    pub fn cancel(&self, id: Vec<u8>) -> Result<(), BoundError> {
        self.end(&self.find(Direction::Sending, id)?, TransferState::Cancelled, None)
    }

    /// Sends a file again that failed.
    pub fn retry(&self, id: Vec<u8>) -> Result<(), BoundError> {
        let transfer = self.find(Direction::Sending, id)?;
        Ok(self.store.lock().move_transfer(transfer.direction, transfer.id, transfer.state, TransferState::Waiting, None)?)
    }

    /// The owner wants this file.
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
    /// the relay has something of it, or the other device would still get it.
    pub fn forget(&self, id: Vec<u8>, is_sending: bool) -> Result<(), BoundError> {
        let direction = if is_sending { Direction::Sending } else { Direction::Receiving };
        let transfer = self.find(direction, id)?;
        if transfer.state == TransferState::Cancelled && matches!(transfer.at_relay, AtRelay::Something | AtRelay::Everything) {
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

    /// Prekeys that nothing needs any more. Call after anything changed.
    pub fn spent_prekeys(&self, identity: &Identity) -> Result<Vec<SpentPrekey>, BoundError> {
        let mut spent = Vec::new();
        // Not in the loop's head, where the lock would last as long as the loop.
        let all = self.store.lock().transfers()?;
        for transfer in all {
            if transfer.direction == Direction::Sending || transfer.state.needs_file() {
                continue;
            }
            let Some(offer) = self.offer(&transfer)? else { continue };
            if let Some((prekey, _)) = bound_client::wrapped_for(&offer, identity.me) {
                spent.push(SpentPrekey { transfer: transfer.id.0.into(), sender: transfer.other.0.into(), prekey: prekey.0.into() });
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
        Some(Claim { transfers: self.clone(), id, file })
    }

    /// Whether an offer is the one that a known transfer began with. The same name for something
    /// else could replace what the owner said yes to.
    pub(crate) fn is_same(&self, known: &Transfer, offer: &Offer) -> Result<bool, BoundError> {
        Ok(offer.preamble.sender == known.other.into() && self.offer(known)?.is_none_or(|first| first == *offer))
    }

    fn find(&self, direction: Direction, id: Vec<u8>) -> Result<Transfer, BoundError> {
        let id = TransferId(id.try_into().map_err(|_| BoundError::Invalid)?);
        self.store.lock().transfer(direction, id)?.ok_or(BoundError::Changed)
    }

    pub(crate) fn offer(&self, transfer: &Transfer) -> Result<Option<Offer>, BoundError> {
        let bytes = self.store.lock().offer(transfer.direction, transfer.id)?;
        bytes.map(|bytes| decode_offer(&bytes).map_err(|_| BoundError::Damaged)).transpose()
    }

    /// Keeps an offer that the app has opened, or found that it can't.
    pub(crate) fn take_in(
        &self,
        log: &IdentityLog,
        offer: &Offer,
        found: Option<(&[u8], PrekeySecret)>,
        wanted: TransferState,
        now: u64,
    ) -> Result<TakenIn, BoundError> {
        let id = offer.preamble.transfer;
        // Opening it took a while, and the same file can have come another way.
        let known = self.store.lock().transfer(Direction::Receiving, id)?;
        if let Some(known) = &known {
            let is_same = self.is_same(known, offer)?;
            if !is_same || known.state.is_over() && !matches!(known.state, TransferState::Failed(_)) {
                let is_answered = is_same && matches!(known.state, TransferState::Delivered | TransferState::Declined);
                return Ok(TakenIn::Over(is_answered.then(|| known.clone())));
            }
        }
        let opened = found.and_then(|(inner, prekey)| Opened::new(log, offer, inner, &prekey).ok());
        let Some(opened) = opened else { return Ok(TakenIn::CannotOpen(known)) };
        match known {
            None => {
                let transfer = Transfer {
                    id,
                    direction: Direction::Receiving,
                    other: offer.preamble.sender.device().ok_or(BoundError::Invalid)?,
                    name: opened.manifest.name.clone(),
                    media_type: opened.manifest.media_type.clone(),
                    size: opened.manifest.size,
                    created_at: now,
                    expires_at: offer.preamble.expires_at,
                    state: wanted,
                    at_relay: AtRelay::Nothing,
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

    fn describe(&self, transfer: Transfer) -> TransferInfo {
        let Transfer { id, direction, other, name, media_type, size, created_at, expires_at, state, at_relay } = transfer;
        let is_sending = direction == Direction::Sending;
        TransferInfo {
            id: id.0.into(),
            is_sending,
            device: other.0.into(),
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
            thumbnail: Some(self.thumbnail(direction, id)).filter(|path| path.exists()).map(|path| path.to_string_lossy().into_owned()),
        }
    }

    /// Ends a transfer, and deletes its file unless it can be tried again.
    pub(crate) fn end(&self, transfer: &Transfer, state: TransferState, receipt: Option<&[u8]>) -> Result<(), BoundError> {
        let mut store = self.store.lock();
        store.move_transfer(transfer.direction, transfer.id, transfer.state, state, receipt)?;
        if transfer.direction == Direction::Sending && matches!(state, TransferState::Delivered | TransferState::Declined) {
            store.drop_offer(transfer.direction, transfer.id)?;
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

/// What the app needs to open an offer.
pub(crate) fn sealed_key(offer: &Offer, me: DeviceId) -> Option<SealedFileKey> {
    let (prekey, sealed) = bound_client::wrapped_for(offer, me)?;
    let (encapsulated_key, ciphertext) = sealed.split_at_checked(65)?;
    Some(SealedFileKey {
        transfer: offer.preamble.transfer.0.into(),
        sender: offer.preamble.sender.device()?.0.into(),
        prekey: prekey.0.into(),
        encapsulated_key: encapsulated_key.into(),
        ciphertext: ciphertext.into(),
        context: bound_client::wrapping_context(offer),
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

pub(crate) fn write_receipt(offer: &Offer, me: DeviceId, outcome: Outcome, now: u64, signer: &dyn DeviceSigner) -> Option<Vec<u8>> {
    let (receipt, to_sign) = bound_client::write_receipt(offer, me, outcome, now);
    Some(bound_client::encode_signed_receipt(&receipt, &sign(signer, to_sign)?))
}

fn hex(id: TransferId) -> String {
    id.0.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn sign(signer: &dyn DeviceSigner, message: Vec<u8>) -> Option<Signature> {
    Some(Signature(signer.sign(message)?.try_into().ok()?))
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

impl From<FileError> for BoundError {
    fn from(error: FileError) -> Self {
        match error {
            FileError::NoSpace => Self::DiskFull,
            FileError::Damaged => Self::Damaged,
            FileError::Unavailable => Self::Unavailable,
        }
    }
}
