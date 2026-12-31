//! What an app does, called the way an app calls it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;

use bound_domain::{Folder, FolderItem, ItemKind};
use bound_ffi::*;
use bound_wire::{FOLDER_MEDIA_TYPE, FolderPacker, PackStep};
use common::*;

#[test]
fn setting_up_is_remembered() {
    let (store, path) = store("setup");
    assert!(store.identity(keys(1), vec![]).unwrap().is_none());

    let new = new_identity(keys(1), " My iPhone\n".into(), 100, signs(1)).unwrap();
    assert_eq!(new.words.len(), 24);
    let secret = new.change.new_secret().unwrap();
    let identity = new.change.finish(&store, sign(1, &new.change)).unwrap();
    assert_eq!(new.change.finish(&store, sign(1, &new.change)).unwrap_err(), BoundError::Finished);

    let again = BoundStore::open(path).unwrap().identity(keys(1), vec![secret.bytes]).unwrap().unwrap();
    assert_eq!(again.id(), identity.id());
    let [phone] = again.devices().try_into().unwrap();
    assert_eq!((phone.name.as_deref(), phone.added, phone.is_this_device, phone.in_hardware), (Some("My iPhone"), 100, true, true));
    // Without the secret the device is still listed.
    assert_eq!(store.identity(keys(1), vec![]).unwrap().unwrap().devices().first().unwrap().name, None);
}

#[test]
fn a_failed_setup_leaves_nothing() {
    let (store, _) = store("failed");
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    assert_eq!(new.change.finish(&store, vec![1; 3308]).unwrap_err(), BoundError::Invalid);
    assert_eq!(new.change.finish(&store, sign(4, &new.change)).unwrap_err(), BoundError::Invalid);
    assert!(store.identity(keys(1), vec![]).unwrap().is_none());

    assert!(new_identity(keys(1), " \n".into(), 100, signs(1)).is_err());
    assert!(!is_usable_name(" \n".into()) && is_usable_name("a".into()));
    let bad = DeviceKeys { admin: vec![4; 1951], ..keys(1) };
    assert!(new_identity(bad, "My iPhone".into(), 100, signs(1)).is_err());
}

struct NoSigner;
impl DeviceSigner for NoSigner {
    fn sign(&self, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
}

/// The key may be locked away just then, or not belong to the device at all.
#[test]
fn nothing_is_added_without_the_signing_key() {
    assert_eq!(new_identity(keys(1), "One".into(), 1, Arc::new(NoSigner)).err(), Some(BoundError::Unavailable));
    let (phones, _) = store("unproved-phone");
    let new = new_identity(keys(1), "One".into(), 1, signs(4)).unwrap();
    assert_eq!(new.change.finish(&phones, sign(1, &new.change)).unwrap_err(), BoundError::Invalid);
    let new = new_identity(keys(1), "One".into(), 1, signs(1)).unwrap();
    let secrets = vec![new.change.new_secret().unwrap().bytes];
    let identity = new.change.finish(&phones, sign(1, &new.change)).unwrap();

    for (signer, ends_first) in [(Arc::new(NoSigner) as Arc<dyn DeviceSigner>, 1), (signs(1), 0)] {
        let shown = Pairing::show_code(&PairingParty::new_device(keys(4), "My Mac".into(), signer).unwrap()).unwrap();
        let text = shown.code_text(vec![PairingAddress { ip: "192.168.1.5".into(), port: 4000 }]).unwrap();
        let scanned = Pairing::scanned(&PairingParty::existing(identity.clone()).unwrap(), &text).unwrap();
        let sides = [(scanned, 1), (shown, 4)];
        let mut steps = sides.each_ref().map(|(side, _)| std::collections::VecDeque::from(side.opened(1)));
        let mut ended = vec![];
        while let Some(at) = steps.iter().position(|steps| !steps.is_empty()) {
            let (side, first_key) = &sides[at];
            let more = match steps[at].pop_front().unwrap() {
                PairingStep::Send { bytes, .. } => {
                    steps[1 - at].extend(sides[1 - at].0.received(1, &bytes));
                    continue;
                }
                PairingStep::AskToAdd { .. } | PairingStep::AskToJoin { .. } => side.accept(200),
                PairingStep::Sign { bytes } => side.signed(sign_bytes(*first_key, &bytes)),
                PairingStep::Save { .. } => panic!("nothing to save"),
                PairingStep::Ended { ending } => {
                    ended.push((at, ending));
                    continue;
                }
                _ => continue,
            };
            steps[at].extend(more);
        }
        assert!(ended.contains(&(ends_first, PairingEnding::Failed)), "{ends_first} {ended:?}");
    }
    assert_eq!(phones.identity(keys(1), secrets).unwrap().unwrap().devices().len(), 1);
}

#[test]
fn a_second_setup_does_not_replace_the_first() {
    let (store, _) = store("second");
    let (one, two) = (new_identity(keys(1), "One".into(), 1, signs(1)).unwrap(), new_identity(keys(1), "Two".into(), 2, signs(1)).unwrap());
    one.change.finish(&store, sign(1, &one.change)).unwrap();
    assert_eq!(two.change.finish(&store, sign(1, &two.change)).unwrap_err(), BoundError::Changed);
}

#[test]
fn a_scanned_code_adds_a_device_that_can_then_be_removed() {
    let (phones, _) = store("pair-phone");
    let (macs, _) = store("pair-mac");
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    let identity = new.change.finish(&phones, sign(1, &new.change)).unwrap();

    let mac = Pairing::show_code(&PairingParty::new_device(keys(4), "My Mac".into(), signs(4)).unwrap()).unwrap();
    let address = |ip: &str| PairingAddress { ip: ip.into(), port: 4000 };
    let text = mac.code_text(vec![address("127.0.0.1"), address("192.168.1.5"), address("not one")]).unwrap();
    let party = PairingParty::existing(identity).unwrap();
    assert_eq!(Pairing::scanned(&party, "https://example.com").err(), Some(CodeError::NotBound));
    assert_eq!(Pairing::scanned(&party, "BOUND1D:from v0.4").err(), Some(CodeError::OlderVersion));
    let phone = Pairing::scanned(&party, &text).unwrap();
    assert!(phone.may_be_other(&mac.service_name().unwrap()));
    assert_eq!(phone.bluetooth_service(), mac.bluetooth_service());
    let at = |ip: &str| vec![AttachedNetwork { ip: ip.into(), prefix: 24 }];
    assert_eq!(phone.nearby_addresses(at("192.168.1.9")), [address("192.168.1.5")]);
    assert_eq!(phone.nearby_addresses(at("192.168.2.9")), []);

    let mut phone = App { pairing: Some(phone), ..App::new(1, phones, vec![secret]) };
    let mut mac = App { pairing: Some(mac), ..App::new(4, macs, vec![]) };
    talk(&mut phone, &mut mac);

    let names = |app: &App| -> Vec<_> {
        let identity = app.store.identity(keys(app.first_key), app.secrets.clone()).unwrap().unwrap();
        identity.devices().into_iter().map(|device| device.name.unwrap()).collect()
    };
    assert_eq!(names(&phone), ["My iPhone", "My Mac"]);
    assert_eq!(names(&mac), ["My Mac", "My iPhone"]);

    // Removing it needs a new secret. A leftover from an attempt that failed is ignored.
    let identity = phone.store.identity(keys(1), [phone.secrets.clone(), vec![vec![9; 32]]].concat()).unwrap().unwrap();
    let id = identity.devices().last().unwrap().id.clone();
    let change = identity.remove_device(id, 300).unwrap();
    assert_eq!(change.new_secret().unwrap().number, 1);
    phone.secrets.push(change.new_secret().unwrap().bytes);
    let before = phone.store.identity(keys(1), phone.secrets.clone()).unwrap().unwrap();
    let macs = mac.store.identity(keys(4), mac.secrets.clone()).unwrap().unwrap();

    // They meet on a network first.
    let done = meet((&before, 1, &phone.store), (&macs, 4, &mac.store));
    assert_eq!(
        done,
        [
            [NearbyStep::Ready { device: macs.devices().remove(0).id }, NearbyStep::OtherIsCurrent],
            [NearbyStep::Ready { device: before.devices().remove(0).id }, NearbyStep::OtherIsCurrent]
        ]
    );
    let seen = phone.store.identity(keys(1), phone.secrets.clone()).unwrap().unwrap().devices().remove(1);
    assert_eq!((seen.last_contact, seen.may_miss_a_removal), (Some(500), false));

    change.finish(&phone.store, sign(1, &change)).unwrap();
    assert_eq!(names(&phone), ["My iPhone"]);
    let after = phone.store.identity(keys(1), phone.secrets.clone()).unwrap().unwrap();
    assert!(!macs.is_removed());
    // The phone is alone now, but still has to tell the Mac.
    assert!(after.had_others());
    let done = meet((&after, 1, &phone.store), (&macs, 4, &mac.store));
    assert_eq!(done, [[NearbyStep::OtherRemoved, NearbyStep::Close], [NearbyStep::ThisRemoved, NearbyStep::Close]]);
    assert!(mac.store.identity(keys(4), mac.secrets.clone()).unwrap().unwrap().is_removed());
}

/// The Mac knows of the removal for 90 days before it takes the tablet for a stranger's device. Until then,
/// it also tells an own device that was away.
#[test]
fn a_removed_device_is_a_stranger_after_90_days() {
    let (phones, _) = store("limit-phone");
    let (macs, path) = store("limit-mac");
    let (tablets, _) = store("limit-tablet");
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    new.change.finish(&phones, sign(1, &new.change)).unwrap();
    let mut phone = App::new(1, phones, vec![secret]);
    let (mut mac, mut tablet) = (App::new(4, macs, vec![]), App::new(7, tablets, vec![]));
    pair(&mut phone, &mut tablet, "Tablet");
    pair(&mut phone, &mut mac, "My Mac");
    let id = tablet.identity().devices().remove(0).id;
    let removal = mac.identity().remove_device(id, now()).unwrap();
    mac.secrets.push(removal.new_secret().unwrap().bytes);
    let known_since_now = removal.finish(&mac.store, sign(4, &removal)).unwrap();

    const DAY: u64 = 24 * 60 * 60;
    let name = |later| tablet.identity().advertised_name(now() + later).unwrap();
    assert_eq!(known_since_now.recognize(&name(0), now()), Some(0));
    assert_eq!(known_since_now.recognize(&name(89 * DAY), now() + 89 * DAY), Some(0));
    assert_eq!(known_since_now.recognize(&name(90 * DAY), now() + 90 * DAY), None);
    let own = known_since_now.advertised_name(now()).unwrap();
    assert_eq!(known_since_now.recognize(&own, now()), Some(1));

    let connect = |to: &Identity| {
        let secret = tablet.identity().recognize(&name(0), now()).unwrap();
        let from = NearbyConnection::connecting(&tablet.identity(), signs(7), secret, no_transfers(&tablet.store)).unwrap();
        let to = NearbyConnection::accepting(to, signs(4), no_transfers(&mac.store), None).unwrap();
        let sent = |steps: Vec<NearbyStep>| -> Vec<u8> {
            steps.into_iter().flat_map(|step| if let NearbyStep::Send { bytes } = step { bytes } else { vec![] }).collect()
        };
        let proof = sent(from.received(&sent(to.opened())));
        to.received(&[sent(from.opened()), proof].concat())
    };
    assert!(matches!(connect(&known_since_now)[..], [NearbyStep::Send { .. }]));
    let data = rusqlite::Connection::open(path).unwrap();
    assert_eq!(data.execute("UPDATE removal_learned SET time = time - ?1", [90 * DAY as i64]), Ok(1));
    assert_eq!(connect(&mac.identity()), [NearbyStep::Close]);
    assert!(
        NearbyConnection::connecting(&mac.identity(), Arc::new(TestSigner(4)), 0, no_transfers(&mac.store))
            .is_err_and(|error| error == BoundError::Changed)
    );
}

#[test]
fn the_recovery_key_can_be_replaced_with_its_words() {
    let (store, _) = store("replace");
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    let identity = new.change.finish(&store, sign(1, &new.change)).unwrap();
    assert_eq!(identity.recovery_key_id(), new.key_id);
    let other = new_identity(keys(2), "Other".into(), 100, signs(2)).unwrap();
    for wrong in [other.words.join(" "), "not my words".into(), String::new()] {
        assert_eq!(identity.replace_recovery_key(&wrong, 200).err(), Some(BoundError::WrongWords));
    }

    let replacement = identity.replace_recovery_key(&new.words.join(" "), 200).unwrap();
    assert_ne!(replacement.key_id, new.key_id);
    // Until it's finished, the old key is the one in use.
    let load = || store.identity(keys(1), vec![secret.clone()]).unwrap().unwrap();
    assert_eq!(load().recovery_key_id(), new.key_id);
    replacement.change.finish(&store, sign(1, &replacement.change)).unwrap();
    assert_eq!(load().recovery_key_id(), replacement.key_id);
    assert_eq!(load().replace_recovery_key(&new.words.join(" "), 300).err(), Some(BoundError::WrongWords));
    assert!(load().replace_recovery_key(&replacement.words.join(" "), 300).is_ok());
}

#[test]
fn changes_made_apart_are_settled_with_the_words() {
    let (phones, _) = store("conflict-phone");
    let (macs, _) = store("conflict-mac");
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let secrets = vec![new.change.new_secret().unwrap().bytes];
    new.change.finish(&phones, sign(1, &new.change)).unwrap();
    let words = new.words.join(" ");
    let mut phone = App::new(1, phones, secrets.clone());
    let mut mac = App::new(4, macs, vec![]);
    pair(&mut phone, &mut mac, "My Mac");
    let (tablets, _) = store("conflict-tablet");
    pair(&mut phone, &mut App::new(7, tablets, vec![]), "Tablet");
    meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
    assert_eq!(mac.identity().devices().len(), 3);

    // The phone removes the tablet while the Mac adds another device.
    let id = phone.identity().devices().into_iter().find(|d| d.name.as_deref() == Some("Tablet")).unwrap().id;
    let removal = phone.identity().remove_device(id, 300).unwrap();
    phone.secrets.push(removal.new_secret().unwrap().bytes);
    removal.finish(&phone.store, sign(1, &removal)).unwrap();
    let (others, _) = store("conflict-other");
    pair(&mut mac, &mut App::new(10, others, vec![]), "Studio");

    let told = meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
    assert_eq!(told, [[NearbyStep::Conflict, NearbyStep::Close], [NearbyStep::Conflict, NearbyStep::Close]]);
    let conflict = phone.identity().conflict().unwrap();
    let [removed] = conflict.this_device.changes.as_slice() else { panic!() };
    let [added] = conflict.other.changes.as_slice() else { panic!() };
    assert_eq!((removed.kind, removed.device.as_deref()), (ListChangeKind::Removed, Some("Tablet")));
    assert_eq!((&removed.by, removed.time), (&ListChangeAuthor::ThisDevice, 300));
    assert_eq!((added.kind, added.device.as_deref()), (ListChangeKind::Added, Some("Studio")));
    assert_eq!(added.by, ListChangeAuthor::Other { name: Some("My Mac".into()) });
    assert!(conflict.this_device.can_keep && conflict.other.can_keep);

    let before = phone.identity();
    assert_eq!(before.settle(true, "not my words").err(), Some(BoundError::WrongWords));
    let settlement = before.settle(true, &words).unwrap();
    assert_eq!(settlement.sealed_secrets(), []);
    settlement.finish(&phone.store).unwrap();
    assert_ne!(phone.identity().version(), before.version(), "so that the other devices are told");
    assert_eq!(phone.identity().conflict(), None);

    // The Mac would get the secret from the removal, if it chose the same.
    let settlement = mac.identity().settle(false, &words).unwrap();
    assert_eq!(settlement.sealed_secrets().iter().map(|s| s.number).collect::<Vec<_>>(), [1]);
}

/// A device that sends and receives files.
struct Peer {
    app: App,
    transfers: Arc<Transfers>,
    folder: std::path::PathBuf,
    prekeys: Vec<NewPrekeySecrets>,
    saves_automatically: bool,
    placing: PlaceResult,
    /// Happens before the first file key is opened.
    meanwhile: Option<fn(&Peer, &SealedFileKey)>,
    /// How many chunks it takes before the connection breaks.
    chunks: usize,
}
impl Peer {
    fn new(app: App, name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-ffi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Inbox")).unwrap();
        let transfers = Transfers::new(app.store.clone(), folder.to_str().unwrap()).unwrap();
        Self { app, transfers, folder, prekeys: vec![], saves_automatically: false, placing: PlaceResult::Done, meanwhile: None, chunks: usize::MAX }
    }
    fn send(&self, to: &Peer, name: &str, content: &[u8]) -> Result<TransferInfo, BoundError> {
        self.send_as("image/heic", to, name, content)
    }
    fn send_as(&self, media_type: &str, to: &Peer, name: &str, content: &[u8]) -> Result<TransferInfo, BoundError> {
        let path = self.folder.join("original");
        std::fs::write(&path, content).unwrap();
        let file = FileToSend {
            path: path.to_str().unwrap().into(),
            name: name.into(),
            media_type: media_type.into(),
            thumbnail: Some(b"small".to_vec()),
            expires_at: now() + 1000,
        };
        let to = to.app.identity().devices().remove(0).id;
        self.transfers.send(&self.app.identity(), to, file, now(), self.signer(), Arc::new(Patient))
    }
    fn restart(&mut self) {
        self.transfers = Transfers::new(self.app.store.clone(), self.folder.to_str().unwrap()).unwrap();
    }
    /// Its data, past all the rules.
    fn data(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.folder.with_added_extension("sqlite")).unwrap()
    }
    fn signer(&self) -> Arc<TestSigner> {
        Arc::new(TestSigner(self.app.first_key))
    }
    fn statuses(&self) -> Vec<TransferStatus> {
        self.transfers.list(&self.app.identity(), now()).unwrap().into_iter().map(|transfer| transfer.status).collect()
    }
    fn inbox(&self) -> Vec<(String, Vec<u8>)> {
        let files = std::fs::read_dir(self.folder.join("Inbox")).unwrap().map(|file| file.unwrap());
        let mut files: Vec<_> = files.map(|file| (file.file_name().into_string().unwrap(), std::fs::read(file.path()).unwrap())).collect();
        files.sort();
        files
    }
    fn waiting_files(&self) -> usize {
        ["Outbox", "Arriving"].iter().map(|name| std::fs::read_dir(self.folder.join(name)).unwrap().count()).sum()
    }
    fn carry_out(&mut self, connection: &NearbyConnection, step: NearbyStep) -> Vec<NearbyStep> {
        match step {
            NearbyStep::Ready { .. } => [connection.say_prekeys_left(&self.app.store).unwrap(), connection.update_transfers().unwrap()].concat(),
            NearbyStep::SavePrekeys { secrets } => {
                self.prekeys.extend(secrets);
                connection.send_prekeys()
            }
            NearbyStep::KeepPrekeys => {
                connection.keep_prekeys(&self.app.store).unwrap();
                vec![]
            }
            NearbyStep::OpenFileKey { key } => {
                if let Some(meanwhile) = self.meanwhile.take() {
                    meanwhile(self, &key);
                }
                connection
                    .file_key_opened(key.transfer.clone(), open_file_key(self.app.first_key, &self.prekeys, &key), self.saves_automatically)
                    .unwrap()
            }
            NearbyStep::SendMore => connection.send_more(),
            NearbyStep::PlaceFile { transfer, path, name } => {
                let file = self.transfers.received(transfer).unwrap().unwrap();
                if file.is_folder {
                    let (inbox, private) = (self.folder.join("Inbox"), self.folder.join("Private"));
                    let (inbox, private) = (inbox.to_str().unwrap(), private.to_str().unwrap());
                    let unpacked = unpack_folder(&path, &file.name, private, None);
                    self.placing = if unpacked == Err(BoundError::Damaged) { PlaceResult::Damaged } else { PlaceResult::Done };
                    if self.placing == PlaceResult::Done {
                        assert_eq!(leave_private(private, inbox, &file.name), Ok(SavedFolder { name: file.name, is_zip: false }));
                    }
                } else if self.placing == PlaceResult::Done {
                    place_file(&path, self.folder.join("Inbox").to_str().unwrap(), &name).unwrap();
                }
                connection.placed(self.placing).unwrap()
            }
            NearbyStep::Save { .. } => panic!("both know the same"),
            _ => vec![],
        }
    }
}
struct Patient;
impl SealingProgress for Patient {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// Connects two devices until they have nothing to say, or one has had enough. `during` can act
/// for the owners whenever both are quiet, and returns whether it did.
fn exchange(one: &mut Peer, two: &mut Peer, during: impl FnMut(&Peer, &Peer) -> bool) -> [Vec<NearbyStep>; 2] {
    exchange_over(1, one, two, during)
}
/// The same over several connections, which take turns.
fn exchange_over(count: usize, one: &mut Peer, two: &mut Peer, mut during: impl FnMut(&Peer, &Peer) -> bool) -> [Vec<NearbyStep>; 2] {
    let name = two.app.identity().advertised_name(1_000).unwrap();
    let secret = one.app.identity().recognize(&name, 1_100).unwrap();
    let connect = |_| {
        [
            NearbyConnection::connecting(&one.app.identity(), one.signer(), secret, one.transfers.clone()).unwrap(),
            NearbyConnection::accepting(&two.app.identity(), two.signer(), two.transfers.clone(), None).unwrap(),
        ]
    };
    let connections: Vec<_> = (0..count).map(connect).collect();
    let mut all_waiting: Vec<_> = connections.iter().map(|sides| sides.each_ref().map(|side| side.opened())).collect();
    let mut done = [vec![], vec![]];
    let mut turn = 0;
    loop {
        turn += 1;
        let Some(number) = (turn..turn + count).map(|n| n % count).find(|n| all_waiting[*n].iter().any(|steps| !steps.is_empty())) else {
            if !during(one, two) {
                return done;
            }
            all_waiting = connections.iter().map(|sides| sides.each_ref().map(|side| side.update_transfers().unwrap())).collect();
            continue;
        };
        let (sides, waiting) = (&connections[number], &mut all_waiting[number]);
        // The second goes first, so that it breaks off before more is sent.
        let from = waiting.iter().rposition(|steps| !steps.is_empty()).unwrap();
        let step = waiting[from].remove(0);
        if let NearbyStep::Send { bytes } = &step {
            waiting[1 - from].extend(sides[1 - from].received(bytes));
            continue;
        }
        let peer = if from == 0 { &mut *one } else { &mut *two };
        if let NearbyStep::Progress { is_sending: false, .. } = step {
            peer.chunks -= 1;
            if peer.chunks == 0 {
                return done;
            }
        }
        waiting[from].extend(peer.carry_out(&sides[from], step.clone()));
        done[from].push(step);
    }
}
/// Connects the first to the second, until they have nothing to say.
fn connect(one: &mut Peer, two: &mut Peer) -> (Arc<NearbyConnection>, Arc<NearbyConnection>) {
    let secret = one.app.identity().recognize(&two.app.identity().advertised_name(1_000).unwrap(), 1_100).unwrap();
    let from = NearbyConnection::connecting(&one.app.identity(), one.signer(), secret, one.transfers.clone()).unwrap();
    let to = NearbyConnection::accepting(&two.app.identity(), two.signer(), two.transfers.clone(), None).unwrap();
    let first = [from.opened(), to.opened()];
    talk_over([&from, &to], [one, two], first);
    (from, to)
}
fn talk_over(sides: [&NearbyConnection; 2], peers: [&mut Peer; 2], mut waiting: [Vec<NearbyStep>; 2]) {
    while let Some(side) = waiting.iter().position(|steps| !steps.is_empty()) {
        match waiting[side].remove(0) {
            NearbyStep::Send { bytes } => waiting[1 - side].extend(sides[1 - side].received(&bytes)),
            step => waiting[side].extend(peers[side].carry_out(sides[side], step)),
        }
    }
}
fn nobody(_: &Peer, _: &Peer) -> bool {
    false
}

/// A phone and a Mac that have met, so each has the other's prekeys.
fn peers(test: &str) -> (Peer, Peer) {
    let (phones, _) = store(&format!("{test}-phone"));
    let (macs, _) = store(&format!("{test}-mac"));
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    new.change.finish(&phones, sign(1, &new.change)).unwrap();
    let mut phone = App::new(1, phones, vec![secret]);
    let mut mac = App::new(4, macs, vec![]);
    pair(&mut phone, &mut mac, "My Mac");
    let (mut phone, mut mac) = (Peer::new(phone, &format!("{test}-phone")), Peer::new(mac, &format!("{test}-mac")));
    assert_eq!(phone.send(&mac, "early", b"1").unwrap_err(), BoundError::NoPrekeys);
    exchange(&mut phone, &mut mac, nobody);
    (phone, mac)
}

const MIB: usize = 1024 * 1024;
fn content(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

#[test]
fn a_file_waits_for_the_owner_and_arrives_whole() {
    let (mut phone, mut mac) = peers("arrives");
    let file = content(2 * MIB + 7);
    let sent = phone.send(&mac, "../Photo.heic", &file).unwrap();
    assert_eq!((phone.statuses(), phone.waiting_files()), (vec![TransferStatus::Waiting], 1));
    assert_eq!(std::fs::read(phone.transfers.list(&phone.app.identity(), now()).unwrap()[0].thumbnail.as_ref().unwrap()).unwrap(), b"small");

    // The owner isn't there. Being asked again changes nothing.
    for _ in 0..2 {
        exchange(&mut phone, &mut mac, nobody);
        let [offered] = mac.transfers.list(&mac.app.identity(), now()).unwrap().try_into().unwrap();
        assert_eq!(std::fs::read(offered.thumbnail.unwrap()).unwrap(), b"small");
        assert_eq!((offered.status, offered.name.as_str(), offered.size), (TransferStatus::Waiting, "_Photo.heic", file.len() as u64));
    }
    // A relay had it too, and says that it's gone. It can still come directly.
    let records = std::env::temp_dir().join(format!("bound-ffi-arrives-mac-{}.sqlite", std::process::id()));
    let records = rusqlite::Connection::open(records).unwrap();
    records.execute("UPDATE transfer SET at_relay = 3", []).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!(records.query_row("SELECT at_relay FROM transfer", [], |row| row.get(0)), Ok(0));
    mac.transfers.accept(sent.id.clone()).unwrap();
    let [told, _] = exchange(&mut mac, &mut phone, nobody);
    assert!(told.contains(&NearbyStep::Progress { transfer: sent.id.clone(), is_sending: false, bytes: file.len() as u64 }));
    assert_eq!((phone.statuses(), mac.statuses()), (vec![TransferStatus::Delivered], vec![TransferStatus::Delivered]));
    assert_eq!(mac.inbox(), [("_Photo.heic".into(), file)]);
    assert_eq!((phone.waiting_files(), mac.waiting_files()), (0, 0));

    // Its prekey has done its work.
    let identity = mac.app.identity();
    let [spent] = mac.transfers.spent_prekeys(&identity).unwrap().try_into().unwrap();
    assert!(find_prekey(&mac.prekeys[0].keys, &spent.prekey).is_some());
    mac.transfers.prekey_destroyed(spent.transfer).unwrap();
    assert_eq!(mac.transfers.spent_prekeys(&identity).unwrap(), []);
    assert_eq!(phone.transfers.cancel(sent.id), Err(BoundError::Changed), "too late");
}

#[test]
fn files_can_be_saved_without_asking_one_after_the_other() {
    let (mut phone, mut mac) = peers("automatic");
    mac.saves_automatically = true;
    for content in [&b"one"[..], b"", b"three"] {
        phone.send(&mac, "a.txt", content).unwrap();
    }
    mac.send(&phone, "back.txt", b"back").unwrap();
    exchange(&mut phone, &mut mac, nobody);
    let names: Vec<_> = mac.inbox().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["a (2).txt", "a (3).txt", "a.txt"]);
    assert_eq!(mac.inbox().iter().map(|(_, content)| content.len()).sum::<usize>(), 8);
    assert_eq!(phone.statuses().iter().filter(|status| **status == TransferStatus::Delivered).count(), 3);
    assert_eq!(phone.statuses().iter().filter(|status| **status == TransferStatus::Waiting).count(), 1);

    // Also while they're connected.
    let mut sent = false;
    exchange(&mut phone, &mut mac, |phone, mac| {
        if !sent {
            phone.send(mac, "later.txt", b"later").unwrap();
        }
        !std::mem::replace(&mut sent, true)
    });
    assert_eq!(mac.inbox().len(), 4);
}

#[test]
fn a_broken_transfer_goes_on_and_is_saved_once() {
    let (mut phone, mut mac) = peers("resumes");
    mac.saves_automatically = true;
    let file = content(4 * MIB);
    phone.send(&mac, "Film.mov", &file).unwrap();
    mac.chunks = 3;
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!((phone.statuses(), mac.statuses()), (vec![TransferStatus::Waiting], vec![TransferStatus::Accepted]));
    assert!(mac.inbox().is_empty());

    // The rest arrives, but the folder is gone. The sender must not hear that it was saved.
    (mac.chunks, mac.placing) = (usize::MAX, PlaceResult::Unavailable);
    mac.restart();
    let [_, told] = exchange(&mut phone, &mut mac, nobody);
    let arrived = |steps: &[NearbyStep]| steps.iter().filter(|step| matches!(step, NearbyStep::Progress { .. })).count();
    assert_eq!(arrived(&told), 1, "only what was missing");
    assert_eq!((phone.statuses(), mac.statuses()), (vec![TransferStatus::Waiting], vec![TransferStatus::Accepted]));

    mac.placing = PlaceResult::Done;
    let [_, told] = exchange(&mut phone, &mut mac, nobody);
    assert_eq!((arrived(&told), mac.inbox()), (0, vec![("Film.mov".into(), file)]));
    assert_eq!(phone.statuses(), [TransferStatus::Delivered]);
}

#[test]
fn both_sides_can_say_no() {
    let (mut phone, mut mac) = peers("no");
    let ids: Vec<_> = (0..3).map(|n| phone.send(&mac, &format!("{n}"), &content(2 * MIB)).unwrap().id).collect();
    exchange(&mut phone, &mut mac, nobody);
    // One is declined while they aren't connected, one is cancelled while they are.
    mac.transfers.decline(&mac.app.identity(), mac.signer(), ids[0].clone(), now()).unwrap();
    assert_eq!(mac.transfers.accept(ids[0].clone()), Err(BoundError::Changed));
    let mut is_cancelled = false;
    exchange(&mut phone, &mut mac, |phone, _| {
        if !is_cancelled {
            phone.transfers.cancel(ids[1].clone()).unwrap();
        }
        !std::mem::replace(&mut is_cancelled, true)
    });
    // Newest first.
    let expected = [TransferStatus::Waiting, TransferStatus::Cancelled, TransferStatus::Declined];
    let by_id = |peer: &Peer| {
        ids.iter()
            .rev()
            .map(|id| peer.transfers.list(&peer.app.identity(), now()).unwrap().into_iter().find(|t| t.id == *id).unwrap().status)
            .collect::<Vec<_>>()
    };
    assert_eq!((by_id(&phone), by_id(&mac)), (expected.to_vec(), expected.to_vec()));
    assert_eq!((phone.waiting_files(), mac.waiting_files(), mac.inbox().len()), (1, 0, 0));

    // Cancelled while the other is away. It's told next time.
    phone.transfers.cancel(ids[2].clone()).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!(by_id(&mac)[0], TransferStatus::Cancelled);
    phone.transfers.forget(ids[2].clone(), true).unwrap();
    assert_eq!((phone.statuses().len(), phone.waiting_files()), (2, 0));
    assert_eq!(std::fs::read_dir(phone.folder.join("Thumbnails")).unwrap().count(), 0, "nobody needs to see those again");
}

#[test]
fn a_file_that_cannot_be_opened_or_is_damaged_fails() {
    let (mut phone, mut mac) = peers("fails");
    mac.saves_automatically = true;
    let sent = phone.send(&mac, "a", &content(MIB + 1)).unwrap();
    let kept = std::mem::take(&mut mac.prekeys);
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!(phone.statuses(), [TransferStatus::Failed { problem: TransferProblem::CannotOpen }]);
    assert!(mac.statuses().is_empty() && phone.waiting_files() == 1);

    // Damaged in the outbox. Trying again after it's repaired works, with the same transfer.
    mac.prekeys = kept;
    let sealed = std::fs::read_dir(phone.folder.join("Outbox")).unwrap().next().unwrap().unwrap().path().join("1");
    let good = std::fs::read(&sealed).unwrap();
    let mut bad = good.clone();
    *bad.last_mut().unwrap() ^= 1;
    std::fs::write(&sealed, bad).unwrap();
    phone.transfers.retry(sent.id.clone()).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    let damaged = TransferStatus::Failed { problem: TransferProblem::Damaged };
    assert_eq!((phone.statuses(), mac.statuses()), (vec![damaged], vec![damaged]));
    assert_eq!((mac.waiting_files(), mac.inbox().len()), (0, 0));

    std::fs::write(&sealed, good).unwrap();
    phone.transfers.retry(sent.id).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!((phone.statuses(), mac.inbox().len()), (vec![TransferStatus::Delivered], 1));
}

#[test]
fn time_runs_out_on_both_sides() {
    let (mut phone, mut mac) = peers("expires");
    phone.send(&mac, "a", b"1").unwrap();
    exchange(&mut phone, &mut mac, nobody);
    for peer in [&phone, &mac] {
        assert_eq!(peer.transfers.list(&peer.app.identity(), now() + 1200).unwrap()[0].status, TransferStatus::Waiting, "clocks differ");
        assert_eq!(peer.transfers.list(&peer.app.identity(), now() + 1400).unwrap()[0].status, TransferStatus::Expired);
        assert_eq!(peer.waiting_files(), 0);
    }
    assert_eq!(mac.transfers.accept(mac.transfers.list(&mac.app.identity(), now()).unwrap().remove(0).id), Err(BoundError::Changed));
}

#[test]
fn a_file_offered_on_two_connections_comes_once() {
    let (mut phone, mut mac) = peers("twice");
    mac.saves_automatically = true;
    let files = [content(3 * MIB + 9), content(2 * MIB)];
    for (n, file) in files.iter().enumerate() {
        phone.send(&mac, &format!("{n}"), file).unwrap();
    }
    let [_, told] = exchange_over(2, &mut phone, &mut mac, nobody);
    let chunks = told.iter().filter(|step| matches!(step, NearbyStep::Progress { .. })).count();
    assert_eq!(chunks, 6, "nothing is sent twice");
    let [first, second] = files;
    assert!(mac.inbox() == [("0".into(), first), ("1".into(), second)]);
    assert_eq!((phone.statuses(), mac.statuses()), (vec![TransferStatus::Delivered; 2], vec![TransferStatus::Delivered; 2]));
    assert_eq!((phone.waiting_files(), mac.waiting_files()), (0, 0));
}

/// The same answer comes on both connections at the same moment. That must not end either, as one may be
/// busy with another file.
#[test]
fn an_answer_on_two_connections_ends_neither() {
    let (mut phone, mut mac) = peers("answers");
    for n in 0..40 {
        phone.send(&mac, &format!("{n}"), b"1").unwrap();
    }
    let connections = [(); 2].map(|()| connect(&mut phone, &mut mac));
    for transfer in mac.transfers.list(&mac.app.identity(), now()).unwrap() {
        mac.transfers.decline(&mac.app.identity(), mac.signer(), transfer.id, now()).unwrap();
    }
    let answers = connections.each_ref().map(|(_, to)| to.update_transfers().unwrap());
    // Only checked once both are through, as a thread that fails would leave the other one waiting.
    let start = std::sync::Barrier::new(2);
    let has_closed = std::thread::scope(|scope| {
        let both = [0, 1].map(|n| {
            let (from, answers, start) = (&connections[n].0, &answers[n], &start);
            scope.spawn(move || {
                let mut has_closed = false;
                for answer in answers {
                    let NearbyStep::Send { bytes } = answer else { continue };
                    start.wait();
                    has_closed |= from.received(bytes).contains(&NearbyStep::Close);
                }
                has_closed
            })
        });
        both.map(|one| one.join().unwrap())
    });
    assert_eq!(has_closed, [false; 2]);
    assert_eq!(phone.statuses(), [TransferStatus::Declined; 40]);
}

/// One of two connections breaks after the Mac asked for a file on it, before any of the file came. The app
/// may still hold on to that connection when the other one goes on.
#[test]
fn a_file_that_never_began_goes_on_over_another_connection() {
    let (mut phone, mut mac) = peers("never-began");
    let file = content(2 * MIB);
    let sent = phone.send(&mac, "Film.mov", &file).unwrap();
    let [(_, broken), (from, to)] = [(); 2].map(|()| connect(&mut phone, &mut mac));
    mac.transfers.accept(sent.id).unwrap();
    let mut steps = broken.update_transfers().unwrap();
    while !steps.iter().any(|step| matches!(step, NearbyStep::Send { .. })) {
        let step = steps.remove(0);
        steps.extend(mac.carry_out(&broken, step));
    }
    // What it asked never gets there.
    broken.close();
    let steps = to.update_transfers().unwrap();
    talk_over([&from, &to], [&mut phone, &mut mac], [vec![], steps]);
    assert_eq!((phone.statuses(), mac.statuses()), (vec![TransferStatus::Delivered], vec![TransferStatus::Delivered]));
    assert!(mac.inbox() == [("Film.mov".into(), file)]);
}

const INSERT: &str = "INSERT INTO transfer (id, is_sending, other, name, media_type, size, created_at, expires_at, state, offer,
        at_relay, with_person, is_taken, for_any)
    SELECT ?1, 0, other, 'approved.txt', 'text/plain', 8, created_at, expires_at, ?2, offer, 0, 0, 0, 0 FROM transfer WHERE id != ?1 LIMIT 1";

#[test]
fn only_the_offer_that_the_owner_saw_is_saved() {
    let (mut phone, mut mac) = peers("switched");
    phone.send(&mac, "approved.txt", b"approved").unwrap();
    exchange(&mut phone, &mut mac, nobody);
    phone.send(&mac, "other.pkg", b"something else").unwrap();
    // The other file comes with an ID that the owner has already said yes to.
    mac.meanwhile = Some(|mac, key| {
        assert_eq!(mac.data().execute(INSERT, rusqlite::params![key.transfer, 1]).unwrap(), 1);
    });
    exchange(&mut phone, &mut mac, |_, _| false);
    assert_eq!(mac.statuses(), [TransferStatus::Accepted, TransferStatus::Waiting]);
    let mut again = 0;
    exchange(&mut phone, &mut mac, |_, _| {
        again += 1;
        again < 3
    });
    assert_eq!(mac.inbox(), []);
}

#[test]
fn a_saved_file_never_fails_afterwards() {
    let (mut phone, mut mac) = peers("late");
    phone.send(&mac, "a", b"1").unwrap();
    // While the key is looked for, another connection saves the file and destroys the key.
    mac.prekeys.clear();
    mac.meanwhile = Some(|mac, key| {
        let insert = "INSERT INTO transfer (id, is_sending, other, name, media_type, size, created_at, expires_at, state, at_relay, with_person,
                is_taken, for_any)
            VALUES (?1, 0, ?2, 'a', 'a/b', 1, ?3, ?3, 2, 0, 0, 0, 0)";
        mac.data().execute(insert, rusqlite::params![key.transfer, key.sender, now() as i64 + 1000]).unwrap();
        assert_eq!(mac.statuses(), [TransferStatus::Delivered]);
    });
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!((mac.statuses(), phone.statuses()), (vec![TransferStatus::Delivered], vec![TransferStatus::Waiting]));
}

#[test]
fn a_full_disk_is_reported_and_leaves_nothing() {
    let (mut phone, mut mac) = peers("full");
    (mac.saves_automatically, mac.placing) = (true, PlaceResult::DiskFull);
    let sent = phone.send(&mac, "a", b"1").unwrap();
    exchange(&mut phone, &mut mac, nobody);
    let failed = TransferStatus::Failed { problem: TransferProblem::NoSpace };
    assert_eq!((phone.statuses(), mac.statuses(), mac.waiting_files()), (vec![failed], vec![failed], 0));
    mac.placing = PlaceResult::Done;
    phone.transfers.retry(sent.id).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!((phone.statuses(), mac.inbox().len()), (vec![TransferStatus::Delivered], 1));
}

#[test]
fn a_failed_file_goes_again_over_the_other_connection() {
    let (mut phone, mut mac) = peers("again");
    (mac.saves_automatically, mac.placing) = (true, PlaceResult::DiskFull);
    let sent = phone.send(&mac, "a", b"1").unwrap();
    let mut tries = 0;
    exchange_over(2, &mut phone, &mut mac, |phone, mac| {
        let failed = vec![TransferStatus::Failed { problem: TransferProblem::NoSpace }];
        assert_eq!((phone.statuses(), mac.statuses()), (failed.clone(), failed), "after {tries} more");
        tries += 1;
        // That connection closed.
        tries < 2 && phone.transfers.retry(sent.id.clone()).is_ok()
    });
    assert_eq!(tries, 2);
}

/// A folder with one file in it.
fn packed_folder(name: &str, content: &[u8]) -> Vec<u8> {
    let file = ItemKind::File { bytes: content.len() as u64, program: false };
    let items = vec![FolderItem { path: name.into(), kind: ItemKind::Folder }, FolderItem { path: format!("{name}/a"), kind: file }];
    let folder = Folder::received(items).unwrap();
    let (mut packer, mut zip) = (FolderPacker::new(&folder).unwrap(), vec![]);
    while let Some(step) = packer.next().unwrap() {
        match step {
            PackStep::Bytes(bytes) => zip.extend(bytes),
            PackStep::File(_) => {
                packer.content(content).unwrap();
                zip.extend(content);
            }
        }
    }
    zip
}

#[test]
fn a_folder_is_unpacked_and_an_ordinary_zip_is_not() {
    let (mut phone, mut mac) = peers("folder");
    mac.saves_automatically = true;
    let zip = packed_folder("Holiday", b"sand");
    let sent = phone.send_as(FOLDER_MEDIA_TYPE, &mac, "Holiday.zip", &zip).unwrap();
    assert_eq!((sent.name.as_str(), sent.is_folder, sent.size), ("Holiday", true, zip.len() as u64));
    let plain = phone.send_as("application/zip", &mac, "Holiday.zip", &zip).unwrap();
    assert_eq!((plain.name.as_str(), plain.is_folder), ("Holiday.zip", false));
    // Not a name that a folder has.
    let other = phone.send_as(FOLDER_MEDIA_TYPE, &mac, "Holiday.pdf", &zip).unwrap();
    assert_eq!((other.name.as_str(), other.is_folder), ("Holiday.pdf", false));
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!(phone.statuses(), [TransferStatus::Delivered; 3]);
    assert_eq!(std::fs::read(mac.folder.join("Inbox/Holiday/a")).unwrap(), b"sand");
    for name in ["Holiday.zip", "Holiday.pdf"] {
        assert_eq!(std::fs::read(mac.folder.join("Inbox").join(name)).unwrap(), zip);
    }
    assert_eq!(mac.waiting_files(), 0);
}

#[test]
fn a_folder_goes_as_it_is_or_not_at_all() {
    let (mut phone, mut mac) = peers("send-folder");
    mac.saves_automatically = true;
    let top = phone.folder.join("Holiday.v1");
    std::fs::create_dir_all(top.join("empty")).unwrap();
    std::fs::write(top.join("a"), "sand").unwrap();
    link("/etc", top.join("out")).unwrap();
    let to = mac.app.identity().devices().remove(0).id;
    let find = || FolderToSend::find(top.to_str().unwrap()).unwrap();
    let send = |folder: &Arc<FolderToSend>| {
        phone.transfers.send_folder(&phone.app.identity(), to.clone(), folder.clone(), now() + 1000, now(), phone.signer(), Arc::new(Patient))
    };
    let folder = find();
    let info = folder.info();
    assert_eq!((info.name.as_str(), info.files, info.left_out), ("Holiday.v1", 1, 1));
    // It may change until it's encrypted, but nobody was told that this one is left out.
    link("/etc", top.join("out 2")).unwrap();
    assert_eq!(send(&folder), Err(BoundError::Changed));
    std::fs::remove_file(top.join("a")).unwrap();
    link("nowhere", top.join("a")).unwrap();
    assert_eq!(send(&folder), Err(BoundError::Changed));
    std::fs::remove_file(top.join("a")).unwrap();
    std::fs::remove_file(top.join("out 2")).unwrap();
    std::fs::write(top.join("a"), "sand and sea").unwrap();
    let sent = send(&folder).unwrap();
    assert_eq!((sent.name.as_str(), sent.is_folder, sent.media_type.as_str()), ("Holiday.v1", true, FOLDER_MEDIA_TYPE));
    std::fs::remove_dir_all(&top).unwrap();
    assert_eq!(send(&folder), Err(BoundError::Unreadable));
    assert_eq!(phone.waiting_files(), 1);

    exchange(&mut phone, &mut mac, nobody);
    assert_eq!(phone.statuses(), [TransferStatus::Delivered]);
    let there = mac.folder.join("Inbox/Holiday.v1");
    assert_eq!(std::fs::read(there.join("a")).unwrap(), b"sand and sea");
    assert!(there.join("empty").is_dir());
    assert_eq!(std::fs::read_dir(&there).unwrap().count(), 2);
}

#[test]
fn a_folder_that_no_bound_sends_fails() {
    let (mut phone, mut mac) = peers("bad-folder");
    mac.saves_automatically = true;
    let mut compressed = packed_folder("Holiday", b"sand");
    compressed[8] = 8;
    phone.send_as(FOLDER_MEDIA_TYPE, &mac, "Holiday.zip", &compressed).unwrap();
    phone.send_as(FOLDER_MEDIA_TYPE, &mac, "Work.zip", &packed_folder("Holiday", b"sand")).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    // The connection ends after one that fails.
    exchange(&mut phone, &mut mac, nobody);
    let failed = TransferStatus::Failed { problem: TransferProblem::Damaged };
    assert_eq!((phone.statuses(), mac.statuses()), (vec![failed; 2], vec![failed; 2]));
    assert_eq!((mac.inbox().len(), mac.waiting_files()), (0, 0));
}

#[test]
fn nothing_is_received_during_a_conflict() {
    let (mut phone, mut mac) = peers("in-conflict");
    mac.saves_automatically = true;
    // What the log would be if the phone had removed the Mac instead of adding a tablet.
    let (copies, copy) = store("in-conflict-copy");
    drop(copies);
    std::fs::remove_file(&copy).unwrap();
    phone.data().execute("VACUUM INTO ?1", [&copy]).unwrap();
    let copies = BoundStore::open(copy.clone()).unwrap();
    let copied = App::new(1, copies.clone(), phone.app.secrets.clone()).identity();
    let removal = copied.remove_device(copied.devices().remove(0).id, 300).unwrap();
    removal.finish(&copies, sign(1, &removal)).unwrap();
    let (tablets, _) = store("in-conflict-tablet");
    pair(&mut phone.app, &mut App::new(7, tablets, vec![]), "Tablet");
    meet((&phone.app.identity(), 1, &phone.app.store), (&mac.app.identity(), 4, &mac.app.store));

    let other: Vec<u8> = rusqlite::Connection::open(&copy).unwrap().query_row("SELECT log FROM identity", [], |row| row.get(0)).unwrap();
    mac.data().execute("INSERT INTO conflict (only_row, log) VALUES (1, ?1)", [other]).unwrap();
    assert!(mac.app.identity().conflict().is_some());
    let mac_id = phone.app.identity().devices().into_iter().find(|device| device.name.as_deref() == Some("My Mac")).unwrap().id;
    let path = phone.folder.join("original");
    std::fs::write(&path, b"1").unwrap();
    let file =
        FileToSend { path: path.to_str().unwrap().into(), name: "a".into(), media_type: "a/b".into(), thumbnail: None, expires_at: now() + 1000 };
    phone.transfers.send(&phone.app.identity(), mac_id, file, now(), phone.signer(), Arc::new(Patient)).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!((mac.statuses(), phone.statuses()), (vec![], vec![TransferStatus::Waiting]));
    mac.data().execute("DELETE FROM conflict", []).unwrap();
    exchange(&mut phone, &mut mac, nobody);
    assert_eq!(phone.statuses(), [TransferStatus::Delivered]);
}

#[test]
fn files_without_a_record_are_deleted_after_a_while() {
    let (phone, mut mac) = peers("leftovers");
    phone.send(&mac, "a", b"1").unwrap();
    let sent = phone.transfers.list(&phone.app.identity(), now()).unwrap().remove(0);
    let known: String = sent.id.iter().map(|b| format!("{b:02x}")).collect();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 3600);
    let make = |peer: &Peer, name: &str, is_old: bool| {
        let file = std::fs::File::create(peer.folder.join(name)).unwrap();
        if is_old {
            file.set_modified(old).unwrap();
        }
    };
    make(&mac, "Arriving/aa", true);
    make(&mac, "Arriving/bb", false);
    make(&mac, "Outbox/cc", true);
    mac.restart();
    assert_eq!(mac.waiting_files(), 1, "a new one can still be in use");
    let mut options = std::fs::File::options();
    #[cfg(unix)]
    options.read(true);
    // Windows only opens a folder if it's told to, and only to change what it says of it.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(std::os::windows::fs::OpenOptionsExt::access_mode(&mut options, 0x100), 0x0200_0000);
    options.open(phone.folder.join("Outbox").join(&known)).unwrap().set_modified(old).unwrap();
    let mut phone = phone;
    phone.restart();
    assert_eq!(phone.waiting_files(), 1);
}

#[test]
fn only_the_right_halves_open_something() {
    let to = bound_client::PrekeySecret([9; 32]).public().unwrap().0;
    assert_eq!(to.as_bytes().as_slice(), keys(8).agreement, "the tests' hardware has the same key");
    for (purpose, info) in [
        (SealedFor::OwnerSecret, bound_client::SECRETS_INFO),
        (SealedFor::FileKey, bound_client::WRAPPING_INFO),
        (SealedFor::NoteKey, bound_client::NOTE_INFO),
    ] {
        let sealed = bound_client::seal_to(&to, info, b"context", b"secret", &mut rand_core::UnwrapErr(getrandom::SysRng)).unwrap();
        let (share, ciphertext) = sealed.split_at(1153);
        assert_eq!(open(8, purpose, (share, ciphertext), b"context").as_deref(), Some(&b"secret"[..]));
        assert_eq!(open(8, purpose, (share, ciphertext), b"another"), None);
        assert_eq!(open(9, purpose, (share, ciphertext), b"context"), None, "another device");
        for other in [SealedFor::OwnerSecret, SealedFor::FileKey, SealedFor::NoteKey] {
            assert_eq!(open(8, other, (share, ciphertext), b"context").is_some(), other == purpose);
        }
        // Lengths that can't be right.
        let own_point = keys(8).agreement[1184..].to_vec();
        for (share, half, point) in [(&share[..1152], 32, 65), (share, 31, 65), (share, 32, 64)] {
            let (half, point) = (vec![1; half], own_point[..point].to_vec());
            assert_eq!(open_sealed(purpose, share.into(), ciphertext.into(), b"context".into(), half.clone(), half, point), None);
        }
    }
}
