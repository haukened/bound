//! Files on their way: picking and sending them, saving those that arrive, and what the owner reads about them.
//! `FilesModel.swift` and `FolderInbox.swift` have the same rules.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bound_ffi::*;

use crate::{
    failure::{Done, Failure},
    log::Detail,
    near::OtherSide,
    net::has_network,
    people::{other_side, why_paused},
    photos::{Arrived, is_photo},
    platform::{Platform, System},
    relay::{Relay, too_large},
    settings::Settings,
    shown::*,
    their_relays::TheirRelays,
    vault::{hex, now, random_name, text, unhex},
    work::{Work, receivers, shown_name},
};

pub const SAVES_AUTOMATICALLY: &str = "saves-automatically";
pub const HOURS: &str = "hours";
const FOLDER: &str = "folder";
/// Where each file was saved, by its transfer.
const SAVED: &str = "saved-";
pub const MOST_SAVED: usize = 500;
/// The files that "Clear" took off Home.
const CLEARED: &str = "cleared";
/// Where a folder is unpacked, by its transfer.
const UNPACKING: &str = ".bound-folder-";
/// Which folder that's in, for as long as it's there.
const UNPACKS: &str = "unpacks-";
/// Where a file is copied to on a phone before it gets its name, by its transfer.
const COPIES: &str = "copies-";
const COPY: &str = ".bound-";
/// What the core keeps in there.
const UNPACKED: &str = "unpacked";
/// Names whichever of the owner's devices takes a file. No device has this ID.
const ANY: &[u8] = b"any";
const ANY_NAME: &str = "Any of my devices";
const ONLY_OWN_DEVICES: &str = "Folders only go to your own devices. Compress it to send it to a person.";

pub struct Files {
    /// Newest first.
    pub all: Vec<TransferInfo>,
    /// When that was read, in seconds since 1970.
    listed: u64,
    /// How many bytes of a file have gone or arrived since Bound started.
    moved: BTreeMap<Vec<u8>, u64>,
    picked: Option<Pick>,
    /// How often something was picked.
    picks: u32,
    /// The files whose covered pictures the owner wants to see.
    previews: BTreeSet<Vec<u8>>,
    /// How many jobs look at files or encrypt them.
    jobs: usize,
    /// Where files go until the owner chooses.
    usual: PathBuf,
    has_folder: bool,
    /// Whether any device can be near, and when that's looked at again.
    pub has_network: bool,
    next_look: Option<Instant>,
}

#[derive(Clone)]
struct Pick {
    /// Tells it from others.
    number: u32,
    files: Vec<ToGo>,
    receiver: Option<Vec<u8>>,
    /// The receiver is a person whose devices left no keys here yet. Nothing can be encrypted until then, so this
    /// stays, with how many hours the files may take once they're sent.
    waits: Option<u32>,
}

/// A file or folder that was picked.
#[derive(Clone)]
struct ToGo {
    path: String,
    name: String,
    size: u64,
    thumbnail: Option<Vec<u8>>,
    folder: Option<Arc<FolderToSend>>,
    /// Only has to be there.
    _copy: Option<Arc<Copy>>,
}

/// A folder with a copy that only Bound has. It's deleted with the last that needs it.
struct Copy(PathBuf);

impl Drop for Copy {
    fn drop(&mut self) {
        // What's left goes at the next start.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Whether the other device can be reached now, or why not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Nearby,
    Away,
    /// This device isn't on any network, and nothing else would do.
    NoNetwork,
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
    /// Something about the person has to be settled first.
    Paused,
    /// The device or person was removed.
    Removed,
    /// The person's relay takes nothing more for them from here.
    Gone,
    /// The person's relay doesn't know this side. Their devices may not have been there yet.
    Unknown,
    /// The clocks of this device and the person's relay differ.
    WrongTime,
    /// It's too large for a network that costs something.
    NeedsWifi,
}

impl Files {
    pub fn new(usual: PathBuf, settings: &Settings) -> Self {
        let mut files = Self {
            all: vec![],
            listed: 0,
            moved: BTreeMap::new(),
            picked: None,
            picks: 0,
            previews: BTreeSet::new(),
            jobs: 0,
            usual,
            has_folder: true,
            has_network: true,
            next_look: None,
        };
        files.has_folder = settings.get(FOLDER).is_none_or(|folder| files.is_there(Path::new(folder)));
        files
    }

    /// The usual folder is made once it's needed.
    fn is_there(&self, folder: &Path) -> bool {
        folder == self.usual || folder.is_dir()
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
        self.previews.clear();
        self.picked = None;
    }
    /// Also what jobs are doing.
    pub fn forget_all(&mut self) {
        self.forget();
        self.jobs = 0;
    }
    /// The folder is there, or is made when a file comes.
    pub fn folder_changed(&mut self, has_folder: bool) {
        self.has_folder = has_folder;
    }
    pub fn show_preview(&mut self, file: Vec<u8>, on: bool) {
        if on {
            self.previews.insert(file)
        } else {
            self.previews.remove(&file)
        };
    }
    pub fn note_moved(&mut self, transfer: Vec<u8>, bytes: u64) {
        self.moved.insert(transfer, bytes);
    }

    /// How many files for the owner's devices wait at the relay.
    pub fn count_sent(&self) -> usize {
        self.all.iter().filter(|file| is_sent(file) && file.person.is_none()).count()
    }

    /// Whether this device has something to send to another one or to a person, or wants something from them.
    pub fn has_work_with(&self, other: &OtherSide) -> bool {
        self.all.iter().any(|file| {
            if file.is_sending {
                let is_for_other = file.is_for_any && matches!(other, OtherSide::Device(_)) || other_side(file) == *other;
                file.status == TransferStatus::Waiting && is_for_other
            } else {
                file.status == TransferStatus::Accepted && other_side(file) == *other
            }
        })
    }

    /// When something was last sent to a person.
    pub fn last_sent(&self, person: &[u8]) -> u64 {
        let sent = self.all.iter().filter(|file| file.is_sending && file.person.as_deref() == Some(person));
        sent.map(|file| file.created_at).max().unwrap_or_default()
    }

    /// How many files from a person aren't saved yet.
    pub fn waiting_from(&self, person: &[u8]) -> usize {
        self.all.iter().filter(|file| !file.is_sending && !is_over(file) && file.person.as_deref() == Some(person)).count()
    }
}

fn is_over(file: &TransferInfo) -> bool {
    !matches!(file.status, TransferStatus::Waiting | TransferStatus::Accepted)
}

/// The relay has all of it, so this device can go offline.
pub fn is_sent(file: &TransferInfo) -> bool {
    file.is_sending && file.status == TransferStatus::Waiting && file.relay_copy == RelayCopy::Everything
}

/// The relay hasn't heard yet that it was cancelled.
fn is_cancelling(file: &TransferInfo) -> bool {
    file.is_sending && file.status == TransferStatus::Cancelled && matches!(file.relay_copy, RelayCopy::Something | RelayCopy::Everything)
}

/// It waits until it's at the relay of the person who gets it, or near them.
fn waits_for_person(file: &TransferInfo) -> bool {
    file.is_sending && file.status == TransferStatus::Waiting && file.person.is_some()
}

/// Tells a file from one that another device happened to name the same.
fn key(file: &TransferInfo) -> String {
    format!("{}{}", hex(&file.id), if file.is_sending { "s" } else { "r" })
}

/// What to tell the core about a file that couldn't be saved.
pub fn place_result(error: &Failure) -> PlaceResult {
    match error {
        Failure::Bound(BoundError::DiskFull) => PlaceResult::DiskFull,
        Failure::Bound(BoundError::Damaged) => PlaceResult::Damaged,
        _ => PlaceResult::Unavailable,
    }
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
            has_chosen_folder: self.platform.phone.is_some() || self.vault.settings.get(FOLDER).is_some(),
            saves_automatically: self.saves_automatically(),
            hours: self.vault.settings.get(HOURS).and_then(|hours| hours.parse().ok()).unwrap_or(7 * 24),
            shown_to_people: self.is_shown_to_people(),
            notifies: self.notifies(),
            is_logging: self.log.is_on(),
            log: self.log.file().map(|file| text(&file)),
            cellular: self.cellular(),
        }
    }

    fn folder(&self) -> PathBuf {
        self.vault.settings.get(FOLDER).map_or_else(|| self.files.usual.clone(), PathBuf::from)
    }

    pub fn use_folder(&mut self, folder: &str) -> Done {
        if self.platform.phone.is_some() {
            return Ok(());
        }
        self.vault.settings.set(FOLDER, Some(folder))?;
        self.files.has_folder = self.files.is_there(Path::new(folder));
        // Files that couldn't be saved can now.
        self.update_transfers();
        Ok(())
    }

    /// Reads the list again.
    pub fn refresh_files(&mut self) {
        self.try_to("files", "Files not listed", |work| {
            let (transfers, identity) = (work.vault.transfers()?, work.vault.identity()?);
            work.files.listed = now();
            let before = std::mem::replace(&mut work.files.all, transfers.list(&identity, work.files.listed)?);
            work.log_files(&before);
            let over: BTreeSet<_> = work.files.all.iter().filter(|file| is_over(file) || is_sent(file)).map(|file| file.id.clone()).collect();
            work.files.moved.retain(|transfer, _| !over.contains(transfer));
            // With no relay, nothing waits anywhere that this device doesn't know of.
            work.vault.destroy_spent_prekeys(identity.relay().is_none() || work.relay.has_checked_inbox())
        });
    }

    /// Notes those that are new or further than before.
    fn log_files(&self, before: &[TransferInfo]) {
        if !self.log.is_on() {
            return;
        }
        for file in &self.files.all {
            let same = |one: &&TransferInfo| one.id == file.id && one.is_sending == file.is_sending;
            if before.iter().find(same).is_none_or(|one| one.status != file.status || one.relay_copy != file.relay_copy) {
                let what = if file.is_sending { "Sending" } else { "Receiving" };
                let (id, device) = (Detail::File(&file.id), Detail::Device(&file.device));
                self.log.add("files", what, &[id, device, Detail::State(&file.status), Detail::AtRelay(file.relay_copy)]);
            }
        }
    }

    pub fn tick_files(&mut self) {
        // It only matters for files that are on their way.
        if self.files.next_look.is_none_or(|time| time <= Instant::now()) && self.files.all.iter().any(|file| !is_over(file)) {
            self.files.has_network = has_network(&self.platform);
            self.files.next_look = Some(Instant::now() + Duration::from_secs(5));
        }
        // The core allows for clocks that differ by 5 minutes. A file that arrives just then goes on, so it isn't
        // asked about more than once a minute.
        let now = now();
        if now >= self.files.listed + 60 && self.files.all.iter().any(|file| !is_over(file) && file.expires_at + 5 * 60 < now) {
            self.refresh_files();
        }
    }

    // MARK: Picking and sending

    pub fn pick(&mut self, files: Vec<Picked>, receiver: Option<Vec<u8>>) {
        // From here on, the copies go whatever happens.
        let files: Vec<_> = files.into_iter().map(|file| (file.copied_to.clone().map(|to| Arc::new(Copy(to.into()))), file)).collect();
        if files.is_empty() {
            return;
        }
        if let Some(problem) = self.why_not_sent() {
            self.problem = Some(problem);
            return;
        }
        self.files.jobs += 1;
        let look = move || files.into_iter().map(|(copy, file)| look_at(file, copy)).collect::<Result<Vec<_>, _>>();
        self.job(look, move |work, found| {
            work.files.jobs -= 1;
            match found {
                Ok(files) => {
                    work.files.picks += 1;
                    work.files.picked = Some(Pick { number: work.files.picks, files, receiver, waits: None });
                }
                // Rather none than only some.
                Err(error) => work.problem = Some(why_unreadable(&error).unwrap_or_else(|| Problem::new("Not sent, file can't be read"))),
            }
            Ok(())
        });
    }

    /// Why nothing can be sent now.
    pub fn why_not_sent(&self) -> Option<Problem> {
        if self.stage == Stage::Failed {
            return Some(Problem::with("Bound can't open its data", self.platform.wording.restart()));
        }
        let Some(identity) = self.identity.as_ref().filter(|_| self.stage == Stage::Ready) else {
            return Some(Problem::with("Not set up", format!("Set up this {}, then try again.", self.platform.wording.device)));
        };
        if self.deletion.is_some() {
            return Some(Problem::with("Sending paused", "Open Bound to go on."));
        }
        if identity.conflict().is_some() {
            return Some(Problem::with("Sending paused", "Your devices changed twice."));
        }
        if self.can_send(identity) {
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
            name: ANY_NAME.into(),
            detail: "Save it on the one you want".into(),
            kind: ReceiverKind::Any,
            problem: None,
            added: None,
            warning: None,
        });
        // Nobody else gets a folder just because the person can't.
        let gets_all = |receiver: &Vec<u8>| folders.is_empty() || self.people.find(receiver).is_none();
        let usual = || if let [only] = &devices[..] { Some(only.id.clone()) } else { None };
        let receiver = if pick.receiver.is_some() { pick.receiver.clone().filter(gets_all) } else { usual() };
        let shown = devices.iter().map(|device| Receiver {
            id: device.id.clone(),
            name: shown_name(device),
            detail: if near.contains(&device.id) { "Nearby".into() } else { String::new() },
            kind: ReceiverKind::Device,
            problem: None,
            added: None,
            warning: None,
        });
        let thumbnail = pick.files.first().and_then(|file| file.thumbnail.clone());
        let people = self.receiving_people();
        let near = self.near.people();
        let only_own_devices = (!folders.is_empty() && !people.is_empty()).then(|| ONLY_OWN_DEVICES.into());
        let people = people.into_iter().map(|person| {
            let is_nearby = near.contains(&person.id);
            let why_cut_off = match &person.relay {
                _ if person.status != PersonStatus::Ready || is_nearby => None,
                None => Some(format!("{} has no relay.", person.name)),
                Some(_) => self.own_rules().filter(|rules| !rules.uses_relay).map(|_| self.relay_is_off()),
            };
            Receiver {
                id: person.id.clone(),
                name: person.name.clone(),
                detail: if is_nearby { "Nearby".into() } else { String::new() },
                kind: ReceiverKind::Person,
                problem: why_paused(person.status).map(Into::into),
                added: self.people.has_namesake(person).then_some(person.added),
                warning: why_cut_off.map(|why: String| self.near_advice(&why)),
            }
        });
        let waits = pick.waits.map(|_| {
            let name = self.person_name(pick.receiver.as_deref().unwrap_or_default());
            let advice = "Open Bound near each other, with its latest version on both. Leave this open until then.";
            Problem::with(format!("Not sent, waiting for {name}'s devices"), advice)
        });
        let receivers = any.into_iter().chain(shown).chain(people).collect();
        Some(ToSend {
            title,
            detail,
            thumbnail,
            left_out,
            has_folder: !folders.is_empty(),
            receiver,
            receivers,
            only_own_devices,
            waits,
            pick: pick.number,
        })
    }

    fn relay_is_off(&self) -> String {
        format!("The relay is off for this {}.", self.platform.wording.device)
    }

    fn person_name(&self, person: &[u8]) -> String {
        self.people.find(person).map_or_else(|| "Removed person".into(), |person| person.name.clone())
    }

    /// Tries again to send what waits for a person's keys. They may have left some meanwhile.
    pub fn send_awaited(&mut self) {
        let waiting = self.files.picked.as_ref().and_then(|pick| Some((pick.receiver.clone()?, pick.waits?, pick.number)));
        if let Some((receiver, hours, number)) = waiting {
            self.send(receiver, hours, number);
        }
    }

    /// Encrypts what was picked, one after the other, and puts it in the outbox. Only the pick with this number goes.
    pub fn send(&mut self, receiver: Vec<u8>, hours: u32, number: u32) {
        let (Some(identity), false) = (self.identity.clone(), self.files.is_busy() || self.deletion.is_some()) else { return };
        let Some(pick) = self.files.picked.take_if(|pick| pick.number == number) else { return };
        let (waited, reads) = (pick.waits.is_some(), self.people.reads);
        let is_person = waited || self.people.find(&receiver).is_some();
        if is_person && pick.files.iter().any(|file| file.folder.is_some()) {
            self.problem = Some(Problem::with("Not sent", ONLY_OWN_DEVICES));
            self.files.picked = Some(pick);
            return;
        }
        if waited {
            // It stays on screen until it's known whether that helped.
            self.files.picked = Some(pick.clone());
        }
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
            let expires_at = now() + u64::from(hours) * 3600;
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
                    None if is_person => transfers.send_to_person(&identity, to.clone(), to_send, now(), signer, silent),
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
            // The owner may have cancelled, or picked something else.
            let is_wanted = !waited || work.files.picked.take_if(|pick| pick.number == number).is_some();
            if let Some(error) = problem.filter(|_| is_wanted) {
                let waits = (is_person && error == BoundError::NoPrekeys).then_some(hours);
                if waits.is_none() {
                    let is_folder = files.first().is_some_and(|file| file.folder.is_some());
                    work.problem = Some(work.why_unsent(error, &receiver, is_person, is_folder));
                }
                // They can be sent to somebody else, or again, unless the owner has gone on to others.
                if work.files.picked.is_none() {
                    work.files.picked = Some(Pick { number, files, receiver: Some(receiver), waits });
                }
                // Keys may have come meanwhile.
                if waits.is_some() && work.people.reads != reads {
                    work.send_awaited();
                }
            }
            work.refresh_files();
            work.update_transfers();
            Ok(())
        });
    }

    fn why_unsent(&self, error: BoundError, receiver: &[u8], is_person: bool, is_folder: bool) -> Problem {
        let this = self.platform.wording.device;
        match error {
            // Something changed since they were chosen.
            BoundError::NotAllowed if is_person => Problem::new(format!("Not sent, sending to {} paused", self.person_name(receiver))),
            BoundError::NoPrekeys if receiver == ANY => {
                Problem::with("Not sent, no device nearby", format!("Open Bound on another of your devices near this {this}, then try again."))
            }
            BoundError::NoPrekeys => {
                let name = self.identity.as_ref().map_or_else(String::new, |identity| name_of(identity, receiver));
                Problem::with(format!("Not sent, {name} not nearby"), format!("Open Bound on {name} near this {this}, then try again."))
            }
            BoundError::Changed => Problem::new(if is_folder { "Not sent, folder changed" } else { "Not sent, file changed" }),
            error => why_unreadable(&error).unwrap_or_else(|| self.problem_with("Not sent", &error.into())),
        }
    }

    /// `too_late` says what happened if the file has moved on meanwhile.
    pub fn change_file(&mut self, too_late: &'static str, act: impl FnOnce(&Transfers) -> Result<(), BoundError>) {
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

    /// Sends a file again, or asks a person's relay again that was full.
    pub fn retry_file(&mut self, file: Vec<u8>) {
        let waiting = self.files.all.iter().find(|one| one.id == file && waits_for_person(one));
        match waiting.and_then(|file| file.person.clone()) {
            Some(person) => self.retry_their_relay(person),
            None => self.change_file("Not sent", |transfers| transfers.retry(file)),
        }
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
        let known = self.vault.transfers().and_then(|transfers| Ok(transfers.received(transfer.clone())?));
        self.place_known(known, Arrived { transfer, path, name }, then);
    }

    pub fn place_known(
        &mut self,
        known: Done<Option<TransferInfo>>,
        file: Arrived,
        then: impl FnOnce(&mut Work, PlaceResult) -> Done + Send + 'static,
    ) {
        // Bound may have stopped after saving it, but before the core knew.
        if self.photo(&file.transfer).is_some() {
            return self.job(|| (), |work, ()| then(work, PlaceResult::Done));
        }
        let photos = self.platform.phone.as_ref().map(|phone| phone.photos.clone());
        match (photos, &known) {
            (Some(photos), Ok(Some(photo))) if is_photo(photo) && !self.is_in_folder(&file.transfer) => {
                let media_type = photo.media_type.clone();
                self.save_in_photos(photos, file, media_type, |work, file, result| match result {
                    Some(result) => then(work, result),
                    None => {
                        work.place_in_folder(known, file, then);
                        Ok(())
                    }
                });
            }
            _ => self.place_in_folder(known, file, then),
        }
    }

    fn is_in_folder(&self, transfer: &[u8]) -> bool {
        self.vault.settings.get(&format!("{SAVED}{}", hex(transfer))).is_some_and(|saved| Path::new(saved).exists())
    }

    fn place_in_folder(
        &mut self,
        known: Done<Option<TransferInfo>>,
        file: Arrived,
        then: impl FnOnce(&mut Work, PlaceResult) -> Done + Send + 'static,
    ) {
        let Arrived { transfer, path, name } = file;
        // As above.
        let is_saved = self.is_in_folder(&transfer);
        let folder = self.folder();
        let is_usual = folder == self.files.usual;
        let is_folder = matches!(&known, Ok(Some(file)) if file.is_folder);
        // What's unfinished there is noted first.
        let is_copied = !is_folder && self.platform.phone.is_some();
        let note = format!("{}{}", if is_folder { UNPACKS } else { COPIES }, hex(&transfer));
        let before = self.vault.settings.get(&note).filter(|_| is_copied).map(PathBuf::from);
        let copy = if is_copied { random_name().map(|name| Some(folder.join(format!("{COPY}{name}")))) } else { Ok(None) };
        let noted = copy.and_then(|copy| {
            if let Some(place) = copy.as_ref().or(is_folder.then_some(&folder)).filter(|_| !is_saved) {
                self.vault.settings.set(&note, Some(&text(place)))?;
            }
            Ok(copy)
        });
        let (id, place, system) = (transfer.clone(), folder.clone(), self.platform.system.clone());
        let save = move || {
            let copy = noted?;
            if is_saved {
                return Ok(None);
            }
            if is_usual {
                fs::create_dir_all(&folder)?;
            }
            match known?.filter(|file| file.is_folder) {
                Some(file) => save_folder(&system, &id, &path, &file.name, &folder).map(Some),
                None => match copy {
                    Some(copy) => save_copy(&*system, &path, before.as_deref(), &copy, &name, &folder).map(Some),
                    None => save_file(&*system, &path, &name, &folder).map(Some),
                },
            }
        };
        self.job(save, move |work, saved| {
            let result = match saved {
                Ok(saved) => {
                    // Nothing about the owner's files may come back once their identity was deleted.
                    if let Some(saved) = saved.filter(|_| work.vault.identity().is_ok()) {
                        work.remember(&transfer, &saved)?;
                    }
                    if is_folder {
                        let _ = fs::remove_dir_all(unpacking_place(&transfer, &place));
                    }
                    PlaceResult::Done
                }
                Err(error) => {
                    work.log.add("storage", "Not saved", &[Detail::Error(&error)]);
                    place_result(&error)
                }
            };
            if is_folder || is_copied {
                work.vault.settings.set(&note, None)?;
            }
            // Even the usual one can be missing, such as on a disk that isn't there, and then it can't be made.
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
        self.forget_photos()?;
        self.forget_copies(|_, _| true);
        let all: Vec<_> = self.vault.settings.all(SAVED).map(|(name, _)| format!("{SAVED}{name}")).collect();
        all.iter().map(String::as_str).chain([CLEARED]).try_for_each(|name| self.vault.settings.set(name, None))
    }

    /// Cleans up after a Bound that was stopped while it unpacked a folder. It only looks where it noted that it did,
    /// as other programs use the owner's folder too.
    pub fn settle_leftovers(&mut self) {
        let all: Vec<_> = self.vault.settings.all(UNPACKS).map(|(name, folder)| (name.to_owned(), PathBuf::from(folder))).collect();
        for (name, folder) in all {
            let Some(transfer) = unhex(&name) else { continue };
            let hidden = unpacking_place(&transfer, &folder);
            if let Some(saved) = settle_private(&text(&hidden.join(UNPACKED)), &text(&folder)) {
                self.note(|work| work.remember(&transfer, &unpacked(&*work.platform.system, saved, &folder)));
            }
            let _ = fs::remove_dir_all(hidden);
            self.note(|work| work.vault.settings.set(&format!("{UNPACKS}{name}"), None));
        }
    }

    /// Cleans up after files that were being copied when Bound was stopped, and that don't come any more. It only tries
    /// once.
    pub fn settle_copies(&mut self) {
        self.forget_copies(|work, id| !work.is_awaited(id));
    }

    fn forget_copies(&mut self, which: impl Fn(&mut Self, &str) -> bool) {
        let all: Vec<_> = self.vault.settings.all(COPIES).map(|(id, copy)| (id.to_owned(), copy.to_owned())).collect();
        for (id, copy) in all {
            if which(self, &id) {
                let _ = fs::remove_file(copy);
                self.note(|work| work.vault.settings.set(&format!("{COPIES}{id}"), None));
            }
        }
    }

    // MARK: What the owner reads

    pub fn shown_files(&self, identity: &Identity) -> Vec<ShownFile> {
        let (near, devices) = (self.near.devices(), identity.devices());
        let cleared: BTreeSet<_> = self.vault.settings.get(CLEARED).unwrap_or_default().split(' ').collect();
        let (near_people, rules, limit) = (self.near.people(), self.own_rules(), self.relay_limit());
        let show = |file: &TransferInfo| {
            let person = file.person.as_ref().map(|id| (self.people.find(id), near_people.contains(id)));
            let reach = match &person {
                Some((known, is_near)) => match reach_of_person(file, known.map(|known| known.status), rules, *is_near) {
                    Reach::Away => reach_over_relay(file, *known, rules, &self.relay, &self.their_relays),
                    reach => reach,
                },
                None => reach(file, &devices, &near, &self.relay),
            };
            let reach = if reach == Reach::Away && !self.files.has_network { Reach::NoNetwork } else { reach };
            let is_held = reach == Reach::Relay && limit.as_ref().is_some_and(|limit| limit.holds(&file.id, file.size));
            let reach = if is_held { Reach::NeedsWifi } else { reach };
            let elsewhere = file.elsewhere.as_ref().map(|elsewhere| name_of(identity, &elsewhere.device));
            let other = self.other_name(file, identity);
            let moved = self
                .files
                .moved
                .get(&file.id)
                .filter(|_| matches!(reach, Reach::Nearby | Reach::Relay) && !is_over(file) && !is_sent(file) && file.size > 0);
            ShownFile {
                status: self.status(file, &other, elsewhere.as_deref(), reach),
                detail: match person {
                    _ if self.is_zip(file) => Some(format!("This {} can't hold some of its names or links.", self.platform.wording.device)),
                    Some((known, _)) if file.status == TransferStatus::Waiting => self.advice_for_person(file, known, reach),
                    _ => advice(&self.platform, file, &other, elsewhere.as_deref(), reach),
                },
                has_preview: has_preview(file),
                preview: file.preview.clone().filter(|_| has_preview(file) && self.files.previews.contains(&file.id)),
                send_again_to: Some(file).filter(|file| needs_another(file)).and_then(|file| self.can_get_again(file, identity)),
                person: file.person.clone(),
                moved: moved.map(|moved| Moved {
                    part: (*moved as f64 / file.size as f64).min(1.0),
                    text: format!("{} of {}", shown_size(*moved), shown_size(file.size)),
                }),
                place: self.place_of(file).map(Into::into),
                is_in_photos: self.place_of(file).is_some() && self.photo(&file.id).is_some(),
                size: shown_size(file.size),
                has_failed: matches!(file.status, TransferStatus::Failed { .. } | TransferStatus::Expired)
                    || file.is_sending && file.status == TransferStatus::Declined,
                asks: asks(file) && reach != Reach::Removed,
                way: format!("{} {}", if file.is_sending { "To" } else { "From" }, if other == ANY_NAME { "any of my devices" } else { &other }),
                can_cancel: file.is_sending && file.status == TransferStatus::Waiting,
                can_retry: file.is_sending && file.status == (TransferStatus::Failed { problem: TransferProblem::NoSpace })
                    || waits_for_person(file) && reach == Reach::RelayFull,
                can_go_now: is_held && self.can_go_now(file),
                needs_folder: self.needs_folder(file),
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

    /// What the owner calls whoever is on the other side.
    fn other_name(&self, file: &TransferInfo, identity: &Identity) -> String {
        if let Some(person) = &file.person {
            return self.person_name(person);
        }
        if !file.is_for_any || !file.is_sending {
            return name_of(identity, &file.device);
        }
        let elsewhere = file.elsewhere.as_ref().filter(|_| is_over(file));
        elsewhere.map_or(ANY_NAME.into(), |elsewhere| name_of(identity, &elsewhere.device))
    }

    pub fn name_in_notice(&self, file: &TransferInfo, identity: &Identity) -> String {
        let name = self.other_name(file, identity);
        if name == ANY_NAME { "any of your devices".into() } else { name }
    }

    /// The owner wants it, but there's no folder to save it in.
    fn needs_folder(&self, file: &TransferInfo) -> bool {
        !file.is_sending && file.status == TransferStatus::Accepted && !self.files.has_folder
    }

    /// Where a file was saved.
    fn place_of(&self, file: &TransferInfo) -> Option<&str> {
        let is_here = !file.is_sending && file.status == TransferStatus::Delivered;
        self.photo(&file.id).or_else(|| self.vault.settings.get(&format!("{SAVED}{}", hex(&file.id)))).filter(|_| is_here)
    }

    /// A folder that couldn't be unpacked here is saved as it came. One may also be called "Old.zip".
    fn is_zip(&self, file: &TransferInfo) -> bool {
        file.is_folder && !file.name.ends_with(".zip") && self.place_of(file).is_some_and(|place| place.ends_with(".zip"))
    }

    /// Only where there's something to do. Without a relay, they have to be near each other.
    fn advice_for_person(&self, file: &TransferInfo, person: Option<&PersonInfo>, reach: Reach) -> Option<String> {
        let person = person.filter(|_| file.is_sending && !is_sent(file))?;
        match reach {
            Reach::OnlyNearby => Some(self.near_advice(&self.relay_is_off())),
            Reach::RelayTooOld => Some(self.near_advice("Their relay has to be updated.")),
            Reach::Unknown => Some("Open Bound near each other.".into()),
            Reach::WrongTime => Some(self.platform.wording.check_clock()),
            Reach::TooLarge(_) => Some(format!("Send it when {} is nearby.", person.name)),
            Reach::NoNetwork => Some(join_network(&self.platform, &person.name)),
            Reach::Away if person.relay.is_none() => Some(self.near_advice(&format!("{} has no relay.", person.name))),
            Reach::Away => Some(self.near_advice("")),
            Reach::TurnedOff => Some("Change it on another of your devices.".into()),
            Reach::Paused => Some(format!("Open {} in People.", person.name)),
            Reach::Nearby | Reach::Removed | Reach::Relay | Reach::RelayOffline | Reach::RelayFull | Reach::Gone | Reach::NeedsWifi => None,
        }
    }

    /// Whoever was to get a file, if they still can.
    fn can_get_again(&self, file: &TransferInfo, identity: &Identity) -> Option<Vec<u8>> {
        if let Some(person) = &file.person {
            return self.can_send_to(person).then(|| person.clone());
        }
        if file.is_for_any {
            return identity.can_send_to_any().then(|| ANY.into());
        }
        receivers(identity).into_iter().map(|device| device.id).find(|id| *id == file.device)
    }

    /// A few words about where a file is.
    fn status(&self, file: &TransferInfo, name: &str, elsewhere: Option<&str>, reach: Reach) -> String {
        if let Some(text) = status_elsewhere(file, elsewhere) {
            return text;
        }
        if self.needs_folder(file) {
            return "Not saved, folder missing".into();
        }
        let is_over_at_relay = !file.is_sending && file.relay_copy == RelayCopy::Over && reach != Reach::Nearby;
        let way = |yes: &str, no: &str| (if file.is_sending { yes } else { no }).to_owned();
        let off = if self.platform.phone.is_some() { "Wi-Fi off" } else { "no network" };
        match (&file.status, reach) {
            _ if is_sent(file) => "Sent".into(),
            (TransferStatus::Waiting, Reach::Nearby | Reach::Relay) if file.is_sending => "Sending".into(),
            (TransferStatus::Waiting, Reach::NeedsWifi) if file.is_sending => "Waiting for Wi-Fi".into(),
            (TransferStatus::Waiting, Reach::RelayOffline) if file.is_sending && file.person.is_some() => {
                format!("Not sent, {name}'s relay is offline")
            }
            (TransferStatus::Waiting, Reach::RelayFull) if file.is_sending && file.person.is_some() => format!("Not sent, {name}'s relay is full"),
            (TransferStatus::Waiting, Reach::RelayTooOld) if file.is_sending && file.person.is_some() => {
                format!("Not sent, {name}'s relay is too old")
            }
            (TransferStatus::Waiting, Reach::Gone) if file.is_sending => "Not sent, no longer available".into(),
            (TransferStatus::Waiting, Reach::Unknown) if file.is_sending => format!("Not sent, waiting for {name}'s devices"),
            (TransferStatus::Waiting, Reach::WrongTime) if file.is_sending => "Not sent, clock is wrong".into(),
            (TransferStatus::Waiting, Reach::RelayOffline) if file.is_sending => "Not sent, relay offline".into(),
            (TransferStatus::Waiting, Reach::RelayFull) if file.is_sending => "Not sent, relay full".into(),
            (TransferStatus::Waiting, Reach::RelayTooOld) if file.is_sending => "Not sent, update your relay".into(),
            (TransferStatus::Waiting, Reach::TooLarge(limit)) if file.is_sending => too_large(limit),
            (TransferStatus::Waiting, Reach::TurnedOff) if file.is_sending && file.is_for_any => "Not sent, sending is turned off".into(),
            (TransferStatus::Waiting, Reach::TurnedOff) if file.is_sending => format!("Not sent, turned off for {name}"),
            (TransferStatus::Waiting, Reach::Paused) if file.is_sending => "Not sent, sending paused".into(),
            (TransferStatus::Waiting, Reach::NoNetwork) if file.is_sending => format!("Not sent, {off}"),
            (TransferStatus::Waiting, _) if file.is_sending && file.is_for_any => "Not sent, no device nearby".into(),
            (TransferStatus::Waiting, _) if file.is_sending => format!("Not sent, {name} not nearby"),
            (TransferStatus::Waiting, Reach::Removed) => "No longer available".into(),
            (TransferStatus::Waiting, _) if is_over_at_relay => "No longer available".into(),
            (TransferStatus::Waiting, _) => format!("{}, {}", kind(file), shown_size(file.size)),
            (TransferStatus::Accepted, Reach::Removed) => "Not received, no longer available".into(),
            (TransferStatus::Accepted, _) if is_over_at_relay => "Not received, no longer available".into(),
            (TransferStatus::Accepted, Reach::Nearby | Reach::Relay) => "Receiving".into(),
            (TransferStatus::Accepted, Reach::NeedsWifi) => "Waiting for Wi-Fi".into(),
            (TransferStatus::Accepted, Reach::NoNetwork) => format!("Not received, {off}"),
            (TransferStatus::Accepted, Reach::RelayOffline) => "Not received, relay offline".into(),
            (TransferStatus::Accepted, Reach::TurnedOff) => format!("Not received, turned off for {name}"),
            (TransferStatus::Accepted, Reach::Paused) => "Not received, sending paused".into(),
            (TransferStatus::Delivered, _) if self.is_zip(file) => "Saved as a ZIP".into(),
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
                // While it's put together, one of its parts is there twice. A folder is unpacked besides, and
                // on a phone, every file is copied.
                let is_twice = file.is_folder || self.platform.phone.is_some();
                let needed = missing(if is_twice { file.size * 2 } else { file.size }, 65 << 20, self.vault.free_space());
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
        (Some(RelayRefusal::Gone), _) => Reach::Gone,
        (None, RelayState::Online | RelayState::Connecting) => Reach::Relay,
        (None, RelayState::Offline) => Reach::RelayOffline,
        (None, RelayState::TooOld) => Reach::RelayTooOld,
        (None, RelayState::Refused | RelayState::Unknown | RelayState::WrongTime | RelayState::TurnedOff) => Reach::Away,
    }
}

/// The same for a person's file. `status` is theirs, if they're still there, and `rules` are for this device.
fn reach_of_person(file: &TransferInfo, status: Option<PersonStatus>, rules: Option<DeviceRules>, is_near: bool) -> Reach {
    match status {
        None => Reach::Removed,
        Some(PersonStatus::Ready) if !rules.is_some_and(|rules| if file.is_sending { rules.sends } else { rules.receives }) => Reach::TurnedOff,
        Some(PersonStatus::Ready) if is_near => Reach::Nearby,
        Some(PersonStatus::Ready) => Reach::Away,
        Some(_) => Reach::Paused,
    }
}

/// What a person sends comes through the owner's relay, and what they get goes through theirs. Only for somebody who
/// isn't near.
fn reach_over_relay(file: &TransferInfo, person: Option<&PersonInfo>, rules: Option<DeviceRules>, relay: &Relay, theirs: &TheirRelays) -> Reach {
    let Some(person) = person else { return Reach::Removed };
    match file.refusal {
        Some(RelayRefusal::Full) => return Reach::RelayFull,
        Some(RelayRefusal::TooLarge) => return Reach::TooLarge(None),
        Some(RelayRefusal::Gone) => return Reach::Gone,
        None => {}
    }
    // Some of it may be at the relay that they used before, and stays there.
    let is_somewhere = file.is_sending && file.relay_copy == RelayCopy::Something;
    let used = if file.is_sending { &person.relay } else { &relay.address };
    if !is_somewhere && used.is_none() {
        return Reach::Away;
    }
    if !rules.is_some_and(|rules| rules.uses_relay) {
        return Reach::OnlyNearby;
    }
    if !file.is_sending {
        return reach_through_relay(file, true, relay);
    }
    match theirs.problem(&person.id, used.as_deref().filter(|_| !is_somewhere)) {
        None => Reach::Relay,
        Some(RelayProblem::Offline | RelayProblem::Damaged) => Reach::RelayOffline,
        Some(RelayProblem::WrongTime) => Reach::WrongTime,
        Some(RelayProblem::TooOld) => Reach::RelayTooOld,
        Some(RelayProblem::Refused | RelayProblem::CodeUsed | RelayProblem::Unknown) => Reach::Unknown,
    }
}

/// Only photos and videos have a picture that says anything.
fn has_preview(file: &TransferInfo) -> bool {
    file.preview.is_some() && ["image/", "video/"].iter().any(|kind| file.media_type.starts_with(kind))
}

/// It waits for the owner's answer, and can still be had.
pub fn asks(file: &TransferInfo) -> bool {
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

/// The encrypted file is gone, or no use to the other device.
fn needs_another(file: &TransferInfo) -> bool {
    use TransferProblem::{CannotOpen, Damaged};
    file.is_sending && matches!(file.status, TransferStatus::Expired | TransferStatus::Failed { problem: Damaged | CannotOpen })
}

fn join_network(platform: &Platform, name: &str) -> String {
    let how = if platform.phone.is_some() { "Turn on Wi-Fi".into() } else { format!("Connect this {} to a network", platform.wording.device) };
    format!("{how}. It will be sent when {name} is nearby.")
}

/// Only where there's something to do, or more to know.
fn advice(platform: &Platform, file: &TransferInfo, name: &str, elsewhere: Option<&str>, reach: Reach) -> Option<String> {
    if !file.is_sending || is_sent(file) {
        return None;
    }
    let (this, other) = (platform.wording.device, if file.is_for_any { "another of your devices" } else { name });
    match (&file.status, reach) {
        (TransferStatus::Delivered, _) if file.is_for_any => elsewhere.map(|place| format!("Saved on {place}")),
        _ if needs_another(file) => Some(format!("Choose the {} again. Bound didn't keep a copy.", if file.is_folder { "folder" } else { "file" })),
        (TransferStatus::Waiting, Reach::TurnedOff) if file.is_for_any => Some("Change it on another of your devices.".into()),
        (TransferStatus::Waiting, Reach::TurnedOff) => Some(format!("Change it in {name}, under Devices.")),
        (TransferStatus::Waiting, Reach::NoNetwork) => Some(join_network(platform, other)),
        (TransferStatus::Waiting, Reach::Away | Reach::RelayTooOld) => Some(format!("Open Bound on {other} near this {this}. It will be sent then.")),
        (TransferStatus::Waiting, Reach::OnlyNearby) => {
            let which = if file.is_for_any { "some" } else { "one" };
            Some(format!("The relay is off for {which} of your devices. Open Bound on {other} near this {this}."))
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

/// Such as "Lease.pdf, PDF, 3.2 MB" or "Beach.jpg, photo, 3.2 MB".
pub fn details(file: &TransferInfo) -> String {
    let kind = kind(file);
    let is_short = kind == kind.to_uppercase();
    format!("{}, {}, {}", file.name, if is_short { kind } else { kind.to_lowercase() }, shown_size(file.size))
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

fn look_at(picked: Picked, copy: Option<Arc<Copy>>) -> Result<ToGo, BoundError> {
    let path = Path::new(&picked.path);
    let found = fs::metadata(path).map_err(|_| BoundError::Unreadable)?;
    if found.is_dir() {
        let folder = FolderToSend::find(&picked.path)?;
        let info = folder.info();
        return Ok(ToGo { path: picked.path, name: info.name, size: info.size, thumbnail: None, folder: Some(folder), _copy: copy });
    }
    fs::File::open(path).map_err(|_| BoundError::Unreadable)?;
    let name = path.file_name().ok_or(BoundError::Unreadable)?.to_string_lossy().into_owned();
    Ok(ToGo { name, size: found.len(), thumbnail: picked.thumbnail, folder: None, _copy: copy, path: picked.path })
}

fn why_unreadable(error: &BoundError) -> Option<Problem> {
    match error {
        BoundError::Unreadable => Some(Problem::new("Not sent, file can't be read")),
        BoundError::TooManyItems => Some(Problem::new("Not sent, too many files")),
        BoundError::PathTooLong => Some(Problem::with("Not sent, names too long", "Use shorter names or fewer folders inside each other.")),
        _ => None,
    }
}

fn save_file(system: &dyn System, path: &str, name: &str, folder: &Path) -> Done<PathBuf> {
    // It's marked first, so that it's never there without. A copy to another disk may lose that.
    system.mark_as_downloaded(Path::new(path))?;
    let place = PathBuf::from(place_file(path, &text(folder), name)?);
    let _ = system.mark_as_downloaded(&place);
    Ok(place)
}

/// The folder is on another disk than Bound's own files, as it always is on a phone. `before` is the copy of a Bound that
/// was stopped.
fn save_copy(system: &dyn System, path: &str, before: Option<&Path>, copy: &Path, name: &str, folder: &Path) -> Done<PathBuf> {
    let path = Path::new(path);
    if let Some(before) = before {
        // If it's gone, it may have left. Whether it can be deleted doesn't matter.
        if fs::remove_file(before).is_err_and(|error| error.kind() == ErrorKind::NotFound)
            && let Some(place) = find_placed(path, folder, name)
        {
            return Ok(place);
        }
    }
    if system.free_space(folder).is_some_and(|free| free < fs::metadata(path).map_or(0, |file| file.len())) {
        return Err(BoundError::DiskFull.into());
    }
    let place = place_copy(path, copy, folder, name)?;
    let _ = system.mark_as_downloaded(&place);
    Ok(place)
}

fn unpacking_place(transfer: &[u8], folder: &Path) -> PathBuf {
    folder.join(format!("{UNPACKING}{}", hex(transfer)))
}

/// Unpacks a folder under another name next to where it goes, which is on the same disk. Until it's whole, only
/// the owner can open it, also where others can write. The caller notes where
/// it is, and only then deletes what's left of the other. If Bound is stopped before that, doing it again never
/// makes a second one.
fn save_folder(system: &Arc<dyn System>, transfer: &[u8], path: &str, name: &str, folder: &Path) -> Done<PathBuf> {
    let hidden = unpacking_place(transfer, folder);
    let private = text(&hidden.join(UNPACKED));
    if let Some(saved) = settle_private(&private, &text(folder)) {
        return Ok(unpacked(&**system, saved, folder));
    }
    // The packed one stays until the other is whole.
    if system.free_space(folder).is_some_and(|free| free < fs::metadata(path).map_or(0, |file| file.len())) {
        return Err(BoundError::DiskFull.into());
    }
    let _ = fs::remove_dir_all(&hidden);
    system.private_folder(&hidden)?;
    system.hide(&hidden);
    let saved =
        unpack_folder(path, name, &private, Some(Arc::new(Marking(system.clone())))).and_then(|()| leave_private(&private, &text(folder), name));
    if saved.is_err() {
        let _ = fs::remove_dir_all(&hidden);
    }
    Ok(unpacked(&**system, saved?, folder))
}

/// Where it is now. Whoever can open other things there can open this too, and nobody else.
fn unpacked(system: &dyn System, saved: SavedFolder, folder: &Path) -> PathBuf {
    let place = folder.join(saved.name);
    system.inherit_rights(&place);
    place
}

struct Marking(Arc<dyn System>);

impl UnpackingProgress for Marking {
    fn made(&self, path: String) -> bool {
        let path = Path::new(&path);
        // The sender hears "Delivered" after this, so it has to be on the disk.
        let keep = || fs::OpenOptions::new().write(true).open(path)?.sync_all();
        !path.is_file() || self.0.mark_as_downloaded(path).and_then(|()| keep()).is_ok()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::people::tests::person;

    #[test]
    fn sizes_read_as_in_explorer() {
        let sizes = [0, 1, 999, 1000, 1024, 1_048_576, 3_355_443, 999 << 20, 1 << 30, 5 << 40];
        assert_eq!(sizes.map(shown_size), ["0 bytes", "1 byte", "999 bytes", "1 KB", "1 KB", "1 MB", "3.2 MB", "999 MB", "1 GB", "5 TB"]);
    }

    fn device(number: u8, uses_relay: bool) -> DeviceInfo {
        DeviceInfo {
            id: vec![number; 32],
            name: None,
            added: 0,
            in_hardware: true,
            is_this_device: number == 1,
            last_contact: None,
            may_miss_a_removal: false,
            rules: DeviceRules { sends: true, receives: true, uses_relay },
        }
    }

    pub fn file(is_sending: bool, device: u8, person: Option<u8>, status: TransferStatus) -> TransferInfo {
        TransferInfo {
            id: vec![1; 16],
            is_sending,
            device: vec![device; 32],
            name: "a.jpg".into(),
            media_type: "image/jpeg".into(),
            size: 10,
            created_at: 5,
            expires_at: 9,
            status,
            relay_copy: RelayCopy::Nothing,
            thumbnail: None,
            person: person.map(|person| vec![person; 32]),
            preview: None,
            is_taken: false,
            elsewhere: None,
            refusal: None,
            is_folder: false,
            is_for_any: false,
            openers: vec![],
        }
    }

    /// Between this device, which is 1, and device 2.
    fn own_file(is_sending: bool, relay_copy: RelayCopy) -> TransferInfo {
        let status = if is_sending { TransferStatus::Waiting } else { TransferStatus::Accepted };
        TransferInfo { relay_copy, ..file(is_sending, 2, None, status) }
    }

    fn relay(state: RelayState) -> Relay {
        let mut relay = Relay::default();
        (relay.address, relay.state) = (Some("relay.example".into()), state);
        relay
    }

    #[test]
    fn a_direct_connection_comes_before_the_relay() {
        let (devices, file) = ([device(1, true), device(2, true)], own_file(true, RelayCopy::Nothing));
        let (near, nobody) = (BTreeSet::from([vec![2; 32]]), BTreeSet::new());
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
            assert!(reach(&own_file(false, copy), &devices, &nobody, &relay) == expected);
        }
    }

    #[test]
    fn says_why_the_relay_does_not_have_a_file() {
        let (devices, nobody, mut relay) = ([device(1, true), device(2, true)], BTreeSet::new(), relay(RelayState::Online));
        let platform = crate::tests::platform();
        let mut file = own_file(true, RelayCopy::Nothing);
        relay.not_taken.insert(file.id.clone(), RelayRefusal::Full);
        assert!(reach(&file, &devices, &nobody, &relay) == Reach::RelayFull);
        relay.not_taken.insert(file.id.clone(), RelayRefusal::TooLarge);
        assert!(reach(&file, &devices, &nobody, &relay) == Reach::TooLarge(None));
        assert_eq!(advice(&platform, &file, "My Mac", None, Reach::TooLarge(None)).as_deref(), Some("Send it when My Mac is nearby."));
        assert_eq!(advice(&platform, &file, "My Mac", None, Reach::RelayOffline), None);
        let advised = advice(&platform, &file, "My Mac", None, Reach::NoNetwork);
        assert_eq!(advised.as_deref(), Some("Connect this PC to a network. It will be sent when My Mac is nearby."));
        let phone = Platform { phone: Some(crate::tests::phone(true).0), ..platform.clone() };
        let advised = advice(&phone, &file, "My Mac", None, Reach::NoNetwork);
        assert_eq!(advised.as_deref(), Some("Turn on Wi-Fi. It will be sent when My Mac is nearby."));
        // Nothing is left to do once the relay has it.
        file.relay_copy = RelayCopy::Everything;
        assert!(is_sent(&file) && advice(&platform, &file, "My Mac", None, Reach::Away).is_none());
    }

    #[test]
    fn knows_whom_there_is_work_with() {
        let (device, person) = (|id: u8| OtherSide::Device(vec![id; 32]), |id: u8| OtherSide::Person(vec![id; 32]));
        let with = |file: TransferInfo| Files { all: vec![file], ..Files::new(PathBuf::new(), &Settings::open(PathBuf::new())) };
        let sending = with(file(true, 0, Some(7), TransferStatus::Waiting));
        assert!(sending.has_work_with(&person(7)) && !sending.has_work_with(&person(8)) && !sending.has_work_with(&device(7)));
        // Which of a person's devices sent a file doesn't make it one of the owner's.
        let arriving = with(file(false, 3, Some(7), TransferStatus::Accepted));
        assert!(arriving.has_work_with(&person(7)) && !arriving.has_work_with(&device(3)));
        assert!(!with(file(false, 3, Some(7), TransferStatus::Waiting)).has_work_with(&person(7)), "The owner hasn't said yes");
        let for_any = with(TransferInfo { is_for_any: true, ..file(true, 0, None, TransferStatus::Waiting) });
        assert!(for_any.has_work_with(&device(3)) && !for_any.has_work_with(&person(7)));
        assert_eq!((sending.last_sent(&[7; 32]), sending.last_sent(&[8; 32]), sending.waiting_from(&[7; 32])), (5, 0, 0));
        assert_eq!(arriving.waiting_from(&[7; 32]), 1);
    }

    #[test]
    fn says_whether_a_person_can_be_reached() {
        let all = DeviceRules { sends: true, receives: true, uses_relay: true };
        let (out, incoming) = (file(true, 0, Some(7), TransferStatus::Waiting), file(false, 3, Some(7), TransferStatus::Accepted));
        let reach = |file, status, rules, is_near| reach_of_person(file, status, Some(rules), is_near);
        assert!(reach(&out, None, all, true) == Reach::Removed);
        assert!(reach(&out, Some(PersonStatus::ChangedTwice), all, true) == Reach::Paused);
        assert!(reach(&out, Some(PersonStatus::Ready), all, true) == Reach::Nearby);
        assert!(reach(&out, Some(PersonStatus::Ready), all, false) == Reach::Away);
        let only_receives = DeviceRules { sends: false, ..all };
        assert!(reach(&out, Some(PersonStatus::Ready), only_receives, true) == Reach::TurnedOff);
        assert!(reach(&incoming, Some(PersonStatus::Ready), only_receives, true) == Reach::Nearby);
    }

    #[test]
    fn a_persons_file_goes_through_their_relay_and_theirs_through_the_owners() {
        let rules = DeviceRules { sends: true, receives: true, uses_relay: true };
        let (out, incoming) = (file(true, 0, Some(7), TransferStatus::Waiting), file(false, 3, Some(7), TransferStatus::Accepted));
        let (sam, sams_relay) = (person(7, "Sam"), PersonInfo { relay: Some("theirs.example".into()), ..person(7, "Sam") });
        let (own, none, theirs) = (relay(RelayState::Online), Relay::default(), TheirRelays::default());
        let reach = |file: &TransferInfo, person: &PersonInfo, rules, own: &Relay| reach_over_relay(file, Some(person), Some(rules), own, &theirs);
        assert!(reach(&out, &sam, rules, &own) == Reach::Away, "The owner's relay doesn't help");
        assert!(reach(&out, &sams_relay, rules, &none) == Reach::Relay);
        assert!(reach(&out, &sams_relay, DeviceRules { uses_relay: false, ..rules }, &none) == Reach::OnlyNearby);
        // What's at a relay already stays there.
        assert!(reach(&TransferInfo { relay_copy: RelayCopy::Something, ..out.clone() }, &sam, rules, &none) == Reach::Relay);
        for (refusal, expected) in
            [(RelayRefusal::Full, Reach::RelayFull), (RelayRefusal::TooLarge, Reach::TooLarge(None)), (RelayRefusal::Gone, Reach::Gone)]
        {
            assert!(reach(&TransferInfo { refusal: Some(refusal), ..out.clone() }, &sams_relay, rules, &none) == expected);
        }
        assert!(reach(&incoming, &sams_relay, rules, &none) == Reach::Away, "Their relay doesn't help");
        assert!(reach(&TransferInfo { relay_copy: RelayCopy::Something, ..incoming }, &sam, rules, &own) == Reach::Relay);
    }

    #[test]
    fn only_pictures_have_a_preview() {
        let sent = TransferInfo { preview: Some("somewhere".into()), ..file(false, 3, Some(7), TransferStatus::Waiting) };
        assert!(has_preview(&sent));
        assert!(!has_preview(&TransferInfo { media_type: "application/pdf".into(), ..sent }));
    }

    #[test]
    fn says_how_much_is_missing() {
        assert_eq!(missing(1000, 0, Some(1001)), None);
        assert_eq!(missing(1000, 0, None), None);
        assert_eq!(missing(10 << 20, 0, Some(0)).as_deref(), Some("10 MB"));
    }
}
