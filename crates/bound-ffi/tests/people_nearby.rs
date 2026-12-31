//! People who find each other nearby and send files, called the way an app calls it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[path = "people_nearby/any.rs"]
mod any;
// Some of it is only for the owner's own devices.
#[path = "people_nearby/changes.rs"]
mod changes;
#[allow(dead_code)]
mod common;
#[path = "people_nearby/far.rs"]
mod far;
#[path = "people_nearby/old.rs"]
mod old;
#[path = "v0.2/peer.rs"]
mod peer;
#[path = "people_nearby/privacy.rs"]
mod privacy;

/// What `v0.2/v02.rs` and `v0.2/v03.rs` have for those.
mod version {
    use super::*;

    pub fn accepting(identity: &Identity, signer: Arc<dyn DeviceSigner>, transfers: Arc<Transfers>) -> Arc<NearbyConnection> {
        NearbyConnection::accepting(identity, signer, transfers, None).unwrap()
    }
    pub fn header(request: &RelayRequest) -> &str {
        &request.header
    }
    pub fn show_digits(party: &PairingParty) -> Arc<Pairing> {
        Pairing::show_digits(party, vec![], vec![]).unwrap()
    }
    pub fn typed(party: &PairingParty, digits: &str) -> Arc<Pairing> {
        Pairing::typed(party, digits, Arc::new(Settings::default()), None).unwrap()
    }
    pub fn send_to_any(
        transfers: &Transfers,
        identity: &Identity,
        file: FileToSend,
        now: u64,
        signer: Arc<dyn DeviceSigner>,
        progress: Arc<dyn SealingProgress>,
    ) {
        transfers.send_to_any(identity, file, now, signer, progress).unwrap();
    }
}

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use bound_client::{Direction, Keeper, OwnPeople, PeopleStore, PrekeyStore, Transfer, TransferStore, decode_person_offer, whole_log};
use bound_domain::{CHUNK_BYTES, DeviceId, EntryHash, IdentityLog, NearbyKey, OwnerSecret, PublicKey, Signature, TransferId, TransferState};
use bound_ffi::*;
use bound_lan::{Me, Role, Session, Step};
use bound_store::SqliteStore;
use common::{people::*, *};
use p256::ecdsa::signature::Signer;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// A device that sends and receives files. It saves automatically, which must not matter here.
struct Device {
    app: App,
    transfers: Arc<Transfers>,
    folder: PathBuf,
    /// What the keychain has for the owner's other devices.
    prekeys: Mutex<Vec<NewPrekeySecrets>>,
}
impl Device {
    fn new(app: App, test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-ffi-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Inbox")).unwrap();
        let transfers = Transfers::new(app.store.clone(), folder.to_str().unwrap()).unwrap();
        Self { app, transfers, folder, prekeys: Mutex::default() }
    }
    fn signer(&self) -> Arc<TestSigner> {
        signer(&self.app)
    }
    fn near(&self) -> Arc<NearbyPeople> {
        self.app.identity().nearby_people(&self.app.store, self.signer()).unwrap()
    }
    fn id(&self) -> Vec<u8> {
        self.app.identity().id()
    }
    /// What this device is called by others, and the tags for people.
    fn advertised(&self, now: u64) -> (String, Vec<Vec<u8>>) {
        let name = self.app.identity().advertised_name(now).unwrap();
        let tags = self.app.identity().advertised_records(name.clone(), Some(self.near()), now).unwrap().remove(0);
        (name, tags)
    }
    fn finds(&self, (name, tags): &(String, Vec<Vec<u8>>), now: u64) -> Option<FoundPerson> {
        self.near().recognize(name, tags.clone(), now)
    }
    fn original(&self, name: &str, content: &[u8]) -> FileToSend {
        let path = self.folder.join("original");
        std::fs::write(&path, content).unwrap();
        FileToSend {
            path: path.to_str().unwrap().into(),
            name: name.into(),
            media_type: "image/heic".into(),
            thumbnail: Some(b"small".to_vec()),
            expires_at: now() + 1000,
        }
    }
    fn send(&self, to: &Device, name: &str, content: &[u8]) -> Result<TransferInfo, BoundError> {
        self.send_as("image/heic", to, name, content)
    }
    fn send_as(&self, media_type: &str, to: &Device, name: &str, content: &[u8]) -> Result<TransferInfo, BoundError> {
        let file = FileToSend { media_type: media_type.into(), ..self.original(name, content) };
        self.transfers.send_to_person(&self.app.identity(), to.id(), file, now(), self.signer(), Arc::new(Patient))
    }
    fn list(&self) -> Vec<TransferInfo> {
        self.transfers.list(&self.app.identity(), now()).unwrap()
    }
    fn statuses(&self) -> Vec<TransferStatus> {
        self.list().into_iter().map(|transfer| transfer.status).collect()
    }
    fn accept(&self) {
        self.transfers.accept(self.list()[0].id.clone()).unwrap();
    }
    fn decline(&self) {
        self.transfers.decline(&self.app.identity(), self.signer(), self.list()[0].id.clone(), now()).unwrap();
    }
    fn inbox(&self) -> Vec<(String, Vec<u8>)> {
        let files = std::fs::read_dir(self.folder.join("Inbox")).unwrap().map(|file| file.unwrap());
        files.map(|file| (file.file_name().into_string().unwrap(), std::fs::read(file.path()).unwrap())).collect()
    }
    /// Its data, past all the rules.
    fn data(&self) -> SqliteStore {
        SqliteStore::open(&self.folder.with_added_extension("sqlite")).unwrap()
    }
    /// How many one-time prekeys it still has for a person's devices.
    fn one_time(&self, person: &Device) -> usize {
        let made = self.data().person_prekeys(hash(&person.id())).unwrap();
        made.iter().filter(|prekey| prekey.sender.is_some()).count()
    }
    /// Opens a file's key, whoever it's from.
    fn open(&self, key: &SealedFileKey) -> Option<OpenedFileKey> {
        if key.is_from_person {
            return Some(OpenedFileKey { inner: open_inner(self.app.first_key, key), prekey: vec![] });
        }
        open_file_key(self.app.first_key, &self.prekeys.lock().unwrap(), key)
    }
    /// The same as `carry_out`, for a connection between the owner's devices.
    fn carry_out_at_home(&self, connection: &NearbyConnection, step: NearbyStep) -> Vec<NearbyStep> {
        match step {
            NearbyStep::Ready { .. } => [connection.say_prekeys_left(&self.app.store).unwrap(), connection.update_transfers().unwrap()].concat(),
            NearbyStep::SavePrekeys { secrets } => {
                self.prekeys.lock().unwrap().extend(secrets);
                connection.send_prekeys()
            }
            NearbyStep::KeepPrekeys => {
                connection.keep_prekeys(&self.app.store).unwrap();
                vec![]
            }
            // Whoever removes a device gives the others the new secret.
            NearbyStep::Save { .. } => connection.save(&self.app.store).unwrap(),
            NearbyStep::OpenFileKey { key } => connection.file_key_opened(key.transfer.clone(), self.open(&key), true).unwrap(),
            NearbyStep::AskOwnRelay | NearbyStep::OtherIsCurrent | NearbyStep::ThisRemoved | NearbyStep::OtherRemoved => vec![],
            step => self.carry_out(connection, step),
        }
    }
    fn carry_out(&self, connection: &NearbyConnection, step: NearbyStep) -> Vec<NearbyStep> {
        match step {
            NearbyStep::ReadyWithPerson { .. } => connection.update_transfers().unwrap(),
            NearbyStep::OpenFileKey { key } => {
                assert!(key.is_from_person);
                let opened = OpenedFileKey { inner: open_inner(self.app.first_key, &key), prekey: vec![] };
                connection.file_key_opened(key.transfer, Some(opened), true).unwrap()
            }
            NearbyStep::SendMore => connection.send_more(),
            NearbyStep::PlaceFile { path, name, .. } => {
                place_file(&path, self.folder.join("Inbox").to_str().unwrap(), &name).unwrap();
                connection.placed(PlaceResult::Done).unwrap()
            }
            NearbyStep::Close
            | NearbyStep::PeopleChanged
            | NearbyStep::AskTheirRelay { .. }
            | NearbyStep::TransfersChanged
            | NearbyStep::Started { .. }
            | NearbyStep::Progress { .. } => vec![],
            step => panic!("only for the owner's devices: {step:?}"),
        }
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
        for ending in ["sqlite", "sqlite-wal", "sqlite-shm"] {
            let _ = std::fs::remove_file(self.folder.with_added_extension(ending));
        }
    }
}
struct Patient;
impl SealingProgress for Patient {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}
fn hash(id: &[u8]) -> EntryHash {
    EntryHash(id.try_into().unwrap())
}

/// A connection between two people's devices, or between two of one owner.
struct Link {
    is_at_home: bool,
    sides: [Arc<NearbyConnection>; 2],
    waiting: [Vec<NearbyStep>; 2],
    /// What each side was told, except for bytes to send.
    told: [Vec<NearbyStep>; 2],
    /// The most bytes that arrive at once.
    size: usize,
}
impl Link {
    /// The first finds the second and connects.
    fn new(one: &Device, two: &Device) -> Self {
        let found = one.finds(&two.advertised(now()), now()).unwrap();
        assert_eq!(found.person, two.id());
        let from = NearbyConnection::to_person(&one.app.identity(), one.signer(), one.near(), found, one.transfers.clone()).unwrap();
        let to = NearbyConnection::accepting(&two.app.identity(), two.signer(), two.transfers.clone(), Some(two.near())).unwrap();
        Self::between([from, to], false)
    }
    /// The same between two of the owner's devices.
    fn at_home(one: &Device, two: &Device) -> Self {
        let secret = one.app.identity().recognize(&two.advertised(now()).0, now()).unwrap();
        let from = NearbyConnection::connecting(&one.app.identity(), one.signer(), secret, one.transfers.clone()).unwrap();
        let to = NearbyConnection::accepting(&two.app.identity(), two.signer(), two.transfers.clone(), None).unwrap();
        Self::between([from, to], true)
    }
    fn between(sides: [Arc<NearbyConnection>; 2], is_at_home: bool) -> Self {
        let waiting = sides.each_ref().map(|side| side.opened());
        Self { is_at_home, sides, waiting, told: [vec![], vec![]], size: usize::MAX }
    }
    /// Goes on until both are quiet, or until this many messages were sent. Returns whether both are quiet.
    fn run_for(&mut self, devices: [&Device; 2], mut messages: usize) -> bool {
        while let Some(from) = self.next() {
            if matches!(self.waiting[from][0], NearbyStep::Send { .. }) {
                if messages == 0 {
                    return false;
                }
                messages -= 1;
            }
            self.step(devices);
        }
        true
    }
    /// Which side has something to do.
    fn next(&self) -> Option<usize> {
        self.waiting.iter().rposition(|steps| !steps.is_empty())
    }
    fn step(&mut self, devices: [&Device; 2]) {
        let from = self.next().unwrap();
        let step = self.waiting[from].remove(0);
        if let NearbyStep::Send { bytes } = &step {
            for part in bytes.chunks(self.size) {
                let more = self.sides[1 - from].received(part);
                self.waiting[1 - from].extend(more);
            }
            return;
        }
        self.told[from].push(step.clone());
        let more = match self.is_at_home {
            true => devices[from].carry_out_at_home(&self.sides[from], step),
            false => devices[from].carry_out(&self.sides[from], step),
        };
        // What a step asks for comes before what was waiting.
        self.waiting[from].splice(0..0, more);
    }
    fn run(&mut self, devices: [&Device; 2]) {
        assert!(self.run_for(devices, usize::MAX));
    }
    /// An owner did something.
    fn update(&mut self, devices: [&Device; 2]) {
        for (side, waiting) in self.sides.iter().zip(&mut self.waiting) {
            waiting.extend(side.update_transfers().unwrap());
        }
        self.run(devices);
    }
    /// A second went by.
    fn tick(&mut self, devices: [&Device; 2]) {
        for (side, waiting) in self.sides.iter().zip(&mut self.waiting) {
            waiting.extend(side.tick());
        }
        self.run(devices);
    }
    fn is_closed(&self) -> [bool; 2] {
        self.told.each_ref().map(|told| told.contains(&NearbyStep::Close))
    }
    fn is_ready(&self) -> [bool; 2] {
        self.told.each_ref().map(|told| told.iter().any(|step| matches!(step, NearbyStep::ReadyWithPerson { .. })))
    }
}
/// Connects two devices until they have nothing to say.
fn link(one: &Device, two: &Device) -> Link {
    let mut link = Link::new(one, two);
    link.run([one, two]);
    link
}

fn somebody(test: &str, first_key: u8, name: &str) -> App {
    let mut app = person(test, first_key, name);
    app.now = now();
    app
}
/// The phones of Ana and Sam, who added each other.
fn friends(test: &str) -> [Device; 2] {
    let tests = [format!("{test}-ana"), format!("{test}-sam")];
    let (mut ana, mut sam) = (somebody(&tests[0], 1, "Ana"), somebody(&tests[1], 11, "Sam"));
    add(&mut ana, &mut sam, false);
    [Device::new(ana, &tests[0]), Device::new(sam, &tests[1])]
}
/// Another device of the same owner, which has the list of people already.
fn with_another(test: &str, first_key: u8, phone: &mut Device) -> Device {
    let new = Device::new(another(test, first_key, &mut phone.app), test);
    share(&phone.app, &new.app);
    new
}
/// Its owner removes one of their devices on this one.
fn remove(phone: &mut Device, device: &Device) {
    let id = DeviceId::of(&public(device.app.first_key)).0.to_vec();
    let removal = phone.app.identity().remove_device(id, now()).unwrap();
    phone.app.secrets.push(removal.new_secret().unwrap().bytes);
    removal.finish(&phone.app.store, sign(phone.app.first_key, &removal)).unwrap();
}
fn public(n: u8) -> PublicKey {
    PublicKey::from_compressed(key(n).verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
}

#[test]
fn people_find_each_other_and_nobody_else_can_tell() {
    let [ana, sam] = friends("find");
    let kim = Device::new(somebody("find-kim", 21, "Kim"), "find-kim");
    let start = 1_000_000_000;
    let seen = ana.advertised(start);
    assert_eq!(sam.finds(&seen, start + 60).unwrap().person, ana.id());
    assert_eq!(ana.finds(&sam.advertised(start), start).unwrap().person, sam.id());
    assert_eq!(kim.finds(&seen, start), None);
    assert_eq!(ana.app.identity().recognize(&seen.0, start), Some(0), "as before");
    // Somebody plays it back to Ana's own device, to Sam much later, or with another name.
    assert_eq!(ana.finds(&seen, start), None);
    assert_eq!(sam.finds(&seen, start + 3600), None);
    assert_eq!(sam.finds(&(kim.advertised(start).0, seen.1.clone()), start), None);
    // It's new every time, and looks the same without anybody or with the setting off.
    let again = ana.advertised(start);
    assert!(again.0 != seen.0 && again.1 != seen.1);
    let hidden = ana.app.identity().advertised_records(seen.0.clone(), None, start).unwrap().remove(0);
    for tags in [&seen.1, &again.1, &hidden, &kim.advertised(start).1] {
        assert_eq!(tags.iter().map(Vec::len).collect::<Vec<_>>(), [240]);
    }
    assert_eq!(sam.finds(&(seen.0, hidden), start), None);

    // With the setting off, somebody who still tries doesn't get past the greeting.
    let found = sam.finds(&ana.advertised(now()), now()).unwrap();
    let from = NearbyConnection::to_person(&sam.app.identity(), sam.signer(), sam.near(), found, sam.transfers.clone()).unwrap();
    let to = NearbyConnection::accepting(&ana.app.identity(), ana.signer(), ana.transfers.clone(), None).unwrap();
    let waiting = [from.opened(), to.opened()];
    let mut link = Link { is_at_home: false, sides: [from, to], waiting, told: [vec![], vec![]], size: usize::MAX };
    link.run([&sam, &ana]);
    assert_eq!(link.told[1], [NearbyStep::Close]);
    assert_eq!(link.is_ready(), [false, false]);
}

#[test]
fn a_file_from_a_person_waits_for_the_owner_and_arrives_whole() {
    let [ana, sam] = friends("file");
    let content: Vec<u8> = (0..300_000).map(|n| (n % 251) as u8).collect();
    let sent = ana.send(&sam, "Lake.heic", &content).unwrap();
    assert_eq!((&sent.person, sent.device.len(), sent.preview, sent.thumbnail.is_some()), (&Some(sam.id()), 0, None, true));

    let mut link = Link::new(&ana, &sam);
    link.size = 500;
    link.run([&ana, &sam]);
    assert_eq!(link.is_ready(), [true, true]);
    let [info] = sam.list().try_into().unwrap();
    assert_eq!((info.person, info.name.as_str(), info.media_type.as_str(), info.size), (Some(ana.id()), "Lake.heic", "image/heic", 300_000));
    assert_eq!((info.status, info.is_taken, info.thumbnail), (TransferStatus::Waiting, false, None));
    assert_eq!(std::fs::read(info.preview.unwrap()).unwrap(), b"small");
    assert!(sam.inbox().is_empty());

    assert_eq!(sam.one_time(&ana), 20);
    sam.accept();
    link.update([&ana, &sam]);
    assert_eq!((ana.statuses(), sam.statuses()), (vec![TransferStatus::Delivered], vec![TransferStatus::Delivered]));
    assert_eq!(sam.inbox(), [("Lake.heic".into(), content)]);
    assert_eq!(sam.one_time(&ana), 19, "the key was used once and is gone");
    assert_eq!(sam.transfers.spent_prekeys(&sam.app.identity()).unwrap(), []);
    assert!(people(&sam.app).people[0].last_contact.unwrap() + 100 > now());

    // The other way, and not wanted.
    sam.send(&ana, "No.txt", b"no").unwrap();
    link.update([&ana, &sam]);
    ana.decline();
    link.update([&ana, &sam]);
    assert_eq!((ana.statuses()[0], sam.statuses()[0]), (TransferStatus::Declined, TransferStatus::Declined));
    assert_eq!(ana.one_time(&sam), 19);
    assert!(ana.inbox().is_empty());
}

/// Whatever a person calls it, it's never unpacked.
#[test]
fn a_folder_from_a_person_is_a_file() {
    let [ana, sam] = friends("folder");
    let sent = ana.send_as("application/vnd.bound.folder+zip", &sam, "Holiday.zip", b"packed").unwrap();
    assert_eq!((sent.name.as_str(), sent.is_folder), ("Holiday.zip", false));
    let mut link = Link::new(&ana, &sam);
    link.run([&ana, &sam]);
    let [info] = sam.list().try_into().unwrap();
    assert_eq!((info.name.as_str(), info.is_folder, info.status), ("Holiday.zip", false, TransferStatus::Waiting));
    sam.accept();
    link.update([&ana, &sam]);
    assert_eq!(sam.inbox(), [("Holiday.zip".into(), b"packed".to_vec())]);
}

/// The connection drops after every possible number of messages, one more each time.
#[test]
fn a_connection_that_keeps_dropping_loses_and_doubles_nothing() {
    let [ana, sam] = friends("drop");
    let content = vec![7; CHUNK_BYTES as usize + 5];
    ana.send(&sam, "Big.bin", &content).unwrap();
    for messages in 1.. {
        let mut link = Link::new(&ana, &sam);
        let is_quiet = link.run_for([&ana, &sam], messages);
        for side in &link.sides {
            side.close();
        }
        if sam.statuses() == [TransferStatus::Waiting] {
            sam.accept();
        }
        if is_quiet && ana.statuses() == [TransferStatus::Delivered] {
            break;
        }
        assert!(messages < 100);
    }
    assert_eq!(sam.statuses(), [TransferStatus::Delivered]);
    assert_eq!(sam.inbox(), [("Big.bin".into(), content)]);
}

#[test]
fn somebody_who_was_removed_is_neither_seen_nor_heard() {
    let [ana, sam] = friends("removed");
    let sams = sam.finds(&ana.advertised(now()), now()).unwrap();
    let (sams_people, anas_people) = (sam.near(), ana.near());
    assert!(anas_people.advertises_same(&ana.near()));
    sam.send(&ana, "Secret.txt", b"from Sam").unwrap();
    ana.send(&sam, "Also.txt", b"from Ana").unwrap();
    let mut link = link(&ana, &sam);
    assert_eq!((link.is_ready(), ana.list().len()), ([true, true], 2));
    let preview = ana.list().into_iter().find_map(|transfer| transfer.preview).unwrap();
    // Ana would have taken it.
    let id = ana.list().into_iter().find(|transfer| !transfer.is_sending).unwrap().id;
    ana.transfers.accept(id).unwrap();

    ana.app.identity().remove_person(&ana.app.store, ana.signer(), sam.id()).unwrap();
    link.told = [vec![], vec![]];
    link.tick([&ana, &sam]);
    assert_eq!(link.is_closed(), [true, false], "the network tells Sam");
    assert!(ana.list().is_empty() && ana.inbox().is_empty() && !std::fs::exists(preview).unwrap());
    assert_eq!(ana.send(&sam, "More.txt", b"more").err(), Some(BoundError::NotAllowed));
    assert_eq!(ana.finds(&sam.advertised(now()), now()), None);
    assert_eq!(sam.finds(&ana.advertised(now()), now()), None);
    let accepting = |people| NearbyConnection::accepting(&ana.app.identity(), ana.signer(), ana.transfers.clone(), Some(people));
    assert!(!anas_people.advertises_same(&ana.near()));
    assert_eq!(accepting(anas_people).err(), Some(BoundError::Changed), "made before the removal");

    // Sam doesn't know, and tries with what he saw before.
    let from = NearbyConnection::to_person(&sam.app.identity(), sam.signer(), sams_people, sams, sam.transfers.clone()).unwrap();
    let to = accepting(ana.near()).unwrap();
    let waiting = [from.opened(), to.opened()];
    let mut link = Link { is_at_home: false, sides: [from, to], waiting, told: [vec![], vec![]], size: usize::MAX };
    link.run([&sam, &ana]);
    assert_eq!(link.told[1], [NearbyStep::Close]);
    assert!(ana.list().is_empty());
}

#[test]
fn a_device_that_its_owner_removed_is_cut_off_with_its_files() {
    let [ana, mut sam] = friends("device");
    let mac = with_another("device-mac", 14, &mut sam);
    mac.send(&ana, "From the Mac.txt", b"hello").unwrap();
    // Ana's phone has never heard of the Mac, so its log comes first.
    let mut with_mac = link(&mac, &ana);
    assert_eq!((with_mac.is_ready(), ana.statuses()), ([true, true], vec![TransferStatus::Waiting]));
    assert_eq!(ana.list()[0].device, DeviceId::of(&public(14)).0);

    remove(&mut sam, &mac);
    link(&sam, &ana);
    assert_eq!(people(&ana.app).people[0].devices, 1);
    assert!(ana.list().is_empty());
    with_mac.told = [vec![], vec![]];
    with_mac.tick([&mac, &ana]);
    assert_eq!(with_mac.is_closed(), [false, true]);

    // The Mac doesn't know yet, and still has the key that Ana made for Sam. It's refused before anything
    // is said.
    assert_eq!(Liar::new(&ana, &mac, 14).told, [NearbyStep::Close]);
    assert!(ana.list().is_empty());
}

#[test]
fn two_new_devices_that_nobody_knows_yet_tell_each_other_who_they_are() {
    let [mut ana, mut sam] = friends("new");
    let (anas, sams) = (with_another("new-ana-mac", 4, &mut ana), with_another("new-sam-mac", 14, &mut sam));
    let mut link = link(&anas, &sams);
    assert_eq!((link.is_ready(), link.is_closed()), ([true, true], [false, false]));
    anas.send(&sams, "Hello.txt", b"hello").unwrap();
    link.update([&anas, &sams]);
    sams.accept();
    link.update([&anas, &sams]);
    assert_eq!(sams.inbox(), [("Hello.txt".into(), b"hello".to_vec())]);
}

#[test]
fn the_first_device_that_accepts_gets_the_file() {
    let [ana, mut phone] = friends("first");
    let mac = with_another("first-mac", 14, &mut phone);
    let (mut to_phone, mut to_mac) = (link(&ana, &phone), link(&ana, &mac));
    let (with_phone, with_mac) = ([&ana, &phone], [&ana, &mac]);
    let content = vec![3; CHUNK_BYTES as usize + 9];
    ana.send(&phone, "One.bin", &content).unwrap();
    to_phone.update(with_phone);
    to_mac.update(with_mac);
    assert_eq!((phone.statuses(), mac.statuses()), (vec![TransferStatus::Waiting], vec![TransferStatus::Waiting]));

    mac.accept();
    to_mac.waiting[1].extend(to_mac.sides[1].update_transfers().unwrap());
    assert!(!to_mac.run_for(with_mac, 2));
    to_phone.tick(with_phone);
    assert!(phone.list()[0].is_taken && !mac.list()[0].is_taken);
    // The phone says yes too, and then no. Neither counts while the Mac has it.
    phone.accept();
    to_phone.update(with_phone);
    assert!(phone.list()[0].is_taken && phone.inbox().is_empty());
    phone.decline();
    to_phone.update(with_phone);
    assert_eq!(ana.statuses(), [TransferStatus::Waiting]);
    to_mac.run(with_mac);
    assert_eq!((ana.statuses(), mac.statuses()), (vec![TransferStatus::Delivered], vec![TransferStatus::Delivered]));
    assert_eq!(mac.inbox(), [("One.bin".into(), content)]);

    // While nobody has it, one device's no is enough.
    ana.send(&phone, "Two.txt", b"two").unwrap();
    to_phone.update(with_phone);
    to_mac.update(with_mac);
    phone.decline();
    to_phone.update(with_phone);
    to_mac.tick(with_mac);
    assert_eq!((ana.statuses()[0], mac.statuses()[0]), (TransferStatus::Declined, TransferStatus::Cancelled));
}

/// The Mac saves a file, but the connection ends before it can say so. Meanwhile the phone says no.
#[test]
fn a_saved_file_beats_a_no() {
    let [mut ana, mut phone] = friends("beats");
    let mac = with_another("beats-mac", 14, &mut phone);
    link(&ana, &mac);
    ana.send(&phone, "One.txt", b"one").unwrap();
    let mut to_mac = link(&ana, &mac);
    mac.accept();
    to_mac.waiting[1].extend(to_mac.sides[1].update_transfers().unwrap());
    while mac.inbox().is_empty() {
        assert!(!to_mac.run_for([&ana, &mac], 1));
    }
    drop(to_mac);
    assert_eq!((ana.statuses(), mac.statuses()), (vec![TransferStatus::Waiting], vec![TransferStatus::Delivered]));
    // Ana's app starts again, so it no longer knows who had the file.
    ana.transfers = Transfers::new(ana.app.store.clone(), ana.folder.to_str().unwrap()).unwrap();
    let mut to_phone = link(&ana, &phone);
    phone.decline();
    to_phone.update([&ana, &phone]);
    assert_eq!(ana.statuses(), [TransferStatus::Declined]);
    link(&ana, &mac);
    assert_eq!((ana.statuses(), mac.statuses()), (vec![TransferStatus::Delivered], vec![TransferStatus::Delivered]));
}

#[test]
fn a_person_cannot_fill_the_list() {
    let [ana, sam] = friends("many");
    let (person, device) = (hash(&sam.id()), DeviceId::of(&public(11)));
    for n in 0..49 {
        let transfer = Transfer {
            id: TransferId([n; 16]),
            direction: Direction::Receiving,
            other: bound_client::Other::Person { person, device: Some(device) },
            name: "x".into(),
            media_type: "text/plain".into(),
            size: 1,
            created_at: 1,
            expires_at: now() + 1000,
            state: TransferState::Waiting,
            at_relay: bound_client::AtRelay::Nothing,
            is_taken: false,
        };
        ana.data().add_transfer(&transfer, &[1]).unwrap();
    }
    sam.send(&ana, "50.txt", b"50").unwrap();
    sam.send(&ana, "51.txt", b"51").unwrap();
    link(&sam, &ana);
    assert_eq!(ana.list().len(), 50);
    // There's room again.
    ana.decline();
    link(&sam, &ana);
    assert_eq!(ana.list().iter().filter(|transfer| transfer.status == TransferStatus::Waiting).count(), 50);
}

#[test]
fn nothing_goes_to_or_comes_from_somebody_who_waits_for_approval() {
    let mut ana = Device::new(somebody("paused-ana", 1, "Ana"), "paused-ana");
    let mut sam = somebody("paused-sam", 11, "Sam");
    let mut mac = with_another("paused-mac", 4, &mut ana);
    mac.app.now = now();
    add(&mut mac.app, &mut sam, false);
    share(&ana.app, &mac.app);
    let sam = Device::new(sam, "paused-sam");
    let mut open = link(&ana, &sam);
    sam.send(&ana, "Wait.txt", b"wait").unwrap();

    remove(&mut ana, &mac);
    assert_eq!(people(&ana.app).people[0].status, PersonStatus::NeedsApproval);
    open.told = [vec![], vec![]];
    let more = open.sides[0].tick();
    open.waiting[0].extend(more);
    open.run([&ana, &sam]);
    assert_eq!(open.is_closed(), [true, false]);
    assert_eq!(ana.finds(&sam.advertised(now()), now()), None);
    assert_eq!(sam.finds(&ana.advertised(now()), now()), None);
    assert_eq!(ana.send(&sam, "No.txt", b"no").err(), Some(BoundError::NotAllowed));
    assert!(ana.list().is_empty());
}

/// Somebody who doesn't follow the rules, and signs with the key of this number.
struct Liar {
    session: Session,
    seen: Vec<Step>,
    told: Vec<NearbyStep>,
    ana: Arc<NearbyConnection>,
}
struct LiarsKey(u8);
impl bound_lan::SigningKey for LiarsKey {
    fn public(&self) -> PublicKey {
        public(self.0)
    }
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        let signature: p256::ecdsa::Signature = key(self.0).sign(message);
        Some(Signature(signature.to_bytes().into()))
    }
}
fn log(device: &Device) -> IdentityLog {
    bound_client::load_identity(&device.data()).unwrap().unwrap()
}
fn own_people(device: &Device) -> OwnPeople {
    let sign = device.app.first_key;
    let keeper = Keeper {
        me: DeviceId::of(&public(sign)),
        log: log(device),
        secrets: device.app.secrets.iter().map(|secret| OwnerSecret(secret.as_slice().try_into().unwrap())).collect(),
        sign: Arc::new(move |bytes| bound_lan::SigningKey::sign(&LiarsKey(sign), bytes)),
    };
    OwnPeople::load(&device.data(), keeper).unwrap()
}
/// The note that this device would tell the other person's.
fn note(from: &Device, to: &Device) -> Vec<u8> {
    let to = (hash(&to.id()), DeviceId::of(&public(to.app.first_key)));
    own_people(from).write_note(to, &[], now(), &mut rng()).unwrap().signed
}
fn rng() -> impl rand_core::CryptoRng {
    rand_core::UnwrapErr(getrandom::SysRng)
}
impl Liar {
    /// Connects to Ana with a key that she made for Sam.
    fn new(ana: &Device, sam: &Device, key: u8) -> Self {
        let shared: NearbyKey = own_people(sam).reachable()[&hash(&ana.id())].details.their_nearby[0].key.clone();
        let me = Me { id: DeviceId::of(&public(key)), log: log(sam), secrets: vec![], people: vec![shared], key: Arc::new(LiarsKey(key)) };
        let (session, first) = Session::new(Role::ToPerson(0), me, &mut rng(), Duration::ZERO);
        let connection = NearbyConnection::accepting(&ana.app.identity(), ana.signer(), ana.transfers.clone(), Some(ana.near())).unwrap();
        let mut new = Self { session, seen: vec![], told: vec![], ana: connection };
        let opened = new.ana.opened();
        new.talk(ana, first, opened);
        assert!(matches!(new.seen[0], Step::Met(0)));
        new
    }
    fn talk(&mut self, ana: &Device, mut mine: Vec<Step>, mut hers: Vec<NearbyStep>) {
        loop {
            if !mine.is_empty() {
                match mine.remove(0) {
                    Step::Send(bytes) => hers.extend(self.ana.received(&bytes)),
                    step => self.seen.push(step),
                }
            } else if !hers.is_empty() {
                match hers.remove(0) {
                    NearbyStep::Send { bytes } => mine.extend(self.session.received(&bytes, Duration::ZERO)),
                    step => {
                        self.told.push(step.clone());
                        hers.extend(ana.carry_out(&self.ana, step));
                    }
                }
            } else {
                return;
            }
        }
    }
    fn say(&mut self, ana: &Device, log: &[Vec<u8>], note: Option<&[u8]>) {
        let sent = self.session.introduce(log, note);
        self.talk(ana, sent, vec![]);
    }
    /// Ana has closed, and never thought that this was Sam.
    fn was_refused(&self) -> bool {
        self.told == [NearbyStep::Close] && !self.seen.iter().any(|step| matches!(step, Step::Note(_)))
    }
}

/// Kim got the nearby key that Ana made for Sam, but can't sign as one of Sam's devices.
#[test]
fn a_key_alone_does_not_make_anybody_a_friend() {
    let [ana, sam] = friends("liar");
    let kim = Device::new(somebody("liar-kim", 21, "Kim"), "liar-kim");
    let version = ana.data().people_version().unwrap();
    let liar = || Liar::new(&ana, &sam, 21);

    let mut silent = liar();
    assert_eq!(silent.told, []);
    // Sam's own log says nothing about Kim, so she still doesn't get a note.
    silent.say(&ana, &whole_log(&log(&sam), None), None);
    assert!(silent.told.is_empty() && !silent.seen.iter().any(|step| matches!(step, Step::Note(_))), "{:?}", silent.seen);

    let mut with_own_log = liar();
    with_own_log.say(&ana, &whole_log(&log(&kim), None), None);
    assert!(with_own_log.was_refused(), "{:?}", with_own_log.told);
    let mut with_his_note = liar();
    with_his_note.say(&ana, &[], Some(&note(&sam, &ana)));
    assert!(with_his_note.was_refused(), "{:?}", with_his_note.told);
    assert_eq!(ana.data().people_version().unwrap(), version, "nothing was saved");
}

/// Ana's Mac was removed. It still has the keys that she and Sam made for each other, and would like to know
/// what has changed since.
#[test]
fn a_removed_device_learns_nothing_by_posing_as_a_person() {
    let [mut ana, sam] = friends("posing");
    let mac = with_another("posing-mac", 4, &mut ana);
    remove(&mut ana, &mac);
    let posing = Liar::new(&ana, &sam, 4);
    assert!(posing.was_refused(), "{:?}", posing.told);
    assert!(!posing.seen.iter().any(|step| matches!(step, Step::TheirLog(_))), "{:?}", posing.seen);
}

/// Sam's phone passes on a file that names his Mac as the sender.
#[test]
fn a_file_only_counts_from_the_device_that_brings_it() {
    let [ana, mut sam] = friends("relayed");
    let mac = with_another("relayed-mac", 14, &mut sam);
    link(&mac, &ana);
    link(&sam, &ana);
    // With the fallback, which any of Sam's devices may use.
    while mac.data().take_prekey(DeviceId::of(&public(1)), 0).unwrap().is_some() {}
    let id = mac.send(&ana, "Not mine.txt", b"text").unwrap().id;
    let offer = mac.data().offer(Direction::Sending, TransferId(id.try_into().unwrap())).unwrap().unwrap();
    let offer = decode_person_offer(&offer).unwrap();

    let mut liar = Liar::new(&ana, &sam, 11);
    let note = note(&sam, &ana);
    liar.say(&ana, &[], Some(&note));
    assert!(liar.told.contains(&NearbyStep::ReadyWithPerson { person: sam.id() }));
    liar.session.trust();
    let sent = liar.session.offer(&offer);
    liar.talk(&ana, sent, vec![]);
    assert!(matches!(liar.seen.last(), Some(Step::Receipt { .. })), "{:?}", liar.seen.last());
    assert!(ana.list().is_empty());

    // From the Mac it's fine, even after that.
    link(&mac, &ana);
    assert_eq!(ana.list()[0].name, "Not mine.txt");
}

/// The owner's own devices still find each other where people can connect.
#[test]
fn own_devices_are_not_mistaken_for_people() {
    let [mut ana, sam] = friends("own");
    let mac = with_another("own-mac", 4, &mut ana);
    let secret = mac.app.identity().recognize(&ana.advertised(now()).0, now()).unwrap();
    let sides = [
        NearbyConnection::connecting(&mac.app.identity(), mac.signer(), secret, mac.transfers.clone()).unwrap(),
        NearbyConnection::accepting(&ana.app.identity(), ana.signer(), ana.transfers.clone(), Some(ana.near())).unwrap(),
    ];
    let mut waiting = sides.each_ref().map(|side| side.opened());
    let mut ready = [false, false];
    while let Some(from) = waiting.iter().position(|steps| !steps.is_empty()) {
        match waiting[from].remove(0) {
            NearbyStep::Send { bytes } => waiting[1 - from].extend(sides[1 - from].received(&bytes)),
            NearbyStep::Ready { .. } => ready[from] = true,
            NearbyStep::OtherIsCurrent => {}
            step => panic!("{step:?}"),
        }
    }
    assert_eq!(ready, [true, true]);
    assert_eq!(mac.finds(&sam.advertised(now()), now()).unwrap().person, sam.id());
}
