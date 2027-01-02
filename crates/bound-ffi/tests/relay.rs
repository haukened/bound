//! Apps and a real relay, without a network between them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[allow(dead_code)]
mod common;
#[path = "relay/deletion.rs"]
mod deletion;
#[path = "relay/downloads.rs"]
mod downloads;
#[path = "relay/privacy.rs"]
mod privacy;

use std::{path::PathBuf, sync::Arc};

use bound_ffi::*;
use bound_relay::http;
use bound_wire::{Invite, write_relay_code};
use common::{relay::TestRelay, *};

impl TestRelay {
    /// Lets the relay answer until it would wait. Returns what else the app was told.
    fn visit(&self, app: &App) -> Vec<RelayStep> {
        self.visit_with(app, &no_transfers(&app.store), vec![], usize::MAX)
    }
    /// The same with the transfers in this folder. Goes offline instead of sending more parts than this.
    fn visit_with(&self, app: &App, transfers: &Arc<Transfers>, nearby: Vec<Vec<u8>>, parts: usize) -> Vec<RelayStep> {
        self.visit_and(app, transfers, nearby, parts, None)
    }
    /// The same, but the owner does something once the relay would wait.
    fn visit_and(
        &self,
        app: &App,
        transfers: &Arc<Transfers>,
        nearby: Vec<Vec<u8>>,
        mut parts: usize,
        mut meanwhile: Option<&dyn Fn()>,
    ) -> Vec<RelayStep> {
        let connection = RelayConnection::open(&app.identity(), Arc::new(TestSigner(app.first_key)), transfers.clone()).unwrap();
        let (mut steps, mut told) = (connection.start(), vec![]);
        while !steps.is_empty() {
            match steps.remove(0) {
                RelayStep::Ask { request } if request.waits > 0 => {}
                RelayStep::Ask { request } => {
                    let (status, body) = self.ask(&request);
                    steps.extend(connection.answered(request.number, status, &body));
                    assert!(connection.answered(request.number, status, &body).is_empty(), "only once");
                }
                RelayStep::Upload { upload } if parts == 0 => {
                    told.extend(connection.failed(upload.number));
                    return told;
                }
                RelayStep::Upload { upload } => {
                    parts -= 1;
                    told.extend(connection.uploaded(upload.number, 5));
                    let (status, body) = self.upload(&upload);
                    steps.extend(connection.answered(upload.number, status, &body));
                }
                RelayStep::Save { secrets } => {
                    assert_eq!(secrets, []);
                    connection.save(&app.store).unwrap();
                    told.push(RelayStep::Save { secrets });
                }
                RelayStep::SavePrekeys { secrets } => {
                    assert!(secrets.iter().all(|s| s.keys.len() == if s.is_fallback { 32 } else { 3200 }));
                    steps.extend(connection.publish_prekeys());
                }
                RelayStep::Conflict => {
                    connection.note_conflict(&app.store).unwrap();
                    told.push(RelayStep::Conflict);
                }
                RelayStep::Connected => {
                    told.push(RelayStep::Connected);
                    steps.extend(connection.update_transfers(nearby.clone()));
                    steps.extend(connection.ask_usage());
                }
                other => told.push(other),
            }
            if steps.is_empty()
                && let Some(act) = meanwhile.take()
            {
                act();
                steps = connection.update_transfers(nearby.clone());
            }
        }
        told
    }
}
fn change(app: &App, change: Arc<PendingChange>) {
    change.finish(&app.store, sign(app.first_key, &change)).unwrap();
}

/// A phone and a Mac that use this relay, and the recovery words.
fn using(relay: &TestRelay, test: &str) -> (App, App, String) {
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let store = |name: &str| store(&format!("{test}-{name}")).0;
    let mut phone = App::new(1, store("phone"), vec![new.change.new_secret().unwrap().bytes]);
    change(&phone, new.change.clone());
    let mut mac = App::new(4, store("mac"), vec![]);
    pair(&mut phone, &mut mac, "My Mac");

    let code = relay.invite(1);
    assert_eq!((code.name().as_str(), phone.identity().relay()), ("relay.example", None));
    for _ in 0..2 {
        let (status, body) = relay.ask(&code.registration(&phone.identity(), Arc::new(TestSigner(1))).unwrap());
        assert_eq!(registration_problem(status, &body), None, "again is fine");
    }
    change(&phone, code.use_relay(&phone.identity(), 200).unwrap());
    meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
    for app in [&phone, &mac] {
        assert_eq!(app.identity().relay().as_deref(), Some("relay.example"));
    }
    (phone, mac, new.words.join(" "))
}

const UNUSED: RelayStep = RelayStep::Usage { used: 0, allowed: 20_000_000_000, largest_file: 5_000_000_000 };
const REFUSED: RelayStep = RelayStep::Ended { problem: RelayProblem::Refused };

#[test]
fn devices_learn_of_changes_through_the_relay() {
    let relay = TestRelay::new("changes");
    let (phone, mac, words) = using(&relay, "relay-changes");
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);

    let new = phone.identity().replace_recovery_key(&words, 300).unwrap();
    change(&phone, new.change);
    // The Mac asks before the phone has told the relay, then after it.
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [RelayStep::Save { secrets: vec![] }]);
    assert_eq!(mac.identity().recovery_key_id(), new.key_id);
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);

    // A removed device gets nothing more.
    let change_ = phone.identity().remove_device(mac.identity().devices()[0].id.clone(), 400).unwrap();
    let secrets = [phone.secrets.clone(), vec![change_.new_secret().unwrap().bytes]].concat();
    change(&phone, change_);
    let phone = App { secrets, ..phone };
    assert_eq!(phone.identity().relay().as_deref(), Some("relay.example"), "sealed with the secret before");
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [REFUSED]);

    change(&phone, phone.identity().stop_using_relay(500).unwrap());
    assert_eq!(phone.identity().relay(), None);
    assert_eq!(RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1)), no_transfers(&phone.store)).err(), Some(BoundError::NotAllowed));
}

#[test]
fn changes_made_apart_meet_at_the_relay() {
    let relay = TestRelay::new("apart");
    let (phone, mac, words) = using(&relay, "relay-apart");
    relay.visit(&phone);
    let code = relay.invite(2);
    change(&phone, code.use_relay(&phone.identity(), 300).unwrap());
    change(&mac, code.use_relay(&mac.identity(), 301).unwrap());
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [RelayStep::Conflict]);
    assert_eq!(mac.identity().conflict().unwrap().other.changes.len(), 1);

    // The Mac's version wins, which the phone hears from the relay.
    mac.identity().settle(true, &words).unwrap().finish(&mac.store).unwrap();
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&phone) == [RelayStep::Save { secrets: vec![] }]);
    assert_eq!(phone.identity().version(), mac.identity().version());
}

#[test]
fn problems_are_told_apart() {
    let relay = TestRelay::new("problems");
    let (phone, ..) = using(&relay, "relay-problems");
    let (other_store, _) = store("relay-stranger");
    let new = new_identity(keys(7), "Stranger".into(), 100, signs(7)).unwrap();
    let stranger = App::new(7, other_store, vec![new.change.new_secret().unwrap().bytes]);
    change(&stranger, new.change);
    let used = RelayCode::read(&write_relay_code(&Invite { relay: "https://relay.example".into(), code: [1; 16] })).unwrap();
    let (status, body) = relay.ask(&used.registration(&stranger.identity(), Arc::new(TestSigner(7))).unwrap());
    assert_eq!(registration_problem(status, &body), Some(RelayProblem::CodeUsed));
    // It uses the relay without having been let in.
    change(&stranger, used.use_relay(&stranger.identity(), 200).unwrap());
    assert!(relay.visit(&stranger) == [RelayStep::Ended { problem: RelayProblem::Unknown }]);

    let open = || {
        let connection = RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1)), no_transfers(&phone.store)).unwrap();
        assert!(matches!(connection.start().as_slice(), [RelayStep::Ask { .. }]));
        connection
    };
    let ended = |steps: Vec<RelayStep>| match steps.as_slice() {
        [RelayStep::Ended { problem }] => *problem,
        _ => panic!(),
    };
    assert_eq!(ended(open().failed(1)), RelayProblem::Offline);
    assert_eq!(ended(open().answered(1, 503, b"stopping")), RelayProblem::Offline);
    assert_eq!(ended(open().answered(1, 401, b"wrong_time")), RelayProblem::WrongTime);
    assert_eq!(ended(open().answered(1, 401, b"removed")), RelayProblem::Refused);
    // A system that lost its connection repeats a request by itself. The next one is signed afresh.
    assert_eq!(ended(open().answered(1, 401, b"replayed")), RelayProblem::Offline);
    assert_eq!(ended(open().answered(1, 200, b"<html>")), RelayProblem::Damaged);
    assert_eq!(ended(open().answered(1, 302, b"")), RelayProblem::Damaged);

    assert_eq!(RelayCode::read("https://relay.example").err(), Some(RelayCodeError::NotBound));
    let pairing = Pairing::show_code(&PairingParty::new_device(keys(4), "Mac".into(), signs(4)).unwrap()).unwrap();
    assert_eq!(RelayCode::read(&pairing.code_text(vec![]).unwrap()).err(), Some(RelayCodeError::ForPairing));
}

#[test]
fn a_device_says_how_apple_can_reach_it() {
    let told = |relay: &TestRelay, app: &App, act: &dyn Fn(&RelayConnection) -> Vec<RelayStep>| {
        let connection = RelayConnection::open(&app.identity(), Arc::new(TestSigner(app.first_key)), no_transfers(&app.store)).unwrap();
        let steps = act(&connection);
        let [RelayStep::Ask { request }] = steps.as_slice() else { panic!() };
        let (status, body) = relay.ask(request);
        connection.answered(request.number, status, &body)
    };
    let save = |connection: &RelayConnection| connection.save_push_token(&[7; 32]).unwrap();
    let delete = |connection: &RelayConnection| connection.delete_push_token();
    let tokens = |relay: &TestRelay| {
        let records = rusqlite::Connection::open(relay.folder.join("relay.sqlite")).unwrap();
        records.query_row("SELECT count(*) FROM push_token", [], |row| row.get::<_, u32>(0)).unwrap()
    };

    let relay = TestRelay::new("push");
    let (phone, mac, _) = using(&relay, "relay-push");
    relay.visit(&phone);
    assert!(told(&relay, &phone, &save) == [RelayStep::PushTokenSaved]);
    assert!(told(&relay, &mac, &delete) == [RelayStep::PushTokenDeleted]);
    assert_eq!(tokens(&relay), 1, "the Mac deleted only its own");
    assert!(told(&relay, &phone, &delete) == [RelayStep::PushTokenDeleted]);
    assert_eq!(tokens(&relay), 0);
    // If the system sends it twice, the app does it again on the next connection, and nothing changes by that.
    relay.repeats.replace(Some([].into()));
    let offline = RelayStep::Ended { problem: RelayProblem::Offline };
    assert!(told(&relay, &phone, &save) == [offline.clone()] && tokens(&relay) == 1);
    assert!(told(&relay, &phone, &save) == [RelayStep::PushTokenSaved] && tokens(&relay) == 1);
    assert!(told(&relay, &phone, &delete) == [offline] && tokens(&relay) == 0);
    assert!(told(&relay, &phone, &delete) == [RelayStep::PushTokenDeleted]);

    let relay = TestRelay::new("without");
    let (phone, ..) = using(&relay, "relay-without");
    relay.visit(&phone);
    assert!(told(&relay, &phone, &save) == [RelayStep::NoPush]);
    assert!(told(&relay, &phone, &delete) == [RelayStep::PushTokenDeleted]);
    let connection = RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1)), no_transfers(&phone.store)).unwrap();
    for bad in [0, 201] {
        assert_eq!(connection.save_push_token(&vec![7; bad]).err(), Some(BoundError::Invalid));
    }
    // Anything else ends the connection as usual.
    let steps = save(&connection);
    let [RelayStep::Ask { request }] = steps.as_slice() else { panic!() };
    assert!(connection.answered(request.number, 401, b"removed") == [REFUSED]);
}

#[test]
fn a_removed_relay_tells_the_others() {
    let relay = TestRelay::new("farewell");
    let (phone, mac, _) = using(&relay, "relay-farewell");
    relay.visit(&phone);
    relay.visit(&mac);

    let before = phone.identity();
    change(&phone, before.stop_using_relay(300).unwrap());
    let last = RelayConnection::leave(&before, &phone.identity(), Arc::new(TestSigner(1)), no_transfers(&phone.store)).unwrap();
    let mut steps = last.start();
    while steps != [RelayStep::Connected] {
        let [RelayStep::Ask { request }] = steps.as_slice() else { panic!() };
        let (status, body) = relay.ask(request);
        steps = last
            .answered(request.number, status, &body)
            .into_iter()
            .filter(|step| !matches!(step, RelayStep::Ask { request } if request.waits > 0))
            .collect();
    }

    assert!(relay.visit(&mac) == [RelayStep::Save { secrets: vec![] }]);
    assert_eq!(mac.identity().relay(), None);
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// Asks the relay for the identity of these words.
fn find(relay: &TestRelay, words: &str) -> Result<Arc<FoundIdentity>, RecoveryError> {
    let recovery = Recovery::start(words, " Relay.Example/ ")?;
    loop {
        let request = recovery.request(now())?;
        assert!(!request.proof.is_empty() && request.body.is_empty());
        let (status, body) = relay.ask(&request);
        if let Some(found) = recovery.answered(status, &body)? {
            return Ok(found);
        }
    }
}

#[test]
fn a_new_phone_recovers_the_identity() {
    let relay = TestRelay::new("recover");
    let (phone, mac, words) = using(&relay, "relay-recover");
    relay.visit(&phone);
    relay.visit(&mac);

    let found = find(&relay, &words).unwrap();
    let names: Vec<_> = found.devices().into_iter().map(|device| device.name.unwrap()).collect();
    assert_eq!(names, ["My iPhone", "My Mac"]);

    // Whoever has the lost phone removes the Mac, before the new phone tells the relay.
    let theirs = phone.identity().remove_device(mac.identity().devices()[0].id.clone(), 300).unwrap();
    let thief = App::new(1, phone.store.clone(), [phone.secrets.clone(), vec![theirs.new_secret().unwrap().bytes]].concat());
    change(&thief, theirs);
    relay.visit(&thief);

    let unproved = found.join(keys(10), "New iPhone".into(), 400, signs(1)).unwrap().change;
    assert_eq!(unproved.finish(&store("relay-recover-unproved").0, sign(10, &unproved)).err(), Some(BoundError::Invalid));
    let joining = found.join(keys(10), "New iPhone".into(), 400, signs(10)).unwrap();
    assert_eq!(joining.secrets.iter().map(|secret| secret.number).collect::<Vec<_>>(), [0]);
    let mut new = App::new(10, store("relay-recover-new").0, joining.secrets.into_iter().map(|secret| secret.bytes).collect());
    change(&new, joining.change);
    assert_eq!(new.identity().relay().as_deref(), Some("relay.example"));
    for lost in found.devices() {
        let removal = new.identity().remove_device(lost.id, 401).unwrap();
        new.secrets.push(removal.new_secret().unwrap().bytes);
        change(&new, removal);
    }
    let left: Vec<_> = new.identity().devices().into_iter().map(|device| device.name.unwrap()).collect();
    assert_eq!(left, ["New iPhone"]);

    // The relay doesn't know this phone until it brings its log, and that overrules the other's.
    assert!(relay.visit(&new) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&new) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&thief) == [REFUSED]);
    assert!(relay.visit(&mac) == [REFUSED]);
    assert_eq!(find(&relay, &words).unwrap().devices().len(), 1, "the key still works");
}

#[test]
fn limits_hold_on_every_route() {
    let relay = TestRelay::new("rules");
    let (phone, mac, _) = using(&relay, "relay-rules");
    let id_of_mac = mac.identity().devices()[0].id.clone();
    let all = DeviceRules { sends: true, receives: true, uses_relay: true };
    let limit = |rules| {
        change(&phone, phone.identity().set_rules(id_of_mac.clone(), rules, 300).unwrap());
        meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
        assert_eq!(mac.identity().devices()[0].rules, rules);
    };
    limit(DeviceRules { uses_relay: false, ..all });
    let open = || RelayConnection::open(&mac.identity(), Arc::new(TestSigner(4)), no_transfers(&mac.store)).err();
    assert_eq!(open(), Some(BoundError::NotAllowed));

    // It can't lift its own limit, or change anything else.
    assert!(phone.identity().can_change_devices() && !mac.identity().can_change_devices());
    assert_eq!(mac.identity().set_rules(id_of_mac.clone(), all, 301).err(), Some(BoundError::NotAllowed));
    let stop = mac.identity().stop_using_relay(301).unwrap();
    assert_eq!(stop.finish(&mac.store, sign(4, &stop)).err(), Some(BoundError::Invalid));

    limit(all);
    assert_eq!(open(), None);
}

#[test]
fn recovery_says_what_is_wrong() {
    let relay = TestRelay::new("recover-wrong");
    let (.., words) = using(&relay, "relay-recover-wrong");
    let swapped = words.split(' ').rev().collect::<Vec<_>>().join(" ");
    assert!(are_recovery_words(&words.to_uppercase()) && !are_recovery_words("hello"));
    assert_eq!(find(&relay, "hello").err(), Some(RecoveryError::WrongWords));
    // One in 256 reversed keys has a right checksum by chance.
    if !are_recovery_words(&swapped) {
        assert_eq!(find(&relay, &swapped).err(), Some(RecoveryError::WrongWords));
    }
    assert_eq!(Recovery::start(&words, "http://relay.example").err(), Some(RecoveryError::WrongAddress));

    let stranger = new_identity(keys(7), "Stranger".into(), 100, signs(7)).unwrap();
    assert_eq!(find(&relay, &stranger.words.join(" ")).err(), Some(RecoveryError::NotFound));

    let answered = |status, body: &[u8]| Recovery::start(&words, "relay.example").unwrap().answered(status, body).err();
    assert_eq!(answered(503, b"stopping"), Some(RecoveryError::Offline));
    assert_eq!(answered(429, b"too_many"), Some(RecoveryError::Offline));
    // What a relay from before v0.5 says to everything.
    assert_eq!(answered(404, b""), Some(RecoveryError::TooOld));
    assert_eq!(registration_problem(404, b""), Some(RelayProblem::TooOld));
    assert_eq!(registration_problem(404, b"<html>"), Some(RelayProblem::Refused));
    assert_eq!(answered(200, b"<html>"), Some(RecoveryError::Damaged));
    // A relay that answers with someone else's identity.
    let (_, theirs) = relay.ask(&Recovery::start(&words, "relay.example").unwrap().request(now()).unwrap());
    let other = Recovery::start(&stranger.words.join(" "), "relay.example").unwrap();
    assert_eq!(other.answered(200, &theirs).err(), Some(RecoveryError::Damaged));
}

/// A phone's outbox, and what it sends from.
struct Outbox {
    identity: Arc<Identity>,
    folder: PathBuf,
    transfers: Arc<Transfers>,
}
impl Outbox {
    fn new(phone: &App, test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-ffi-outbox-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self { identity: phone.identity(), transfers: Transfers::new(phone.store.clone(), folder.to_str().unwrap()).unwrap(), folder }
    }
    fn send(&self, phone: &App, mac: &App, bytes: usize) -> Result<TransferInfo, BoundError> {
        let path = self.folder.join("Holiday.mov");
        std::fs::write(&path, vec![7; bytes]).unwrap();
        let file = FileToSend {
            path: path.to_str().unwrap().into(),
            name: "Holiday.mov".into(),
            media_type: "video/quicktime".into(),
            thumbnail: None,
            expires_at: http::now() + 3600,
        };
        let device = mac.identity().devices().remove(0).id;
        self.transfers.send(&phone.identity(), device, file, http::now(), Arc::new(TestSigner(1)), Arc::new(Quiet))
    }
    fn copy(&self, id: &[u8]) -> RelayCopy {
        self.transfers.list(&self.identity, http::now()).unwrap().into_iter().find(|file| file.id == id).unwrap().relay_copy
    }
}
impl Drop for Outbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
struct Quiet;
impl SealingProgress for Quiet {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}

const MIB: usize = 1 << 20;

#[test]
fn a_file_goes_to_the_relay_in_parts() {
    let relay = TestRelay::new("parts");
    let (phone, mac, _) = using(&relay, "relay-parts");
    let outbox = Outbox::new(&phone, "parts");
    let file = outbox.send(&phone, &mac, 65 * MIB).unwrap();
    assert_eq!(file.relay_copy, RelayCopy::Nothing);

    // The Mac is near, so it can go directly.
    assert!(relay.visit_with(&phone, &outbox.transfers, vec![file.device.clone()], 9) == [RelayStep::Connected, UNUSED]);
    assert_eq!(outbox.copy(&file.id), RelayCopy::Nothing);

    // The connection breaks after two parts. The next one only sends the third.
    let told = relay.visit_with(&phone, &outbox.transfers, vec![], 2);
    let progress = |bytes| RelayStep::Progress { transfer: file.id.clone(), is_sending: true, bytes };
    assert!(told.contains(&progress(5)) && told.last() == Some(&RelayStep::Ended { problem: RelayProblem::Offline }));
    assert_eq!((outbox.copy(&file.id), relay.parts()), (RelayCopy::Something, 2));
    let told = relay.visit_with(&phone, &outbox.transfers, vec![], 1);
    assert!(told.contains(&progress(64 * MIB as u64 + 5)) && told.contains(&RelayStep::TransfersChanged));
    assert_eq!((outbox.copy(&file.id), relay.parts()), (RelayCopy::Everything, 3));
    assert_eq!(outbox.transfers.list(&outbox.identity, http::now()).unwrap()[0].status, TransferStatus::Waiting, "sent isn't delivered");
    relay.visit_with(&phone, &outbox.transfers, vec![], 0);

    // Once cancelled, it stays in the list until the relay knows.
    outbox.transfers.cancel(file.id.clone()).unwrap();
    assert_eq!(outbox.transfers.forget(file.id.clone(), true), Err(BoundError::NotAllowed));
    relay.visit_with(&phone, &outbox.transfers, vec![], 0);
    assert_eq!((outbox.copy(&file.id), relay.parts()), (RelayCopy::Over, 0));
    outbox.transfers.forget(file.id, true).unwrap();
}

/// A phone whose system uploads files by itself, as iOS does.
struct Phone<'a> {
    relay: &'a TestRelay,
    connection: Arc<RelayConnection>,
    /// What the system still has.
    system: Vec<(Vec<u8>, RelayUpload)>,
    not_before: u64,
}
impl<'a> Phone<'a> {
    fn open(relay: &'a TestRelay, phone: &App, outbox: &Outbox, system: Vec<(Vec<u8>, RelayUpload)>) -> Self {
        let connection = RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1)), outbox.transfers.clone()).unwrap();
        connection.use_system_uploads(system.iter().map(|(id, _)| id.clone()).collect());
        Self { relay, connection, system, not_before: 0 }
    }
    /// Does everything but the uploads.
    fn carry_out(&mut self, mut steps: Vec<RelayStep>) {
        while !steps.is_empty() {
            match steps.remove(0) {
                RelayStep::Ask { request } if request.waits == 0 => {
                    let (status, body) = self.relay.ask(&request);
                    steps.extend(self.connection.answered(request.number, status, &body));
                }
                RelayStep::HandOver { transfer, uploads, not_before, .. } => {
                    assert!(!self.system.iter().any(|(id, _)| *id == transfer), "never twice");
                    self.not_before = not_before;
                    self.system.extend(uploads.into_iter().map(|upload| (transfer.clone(), upload)));
                }
                RelayStep::TakeBack { transfer } => self.system.retain(|(id, _)| *id != transfer),
                RelayStep::Upload { .. } | RelayStep::Ended { .. } => panic!(),
                _ => {}
            }
        }
    }
    /// The system finishes its first upload, with this answer or the relay's.
    fn finish_one(&mut self, answer: Option<Option<u16>>) {
        let (id, upload) = self.system.remove(0);
        let (status, body) = match answer {
            Some(status) => (status, vec![]),
            None => {
                let (status, body) = self.relay.upload(&upload);
                (Some(status), body)
            }
        };
        let left = self.system.iter().filter(|(other, _)| *other == id).count();
        let steps = self.connection.system_finished(id, upload.part, status, &body, left as u32);
        self.carry_out(steps);
    }
}

#[test]
fn the_system_uploads_while_the_app_is_closed() {
    let relay = TestRelay::new("system");
    let (phone, mac, _) = using(&relay, "relay-system");
    let outbox = Outbox::new(&phone, "system");
    let sent = outbox.send(&phone, &mac, 70_000_000).unwrap();

    // It goes to the system even though the relay hasn't answered yet.
    let mut app = Phone::open(&relay, &phone, &outbox, vec![]);
    let steps = app.connection.update_transfers(vec![]);
    app.carry_out(steps);
    assert_eq!(app.system.iter().map(|(_, upload)| upload.part).collect::<Vec<_>>(), [0, 1, 2]);
    let again = app.connection.update_transfers(vec![]);
    app.carry_out(again);
    assert_eq!(app.system.len(), 3);

    // The app is closed. One part arrives, one is lost, and one is still waiting when it opens again.
    let mut system = app.system;
    assert_eq!(relay.upload(&system.remove(0).1).0, 202);
    system.remove(0);
    let mut app = Phone::open(&relay, &phone, &outbox, system);
    let steps = app.connection.start();
    app.carry_out(steps);
    let steps = app.connection.update_transfers(vec![]);
    app.carry_out(steps);
    assert_eq!(app.system.len(), 1, "the system has the file, so nothing is added");
    app.finish_one(None);
    assert_eq!(app.system.iter().map(|(_, upload)| upload.part).collect::<Vec<_>>(), [1], "only what the relay lacks");
    app.finish_one(None);
    assert!(app.system.is_empty());
    assert_eq!(outbox.copy(&sent.id), RelayCopy::Everything);
}

#[test]
fn the_system_takes_no_more_than_it_should() {
    let relay = TestRelay::new("system-stop");
    let (phone, mac, _) = using(&relay, "relay-system-stop");
    let outbox = Outbox::new(&phone, "system-stop");
    let mac_id = mac.identity().devices().remove(0).id;
    let sent = outbox.send(&phone, &mac, 1000).unwrap();
    let mut app = Phone::open(&relay, &phone, &outbox, vec![]);
    let steps = app.connection.start();
    app.carry_out(steps);

    // It starts later if the file can go directly.
    let steps = app.connection.update_transfers(vec![mac_id.clone()]);
    app.carry_out(steps);
    assert_eq!((app.system.len(), app.not_before), (2, sent.created_at + 120));
    outbox.transfers.cancel(sent.id).unwrap();
    let steps = app.connection.update_transfers(vec![mac_id]);
    app.carry_out(steps);
    assert!(app.system.is_empty(), "cancelled");

    // Without an answer, it's tried again, but not forever.
    let sent = outbox.send(&phone, &mac, 1000).unwrap();
    let steps = app.connection.update_transfers(vec![]);
    app.carry_out(steps);
    let mut tries = 0;
    while !app.system.is_empty() {
        app.finish_one(Some(if tries % 2 == 0 { None } else { Some(502) }));
        tries += 1;
        assert!(tries < 20);
    }
    assert_eq!(tries, 6, "three times two parts");
    assert_eq!(outbox.copy(&sent.id), RelayCopy::Something);

    // Once the relay has refused one part, the others are of no use.
    outbox.send(&phone, &mac, 1000).unwrap();
    let steps = app.connection.update_transfers(vec![]);
    app.carry_out(steps);
    app.finish_one(Some(Some(507)));
    assert!(app.system.is_empty());
}

#[test]
fn a_file_can_be_cancelled_right_after_it_was_sent() {
    let relay = TestRelay::new("cancel");
    let (phone, mac, _) = using(&relay, "relay-cancel");
    let outbox = Outbox::new(&phone, "cancel");
    let file = outbox.send(&phone, &mac, 5).unwrap();
    let cancel = || {
        assert_eq!(outbox.copy(&file.id), RelayCopy::Everything);
        outbox.transfers.cancel(file.id.clone()).unwrap();
    };
    relay.visit_and(&phone, &outbox.transfers, vec![], usize::MAX, Some(&cancel));
    assert_eq!((outbox.copy(&file.id), relay.parts()), (RelayCopy::Over, 0));
}

#[test]
fn files_go_directly_once_the_relay_is_removed() {
    let relay = TestRelay::new("removed");
    let (phone, mac, _) = using(&relay, "relay-removed");
    let mut outbox = Outbox::new(&phone, "removed");
    let [kept, cancelled] = [(); 2].map(|()| outbox.send(&phone, &mac, 100).unwrap().id);
    relay.visit_with(&phone, &outbox.transfers, vec![], 9);
    outbox.transfers.cancel(cancelled.clone()).unwrap();
    assert_eq!((outbox.copy(&kept), outbox.copy(&cancelled)), (RelayCopy::Everything, RelayCopy::Everything));

    change(&phone, phone.identity().stop_using_relay(300).unwrap());
    outbox.identity = phone.identity();
    assert_eq!((outbox.copy(&kept), outbox.copy(&cancelled)), (RelayCopy::Nothing, RelayCopy::Nothing));
    outbox.transfers.forget(cancelled, true).unwrap();
    outbox.transfers.forget_all().unwrap();
    assert!(outbox.transfers.list(&outbox.identity, http::now()).unwrap().is_empty());
}

#[test]
fn a_relay_can_be_too_small() {
    let relay = TestRelay::new("small");
    let (phone, mac, _) = using(&relay, "relay-small");
    let outbox = Outbox::new(&phone, "small");
    let send = |bytes| outbox.send(&phone, &mac, bytes).unwrap().id;
    let (large, first, second) = (send(4 * MIB), send(3 * MIB), send(3 * MIB));
    let told = relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    let refused = |transfer: &Vec<u8>, refusal| RelayStep::NotTaken { transfer: transfer.clone(), refusal };
    assert!(told.contains(&refused(&large, RelayRefusal::TooLarge)) && told.contains(&refused(&second, RelayRefusal::Full)));
    assert_eq!(outbox.copy(&first), RelayCopy::Everything);

    // Whatever the relay has lost is sent again.
    std::fs::remove_dir_all(relay.folder.join("transfers")).unwrap();
    let relay = relay.restarted();
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    assert_eq!((outbox.copy(&first), relay.parts()), (RelayCopy::Everything, 2));
}

#[test]
fn prekeys_come_through_the_relay() {
    let relay = TestRelay::new("prekeys");
    let (phone, mac, _) = using(&relay, "relay-prekeys");
    let outbox = Outbox::new(&phone, "prekeys");
    let path = std::env::temp_dir().join(format!("bound-ffi-relay-prekeys-phone-{}.sqlite", std::process::id()));
    let phones = rusqlite::Connection::open(path).unwrap();
    let left = || phones.query_row("SELECT count(*) FROM prekey", [], |row| row.get::<_, u32>(0)).unwrap();
    let use_up = || phones.execute("DELETE FROM prekey", []).unwrap();
    use_up();
    assert_eq!(outbox.send(&phone, &mac, 5).err(), Some(BoundError::NoPrekeys));
    relay.visit(&mac);
    relay.visit(&phone);
    assert_eq!(left(), 101);
    outbox.send(&phone, &mac, 5).unwrap();
    use_up();
    // The relay still has the same ones, which must not be used twice.
    relay.visit(&phone);
    assert_eq!(left(), 0);
}

/// As some systems do when a connection breaks.
#[test]
fn a_new_relay_and_device_and_the_end_work_if_requests_come_twice() {
    let relay = TestRelay::new("twice");
    relay.repeats.replace(Some([].into()));
    // This registers the owner.
    let (phone, mac, _) = using(&relay, "relay-twice");
    let connect = |app: &App| {
        let tries = (1..50).find(|_| !relay.visit(app).contains(&RelayStep::Ended { problem: RelayProblem::Offline }));
        assert!(tries.is_some_and(|tries| tries > 1), "{:?}", relay.take_asked());
    };
    connect(&phone);
    connect(&mac);
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED], "the relay knows the new device");
    let [deletion] = phone.identity().deletions(Arc::new(TestSigner(1))).try_into().ok().unwrap();
    assert!(relay.delete(&deletion, 3) == DeletionStep::Gone);
    assert_eq!(relay.count("identity"), 0);
}

#[test]
fn a_registration_that_was_refused_never_looks_done() {
    let relay = TestRelay::new("refused-twice");
    let new = new_identity(keys(1), "My iPhone".into(), 100, signs(1)).unwrap();
    let phone = App::new(1, store("refused-twice").0, vec![new.change.new_secret().unwrap().bytes]);
    change(&phone, new.change);
    let registration = |code: &RelayCode| code.registration(&phone.identity(), Arc::new(TestSigner(1))).unwrap();
    let problem = |request: &RelayRequest| {
        let (status, body) = relay.ask(request);
        registration_problem(status, &body)
    };
    // The relay can't save it at first.
    let request = registration(&relay.invite(1));
    relay.records().execute_batch("CREATE TRIGGER full BEFORE INSERT ON identity BEGIN SELECT RAISE(ABORT, 'full'); END").unwrap();
    for _ in 0..2 {
        assert_eq!(problem(&request), Some(RelayProblem::Offline));
    }
    assert_eq!(relay.count("identity"), 0);
    relay.records().execute_batch("DROP TRIGGER full").unwrap();
    // The next one that comes does it after all. Only then do further ones say that it's done.
    assert_eq!(relay.ask(&request).0, 201);
    assert_eq!(relay.ask(&request), (401, b"replayed".into()));
    assert_eq!((problem(&request), relay.count("identity")), (None, 1));

    // A code that somebody else used.
    let other = TestRelay::new("refused-used");
    let code = other.invite(1);
    other.records().execute("DELETE FROM invite", []).unwrap();
    let request = registration(&code);
    for _ in 0..2 {
        let (status, body) = other.ask(&request);
        assert_eq!(registration_problem(status, &body), Some(RelayProblem::CodeUsed));
    }
    assert_eq!(other.count("identity"), 0);
}

/// A Mac's inbox, and the keys that open what arrives.
struct Mac<'a> {
    app: App,
    relay: &'a TestRelay,
    inbox: Outbox,
    prekeys: Vec<NewPrekeySecrets>,
    saves_automatically: bool,
    /// What the app says when it's asked to put a file in its place.
    place: PlaceResult,
}
impl<'a> Mac<'a> {
    fn status(&self) -> Vec<TransferStatus> {
        self.inbox.transfers.list(&self.app.identity(), http::now()).unwrap().into_iter().map(|file| file.status).collect()
    }
    /// Visits the relay, and goes offline after this many bytes of files. The last chunk of the first
    /// few downloads arrives damaged. Returns what arrived, and where each download began.
    fn visit(&mut self, mut bytes: usize, mut damaged: usize) -> (Vec<Vec<u8>>, Vec<u64>) {
        let connection = RelayConnection::open(&self.app.identity(), Arc::new(TestSigner(self.app.first_key)), self.inbox.transfers.clone()).unwrap();
        let (mut steps, mut placed, mut begun) = (connection.start(), vec![], vec![]);
        while !steps.is_empty() {
            match steps.remove(0) {
                RelayStep::Ask { request } if request.waits > 0 => {}
                RelayStep::Ask { request } => {
                    let (status, body) = self.relay.ask(&request);
                    steps.extend(connection.answered(request.number, status, &body));
                }
                RelayStep::Connected => steps.extend(connection.update_transfers(vec![])),
                RelayStep::SavePrekeys { secrets } => {
                    self.prekeys.extend(secrets);
                    steps.extend(connection.publish_prekeys());
                }
                RelayStep::OpenFileKey { key } => {
                    let opened = open_file_key(self.app.first_key, &self.prekeys, &key);
                    steps.extend(connection.file_key_opened(key.transfer, opened, self.saves_automatically).unwrap());
                }
                RelayStep::Download { request, from } => {
                    begun.push(from);
                    let (status, mut body) = self.relay.download(&request, from);
                    assert_eq!(status, if from > 0 { 206 } else { 200 });
                    if damaged > 0 {
                        damaged -= 1;
                        *body.last_mut().unwrap() ^= 1;
                    }
                    // Networks don't respect chunks.
                    for some in body.chunks(700_001) {
                        if bytes < some.len() {
                            connection.close();
                            return (placed, begun);
                        }
                        bytes -= some.len();
                        steps.extend(connection.arrived(request.number, some));
                    }
                    steps.extend(connection.answered(request.number, status, b""));
                }
                RelayStep::PlaceFile { path, name, .. } => {
                    assert_eq!(name, "Holiday.mov");
                    // Its time runs out just now, but it's here.
                    self.inbox.transfers.list(&self.app.identity(), http::now() + 7200).unwrap();
                    if self.place == PlaceResult::Done {
                        placed.push(std::fs::read(path).unwrap());
                    }
                    steps.extend(connection.placed(self.place));
                }
                RelayStep::Ended { problem } => panic!("{problem:?}"),
                _ => {}
            }
        }
        connection.close();
        (placed, begun)
    }
}

/// A phone with its outbox, and a Mac. The phone has the Mac's prekeys from the relay alone.
fn ready<'a>(relay: &'a TestRelay, test: &str) -> (App, Outbox, Mac<'a>) {
    let (phone, app, _) = using(relay, &format!("relay-{test}"));
    let path = std::env::temp_dir().join(format!("bound-ffi-relay-{test}-phone-{}.sqlite", std::process::id()));
    rusqlite::Connection::open(path).unwrap().execute("DELETE FROM prekey", []).unwrap();
    let inbox = Outbox::new(&app, &format!("{test}-mac"));
    let mut mac = Mac { app, relay, inbox, prekeys: vec![], saves_automatically: true, place: PlaceResult::Done };
    mac.visit(0, 0);
    relay.visit(&phone);
    let outbox = Outbox::new(&phone, test);
    (phone, outbox, mac)
}

#[test]
fn a_file_arrives_through_the_relay() {
    let relay = TestRelay::new("arrives");
    let (phone, outbox, mut mac) = ready(&relay, "arrives");
    let file = outbox.send(&phone, &mac.app, 65 * MIB + 3).unwrap();
    let visit = || drop(relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX));
    visit();

    // It goes on where it stopped, across the relay's parts.
    assert_eq!(mac.visit(3 * MIB, 0), (vec![], vec![0]));
    assert_eq!(mac.status(), [TransferStatus::Accepted]);
    let (placed, begun) = mac.visit(usize::MAX, 0);
    assert!(placed == [vec![7; 65 * MIB + 3]]);
    assert_eq!(begun, [2 * (MIB as u64 + 16)]);
    assert_eq!((mac.status(), relay.parts()), (vec![TransferStatus::Delivered], 0));
    assert_eq!(mac.visit(usize::MAX, 0), (vec![], vec![]), "only once");

    visit();
    let sent = outbox.transfers.list(&outbox.identity, http::now()).unwrap().remove(0);
    assert_eq!((sent.id, sent.status, sent.relay_copy), (file.id, TransferStatus::Delivered, RelayCopy::Over));
}

/// Answers what the connection asks, until it does something else that `wanted` looks for.
fn until(
    relay: &TestRelay,
    connection: &RelayConnection,
    mac: Option<&Mac>,
    mut steps: Vec<RelayStep>,
    wanted: fn(&RelayStep) -> bool,
) -> Option<RelayStep> {
    while !steps.is_empty() {
        let step = steps.remove(0);
        if wanted(&step) {
            assert!(!steps.iter().any(wanted), "one at a time");
            return Some(step);
        }
        match step {
            RelayStep::Ask { request } if request.waits > 0 => {}
            RelayStep::Ask { request } => {
                let (status, body) = relay.ask(&request);
                steps.extend(connection.answered(request.number, status, &body));
            }
            RelayStep::Connected => steps.extend(connection.update_transfers(vec![])),
            RelayStep::OpenFileKey { key } => {
                let mac = mac.unwrap();
                let opened = open_file_key(mac.app.first_key, &mac.prekeys, &key);
                steps.extend(connection.file_key_opened(key.transfer, opened, true).unwrap());
            }
            RelayStep::Ended { problem } => panic!("{problem:?}"),
            _ => {}
        }
    }
    None
}

#[test]
fn large_files_wait_while_the_network_costs_something() {
    let relay = TestRelay::new("limit");
    let (phone, outbox, mut mac) = ready(&relay, "limit");
    let limit = |most, except: &[&TransferInfo]| Some(RelayLimit { most, except: except.iter().map(|file| file.id.clone()).collect() });
    let large = outbox.send(&phone, &mac.app, 65 * MIB).unwrap();
    let connection = RelayConnection::open(&phone.identity(), Arc::new(TestSigner(phone.first_key)), outbox.transfers.clone()).unwrap();
    let hex = |id: &[u8]| id.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let is_upload = |step: &RelayStep| matches!(step, RelayStep::Upload { .. });
    let part = |step: Option<RelayStep>| match step {
        Some(RelayStep::Upload { upload }) => upload,
        _ => panic!("no upload"),
    };
    let first = part(until(&relay, &connection, None, connection.start(), is_upload));
    let (status, body) = relay.upload(&first);
    let second = part(until(&relay, &connection, None, connection.answered(first.number, status, &body), is_upload));

    // What's on its way stops, and a smaller one goes instead.
    outbox.transfers.limit_relays(limit(Some(MIB as u64), &[]));
    let small = outbox.send(&phone, &mac.app, MIB).unwrap();
    let steps = connection.update_transfers(vec![]);
    assert!(steps.contains(&RelayStep::Stop { number: second.number }));
    let mut next = until(&relay, &connection, None, steps, is_upload);
    while let Some(step) = next {
        let upload = part(Some(step));
        assert!(upload.url.contains(&hex(&small.id)));
        let (status, body) = relay.upload(&upload);
        next = until(&relay, &connection, None, connection.answered(upload.number, status, &body), is_upload);
    }
    assert_eq!((outbox.copy(&small.id), outbox.copy(&large.id)), (RelayCopy::Everything, RelayCopy::Something));
    // Nothing goes if the owner wants that, not even what was an exception.
    outbox.transfers.limit_relays(limit(None, &[&large, &small]));
    assert!(until(&relay, &connection, None, connection.update_transfers(vec![]), is_upload).is_none());
    // It goes on where it stopped, each time.
    for _ in 0..2 {
        outbox.transfers.limit_relays(limit(Some(1), &[&large]));
        let again = part(until(&relay, &connection, None, connection.update_transfers(vec![]), is_upload));
        assert_eq!((again.part, again.bytes), (second.part, second.bytes));
        outbox.transfers.limit_relays(limit(Some(1), &[]));
        let steps = connection.update_transfers(vec![]);
        assert!(steps.contains(&RelayStep::Stop { number: again.number }));
        assert!(until(&relay, &connection, None, steps, is_upload).is_none());
    }
    connection.close();
    outbox.transfers.limit_relays(None);
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);

    // The same for what arrives.
    let connection = RelayConnection::open(&mac.app.identity(), Arc::new(TestSigner(mac.app.first_key)), mac.inbox.transfers.clone()).unwrap();
    let is_download = |step: &RelayStep| matches!(step, RelayStep::Download { .. });
    mac.inbox.transfers.limit_relays(limit(Some(MIB as u64), &[]));
    let Some(RelayStep::Download { request, .. }) = until(&relay, &connection, Some(&mac), connection.start(), is_download) else { panic!() };
    assert!(request.url.contains(&hex(&small.id)));
    let (_, body) = relay.download(&request, 0);
    let steps = connection.arrived(request.number, &body);
    assert!(steps.iter().any(|step| matches!(step, RelayStep::PlaceFile { .. })));
    assert!(until(&relay, &connection, Some(&mac), connection.placed(PlaceResult::Done), is_download).is_none());

    mac.inbox.transfers.limit_relays(None);
    let steps = connection.update_transfers(vec![]);
    let Some(RelayStep::Download { request, from: 0 }) = until(&relay, &connection, Some(&mac), steps, is_download) else { panic!() };
    let (_, body) = relay.download(&request, 0);
    connection.arrived(request.number, &body[..3 * MIB]);
    mac.inbox.transfers.limit_relays(limit(Some(MIB as u64), &[]));
    let steps = connection.update_transfers(vec![]);
    assert!(steps.contains(&RelayStep::Stop { number: request.number }));
    assert!(until(&relay, &connection, Some(&mac), steps, is_download).is_none());
    assert!(connection.arrived(request.number, &body[3 * MIB..]).is_empty());
    // "Receive now" goes on with what's here.
    mac.inbox.transfers.limit_relays(limit(Some(MIB as u64), &[&large]));
    let steps = connection.update_transfers(vec![]);
    let Some(RelayStep::Download { request, from }) = until(&relay, &connection, Some(&mac), steps, is_download) else { panic!() };
    assert_eq!(from, 2 * (MIB as u64 + 16));
    let steps = connection.arrived(request.number, &relay.download(&request, from).1);
    assert!(steps.iter().any(|step| matches!(step, RelayStep::PlaceFile { .. })));
    // What's all here needs no network.
    mac.inbox.transfers.limit_relays(limit(None, &[]));
    assert!(!connection.update_transfers(vec![]).iter().any(|step| matches!(step, RelayStep::Stop { .. })));
    until(&relay, &connection, Some(&mac), connection.placed(PlaceResult::Done), is_download);
    connection.close();
    assert_eq!(mac.status(), [TransferStatus::Delivered, TransferStatus::Delivered]);
    assert_eq!(mac.visit(usize::MAX, 0), (vec![], vec![]));
}

#[test]
fn the_owner_decides_about_a_file_from_the_relay() {
    let relay = TestRelay::new("decides");
    let (phone, outbox, mut mac) = ready(&relay, "decides");
    mac.saves_automatically = false;
    let visit = || drop(relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX));
    let status = |id: &[u8]| outbox.transfers.list(&outbox.identity, http::now()).unwrap().into_iter().find(|file| file.id == id).unwrap().status;

    let first = outbox.send(&phone, &mac.app, 5).unwrap().id;
    visit();
    for _ in 0..2 {
        assert_eq!(mac.visit(usize::MAX, 0), (vec![], vec![]));
        assert_eq!(mac.status(), [TransferStatus::Waiting]);
    }
    mac.inbox.transfers.accept(first.clone()).unwrap();
    // The folder can't be used the first time.
    mac.place = PlaceResult::Unavailable;
    mac.visit(usize::MAX, 0);
    assert_eq!(mac.status(), [TransferStatus::Accepted]);
    mac.place = PlaceResult::Done;
    assert_eq!(mac.visit(usize::MAX, 0), (vec![vec![7; 5]], vec![]), "it was here already");
    visit();
    assert_eq!(status(&first), TransferStatus::Delivered);

    let second = outbox.send(&phone, &mac.app, 5).unwrap().id;
    visit();
    mac.visit(usize::MAX, 0);
    mac.inbox.transfers.decline(&mac.app.identity(), Arc::new(TestSigner(4)), second.clone(), http::now()).unwrap();
    assert_eq!(mac.visit(usize::MAX, 0), (vec![], vec![]));
    visit();
    assert_eq!((status(&second), relay.parts()), (TransferStatus::Declined, 0));

    // One that's cancelled no longer waits for an answer.
    let third = outbox.send(&phone, &mac.app, 5).unwrap().id;
    visit();
    mac.visit(usize::MAX, 0);
    outbox.transfers.cancel(third).unwrap();
    visit();
    mac.visit(usize::MAX, 0);
    // Only the relay said so, so the sender could still offer it directly.
    let latest = mac.inbox.transfers.list(&mac.app.identity(), http::now()).unwrap().remove(0);
    assert_eq!((latest.status, latest.relay_copy), (TransferStatus::Waiting, RelayCopy::Over));
}

#[test]
fn a_file_can_arrive_damaged_or_be_lost() {
    let relay = TestRelay::new("damaged");
    let (phone, outbox, mut mac) = ready(&relay, "damaged");
    outbox.send(&phone, &mac.app, 5).unwrap();
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);

    // The disk is full, and then it isn't.
    mac.place = PlaceResult::DiskFull;
    mac.visit(usize::MAX, 0);
    assert_eq!(mac.status(), [TransferStatus::Failed { problem: TransferProblem::NoSpace }]);
    mac.place = PlaceResult::Done;
    assert_eq!(mac.visit(usize::MAX, 0), (vec![vec![7; 5]], vec![0]));

    // The app refuses a folder.
    let refused = outbox.send(&phone, &mac.app, 5).unwrap().id;
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    mac.place = PlaceResult::Damaged;
    mac.visit(usize::MAX, 0);
    let failed = TransferStatus::Failed { problem: TransferProblem::Damaged };
    assert!(mac.status().contains(&failed));
    mac.place = PlaceResult::Done;
    assert_eq!(mac.visit(usize::MAX, 0), (vec![], vec![]), "not again");
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    let sent = outbox.transfers.list(&outbox.identity, http::now()).unwrap().into_iter().find(|file| file.id == refused).unwrap();
    assert_eq!((sent.status, relay.parts()), (failed, 0));

    // One that waits for an answer stays when the relay loses it, and is sent again.
    mac.saves_automatically = false;
    let lost = outbox.send(&phone, &mac.app, 5).unwrap().id;
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    mac.visit(usize::MAX, 0);
    assert!(mac.status().contains(&TransferStatus::Waiting));
    rusqlite::Connection::open(relay.folder.join("relay.sqlite")).unwrap().execute("DELETE FROM transfer", []).unwrap();
    mac.visit(usize::MAX, 0);
    assert!(mac.status().contains(&TransferStatus::Waiting));
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    mac.inbox.transfers.accept(lost).unwrap();
    assert_eq!(mac.visit(usize::MAX, 0), (vec![vec![7; 5]], vec![0]));

    // It's asked for once more, from the start.
    mac.saves_automatically = true;
    outbox.send(&phone, &mac.app, 3 * MIB).unwrap();
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    assert!(mac.visit(usize::MAX, 1) == (vec![vec![7; 3 * MIB]], vec![0, 0]));
    // Then the sender hears.
    let bad = outbox.send(&phone, &mac.app, 5).unwrap().id;
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    assert_eq!(mac.visit(usize::MAX, 9), (vec![], vec![0, 0]));
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    let sent = outbox.transfers.list(&outbox.identity, http::now()).unwrap().into_iter().find(|file| file.id == bad).unwrap();
    assert_eq!(sent.status, TransferStatus::Failed { problem: TransferProblem::Damaged });
}

#[test]
fn a_cancelled_upload_leaves_the_relay() {
    let relay = TestRelay::new("stopped");
    let (phone, outbox, mut mac) = ready(&relay, "stopped");
    let file = outbox.send(&phone, &mac.app, 5).unwrap();
    let connection = RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1)), outbox.transfers.clone()).unwrap();
    let (mut steps, mut sent) = (connection.start(), 0);
    while !steps.is_empty() {
        match steps.remove(0) {
            RelayStep::Ask { request } if request.waits > 0 => {}
            RelayStep::Ask { request } => {
                let (status, body) = relay.ask(&request);
                steps.extend(connection.answered(request.number, status, &body));
            }
            RelayStep::Connected => steps.extend(connection.update_transfers(vec![])),
            RelayStep::Upload { upload } => {
                let (status, body) = relay.upload(&upload);
                sent += 1;
                if sent == 2 {
                    // The relay has everything, but the owner cancels before the phone hears that.
                    assert_eq!(status, 201);
                    outbox.transfers.cancel(file.id.clone()).unwrap();
                    steps.extend(connection.update_transfers(vec![]));
                    assert!(steps.contains(&RelayStep::Stop { number: upload.number }));
                }
                steps.extend(connection.answered(upload.number, status, &body));
            }
            _ => {}
        }
    }
    assert_eq!((outbox.copy(&file.id), relay.parts()), (RelayCopy::Over, 0));
    assert_eq!(mac.visit(usize::MAX, 0), (vec![], vec![]));
}

#[test]
fn nothing_is_received_until_a_conflict_is_settled() {
    let relay = TestRelay::new("unsettled");
    let (phone, outbox, mut mac) = ready(&relay, "unsettled");
    outbox.send(&phone, &mac.app, 5).unwrap();
    relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX);
    // The relay hears of the Mac's change. Then the two meet directly.
    let code = relay.invite(2);
    change(&mac.app, code.use_relay(&mac.app.identity(), 301).unwrap());
    change(&phone, code.use_relay(&phone.identity(), 300).unwrap());
    relay.visit(&mac.app);
    meet((&phone.identity(), 1, &phone.store), (&mac.app.identity(), 4, &mac.app.store));
    assert!(mac.app.identity().conflict().is_some());
    assert_eq!((mac.visit(usize::MAX, 0), mac.status(), relay.parts()), ((vec![], vec![]), vec![], 2));
}
