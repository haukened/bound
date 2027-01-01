//! Files on their way: picking and sending them, saving those that arrive, and what the owner reads about them.
//! `FilesModel.swift` and `FolderInbox.swift` have the same rules.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bound_ffi::*;

use crate::{
    failure::Done,
    relay::{Relay, too_large},
    settings::Settings,
    shown::*,
    system,
    vault::{hex, now, text, unhex},
    work::{Work, receivers, shown_name},
};

pub const SAVES_AUTOMATICALLY: &str = "saves-automatically";
pub const DAYS: &str = "days";
const FOLDER: &str = "folder";
/// Where each file was saved, by its transfer.
const SAVED: &str = "saved-";
const MOST_SAVED: usize = 500;
/// The files that "Clear" took off Home.
const CLEARED: &str = "cleared";
/// Where a folder is unpacked, by its transfer.
const UNPACKING: &str = ".bound-folder-";
/// Names whichever of the owner's devices takes a file. No device has this ID.
const ANY: &[u8] = b"any";

pub struct Files {
    /// Newest first.
    all: Vec<TransferInfo>,
    /// When that was read, in seconds since 1970.
    listed: u64,
    /// How many bytes of a file have gone or arrived since Bound started.
    moved: BTreeMap<Vec<u8>, u64>,
    picked: Option<Pick>,
    /// How many jobs look at files or encrypt them.
    jobs: usize,
    /// Where files go until the owner chooses.
    usual: PathBuf,
    has_folder: bool,
}

struct Pick {
    files: Vec<ToGo>,
    receiver: Option<Vec<u8>>,
}

/// A file or folder that was picked.
#[derive(Clone)]
struct ToGo {
    path: String,
    name: String,
    size: u64,
    thumbnail: Option<Vec<u8>>,
    folder: Option<Arc<FolderToSend>>,
}

/// Whether the other device can be reached now, or why not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Nearby,
    Away,
    /// Through the owner's relay.
    Relay,
    RelayOffline,
    RelayFull,
    RelayTooOld,
    /// The relay doesn't take files of this size, and this is the most, if that's known.
    TooLarge(Option<u64>),
    /// The owner keeps one of the two away from the relay.
    OnlyNearby,
    /// The owner turned this direction off.
    TurnedOff,
    /// The device was removed.
    Removed,
}

impl Files {
    pub fn new(usual: PathBuf, settings: &Settings) -> Self {
        let has_folder = settings.get(FOLDER).is_none_or(|folder| Path::new(folder).is_dir());
        Self { all: vec![], listed: 0, moved: BTreeMap::new(), picked: None, jobs: 0, usual, has_folder }
    }

    pub fn is_busy(&self) -> bool {
        self.jobs > 0
    }
    pub fn unpick(&mut self) {
        self.picked = None;
    }
    pub fn forget(&mut self) {
        self.all.clear();
        self.moved.clear();
        self.picked = None;
    }
    pub fn note_moved(&mut self, transfer: Vec<u8>, bytes: u64) {
        self.moved.insert(transfer, bytes);
    }

    /// How many files for the owner's devices wait at the relay.
    pub fn count_sent(&self) -> usize {
        self.all.iter().filter(|file| is_sent(file) && file.person.is_none()).count()
    }

    /// Whether this device has something to send to another one, or wants something from it.
    pub fn has_work_with(&self, device: &[u8]) -> bool {
        self.all.iter().any(|file| {
            if file.is_sending {
                file.status == TransferStatus::Waiting && (file.is_for_any || file.device == device)
            } else {
                file.status == TransferStatus::Accepted && file.device == device
            }
        })
    }
}

fn is_over(file: &TransferInfo) -> bool {
    !matches!(file.status, TransferStatus::Waiting | TransferStatus::Accepted)
}

/// The relay has all of it, so this device can go offline.
fn is_sent(file: &TransferInfo) -> bool {
    file.is_sending && file.status == TransferStatus::Waiting && file.relay_copy == RelayCopy::Everything
}

/// The relay hasn't heard yet that it was cancelled.
fn is_cancelling(file: &TransferInfo) -> bool {
    file.is_sending && file.status == TransferStatus::Cancelled && matches!(file.relay_copy, RelayCopy::Something | RelayCopy::Everything)
}

/// Tells a file from one that another device happened to name the same.
fn key(file: &TransferInfo) -> String {
    format!("{}{}", hex(&file.id), if file.is_sending { "s" } else { "r" })
}

struct Silent;
impl SealingProgress for Silent {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}

impl Work {
    pub fn saves_automatically(&self) -> bool {
        self.vault.settings.is_on(SAVES_AUTOMATICALLY)
    }

    pub fn choices(&self) -> Choices {
        Choices {
            folder: text(&self.folder()),
            has_folder: self.files.has_folder,
            saves_automatically: self.saves_automatically(),
            days: self.vault.settings.get(DAYS).and_then(|days| days.parse().ok()).unwrap_or(7),
        }
    }

    fn folder(&self) -> PathBuf {
        self.vault.settings.get(FOLDER).map_or_else(|| self.files.usual.clone(), PathBuf::from)
    }

    pub fn use_folder(&mut self, folder: &str) -> Done {
        self.vault.settings.set(FOLDER, Some(folder))?;
        self.files.has_folder = Path::new(folder).is_dir();
        // Files that couldn't be saved can now.
        self.update_transfers();
        Ok(())
    }

    /// Reads the list again.
    pub fn refresh_files(&mut self) {
        self.note(|work| {
            let (transfers, identity) = (work.vault.transfers()?, work.vault.identity()?);
            work.files.listed = now();
            work.files.all = transfers.list(&identity, work.files.listed)?;
            let over: BTreeSet<_> = work.files.all.iter().filter(|file| is_over(file) || is_sent(file)).map(|file| file.id.clone()).collect();
            work.files.moved.retain(|transfer, _| !over.contains(transfer));
            // With no relay, nothing waits anywhere that this device doesn't know of.
            work.vault.destroy_spent_prekeys(identity.relay().is_none() || work.relay.has_checked_inbox())
        });
    }

    pub fn tick_files(&mut self) {
        // The core allows for clocks that differ by 5 minutes. A file that arrives just then goes on, so it isn't
        // asked about more than once a minute.
        let now = now();
        if now >= self.files.listed + 60 && self.files.all.iter().any(|file| !is_over(file) && file.expires_at + 5 * 60 < now) {
            self.refresh_files();
        }
    }

    // MARK: Picking and sending

    pub fn pick(&mut self, files: Vec<Picked>, receiver: Option<Vec<u8>>) {
        if files.is_empty() {
            return;
        }
        if let Some(problem) = self.why_not() {
            self.problem = Some(problem);
            return;
        }
        self.files.jobs += 1;
        let look = move || files.into_iter().map(look_at).collect::<Result<Vec<_>, _>>();
        self.job(look, move |work, found| {
            work.files.jobs -= 1;
            match found {
                Ok(files) => work.files.picked = Some(Pick { files, receiver }),
                // Rather none than only some.
                Err(error) => work.problem = Some(why_unreadable(&error).unwrap_or_else(|| Problem::new("Not sent, file can't be read"))),
            }
            Ok(())
        });
    }

    /// Why nothing can be sent now.
    fn why_not(&self) -> Option<Problem> {
        if self.stage == Stage::Failed {
            return Some(Problem::with("Bound can't open its data", "Restart this PC, then try again."));
        }
        let Some(identity) = self.identity.as_ref().filter(|_| self.stage == Stage::Ready) else {
            return Some(Problem::with("Not set up", "Set up this PC, then try again."));
        };
        if identity.conflict().is_some() {
            return Some(Problem::with("Sending paused", "Your devices changed twice."));
        }
        if !receivers(identity).is_empty() {
            return None;
        }
        Some(if identity.devices().len() < 2 {
            Problem::with("No devices", "Add a device, then try again.")
        } else {
            Problem::with("Sending is turned off", "Change it on another of your devices.")
        })
    }

    pub fn shown_to_send(&self) -> Option<ToSend> {
        let (pick, identity) = (self.files.picked.as_ref()?, self.identity.as_ref()?);
        let folders: Vec<_> = pick.files.iter().filter_map(|file| file.folder.as_ref()).map(|folder| folder.info()).collect();
        let title = match &pick.files[..] {
            [only] => only.name.clone(),
            all => format!("{} {}", all.len(), if folders.is_empty() { "files" } else { "items" }),
        };
        let size = shown_size(pick.files.iter().map(|file| file.size).sum());
        let detail = match &folders[..] {
            [only] if pick.files.len() == 1 => format!("{}, {size}", if only.files == 1 { "1 file".into() } else { format!("{} files", only.files) }),
            _ => size,
        };
        let left_out = match folders.iter().map(|folder| folder.left_out).sum::<u64>() {
            0 => None,
            1 => Some("1 item will be left out".into()),
            more => Some(format!("{more} items will be left out")),
        };
        let near = self.near.devices();
        let devices = receivers(identity);
        let any = identity.can_send_to_any().then(|| Receiver {
            id: ANY.into(),
            name: "Any of my devices".into(),
            detail: "Save it on the one you want".into(),
            kind: ReceiverKind::Any,
            problem: None,
        });
        let receiver = pick.receiver.clone().or_else(|| if let [only] = &devices[..] { Some(only.id.clone()) } else { None });
        let shown = devices.iter().map(|device| Receiver {
            id: device.id.clone(),
            name: shown_name(device),
            detail: if near.contains(&device.id) { "Nearby".into() } else { String::new() },
            kind: ReceiverKind::Device,
            problem: None,
        });
        Some(ToSend { title, detail, left_out, has_folder: !folders.is_empty(), receiver, receivers: any.into_iter().chain(shown).collect() })
    }

    /// Encrypts what was picked, one after the other, and puts it in the outbox.
    pub fn send(&mut self, receiver: Vec<u8>, days: u32) {
        let (Some(identity), false) = (self.identity.clone(), self.files.is_busy()) else { return };
        let Some(pick) = self.files.picked.take() else { return };
        let (transfers, signer) = match self.vault.transfers().and_then(|transfers| Ok((transfers, self.vault.signer()?))) {
            Ok(both) => both,
            Err(error) => return self.fail("Not sent", &error),
        };
        // A little more for the encryption itself.
        let size: u64 = pick.files.iter().map(|file| file.size).sum();
        if let Some(needed) = missing(size, 1 << 20, self.vault.free_space()) {
            self.problem = Some(Problem::new(format!("Not sent, {needed} needed")));
            return;
        }
        self.files.jobs += 1;
        let to = receiver.clone();
        let seal = move || {
            let expires_at = now() + u64::from(days) * 86_400;
            let (mut left, mut problem) = (pick.files.into_iter(), None);
            let mut unsent = vec![];
            for file in left.by_ref() {
                let (signer, silent) = (signer.clone(), Arc::new(Silent));
                let to_send = FileToSend {
                    path: file.path.clone(),
                    name: file.name.clone(),
                    media_type: media_type(&file.name).into(),
                    thumbnail: file.thumbnail.clone(),
                    expires_at,
                };
                let sent = match &file.folder {
                    Some(folder) if to == ANY => transfers.send_folder_to_any(&identity, folder.clone(), expires_at, now(), signer, silent),
                    Some(folder) => transfers.send_folder(&identity, to.clone(), folder.clone(), expires_at, now(), signer, silent),
                    None if to == ANY => transfers.send_to_any(&identity, to_send, now(), signer, silent),
                    None => transfers.send(&identity, to.clone(), to_send, now(), signer, silent),
                };
                if let Err(error) = sent {
                    problem = Some(error);
                    unsent.push(file);
                    break;
                }
            }
            unsent.extend(left);
            (unsent, problem)
        };
        self.job(seal, move |work, (files, problem)| {
            work.files.jobs -= 1;
            if let Some(error) = problem {
                work.problem = Some(work.why_unsent(error, &receiver, files.first().is_some_and(|file| file.folder.is_some())));
                // They can be sent to another device, or again.
                work.files.picked = Some(Pick { files, receiver: Some(receiver) });
            }
            work.refresh_files();
            work.update_transfers();
            Ok(())
        });
    }

    fn why_unsent(&self, error: BoundError, receiver: &[u8], is_folder: bool) -> Problem {
        match error {
            BoundError::NoPrekeys if receiver == ANY => {
                Problem::with("Not sent, no device nearby", "Open Bound on another of your devices near this PC, then try again.")
            }
            BoundError::NoPrekeys => {
                let name = self.identity.as_ref().map_or_else(String::new, |identity| name_of(identity, receiver));
                Problem::with(format!("Not sent, {name} not nearby"), format!("Open Bound on {name} near this PC, then try again."))
            }
            BoundError::Changed => Problem::new(if is_folder { "Not sent, folder changed" } else { "Not sent, file changed" }),
            error => why_unreadable(&error).unwrap_or_else(|| self.problem_with("Not sent", &error.into())),
        }
    }

    /// `too_late` says what happened if the file has moved on meanwhile.
    pub fn change_file(&mut self, too_late: &str, act: impl FnOnce(&Transfers) -> Result<(), BoundError>) {
        let done = self.vault.transfers().map(|transfers| act(&transfers));
        match done {
            Ok(Err(BoundError::Changed)) => self.problem = Some(Problem::new(too_late)),
            Ok(Err(error)) => self.fail("Not changed", &error.into()),
            Err(error) => self.fail("Not changed", &error),
            Ok(Ok(())) => {}
        }
        self.refresh_files();
        self.update_transfers();
    }

    pub fn decline(&mut self, file: Vec<u8>) {
        let (Ok(identity), Ok(signer)) = (self.vault.identity(), self.vault.signer()) else { return };
        self.change_file("Not declined, no longer available", |transfers| transfers.decline(&identity, signer, file, now()));
    }

    /// Takes the files that are over off Home.
    pub fn clear_files(&mut self) -> Done {
        let cleared: Vec<_> = self.files.all.iter().filter(|file| is_over(file)).map(key).collect();
        self.vault.settings.set(CLEARED, Some(&cleared.join(" ")))
    }

    // MARK: Saving what arrives

    /// Puts a file that arrived where the owner keeps them. That can take a while, so `then` hears about it.
    pub fn place(&mut self, transfer: Vec<u8>, path: String, name: String, then: impl FnOnce(&mut Work, PlaceResult) -> Done + Send + 'static) {
        let saved = self.vault.settings.get(&format!("{SAVED}{}", hex(&transfer))).map(PathBuf::from);
        // Bound may have stopped after saving it, but before the core knew.
        let is_saved = saved.is_some_and(|saved| saved.exists());
        let known = self.vault.transfers().ok().and_then(|transfers| transfers.received(transfer.clone()).ok().flatten());
        let (folder, is_usual) = (self.folder(), self.vault.settings.get(FOLDER).is_none());
        let id = transfer.clone();
        let save = move || {
            if is_saved {
                return Ok(None);
            }
            if is_usual {
                fs::create_dir_all(&folder)?;
            }
            match known.filter(|file| file.is_folder) {
                Some(file) => save_folder(&id, &path, &file.name, &folder).map(Some),
                None => save_file(&path, &name, &folder).map(Some),
            }
        };
        self.job(save, move |work, saved| {
            let result = match saved {
                Ok(place) => {
                    if let Some(place) = place {
                        work.remember(&transfer, &place)?;
                    }
                    let _ = fs::remove_dir_all(unpacking_place(&transfer, &work.folder()));
                    PlaceResult::Done
                }
                Err(error) => {
                    work.log.note("Not saved", &error);
                    match error {
                        crate::failure::Failure::Bound(BoundError::DiskFull) => PlaceResult::DiskFull,
                        crate::failure::Failure::Bound(BoundError::Damaged) => PlaceResult::Damaged,
                        _ => PlaceResult::Unavailable,
                    }
                }
            };
            work.files.has_folder = result != PlaceResult::Unavailable || work.folder().is_dir();
            then(work, result)
        });
    }

    /// Notes where a file is, for "Show in folder".
    fn remember(&mut self, transfer: &[u8], place: &Path) -> Done {
        let settings = &mut self.vault.settings;
        // Only a convenience, so old ones needn't be exact.
        if settings.all(SAVED).count() >= MOST_SAVED {
            let gone: Vec<_> = settings.all(SAVED).filter(|(_, place)| !Path::new(place).exists()).map(|(name, _)| name.to_owned()).collect();
            for name in gone {
                settings.set(&format!("{SAVED}{name}"), None)?;
            }
        }
        settings.set(&format!("{SAVED}{}", hex(transfer)), Some(&text(place)))
    }

    pub fn forget_saved_places(&mut self) -> Done {
        let all: Vec<_> = self.vault.settings.all(SAVED).map(|(name, _)| format!("{SAVED}{name}")).collect();
        all.iter().map(String::as_str).chain([CLEARED]).try_for_each(|name| self.vault.settings.set(name, None))
    }

    /// Cleans up after a Bound that was stopped while it unpacked a folder.
    pub fn settle_leftovers(&mut self) {
        let folder = self.folder();
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(transfer) = name.strip_prefix(UNPACKING).and_then(unhex) else { continue };
            if let Some(saved) = settle_private(&text(&entry.path()), &text(&folder)) {
                self.note(|work| work.remember(&transfer, &folder.join(saved.name)));
            }
            let _ = fs::remove_dir_all(entry.path());
        }
    }

    // MARK: What the owner reads

    pub fn shown_files(&self, identity: &Identity) -> Vec<ShownFile> {
        let (near, devices) = (self.near.devices(), identity.devices());
        let cleared: BTreeSet<_> = self.vault.settings.get(CLEARED).unwrap_or_default().split(' ').collect();
        let show = |file: &TransferInfo| {
            let reach = reach(file, &devices, &near, &self.relay);
            let elsewhere = file.elsewhere.as_ref().map(|elsewhere| name_of(identity, &elsewhere.device));
            let other = if file.is_for_any && file.is_sending {
                elsewhere.clone().filter(|_| is_over(file)).unwrap_or_else(|| "Any of my devices".into())
            } else {
                name_of(identity, &file.device)
            };
            let moved = self
                .files
                .moved
                .get(&file.id)
                .filter(|_| matches!(reach, Reach::Nearby | Reach::Relay) && !is_over(file) && !is_sent(file) && file.size > 0);
            let place = self.vault.settings.get(&format!("{SAVED}{}", hex(&file.id)));
            ShownFile {
                status: self.status(file, &other, elsewhere.as_deref(), reach),
                detail: advice(file, &other, elsewhere.as_deref(), reach),
                moved: moved.map(|moved| Moved {
                    part: (*moved as f64 / file.size as f64).min(1.0),
                    text: format!("{} of {}", shown_size(*moved), shown_size(file.size)),
                }),
                place: place.filter(|_| !file.is_sending && file.status == TransferStatus::Delivered).map(Into::into),
                size: shown_size(file.size),
                has_failed: matches!(file.status, TransferStatus::Failed { .. } | TransferStatus::Expired)
                    || file.is_sending && file.status == TransferStatus::Declined,
                asks: asks(file) && reach != Reach::Removed,
                can_cancel: file.is_sending && file.status == TransferStatus::Waiting,
                can_retry: file.is_sending && file.status == (TransferStatus::Failed { problem: TransferProblem::NoSpace }),
                is_over: is_over(file),
                is_cleared: cleared.contains(key(file).as_str()),
                id: file.id.clone(),
                is_sending: file.is_sending,
                name: file.name.clone(),
                other,
                sent: file.created_at,
                thumbnail: file.thumbnail.clone(),
                is_folder: file.is_folder,
            }
        };
        self.files.all.iter().map(show).collect()
    }

    /// A few words about where a file is.
    fn status(&self, file: &TransferInfo, name: &str, elsewhere: Option<&str>, reach: Reach) -> String {
        if let Some(text) = status_elsewhere(file, elsewhere) {
            return text;
        }
        let is_over_at_relay = !file.is_sending && file.relay_copy == RelayCopy::Over && reach != Reach::Nearby;
        let way = |yes: &str, no: &str| (if file.is_sending { yes } else { no }).to_owned();
        match (&file.status, reach) {
            _ if is_sent(file) => "Sent".into(),
            (TransferStatus::Waiting, Reach::Nearby | Reach::Relay) if file.is_sending => "Sending".into(),
            (TransferStatus::Waiting, Reach::RelayOffline) if file.is_sending => "Not sent, relay offline".into(),
            (TransferStatus::Waiting, Reach::RelayFull) if file.is_sending => "Not sent, relay full".into(),
            (TransferStatus::Waiting, Reach::RelayTooOld) if file.is_sending => "Not sent, update your relay".into(),
            (TransferStatus::Waiting, Reach::TooLarge(limit)) if file.is_sending => too_large(limit),
            (TransferStatus::Waiting, Reach::TurnedOff) if file.is_sending && file.is_for_any => "Not sent, sending is turned off".into(),
            (TransferStatus::Waiting, Reach::TurnedOff) if file.is_sending => format!("Not sent, turned off for {name}"),
            (TransferStatus::Waiting, _) if file.is_sending && file.is_for_any => "Not sent, no device nearby".into(),
            (TransferStatus::Waiting, _) if file.is_sending => format!("Not sent, {name} not nearby"),
            (TransferStatus::Waiting, Reach::Removed) => "No longer available".into(),
            (TransferStatus::Waiting, _) if is_over_at_relay => "No longer available".into(),
            (TransferStatus::Waiting, _) => format!("{}, {}", kind(file), shown_size(file.size)),
            (TransferStatus::Accepted, Reach::Removed) => "Not received, no longer available".into(),
            (TransferStatus::Accepted, _) if is_over_at_relay => "Not received, no longer available".into(),
            (TransferStatus::Accepted, Reach::Nearby | Reach::Relay) => "Receiving".into(),
            (TransferStatus::Accepted, Reach::RelayOffline) => "Not received, relay offline".into(),
            (TransferStatus::Accepted, Reach::TurnedOff) => format!("Not received, turned off for {name}"),
            (TransferStatus::Accepted, _) => format!("Not received, {name} not nearby"),
            (TransferStatus::Delivered, _) => way("Delivered", "Received"),
            (TransferStatus::Declined, _) => way("Not delivered, declined", "Declined"),
            (TransferStatus::Expired, _) => way("Not delivered, expired", "Not received, expired"),
            (TransferStatus::Cancelled, _) if is_cancelling(file) => "Cancelling".into(),
            (TransferStatus::Cancelled, _) => "Cancelled".into(),
            (TransferStatus::Failed { problem: TransferProblem::CannotOpen }, _) => {
                way("Not delivered, can't be opened", "Not received, can't be opened")
            }
            (TransferStatus::Failed { problem: TransferProblem::Damaged }, _) => way("Not delivered, file damaged", "Not received, file damaged"),
            (TransferStatus::Failed { problem: TransferProblem::NoSpace }, _) if file.is_sending => "Not delivered, storage full".into(),
            (TransferStatus::Failed { problem: TransferProblem::NoSpace }, _) => {
                // While it's put together, one of its parts is there twice. A folder is unpacked besides.
                let needed = missing(if file.is_folder { file.size * 2 } else { file.size }, 65 << 20, self.vault.free_space());
                needed.map_or_else(|| "Not saved, storage full".into(), |needed| format!("Not saved, {needed} needed"))
            }
        }
    }
}

// MARK: Words

fn name_of(identity: &Identity, device: &[u8]) -> String {
    identity.devices().iter().find(|one| one.id == device).map_or_else(|| "Removed device".into(), shown_name)
}

fn reach(file: &TransferInfo, devices: &[DeviceInfo], near: &BTreeSet<Vec<u8>>, relay: &Relay) -> Reach {
    let Some(me) = devices.iter().find(|device| device.is_this_device) else { return Reach::Away };
    if file.is_for_any && file.is_sending {
        // Another one that's near, or that uses the relay, doesn't help.
        let others: Vec<_> =
            devices.iter().filter(|device| !device.is_this_device && device.rules.receives && file.openers.contains(&device.id)).collect();
        return if !me.rules.sends {
            Reach::TurnedOff
        } else if others.is_empty() {
            Reach::Away
        } else if others.iter().any(|device| near.contains(&device.id)) {
            Reach::Nearby
        } else {
            reach_through_relay(file, me.rules.uses_relay && others.iter().any(|device| device.rules.uses_relay), relay)
        };
    }
    let Some(other) = devices.iter().find(|device| device.id == file.device) else {
        return if file.is_sending { Reach::Away } else { Reach::Removed };
    };
    let (sender, receiver) = if file.is_sending { (me, other) } else { (other, me) };
    if !sender.rules.sends || !receiver.rules.receives {
        Reach::TurnedOff
    } else if near.contains(&other.id) {
        Reach::Nearby
    } else {
        reach_through_relay(file, me.rules.uses_relay && other.rules.uses_relay, relay)
    }
}

fn reach_through_relay(file: &TransferInfo, is_allowed: bool, relay: &Relay) -> Reach {
    if relay.address.is_some() && !is_allowed {
        return Reach::OnlyNearby;
    }
    // What this device receives has to be on the relay already.
    let can_use_relay = if file.is_sending { file.relay_copy != RelayCopy::Over } else { file.relay_copy == RelayCopy::Something };
    if relay.address.is_none() || !can_use_relay {
        return Reach::Away;
    }
    // The core forgets what a relay said once that one was updated.
    let refusal = if file.is_for_any { file.refusal } else { relay.not_taken.get(&file.id).copied() };
    match (refusal, relay.state) {
        (Some(RelayRefusal::Full), _) => Reach::RelayFull,
        (Some(RelayRefusal::TooLarge), _) => Reach::TooLarge(relay.largest_file()),
        // Only other people's relays say so.
        (Some(RelayRefusal::Gone), _) => Reach::Away,
        (None, RelayState::Online | RelayState::Connecting) => Reach::Relay,
        (None, RelayState::Offline) => Reach::RelayOffline,
        (None, RelayState::TooOld) => Reach::RelayTooOld,
        (None, RelayState::Refused | RelayState::Unknown | RelayState::WrongTime | RelayState::TurnedOff) => Reach::Away,
    }
}

/// It waits for the owner's answer, and can still be had.
fn asks(file: &TransferInfo) -> bool {
    let is_saving = file.elsewhere.as_ref().is_some_and(|elsewhere| elsewhere.state == ElsewhereState::Saving);
    !file.is_sending && file.status == TransferStatus::Waiting && file.relay_copy != RelayCopy::Over && !file.is_taken && !is_saving
}

/// What another of the owner's devices does or did with a file that both could take.
fn status_elsewhere(file: &TransferInfo, place: Option<&str>) -> Option<String> {
    let (state, place) = (file.elsewhere.as_ref().map(|elsewhere| elsewhere.state), place.unwrap_or("another device"));
    let is_saving = file.is_taken || state == Some(ElsewhereState::Saving);
    match (&file.status, state) {
        (TransferStatus::Cancelled, Some(ElsewhereState::Saved)) => Some(format!("Saved on {place}")),
        (TransferStatus::Cancelled, Some(ElsewhereState::Declined)) => Some(format!("Declined on {place}")),
        (TransferStatus::Waiting, _) if !file.is_sending && is_saving => Some(format!("Saving on {place}")),
        // The owner chose to save it here a moment later.
        (TransferStatus::Accepted, _) if is_saving => Some(format!("Being saved on {place}")),
        _ => None,
    }
}

/// Only where there's something to do, or more to know.
fn advice(file: &TransferInfo, name: &str, elsewhere: Option<&str>, reach: Reach) -> Option<String> {
    if !file.is_sending || is_sent(file) {
        return None;
    }
    let other = if file.is_for_any { "another of your devices" } else { name };
    match (&file.status, reach) {
        (TransferStatus::Delivered, _) if file.is_for_any => elsewhere.map(|place| format!("Saved on {place}")),
        (TransferStatus::Expired | TransferStatus::Failed { problem: TransferProblem::Damaged | TransferProblem::CannotOpen }, _) => {
            Some(format!("Choose the {} again. Bound didn't keep a copy.", if file.is_folder { "folder" } else { "file" }))
        }
        (TransferStatus::Waiting, Reach::TurnedOff) if file.is_for_any => Some("Change it on another of your devices.".into()),
        (TransferStatus::Waiting, Reach::TurnedOff) => Some(format!("Change it in {name}, under Devices.")),
        (TransferStatus::Waiting, Reach::Away | Reach::RelayTooOld) => Some(format!("Open Bound on {other} near this PC. It will be sent then.")),
        (TransferStatus::Waiting, Reach::OnlyNearby) => {
            let which = if file.is_for_any { "some" } else { "one" };
            Some(format!("The relay is off for {which} of your devices. Open Bound on {other} near this PC."))
        }
        (TransferStatus::Waiting, Reach::TooLarge(_)) => Some(format!("Send it when {other} is nearby.")),
        _ => None,
    }
}

fn kind(file: &TransferInfo) -> String {
    let ending = Path::new(&file.name).extension().map(|ending| ending.to_string_lossy().to_uppercase());
    match file.media_type.split('/').next() {
        _ if file.is_folder => "Folder".into(),
        Some("image") => "Photo".into(),
        Some("video") => "Video".into(),
        _ => ending.unwrap_or_else(|| "File".into()),
    }
}

/// As Windows counts, with 1,024 bytes to a KB.
pub fn shown_size(bytes: u64) -> String {
    size_in(bytes, 1024.0)
}

/// As the relay counts, and whoever set it up, with 1,000 bytes to a KB.
pub fn decimal_size(bytes: u64) -> String {
    size_in(bytes, 1000.0)
}

fn size_in(bytes: u64, step: f64) -> String {
    let (mut size, mut unit) = (bytes as f64, "bytes");
    for next in ["KB", "MB", "GB", "TB"] {
        // So that nothing is "1,024 KB".
        if size < 999.5 {
            break;
        }
        (size, unit) = (size / step, next);
    }
    match unit {
        "bytes" if bytes == 1 => "1 byte".into(),
        "bytes" | "KB" => format!("{size:.0} {unit}"),
        _ if size < 99.95 => format!("{size:.1} {unit}").replace(".0 ", " "),
        _ => format!("{size:.0} {unit}"),
    }
}

/// How much more space is needed, if there isn't enough.
fn missing(size: u64, more: u64, free: Option<u64>) -> Option<String> {
    let needed = size + size / 1000 + more;
    free.filter(|free| needed > *free).map(|free| shown_size(needed - free))
}

/// Other devices only need to know photos and videos from the rest: those go to Photos on an iPhone.
fn media_type(name: &str) -> &'static str {
    let ending = Path::new(name).extension().map(|ending| ending.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "webp" => "image/webp",
        "tif" | "tiff" => "image/tiff",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "dng" => "image/x-adobe-dng",
        "mp4" => "video/mp4",
        "m4v" => "video/x-m4v",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

// MARK: The disk

fn look_at(picked: Picked) -> Result<ToGo, BoundError> {
    let path = Path::new(&picked.path);
    let found = fs::metadata(path).map_err(|_| BoundError::Unreadable)?;
    if found.is_dir() {
        let folder = FolderToSend::find(&picked.path)?;
        let info = folder.info();
        return Ok(ToGo { path: picked.path, name: info.name, size: info.size, thumbnail: None, folder: Some(folder) });
    }
    fs::File::open(path).map_err(|_| BoundError::Unreadable)?;
    let name = path.file_name().ok_or(BoundError::Unreadable)?.to_string_lossy().into_owned();
    Ok(ToGo { name, size: found.len(), thumbnail: picked.thumbnail, folder: None, path: picked.path })
}

fn why_unreadable(error: &BoundError) -> Option<Problem> {
    match error {
        BoundError::Unreadable => Some(Problem::new("Not sent, file can't be read")),
        BoundError::TooManyItems => Some(Problem::new("Not sent, too many files")),
        BoundError::PathTooLong => Some(Problem::with("Not sent, names too long", "Use shorter names or fewer folders inside each other.")),
        _ => None,
    }
}

fn save_file(path: &str, name: &str, folder: &Path) -> Done<PathBuf> {
    // It's marked first, so that it's never there without. A copy to another disk may lose that.
    system::mark_as_downloaded(Path::new(path))?;
    let place = PathBuf::from(place_file(path, &text(folder), name)?);
    let _ = system::mark_as_downloaded(&place);
    Ok(place)
}

fn unpacking_place(transfer: &[u8], folder: &Path) -> PathBuf {
    folder.join(format!("{UNPACKING}{}", hex(transfer)))
}

/// Unpacks a folder under another name next to where it goes, which is on the same disk. The caller notes where
/// it is, and only then deletes what's left of the other. If Bound is stopped before that, doing it again never
/// makes a second one.
fn save_folder(transfer: &[u8], path: &str, name: &str, folder: &Path) -> Done<PathBuf> {
    let private = unpacking_place(transfer, folder);
    if let Some(saved) = settle_private(&text(&private), &text(folder)) {
        return Ok(folder.join(saved.name));
    }
    // The packed one stays until the other is whole.
    if system::free_space(folder).is_some_and(|free| free < fs::metadata(path).map_or(0, |file| file.len())) {
        return Err(BoundError::DiskFull.into());
    }
    let marking = Marking { private: private.clone(), is_hidden: AtomicBool::new(false) };
    unpack_folder(path, name, &text(&private), Some(Arc::new(marking)))?;
    Ok(folder.join(leave_private(&text(&private), &text(folder), name)?.name))
}

struct Marking {
    private: PathBuf,
    is_hidden: AtomicBool,
}

impl UnpackingProgress for Marking {
    fn made(&self, path: String) -> bool {
        if !self.is_hidden.swap(true, Ordering::Relaxed) {
            system::hide(&self.private);
        }
        let path = Path::new(&path);
        // The sender hears "Delivered" after this, so it has to be on the disk.
        let keep = || fs::OpenOptions::new().write(true).open(path)?.sync_all();
        !path.is_file() || system::mark_as_downloaded(path).and_then(|()| keep()).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_in_explorer() {
        let sizes = [0, 1, 999, 1000, 1024, 1_048_576, 3_355_443, 999 << 20, 1 << 30, 5 << 40];
        assert_eq!(sizes.map(shown_size), ["0 bytes", "1 byte", "999 bytes", "1 KB", "1 KB", "1 MB", "3.2 MB", "999 MB", "1 GB", "5 TB"]);
    }

    fn device(number: u8, uses_relay: bool) -> DeviceInfo {
        DeviceInfo {
            id: vec![number],
            name: None,
            added: 0,
            in_hardware: true,
            is_this_device: number == 1,
            last_contact: None,
            may_miss_a_removal: false,
            rules: DeviceRules { sends: true, receives: true, uses_relay },
        }
    }

    /// Between this device, which is 1, and device 2.
    fn file(is_sending: bool, relay_copy: RelayCopy) -> TransferInfo {
        TransferInfo {
            id: vec![9],
            is_sending,
            device: vec![2],
            name: "a.pdf".into(),
            media_type: "application/pdf".into(),
            size: 1,
            created_at: 0,
            expires_at: 0,
            status: if is_sending { TransferStatus::Waiting } else { TransferStatus::Accepted },
            relay_copy,
            thumbnail: None,
            person: None,
            preview: None,
            is_taken: false,
            elsewhere: None,
            refusal: None,
            is_folder: false,
            is_for_any: false,
            openers: vec![],
        }
    }

    fn relay(state: RelayState) -> Relay {
        let mut relay = Relay::default();
        (relay.address, relay.state) = (Some("relay.example".into()), state);
        relay
    }

    #[test]
    fn a_direct_connection_comes_before_the_relay() {
        let (devices, file) = ([device(1, true), device(2, true)], file(true, RelayCopy::Nothing));
        let (near, nobody) = (BTreeSet::from([vec![2]]), BTreeSet::new());
        for state in [RelayState::Online, RelayState::Offline, RelayState::TooOld] {
            assert!(reach(&file, &devices, &near, &relay(state)) == Reach::Nearby);
        }
        assert!(reach(&file, &devices, &nobody, &Relay::default()) == Reach::Away);
        assert!(reach(&file, &devices, &nobody, &relay(RelayState::Online)) == Reach::Relay);
        assert!(reach(&file, &devices, &nobody, &relay(RelayState::Offline)) == Reach::RelayOffline);
        assert!(reach(&file, &devices, &nobody, &relay(RelayState::TooOld)) == Reach::RelayTooOld);
        assert!(reach(&file, &devices, &nobody, &relay(RelayState::Refused)) == Reach::Away);
        for devices in [[device(1, false), device(2, true)], [device(1, true), device(2, false)]] {
            assert!(reach(&file, &devices, &near, &relay(RelayState::Online)) == Reach::Nearby);
            assert!(reach(&file, &devices, &nobody, &relay(RelayState::Online)) == Reach::OnlyNearby);
        }
    }

    #[test]
    fn a_file_comes_through_the_relay_only_once_it_is_there() {
        let (devices, nobody, relay) = ([device(1, true), device(2, true)], BTreeSet::new(), relay(RelayState::Online));
        for (copy, expected) in [(RelayCopy::Nothing, Reach::Away), (RelayCopy::Something, Reach::Relay), (RelayCopy::Over, Reach::Away)] {
            assert!(reach(&file(false, copy), &devices, &nobody, &relay) == expected);
        }
    }

    #[test]
    fn says_why_the_relay_does_not_have_a_file() {
        let (devices, nobody, mut relay) = ([device(1, true), device(2, true)], BTreeSet::new(), relay(RelayState::Online));
        let mut file = file(true, RelayCopy::Nothing);
        relay.not_taken.insert(file.id.clone(), RelayRefusal::Full);
        assert!(reach(&file, &devices, &nobody, &relay) == Reach::RelayFull);
        relay.not_taken.insert(file.id.clone(), RelayRefusal::TooLarge);
        assert!(reach(&file, &devices, &nobody, &relay) == Reach::TooLarge(None));
        assert_eq!(advice(&file, "My Mac", None, Reach::TooLarge(None)).as_deref(), Some("Send it when My Mac is nearby."));
        assert_eq!(advice(&file, "My Mac", None, Reach::RelayOffline), None);
        // Nothing is left to do once the relay has it.
        file.relay_copy = RelayCopy::Everything;
        assert!(is_sent(&file) && advice(&file, "My Mac", None, Reach::Away).is_none());
    }

    #[test]
    fn says_how_much_is_missing() {
        assert_eq!(missing(1000, 0, Some(1001)), None);
        assert_eq!(missing(1000, 0, None), None);
        assert_eq!(missing(10 << 20, 0, Some(0)).as_deref(), Some("10 MB"));
    }
}
