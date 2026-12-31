//! This version and the released v0.2 and v0.3, together. `v0.2/run.sh` builds those and runs these.
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    rc::Rc,
};

use super::{
    common::relay::TestRelay,
    far::*,
    peer::{Peer, hex, unhex},
    *,
};

const ADDRESS: &str = "https://relay.example";
const LARGE: usize = CHUNK_BYTES as usize + 9;

/// A device or a relay that does what `v0.2/peer.rs` says.
enum Side {
    /// This version, in this process.
    New(Box<Peer>),
    Old {
        process: Child,
        to: ChildStdin,
        from: BufReader<ChildStdout>,
    },
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Version {
    Old,
    New,
}
use Version::{New, Old};

impl Side {
    fn new(version: Version) -> Self {
        if version == New {
            return Self::New(Box::default());
        }
        let path = std::env::var_os("BOUND_OLD_PEER").expect("run tests/v0.2/run.sh");
        let mut process = Command::new(path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (to, from) = (process.stdin.take().unwrap(), BufReader::new(process.stdout.take().unwrap()));
        Self::Old { process, to, from }
    }
    fn act(&mut self, line: &str) -> Vec<String> {
        match self {
            Self::New(peer) => peer.act(line),
            Self::Old { to, from, .. } => {
                writeln!(to, "{line}").unwrap();
                let lines = from.lines().map(|line| line.expect("the old version failed")).take_while(|line| line != ".");
                // The relay's log comes the same way.
                lines.filter(|line| !line.starts_with('{')).collect()
            }
        }
    }
    fn say(&mut self, line: &str) -> String {
        self.act(line).pop().unwrap()
    }
    fn device(version: Version, folder: &Path, first_key: u8, secrets: &[String]) -> Self {
        let mut new = Self::new(version);
        let secrets: String = secrets.iter().map(|secret| format!(" {secret}")).collect();
        let (data, files) = (folder.join(format!("{first_key}.sqlite")), folder.join(first_key.to_string()));
        assert_eq!(new.act(&format!("device {} {} {first_key}{secrets}", data.display(), files.display())), [""; 0]);
        new
    }
    fn relay(version: Version, folder: &Path) -> Self {
        let mut new = Self::new(version);
        assert_eq!(new.act(&format!("relay {} {ADDRESS}", folder.display())), [""; 0]);
        new
    }
    fn send(&mut self, name: &str, bytes: usize) {
        self.act(&format!("send {name} {bytes}"));
    }
    fn status(&mut self, name: &str) -> String {
        let files = self.act("files");
        let file = files.iter().find(|file| file.starts_with(name)).unwrap_or_else(|| panic!("{name}: {files:?}"));
        file.split(' ').nth(1).unwrap().into()
    }
}
impl Drop for Side {
    fn drop(&mut self) {
        if let Self::Old { process, .. } = self {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

/// The first adds the second.
fn pair(phone: &mut Side, new: &mut Side) {
    let code = new.say("show");
    phone.act(&format!("scan {code}"));
    assert_eq!(new.say("pair"), "x");
    let mut to_new = phone.say("pair");
    while to_new != "x" {
        let to_phone = new.say(&format!("pair {to_new}"));
        to_new = phone.say(&format!("pair {to_phone}"));
    }
}
/// The one that has an identity adds the other. `typing` types what `showing` shows.
fn pair_by_typing(typing: &mut Side, showing: &mut Side) {
    let digits = showing.say("digits");
    typing.act(&format!("type {digits}"));
    assert_eq!(typing.say("pair"), "x");
    let mut to_typing = showing.say("pair");
    while to_typing != "x" {
        let to_showing = typing.say(&format!("pair {to_typing}"));
        to_typing = showing.say(&format!("pair {to_showing}"));
    }
}
/// Two devices of one owner, on one connection. The first connects.
struct Near<'a>([&'a mut Side; 2]);
impl<'a> Near<'a> {
    fn new(one: &'a mut Side, two: &'a mut Side) -> Self {
        let name = two.say("advertise");
        one.act(&format!("connect {name}"));
        two.act("accept");
        let mut new = Self([one, two]);
        let told = new.go_on("opened");
        assert!(told.iter().all(|told| told.contains(&"told Ready".into())), "{told:?}");
        new
    }
    fn go_on(&mut self, what: &str) -> [Vec<String>; 2] {
        let mut waiting = [0, 1].map(|side| self.0[side].act(&format!("near {what}")));
        let mut told = [vec![], vec![]];
        while let Some(from) = waiting.iter().position(|lines| !lines.is_empty()) {
            let line = waiting[from].remove(0);
            match line.strip_prefix("send ") {
                Some(bytes) => waiting[1 - from].extend(self.0[1 - from].act(&format!("near {bytes}"))),
                None => told[from].push(line),
            }
        }
        told
    }
}
/// The owner says yes to everything on the device that gets it.
fn give_directly(from: &mut Side, to: &mut Side, name: &str, bytes: usize) {
    from.send(name, bytes);
    let mut near = Near::new(from, to);
    near.0[1].act("take");
    near.go_on("update");
    assert_eq!([0, 1].map(|side| near.0[side].status(name)), ["Delivered", "Delivered"]);
    assert!(to.act("inbox").contains(&format!("{name} {bytes}")));
}

fn ask(relay: &mut Side, line: &str) -> (String, String) {
    let words: Vec<_> = line.split(' ').collect();
    let path = |url: &str| url.strip_prefix(ADDRESS).unwrap().to_owned();
    let request = match words.as_slice() {
        ["ask", _, method, url, header, proof, body] => format!("http {method} {} {body} {header} {proof}", path(url)),
        ["put", _, url, header, proof, body] => format!("http PUT {} {body} {header} {proof} content-length {}", path(url), body.len() / 2),
        ["get", _, url, header, proof] => format!("http GET {} x {header} {proof}", path(url)),
        _ => panic!("{line}"),
    };
    let answer = relay.say(&request);
    (words[1].into(), answer)
}
/// Returns what the app was told.
fn visit_relay(device: &mut Side, relay: &mut Side) -> Vec<String> {
    visit_and_note(device, relay, &mut vec![])
}
/// The same, and notes every request with the status of its answer.
fn visit_and_note(device: &mut Side, relay: &mut Side, asked: &mut Vec<(String, u16)>) -> Vec<String> {
    let (mut lines, mut told) = (device.act("visit"), vec![]);
    while !lines.is_empty() {
        let line = lines.remove(0);
        if line.starts_with("told") {
            told.push(line);
            continue;
        }
        let (number, answer) = ask(relay, &line);
        asked.push((line.split(' ').take(4).collect::<Vec<_>>().join(" "), answer.split(' ').next().unwrap().parse().unwrap()));
        let what = if line.starts_with("get") { "arrived" } else { "answer" };
        lines.extend(device.act(&format!("{what} {number} {answer}")));
    }
    told
}
fn give_through(relay: &mut Side, from: &mut Side, to: &mut Side, name: &str, bytes: usize) {
    from.send(name, bytes);
    visit_relay(from, relay);
    visit_relay(to, relay);
    assert_eq!(to.status(name), "Waiting");
    to.act("take");
    visit_relay(to, relay);
    visit_relay(from, relay);
    assert_eq!([from.status(name), to.status(name)], ["Delivered", "Delivered"]);
    assert!(to.act("inbox").contains(&format!("{name} {bytes}")));
}
fn start_using(relay: &mut Side, device: &mut Side) {
    let code = relay.say(&format!("invite 1 {ADDRESS}"));
    let request = device.say(&format!("register {code}"));
    assert!(ask(relay, &request).1.starts_with("201"));
    device.act(&format!("use {code}"));
}

struct Folder(PathBuf);
impl Folder {
    fn new(test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-ffi-old-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn own_devices_of_both_versions_work_together() {
    for (one, two, at_relay) in [(Old, New, Old), (Old, New, New), (New, Old, Old), (New, Old, New)] {
        let folder = Folder::new(&format!("{one:?}-{two:?}-{at_relay:?}"));
        let (mut phone, mut mac) = (Side::device(one, &folder.0, 1, &[]), Side::device(two, &folder.0, 4, &[]));
        phone.act("start");
        pair(&mut phone, &mut mac);
        // Prekeys come first.
        Near::new(&mut phone, &mut mac);
        give_directly(&mut phone, &mut mac, "A", LARGE);
        give_directly(&mut mac, &mut phone, "B", 5);
        phone.act("renew");
        Near::new(&mut mac, &mut phone);
        assert_eq!(phone.say("version"), mac.say("version"));
        for side in [&phone, &mac] {
            let Side::New(new) = side else { continue };
            let near = new.near.as_ref().unwrap();
            assert_eq!(near.is_other_too_old_for_people(), std::env::var_os("BOUND_OLD_KNOWS_PEOPLE").is_none());
            assert!(near.is_other_too_old_for_any());
        }

        let mut relay = Side::relay(at_relay, &folder.0.join("relay"));
        start_using(&mut relay, &mut phone);
        assert_eq!(visit_relay(&mut phone, &mut relay), ["told Connected"]);
        Near::new(&mut phone, &mut mac);
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Connected"]);
        give_through(&mut relay, &mut phone, &mut mac, "C", LARGE);
        give_through(&mut relay, &mut mac, &mut phone, "D", 5);
        phone.act("renew");
        visit_relay(&mut phone, &mut relay);
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Save"]);
        assert_eq!(phone.say("version"), mac.say("version"));
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Connected"]);

        phone.act("remove");
        assert_eq!(visit_relay(&mut phone, &mut relay), ["told Connected"]);
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Ended Refused"]);
    }
}

/// A folder is a ZIP there, near and through both relays.
#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn own_folders_reach_an_older_one_as_a_zip() {
    for at_relay in [New, Old] {
        let folder = Folder::new(&format!("folder-{at_relay:?}"));
        let (mut phone, mut mac) = (Side::device(New, &folder.0, 1, &[]), Side::device(Old, &folder.0, 4, &[]));
        phone.act("start");
        pair(&mut phone, &mut mac);
        let mut relay = Side::relay(at_relay, &folder.0.join("relay"));
        start_using(&mut relay, &mut phone);
        visit_relay(&mut phone, &mut relay);
        Near::new(&mut phone, &mut mac);
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Connected"]);

        for name in ["Near", "Far"] {
            let top = folder.0.join(name);
            std::fs::create_dir(&top).unwrap();
            std::fs::write(top.join("a"), name).unwrap();
            std::os::unix::fs::symlink("a", top.join("link")).unwrap();
            let Side::New(peer) = &phone else { panic!() };
            let owned = peer.owned.as_ref().unwrap();
            let identity = owned.app.identity();
            let to = identity.devices().into_iter().find(|device| !device.is_this_device).unwrap().id;
            let found = FolderToSend::find(top.to_str().unwrap()).unwrap();
            owned.transfers.send_folder(&identity, to, found, now() + 1000, now(), signer(&owned.app), Arc::new(Patient)).unwrap();

            let zip = format!("{name}.zip");
            if name == "Near" {
                let mut near = Near::new(&mut phone, &mut mac);
                near.0[1].act("take");
                near.go_on("update");
            } else {
                visit_relay(&mut phone, &mut relay);
                visit_relay(&mut mac, &mut relay);
                assert_eq!(mac.status(&zip), "Waiting");
                mac.act("take");
                visit_relay(&mut mac, &mut relay);
                visit_relay(&mut phone, &mut relay);
            }
            assert_eq!([phone.status(name), mac.status(&zip)], ["Delivered", "Delivered"]);
            // Another program would find the same in it.
            let (saved, private) = (folder.0.join("4/Inbox").join(&zip), folder.0.join("private"));
            unpack_folder(saved.to_str().unwrap(), name, private.to_str().unwrap(), None).unwrap();
            assert_eq!(std::fs::read_to_string(private.join("folder/link")).unwrap(), name);
            std::fs::remove_dir_all(private).unwrap();
        }
    }
}

/// The owner deletes the identity on a new device. The other one has v0.2, or the relay has.
#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn v02_copes_with_a_deleted_identity() {
    for at_relay in [New, Old] {
        let folder = Folder::new(&format!("deleted-{at_relay:?}"));
        let (mut phone, mut mac) = (Side::device(New, &folder.0, 1, &[]), Side::device(Old, &folder.0, 4, &[]));
        phone.act("start");
        pair(&mut phone, &mut mac);
        let mut relay = Side::relay(at_relay, &folder.0.join("relay"));
        start_using(&mut relay, &mut phone);
        visit_relay(&mut phone, &mut relay);
        Near::new(&mut phone, &mut mac);
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Connected"]);

        // What the app does, with the same data.
        let secrets = phone.act("secrets").iter().map(|secret| unhex(secret)).collect();
        let app = App::new(1, BoundStore::open(folder.0.join("1.sqlite").to_str().unwrap().into()).unwrap(), secrets);
        let deletion = app.identity().deletions(signer(&app)).remove(0);
        let relay = Rc::new(RefCell::new(relay));
        let same = relay.clone();
        let place = Folder::new(&format!("deleted-place-{at_relay:?}"));
        let through = TestRelay::of_another_version(place.0.clone(), ADDRESS, Box::new(move |line| same.borrow_mut().act(line)));
        let step = through.delete(&deletion, 3);
        drop(through);
        let mut relay = Rc::into_inner(relay).unwrap().into_inner();
        if at_relay == Old {
            assert!(step == DeletionStep::Failed { why: NotDeleted::TooOld });
            assert_eq!(visit_relay(&mut mac, &mut relay), ["told Connected"], "nothing happened");
            continue;
        }
        assert!(step == DeletionStep::Gone);
        for _ in 0..3 {
            assert_eq!(visit_relay(&mut mac, &mut relay), ["told Ended Refused"], "Not allowed");
        }
        assert_eq!(visit_relay(&mut phone, &mut relay), ["told Ended Unknown"]);
        // Directly, the two still know each other.
        give_directly(&mut phone, &mut mac, "A", 5);
    }
}

/// Sam's relay is v0.2, and then its operator updates it.
#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn people_do_without_a_relay_of_v02() {
    let folder = Folder::new("people");
    let place = folder.0.join("relay");
    let old = RefCell::new(Side::relay(Old, &place));
    let relay = TestRelay::of_another_version(place.clone(), ADDRESS, Box::new(move |line| old.borrow_mut().act(line)));
    let [ana, sam] = friends_at("old-relay", None, Some(&relay));
    let told = sync(&sam, &relay);
    assert_eq!(told.iter().filter(|step| **step == RelayStep::RelayTooOld).count(), 1);
    assert!(told.contains(&RelayStep::Connected) && !told.iter().any(|step| matches!(step, RelayStep::Ended { .. })));
    ana.send(&sam, "One.txt", b"one").unwrap();
    assert!(visit(&ana, &relay) == [RelayStep::Ended { problem: RelayProblem::Refused }]);
    assert_eq!(ana.statuses(), [TransferStatus::Waiting]);
    let mut near = link(&ana, &sam);
    sam.accept();
    near.update([&ana, &sam]);
    assert_eq!((ana.statuses(), sam.inbox().len()), (vec![TransferStatus::Delivered], 1));

    let relay = relay.restarted();
    ana.send(&sam, "Two.txt", b"two").unwrap();
    assert!(!sync(&sam, &relay).contains(&RelayStep::RelayTooOld));
    // Not at once, as it was refused.
    visit_later(&ana, &relay, 11 * 60);
    sync(&sam, &relay);
    assert_eq!(sam.list()[0].status, TransferStatus::Waiting);
}

/// Sam's phone is new and his Mac has v0.2. Ana's file is for the phone alone.
#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn files_from_people_skip_an_own_device_with_v02() {
    let folder = Folder::new("skips");
    let relay = TestRelay::named("far-old-skips", "relay");
    let [ana, mut sam] = friends_at("old-skips", None, Some(&relay));
    // Another process of Sam's phone, with the same data.
    let mut phone = Side::new(New);
    let (data, files) = (sam.folder.with_added_extension("sqlite"), folder.0.join("phone"));
    phone.act(&format!("device {} {} 11 {}", data.display(), files.display(), hex(&sam.app.secrets[0])));
    let mut mac = Side::device(Old, &folder.0, 14, &[]);
    pair(&mut phone, &mut mac);
    Near::new(&mut phone, &mut mac);
    sam.app.secrets = phone.act("secrets").iter().map(|secret| unhex(secret)).collect();
    sync(&sam, &relay);
    assert_eq!(names(&sam.app), ["Ana"]);

    visit(&ana, &relay);
    assert_eq!(people(&ana.app).people[0].devices, 2);
    let sent = ana.send(&sam, "One.txt", b"one").unwrap().id;
    let offer = ana.data().offer(Direction::Sending, TransferId(sent.try_into().unwrap())).unwrap().unwrap();
    assert_eq!(decode_person_offer(&offer).unwrap().keys.len(), 1);
    visit(&ana, &relay);
    // v0.2 hears nothing of it, and all else goes on.
    let through = |device: &mut Side| {
        let (mut lines, mut told) = (device.act("visit"), vec![]);
        while !lines.is_empty() {
            let line = lines.remove(0);
            let words: Vec<_> = line.split(' ').collect();
            let ["ask", number, method, url, header, proof, body] = words.as_slice() else {
                told.push(line);
                continue;
            };
            let request = RelayRequest {
                number: 0,
                method: (*method).into(),
                url: (*url).into(),
                proof: (*proof).into(),
                body: unhex(body),
                waits: 0,
                header: (*header).into(),
            };
            let (status, body) = relay.ask(&request);
            lines.extend(device.act(&format!("answer {number} {status} {}", hex(&body))));
        }
        told
    };
    assert_eq!(through(&mut mac), ["told Connected"]);
    assert_eq!(mac.act("files"), [""; 0]);
    assert!(ana.near().recognize(&mac.say("advertise"), vec![], 1_000).is_none());
    sync(&sam, &relay);
    sam.accept();
    sync(&sam, &relay);
    assert_eq!(sam.inbox().len(), 1);
    assert_eq!(through(&mut mac), ["told Connected"]);
    give_directly(&mut phone, &mut mac, "Own", 5);
    give_directly(&mut mac, &mut phone, "Back", 5);
    assert_eq!(names(&sam.app), ["Ana"]);
}

/// Everything waits somewhere when the owner updates: at the relay, on the device it's for, and where it's from.
#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn own_files_are_all_there_after_the_update() {
    let folder = Folder::new("update");
    let place = folder.0.join("relay");
    let (mut phone, mut mac) = (Side::device(Old, &folder.0, 1, &[]), Side::device(Old, &folder.0, 4, &[]));
    phone.act("start");
    pair(&mut phone, &mut mac);
    Near::new(&mut phone, &mut mac);
    let mut relay = Side::relay(Old, &place);
    start_using(&mut relay, &mut phone);
    visit_relay(&mut phone, &mut relay);
    Near::new(&mut phone, &mut mac);
    visit_relay(&mut mac, &mut relay);
    phone.send("Offered", LARGE);
    Near::new(&mut phone, &mut mac);
    phone.send("Stored", LARGE);
    visit_relay(&mut phone, &mut relay);
    mac.send("Unsent", 5);
    let before = [phone.act("files"), mac.act("files")];
    assert_eq!((before[0].len(), before[1].len()), (2, 2));

    // One after the other, starting anywhere.
    drop(relay);
    let mut relay = Side::relay(New, &place);
    let update = |mut old: Side, first_key: u8| {
        let (secrets, prekeys) = (old.act("secrets"), old.act("prekeys"));
        drop(old);
        let mut new = Side::device(New, &folder.0, first_key, &secrets);
        for prekey in prekeys {
            new.act(&format!("prekeys {prekey}"));
        }
        new
    };
    let mut mac = update(mac, 4);
    let mut phone = update(phone, 1);
    assert_eq!([phone.act("files"), mac.act("files")], before);
    assert_eq!((phone.say("devices"), phone.say("version")), ("2".into(), mac.say("version")));
    visit_relay(&mut mac, &mut relay);
    assert_eq!(mac.status("Stored"), "Waiting");
    mac.act("take");
    visit_relay(&mut mac, &mut relay);
    visit_relay(&mut phone, &mut relay);
    let mut near = Near::new(&mut phone, &mut mac);
    near.0[0].act("take");
    near.go_on("update");
    let states = |side: &mut Side| ["Offered", "Stored", "Unsent"].map(|name| side.status(name));
    assert_eq!([states(&mut phone), states(&mut mac)], [["Delivered"; 3], ["Delivered"; 3]].map(|states| states.map(String::from)));

    // Then somebody goes back to v0.2.
    drop((phone, mac, relay));
    let (data, records) = (folder.0.join("4.sqlite"), place.join("relay.sqlite"));
    let read = || [&data, &records, &place.join("before-upgrade.sqlite")].map(|path| std::fs::read(path).unwrap());
    let before = read();
    let refused = Side::new(Old).act(&format!("device {} {} 4", data.display(), folder.0.join("4").display()));
    assert_eq!(refused, ["Damaged"]);
    let refused = Side::new(Old).act(&format!("relay {} {ADDRESS}", place.display()));
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(read() == before);
}

#[test]
#[ignore = "needs an old version: run tests/v0.2/run.sh"]
fn typed_codes_work_with_an_old_version_on_either_side() {
    for (has_identity, joins, new_one_types) in [(Old, New, true), (Old, New, false), (New, Old, true), (New, Old, false)] {
        let folder = Folder::new(&format!("typed-{has_identity:?}-{new_one_types}"));
        let (mut phone, mut mac) = (Side::device(has_identity, &folder.0, 1, &[]), Side::device(joins, &folder.0, 4, &[]));
        phone.act("start");
        if (has_identity == New) == new_one_types {
            pair_by_typing(&mut phone, &mut mac)
        } else {
            pair_by_typing(&mut mac, &mut phone)
        }
        assert_eq!([phone.say("devices"), mac.say("devices")], ["2", "2"]);
        assert_eq!(phone.say("version"), mac.say("version"));
    }
}

/// This version types a code, and two devices with an old one show codes that begin the same. A connection to
/// the right one has an odd number, and one to the other an even number.
struct Typing {
    app: App,
    settings: Arc<Settings>,
    right: Side,
    other: Side,
    digits: String,
    /// The shares that each got.
    shares: [Vec<String>; 2],
    /// Whether what they say gets lost.
    lost: [bool; 2],
    ending: Option<PairingEnding>,
    _folder: Folder,
}
impl Typing {
    fn new(test: &str) -> Self {
        let folder = Folder::new(test);
        let [mut right, mut other] = [4, 14].map(|key| Side::device(Old, &folder.0, key, &[]));
        let begins = other.say("digits")[..2].to_owned();
        let digits = std::iter::repeat_with(|| right.say("digits")).find(|digits| digits.starts_with(&begins)).unwrap();
        let app = person(test, 1, "Ana");
        let mut new =
            Self { app, settings: Arc::default(), right, other, digits, shares: Default::default(), lost: [false; 2], ending: None, _folder: folder };
        new.start(None);
        new
    }
    fn start(&mut self, before: Option<Arc<Pairing>>) {
        let party = PairingParty::existing(self.app.identity()).unwrap();
        self.app.pairing = Some(Pairing::typed(&party, &self.digits, self.settings.clone(), before).unwrap());
    }
    fn side(&mut self, connection: u64) -> (usize, &mut Side) {
        if connection % 2 == 1 { (0, &mut self.right) } else { (1, &mut self.other) }
    }
    fn open(&mut self, connection: u64) {
        let steps = self.app.pairing().opened(connection);
        self.carry_out(connection, steps);
        let session = self.side(connection).1.say("pair");
        let steps = self.app.pairing().received(connection, &unhex(&session));
        self.carry_out(connection, steps);
    }
    fn carry_out(&mut self, connection: u64, steps: Vec<PairingStep>) {
        let mut out = BTreeMap::<u64, Vec<u8>>::new();
        for step in steps {
            match step {
                PairingStep::Send { connection, bytes } => out.entry(connection).or_default().extend(bytes),
                PairingStep::Ended { ending } => self.ending = Some(ending),
                step => out.entry(connection).or_default().extend(self.app.carry_out(vec![step])),
            }
        }
        for (connection, bytes) in out.into_iter().filter(|(_, bytes)| !bytes.is_empty()) {
            // `peer.rs` can't be told that the code was wrong, and that's all the other gets after a share.
            if connection % 2 == 0 && !self.shares[1].is_empty() {
                continue;
            }
            let (which, side) = self.side(connection);
            let bytes = hex(&bytes);
            let answer = side.say(&format!("pair {bytes}"));
            self.shares[which].push(bytes);
            if !self.lost[which] && answer != "x" {
                let steps = self.app.pairing().received(connection, &unhex(&answer));
                self.carry_out(connection, steps);
            }
        }
    }
    /// Until the next one's turn has begun.
    fn wait_a_turn(&mut self) {
        std::thread::sleep(Duration::from_millis(5_100));
        let steps = self.app.pairing().tick();
        self.carry_out(1, steps);
    }
    fn assert_added(&mut self) {
        assert!(self.app.finished);
        assert_eq!((self.app.identity().devices().len(), self.right.say("devices")), (2, "2".into()));
        assert!(self.settings.kept().is_empty());
    }
}

#[test]
#[ignore = "needs an old version: run tests/v0.2/run.sh"]
fn typed_codes_go_on_to_the_right_device() {
    let mut typing = Typing::new("typed-silent");
    typing.lost[1] = true;
    typing.open(2);
    typing.open(1);
    assert_eq!(typing.shares.each_ref().map(Vec::len), [0, 1]);
    typing.wait_a_turn();
    typing.assert_added();
    assert_eq!(typing.shares[1].len(), 1);
}

#[test]
#[ignore = "needs an old version: run tests/v0.2/run.sh"]
fn typed_codes_come_back_to_a_slow_device_with_the_same_share() {
    let mut typing = Typing::new("typed-slow");
    typing.lost = [true, true];
    typing.open(1);
    typing.open(2);
    typing.app.pairing().closed(1);
    typing.right.act("unpair");
    typing.wait_a_turn();
    assert_eq!(typing.shares.each_ref().map(Vec::len), [1, 1]);
    typing.lost[0] = false;
    typing.open(3);
    typing.wait_a_turn();
    typing.assert_added();
    assert_eq!(typing.shares[0][0], typing.shares[0][1]);
}

#[test]
#[ignore = "needs an old version: run tests/v0.2/run.sh"]
fn typed_again_the_code_tries_the_other_device_first() {
    let mut typing = Typing::new("typed-again");
    typing.lost[0] = true;
    typing.open(1);
    typing.open(2);
    typing.wait_a_turn();
    assert_eq!(typing.ending, Some(PairingEnding::WrongCodeOthersNear));
    assert_eq!(typing.settings.kept().len(), 32);

    for side in [&mut typing.right, &mut typing.other] {
        side.act("unpair");
    }
    typing.start(typing.app.pairing.clone());
    typing.lost[0] = false;
    typing.open(4);
    typing.open(3);
    typing.assert_added();
    assert_eq!(typing.shares[0][0], typing.shares[0][1]);
    assert_eq!(typing.shares[1].len(), 1);
}

/// The phone and the tablet are new, and the Mac isn't. All save by themselves what's for them alone.
#[test]
#[ignore = "needs v0.2: run tests/v0.2/run.sh"]
fn own_files_for_any_device_skip_an_older_one() {
    for at_relay in [New, Old] {
        let folder = Folder::new(&format!("any-{at_relay:?}"));
        let device = |version, first_key| Side::device(version, &folder.0, first_key, &[]);
        let (mut phone, mut mac, mut tablet) = (device(New, 1), device(Old, 4), device(New, 7));
        phone.act("start");
        for other in [&mut mac, &mut tablet] {
            pair(&mut phone, other);
            other.act("automatic");
        }
        let mut relay = Side::relay(at_relay, &folder.0.join("relay"));
        start_using(&mut relay, &mut phone);
        visit_relay(&mut phone, &mut relay);
        for other in [&mut mac, &mut tablet] {
            // Changes come first, then prekeys.
            for _ in 0..2 {
                let name = other.say("advertise");
                phone.act(&format!("connect {name}"));
                other.act("accept");
                Near([&mut phone, other]).go_on("opened");
            }
            assert_eq!(visit_relay(other, &mut relay), ["told Connected"]);
        }

        phone.act("any One 5");
        let mut asked = vec![];
        assert_eq!(visit_and_note(&mut phone, &mut relay, &mut asked), ["told Connected"]);
        assert!(asked.iter().all(|(_, status)| *status < 300), "nothing is refused: {asked:?}");
        let is_there = at_relay == New;
        assert_eq!(asked.iter().any(|(what, _)| what.contains("/v1/transfers")), is_there, "{asked:?}");
        assert_eq!(phone.act("files"), [format!("One Waiting {}", if is_there { "Everything" } else { "Nothing" })]);

        // The Mac hears nothing of it, wherever it asks, and all else goes on.
        assert_eq!(visit_relay(&mut mac, &mut relay), ["told Connected"]);
        let mut near = Near::new(&mut phone, &mut mac);
        near.go_on("update");
        phone.act("renew");
        Near::new(&mut phone, &mut mac);
        assert_eq!(phone.say("version"), mac.say("version"));
        assert_eq!((mac.act("files"), mac.act("inbox")), (vec![], vec![]));

        // The tablet asks.
        if is_there {
            visit_relay(&mut tablet, &mut relay);
        } else {
            Near::new(&mut phone, &mut tablet);
            Near::new(&mut phone, &mut tablet);
        }
        assert_eq!((tablet.status("One"), tablet.act("inbox")), ("Waiting".into(), vec![]));

        // So does the Mac after its update.
        let (secrets, prekeys) = (mac.act("secrets"), mac.act("prekeys"));
        drop(mac);
        let mut mac = Side::device(New, &folder.0, 4, &secrets);
        for prekey in prekeys {
            mac.act(&format!("prekeys {prekey}"));
        }
        mac.act("automatic");
        let mut near = Near::new(&mut phone, &mut mac);
        assert_eq!((near.0[1].status("One"), near.0[1].act("inbox")), ("Waiting".into(), vec![]));
        near.0[1].act("take");
        near.go_on("update");
        if is_there {
            // The relay is asked first.
            visit_relay(near.0[0], &mut relay);
            near.go_on("tick");
        }
        assert_eq!(near.0[1].act("inbox"), ["One 5"]);
        assert_eq!(phone.status("One"), "Delivered");
    }
}
