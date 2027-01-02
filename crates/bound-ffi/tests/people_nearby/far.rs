//! Files for people through the recipient's relay, and what a relay does for one owner's list of people.
//! The relays are real, without a network between them and the apps.
use super::{common::relay::TestRelay, *};

pub type Answer = (u16, Vec<u8>);
pub type Lie<'a> = &'a dyn Fn(&RelayRequest, Answer) -> Answer;

/// A connection to a relay, doing what an app does.
pub struct Visit<'a> {
    device: &'a Device,
    relay: &'a TestRelay,
    pub connection: Arc<RelayConnection>,
    pub waiting: Vec<RelayStep>,
    /// What the app was told, except for requests and files.
    told: Vec<RelayStep>,
    /// The request that the relay would answer once something happens.
    held: Option<RelayRequest>,
    /// Changes what the relay says.
    lie: Option<Lie<'a>>,
    nearby: Vec<Vec<u8>>,
    /// What the system uploads and downloads. The other side of it is `None` without such a system.
    pub uploads: Vec<(Vec<u8>, RelayUpload)>,
    pub downloads: Vec<(Vec<u8>, RelayDownload)>,
}
impl<'a> Visit<'a> {
    pub fn new(device: &'a Device, relay: &'a TestRelay, connection: Arc<RelayConnection>) -> Self {
        let waiting = connection.start();
        let (told, uploads, downloads) = (vec![], vec![], vec![]);
        Self { device, relay, connection, waiting, told, held: None, lie: None, nearby: vec![], uploads, downloads }
    }
    /// To the owner's own relay.
    pub fn home(device: &'a Device, relay: &'a TestRelay) -> Self {
        let connection = RelayConnection::open(&device.app.identity(), device.signer(), device.transfers.clone());
        Self::new(device, relay, connection.unwrap())
    }
    /// To another person's, if it's time.
    fn away(device: &'a Device, relay: &'a TestRelay) -> Option<Self> {
        Self::due(device, relay, now())
    }
    fn due(device: &'a Device, relay: &'a TestRelay, now: u64) -> Option<Self> {
        let mut places = device.transfers.relays_to_ask(&device.app.identity(), now).unwrap();
        places.retain(|place| format!("https://{}", place.relay) == relay.address);
        assert!(places.len() < 2, "one drop at a time");
        Some(Self::at(device, relay, places.pop()?))
    }
    fn at(device: &'a Device, relay: &'a TestRelay, place: PersonRelay) -> Self {
        let connection = RelayConnection::to_person(&device.app.identity(), device.signer(), place, device.transfers.clone());
        Self::new(device, relay, connection.unwrap())
    }
    /// Goes on until the relay would wait, or until it was asked this often. Returns whether it would wait.
    pub fn run_for(&mut self, mut messages: usize) -> bool {
        while !self.waiting.is_empty() {
            let step = self.waiting.remove(0);
            let is_message = matches!(&step, RelayStep::Ask { request } if request.waits == 0);
            if is_message || matches!(step, RelayStep::Upload { .. } | RelayStep::Download { .. }) {
                if messages == 0 {
                    self.connection.close();
                    return false;
                }
                messages -= 1;
            }
            let more = self.carry_out(step);
            self.waiting.extend(more);
        }
        true
    }
    pub fn run(mut self) -> Vec<RelayStep> {
        assert!(self.run_for(usize::MAX));
        std::mem::take(&mut self.told)
    }
    /// The owner did something.
    pub fn update(&mut self) {
        self.waiting.extend(self.connection.update_transfers(self.nearby.clone()));
        assert!(self.run_for(usize::MAX));
    }
    /// Something is new at the relay.
    fn wake(&mut self) {
        let request = self.held.take().unwrap();
        self.waiting.push(RelayStep::Ask { request: RelayRequest { waits: 0, ..request } });
        assert!(self.run_for(usize::MAX));
    }
    fn answer(&self, request: &RelayRequest) -> Answer {
        let answer = self.relay.ask(request);
        self.lie.map_or(answer.clone(), |lie| lie(request, answer))
    }
    fn carry_out(&mut self, step: RelayStep) -> Vec<RelayStep> {
        match step {
            RelayStep::Ask { request } if request.waits > 0 => {
                self.held = Some(request);
                vec![]
            }
            RelayStep::Ask { request } => {
                let (status, body) = self.answer(&request);
                self.connection.answered(request.number, status, &body)
            }
            RelayStep::Upload { upload } => {
                let (status, body) = self.relay.upload(&upload);
                self.connection.answered(upload.number, status, &body)
            }
            RelayStep::Download { request, from } => {
                let (status, body) = self.relay.download(&request, from);
                let steps = self.connection.arrived(request.number, &body);
                [steps, self.connection.answered(request.number, status, &[])].concat()
            }
            RelayStep::OpenFileKey { key } => self.connection.file_key_opened(key.transfer.clone(), self.device.open(&key), true).unwrap(),
            RelayStep::OpenNoteKey { keys, context } => self.connection.note_key_opened(open_note_key(self.device.app.first_key, &keys, &context)),
            RelayStep::PlaceFile { path, name, .. } => {
                place_file(&path, self.device.folder.join("Inbox").to_str().unwrap(), &name).unwrap();
                self.connection.placed(PlaceResult::Done)
            }
            RelayStep::Connected => {
                self.told.push(RelayStep::Connected);
                self.connection.update_transfers(self.nearby.clone())
            }
            RelayStep::SavePrekeys { secrets } => {
                self.device.prekeys.lock().unwrap().extend(secrets);
                self.connection.publish_prekeys()
            }
            RelayStep::Save { secrets } => {
                assert_eq!(secrets, []);
                self.connection.save(&self.device.app.store).unwrap();
                self.told.push(RelayStep::Save { secrets });
                vec![]
            }
            RelayStep::HandOver { transfer, uploads, .. } => {
                assert!(!self.uploads.iter().any(|(id, _)| *id == transfer), "never twice");
                self.uploads.extend(uploads.into_iter().map(|upload| (transfer.clone(), upload)));
                vec![]
            }
            RelayStep::HandOverDownloads { transfer, downloads, .. } => {
                assert!(!self.downloads.iter().any(|(id, _)| *id == transfer), "never twice");
                self.downloads.extend(downloads.into_iter().map(|download| (transfer.clone(), download)));
                vec![]
            }
            RelayStep::TakeBack { transfer } => {
                self.uploads.retain(|(id, _)| *id != transfer);
                self.downloads.retain(|(id, _)| *id != transfer);
                vec![]
            }
            step => {
                self.told.push(step);
                vec![]
            }
        }
    }
}
impl Drop for Visit<'_> {
    fn drop(&mut self) {
        self.connection.close();
    }
}
/// A short connection to the owner's own relay. If the devices changed, there's another one.
pub fn sync(device: &Device, relay: &TestRelay) -> Vec<RelayStep> {
    let mut told = vec![];
    loop {
        told.extend(Visit::home(device, relay).run());
        if !matches!(told.last(), Some(RelayStep::Save { .. })) {
            return told;
        }
    }
}
/// Short connections to another person's relay, which has to be due. While something changes, files can
/// be at more than one drop.
pub fn visit(device: &Device, relay: &TestRelay) -> Vec<RelayStep> {
    visit_later(device, relay, 0)
}
pub fn visit_later(device: &Device, relay: &TestRelay, seconds: u64) -> Vec<RelayStep> {
    let mut places = device.transfers.relays_to_ask(&device.app.identity(), now() + seconds).unwrap();
    places.retain(|place| format!("https://{}", place.relay) == relay.address);
    assert!(!places.is_empty());
    places.into_iter().flat_map(|place| Visit::at(device, relay, place).run()).collect()
}
/// The same, with a relay that changes what it says.
pub fn visit_with(device: &Device, relay: &TestRelay, lie: Lie<'_>) {
    for place in device.transfers.relays_to_ask(&device.app.identity(), now()).unwrap() {
        let mut away = Visit::at(device, relay, place);
        away.lie = Some(lie);
        assert!(away.run_for(usize::MAX));
    }
}
pub fn change(app: &App, change: &PendingChange) {
    change.finish(&app.store, sign(app.first_key, change)).unwrap();
}
/// The owner starts to use this relay on their first device.
pub fn use_relay(app: &App, relay: &TestRelay) {
    let code = relay.invite(app.first_key);
    let (status, body) = relay.ask(&code.registration(&app.identity(), signer(app)).unwrap());
    assert_eq!(registration_problem(status, &body), None);
    change(app, &code.use_relay(&app.identity(), 200).unwrap());
}
/// Ana and Sam, who added each other when they had these relays.
pub fn friends_at(test: &str, anas: Option<&TestRelay>, sams: Option<&TestRelay>) -> [Device; 2] {
    let tests = [format!("{test}-ana"), format!("{test}-sam")];
    let (mut ana, mut sam) = (somebody(&tests[0], 1, "Ana"), somebody(&tests[1], 11, "Sam"));
    for (app, relay) in [(&ana, anas), (&sam, sams)] {
        if let Some(relay) = relay {
            use_relay(app, relay);
        }
    }
    add(&mut ana, &mut sam, false);
    [Device::new(ana, &tests[0]), Device::new(sam, &tests[1])]
}
/// Ana, and Sam with a relay that knows about her.
fn sam_at_home(test: &str) -> (TestRelay, [Device; 2]) {
    let relay = TestRelay::named(&format!("far-{test}"), "sams");
    let friends = friends_at(test, None, Some(&relay));
    sync(&friends[1], &relay);
    (relay, friends)
}
pub const WAITING: [TransferStatus; 1] = [TransferStatus::Waiting];
pub const DELIVERED: [TransferStatus; 1] = [TransferStatus::Delivered];
const TRANSFERS: RelayStep = RelayStep::TransfersChanged;

#[test]
fn a_file_goes_through_the_relay_of_whoever_gets_it() {
    for has_own in [true, false] {
        let test = format!("through-{has_own}");
        let (anas, sams) = (TestRelay::named(&format!("far-{test}-ana"), "anas"), TestRelay::named(&format!("far-{test}"), "sams"));
        let [ana, sam] = friends_at(&test, has_own.then_some(&anas), Some(&sams));
        assert_eq!(people(&ana.app).people[0].relay.as_deref(), Some("sams.example"));
        assert_eq!(people(&sam.app).people[0].relay.as_deref(), has_own.then_some("anas.example"));
        sync(&sam, &sams);
        assert_eq!((sams.count("drop_box"), sams.count("note"), sams.count("people")), (1, 1, 1));
        if has_own {
            sync(&ana, &anas);
        }
        anas.take_asked();
        sams.take_asked();

        let content: Vec<u8> = (0..300_000).map(|n| (n % 251) as u8).collect();
        let sent = ana.send(&sam, "Lake.heic", &content).unwrap();
        let told = visit(&ana, &sams);
        assert!(told.contains(&RelayStep::Connected) && told.contains(&TRANSFERS) && !told.contains(&RelayStep::Done));
        assert_eq!((ana.statuses(), ana.list()[0].relay_copy, ana.list()[0].refusal), (WAITING.into(), RelayCopy::Everything, None));
        assert!(sams.take_asked().iter().all(|(asked, status)| asked.starts_with("Bound-Drop ") && *status < 300));

        let told = sync(&sam, &sams);
        assert!(told.contains(&TRANSFERS));
        let [info] = sam.list().try_into().unwrap();
        assert_eq!((info.person, info.name.as_str(), info.size, info.is_taken), (Some(ana.id()), "Lake.heic", 300_000, false));
        assert_eq!((info.status, info.thumbnail), (TransferStatus::Waiting, None), "whatever this device saves by itself");
        assert_eq!(std::fs::read(info.preview.unwrap()).unwrap(), b"small");
        assert!(sam.inbox().is_empty());
        sam.accept();
        sync(&sam, &sams);
        assert_eq!((sam.statuses(), sam.inbox()), (DELIVERED.into(), vec![("Lake.heic".into(), content)]));

        let told = visit(&ana, &sams);
        assert_eq!((ana.statuses(), ana.list()[0].relay_copy), (DELIVERED.into(), RelayCopy::Over));
        assert_eq!(told.iter().filter(|step| **step == RelayStep::Done).count(), 1);
        assert_eq!(ana.list()[0].id, sent.id);
        assert!(anas.take_asked().is_empty(), "the sender's own relay has no part in it");
        assert!(sam.one_time(&ana) < 40, "the key was used once and is gone");
    }
}

#[test]
fn a_no_reaches_the_sender_and_a_saved_file_is_not_offered_again() {
    let (relay, [ana, sam]) = sam_at_home("no");
    ana.send(&sam, "No.txt", b"no").unwrap();
    visit(&ana, &relay);
    sync(&sam, &relay);
    sam.decline();
    sync(&sam, &relay);
    visit(&ana, &relay);
    assert_eq!((ana.statuses(), sam.statuses()), (vec![TransferStatus::Declined], vec![TransferStatus::Declined]));
    sync(&sam, &relay);
    assert!(sam.inbox().is_empty() && sam.list().len() == 1);
}

/// After every possible number of requests, one more each time.
#[test]
fn connections_that_keep_dropping_lose_and_double_nothing() {
    let relay = TestRelay::named("far-dropping", "sams");
    let [ana, sam] = friends_at("dropping", None, Some(&relay));
    let content = vec![7; CHUNK_BYTES as usize + 5];
    for messages in 1.. {
        if Visit::home(&sam, &relay).run_for(messages) {
            break;
        }
        assert!(messages < 50);
    }
    ana.send(&sam, "Big.bin", &content).unwrap();
    let mut messages = 0;
    while ana.statuses() == WAITING {
        messages += 1;
        assert!(messages < 100, "{:?}", (ana.list(), sam.list()));
        if let Some(mut away) = Visit::away(&ana, &relay) {
            away.run_for(messages);
        }
        Visit::home(&sam, &relay).run_for(messages);
        if sam.statuses() == WAITING {
            sam.accept();
        }
    }
    assert_eq!((ana.statuses(), sam.statuses()), (DELIVERED.into(), DELIVERED.into()));
    assert_eq!(sam.inbox(), [("Big.bin".into(), content)]);
}

/// Whoever's system sends a request twice hears only that the second one came before. Nothing gets lost by
/// that, and nobody has to do anything.
#[test]
fn requests_that_come_twice_lose_and_double_nothing() {
    let [once, twice] = [false, true].map(send_and_cancel);
    assert_eq!(once, twice);
}

/// Sends a file that arrives and one that's cancelled. Returns how many records the relay has after each.
fn send_and_cancel(comes_twice: bool) -> Vec<[u32; 6]> {
    let test = format!("twice-{comes_twice}");
    let relay = TestRelay::named(&format!("far-{test}"), "sams");
    relay.repeats.replace(comes_twice.then(|| [].into()));
    let [ana, sam] = friends_at(&test, None, Some(&relay));
    let records = || ["identity", "drop_box", "note", "people", "transfer", "part"].map(|table| relay.count(table));
    let ended = RelayStep::Ended { problem: RelayProblem::Offline };
    let until = |is_over: &dyn Fn() -> bool| {
        let mut later = 0;
        loop {
            let told = sync(&sam, &relay);
            if let Some(away) = Visit::due(&ana, &relay, now() + later) {
                away.run();
            }
            if is_over() && !told.contains(&ended) {
                break;
            }
            later += 60;
            assert!(later < 6000, "{:?}", (ana.list(), sam.list()));
        }
    };
    until(&|| relay.count("note") == 2);
    // A note from each side.
    let mut after = vec![records()];
    assert_eq!(after[0], [1, 1, 2, 1, 0, 0]);

    ana.send(&sam, "Yes.txt", b"yes").unwrap();
    until(&|| sam.statuses() == WAITING);
    sam.accept();
    until(&|| ana.statuses() == DELIVERED);
    assert_eq!((sam.statuses(), sam.inbox()), (DELIVERED.into(), vec![("Yes.txt".into(), b"yes".into())]));
    after.push(records());

    let other = ana.send(&sam, "Cancelled.txt", b"no").unwrap();
    until(&|| sam.list().len() == 2);
    ana.transfers.cancel(other.id).unwrap();
    until(&|| ana.list()[0].relay_copy == RelayCopy::Over && relay.parts() == 0);
    sam.accept();
    until(&|| true);
    assert_eq!(sam.inbox().len(), 1);
    after.push(records());

    let asked = relay.take_asked();
    for method in ["Bound-Request GET", "Bound-Request PUT", "Bound-Request POST", "Bound-Drop GET", "Bound-Drop PUT", "Bound-Drop DELETE"] {
        let is_refused = asked.iter().any(|(asked, status)| asked.starts_with(method) && *status == 401);
        // Whoever the relay doesn't know yet is refused anyway, and asks with GET first.
        assert!(is_refused == comes_twice || method.ends_with("GET"), "{method}: {asked:?}");
    }
    after
}

/// Which device of the owner did what with their first file, as this one knows.
fn elsewhere(device: &Device) -> Option<(Vec<u8>, ElsewhereState)> {
    device.list()[0].elsewhere.clone().map(|elsewhere| (elsewhere.device, elsewhere.state))
}
fn device_id(device: &Device) -> Vec<u8> {
    DeviceId::of(&public(device.app.first_key)).0.into()
}
/// Ana, and Sam with a phone, a Mac and a relay. Everybody has heard of everybody.
pub fn sams_devices(test: &str) -> (TestRelay, [Device; 3]) {
    let (relay, [ana, mut phone]) = sam_at_home(test);
    let mac = with_another(&format!("{test}-mac"), 14, &mut phone);
    sync(&phone, &relay);
    sync(&mac, &relay);
    visit(&ana, &relay);
    (relay, [ana, phone, mac])
}
impl Visit<'_> {
    /// Goes on until this step is next.
    pub fn run_until(&mut self, is_it: impl Fn(&RelayStep) -> bool) {
        while !self.waiting.first().is_some_and(&is_it) {
            let step = self.waiting.remove(0);
            let more = self.carry_out(step);
            self.waiting.extend(more);
        }
    }
}

#[test]
fn only_one_of_two_devices_that_accept_gets_the_file() {
    let (relay, [ana, phone, mac]) = sams_devices("both");
    ana.send(&phone, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    for device in [&phone, &mac] {
        sync(device, &relay);
        assert_eq!(device.statuses(), WAITING);
        device.accept();
    }
    let mut at_phone = Visit::home(&phone, &relay);
    at_phone.run_until(|step| matches!(step, RelayStep::Download { .. }));
    sync(&mac, &relay);
    assert_eq!((mac.inbox(), mac.list()[0].status), (vec![], TransferStatus::Accepted));
    assert_eq!(elsewhere(&mac), None, "the connection that said so is over");
    let mut at_mac = Visit::home(&mac, &relay);
    at_mac.run_for(usize::MAX);
    assert_eq!(elsewhere(&mac), Some((device_id(&phone), ElsewhereState::Saving)));

    // The phone is gone, and after a while its turn is over.
    drop(at_phone);
    relay.records().execute("UPDATE transfer SET claimed_until = 1", []).unwrap();
    // It asks again, without waiting for something new.
    at_mac.waiting = at_mac.connection.start();
    assert!(at_mac.run_for(usize::MAX));
    drop(at_mac);
    assert_eq!((mac.inbox().len(), mac.statuses()), (1, DELIVERED.into()));
    sync(&phone, &relay);
    assert_eq!((phone.inbox().len(), phone.statuses()), (0, vec![TransferStatus::Cancelled]));
    assert_eq!(elsewhere(&phone), Some((device_id(&mac), ElsewhereState::Saved)));
    visit(&ana, &relay);
    assert_eq!(ana.statuses(), DELIVERED);
}

#[test]
fn a_no_of_one_device_counts_only_while_no_other_has_the_file() {
    let (relay, [ana, phone, mac]) = sams_devices("one-no");
    ana.send(&phone, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    sync(&phone, &relay);
    sync(&mac, &relay);
    mac.accept();
    let mut at_mac = Visit::home(&mac, &relay);
    at_mac.run_until(|step| matches!(step, RelayStep::Download { .. }));
    phone.decline();
    sync(&phone, &relay);
    visit(&ana, &relay);
    assert_eq!(ana.statuses(), WAITING);
    at_mac.run_for(usize::MAX);
    assert_eq!(mac.inbox().len(), 1);
    visit(&ana, &relay);
    assert_eq!(ana.statuses(), DELIVERED);

    ana.send(&phone, "Two.txt", b"two").unwrap();
    visit(&ana, &relay);
    sync(&phone, &relay);
    sync(&mac, &relay);
    phone.decline();
    sync(&phone, &relay);
    sync(&mac, &relay);
    assert_eq!(mac.list()[0].status, TransferStatus::Cancelled);
    assert_eq!(elsewhere(&mac), Some((device_id(&phone), ElsewhereState::Declined)));
    visit(&ana, &relay);
    assert_eq!(ana.list()[0].status, TransferStatus::Declined);
}

/// Two devices of one owner meet at home, and go on until they're quiet.
struct Home {
    sides: [Arc<NearbyConnection>; 2],
    waiting: [Vec<NearbyStep>; 2],
}
impl Home {
    fn new(one: &Device, two: &Device) -> Self {
        let secret = one.app.identity().recognize(&two.advertised(now()).0, now()).unwrap();
        let from = NearbyConnection::connecting(&one.app.identity(), one.signer(), secret, one.transfers.clone()).unwrap();
        let to = NearbyConnection::accepting(&two.app.identity(), two.signer(), two.transfers.clone(), Some(two.near())).unwrap();
        let waiting = [from.opened(), to.opened()];
        let mut new = Self { sides: [from, to], waiting };
        new.run([one, two]);
        new
    }
    fn run(&mut self, devices: [&Device; 2]) {
        while let Some(from) = self.waiting.iter().position(|steps| !steps.is_empty()) {
            let (side, device) = (&self.sides[from], devices[from]);
            let more = match self.waiting[from].remove(0) {
                NearbyStep::Send { bytes } => {
                    let more = self.sides[1 - from].received(&bytes);
                    self.waiting[1 - from].extend(more);
                    continue;
                }
                NearbyStep::Ready { .. } | NearbyStep::PeopleArrived => {
                    let steps = side.exchange_people(&device.app.store, &device.app.identity()).unwrap();
                    [steps, side.update_transfers().unwrap()].concat()
                }
                NearbyStep::Close => panic!(),
                _ => vec![],
            };
            self.waiting[from].extend(more);
        }
    }
    fn update(&mut self, devices: [&Device; 2]) {
        for (side, waiting) in self.sides.iter().zip(&mut self.waiting) {
            waiting.extend(side.update_transfers().unwrap());
        }
        self.run(devices);
    }
}

/// Without a relay, the owner's devices tell each other.
#[test]
fn own_devices_nearby_say_what_became_of_a_file() {
    let [ana, mut phone] = friends("settled");
    let mac = with_another("settled-mac", 14, &mut phone);
    link(&ana, &mac);
    let (at_home, with_mac) = ([&phone, &mac], [&ana, &mac]);
    ana.send(&phone, "One.txt", &[1; CHUNK_BYTES as usize + 1]).unwrap();
    let (mut home, mut to_mac) = (Home::new(&phone, &mac), link(&ana, &mac));
    link(&ana, &phone);
    mac.accept();
    to_mac.waiting[1].extend(to_mac.sides[1].update_transfers().unwrap());
    assert!(!to_mac.run_for(with_mac, 2));
    home.update(at_home);
    assert_eq!((phone.statuses(), elsewhere(&phone)), (WAITING.into(), Some((device_id(&mac), ElsewhereState::Saving))));
    to_mac.run(with_mac);
    home.update(at_home);
    assert_eq!(phone.statuses(), [TransferStatus::Cancelled]);
    assert_eq!(elsewhere(&phone), Some((device_id(&mac), ElsewhereState::Saved)));
    assert_eq!(elsewhere(&mac), None);
}

/// Ana's file waits at the relay while Sam's phone is near her.
#[test]
fn a_file_is_not_given_directly_and_through_the_relay() {
    let (relay, [ana, phone, mac]) = sams_devices("twice");
    let with_phone = [&ana, &phone];
    for is_claimed in [true, false] {
        ana.send(&phone, "One.txt", b"one").unwrap();
        visit(&ana, &relay);
        sync(&mac, &relay);
        let mut near = link(&ana, &phone);
        let mut at_mac = Visit::home(&mac, &relay);
        if is_claimed {
            mac.accept();
            at_mac.run_until(|step| matches!(step, RelayStep::Download { .. }));
        }
        phone.accept();
        near.update(with_phone);
        assert!(near.told[0].contains(&NearbyStep::AskTheirRelay { person: phone.id() }));
        assert_eq!(phone.inbox().len(), 0);
        visit(&ana, &relay);
        near.tick(with_phone);
        assert_eq!((phone.list()[0].is_taken, phone.inbox().len()), (is_claimed, usize::from(!is_claimed)));
        if is_claimed {
            assert!(at_mac.run_for(usize::MAX));
            assert_eq!(mac.inbox().len(), 1);
            sync(&phone, &relay);
        }
        visit(&ana, &relay);
        assert_eq!((ana.list()[0].status, ana.list()[0].relay_copy), (TransferStatus::Delivered, RelayCopy::Over));
        sync(&mac, &relay);
        assert_eq!(mac.inbox().len(), 1, "the relay hasn't got it any more");
    }
}

#[test]
fn a_relay_that_does_not_answer_keeps_nobody_waiting_for_long() {
    let (relay, [ana, sam]) = sam_at_home("silent");
    ana.send(&sam, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    let mut near = link(&ana, &sam);
    sam.accept();
    near.update([&ana, &sam]);
    near.tick([&ana, &sam]);
    assert!(sam.inbox().is_empty());
    std::thread::sleep(Duration::from_secs(5));
    near.tick([&ana, &sam]);
    assert_eq!((ana.statuses(), sam.inbox().len()), (DELIVERED.into(), 1));
}

/// With the other person near, the relay gets a file only if it isn't accepted soon.
#[test]
fn a_file_for_somebody_near_goes_directly_first() {
    let (relay, [ana, sam]) = sam_at_home("near");
    ana.send(&sam, "One.txt", b"one").unwrap();
    let mut away = Visit::away(&ana, &relay).unwrap();
    away.nearby = vec![sam.id()];
    assert!(away.run_for(usize::MAX));
    assert_eq!((relay.count("transfer"), ana.list()[0].relay_copy), (0, RelayCopy::Nothing));
    // Sam left.
    away.nearby.clear();
    away.update();
    assert_eq!((relay.count("transfer"), ana.list()[0].relay_copy), (1, RelayCopy::Everything));
}

#[test]
fn without_a_relay_on_the_other_side_a_file_waits_here() {
    let anas = TestRelay::named("far-later-ana", "anas");
    let sams = TestRelay::named("far-later", "sams");
    let [ana, sam] = friends_at("later", Some(&anas), None);
    assert_eq!(people(&ana.app).people[0].relay, None, "so the app can say it before sending");
    sync(&ana, &anas);
    ana.send(&sam, "One.txt", b"one").unwrap();
    assert!(Visit::away(&ana, &sams).is_none());
    sync(&ana, &anas);
    assert_eq!((ana.statuses(), ana.list()[0].relay_copy, ana.list()[0].refusal), (WAITING.into(), RelayCopy::Nothing, None));
    assert_eq!(anas.count("transfer"), 0);

    // Sam sets one up. Ana hears of it through hers.
    use_relay(&sam.app, &sams);
    sync(&sam, &sams);
    visit(&sam, &anas);
    assert!(sync(&ana, &anas).contains(&RelayStep::PeopleChanged));
    assert_eq!(people(&ana.app).people[0].relay.as_deref(), Some("sams.example"));
    visit(&ana, &sams);
    sync(&sam, &sams);
    sam.accept();
    sync(&sam, &sams);
    assert_eq!(sam.inbox().len(), 1);
}

/// Ana sends right after adding Sam, whose phone hasn't told his relay about her yet.
#[test]
fn a_relay_that_has_not_heard_of_somebody_is_asked_again_soon() {
    let relay = TestRelay::named("far-new", "sams");
    let [ana, sam] = friends_at("new", None, Some(&relay));
    ana.send(&sam, "One.txt", b"one").unwrap();
    let mut later = now();
    for pause in [10, 40, 160, 600, 600] {
        let place = ana.transfers.relays_to_ask(&ana.app.identity(), later).unwrap().remove(0);
        assert!(Visit::at(&ana, &relay, place).run() == [RelayStep::Ended { problem: RelayProblem::Refused }]);
        later = now() + pause;
        assert!(Visit::due(&ana, &relay, later - 3).is_none());
        // The clock goes on while this runs.
        later += 1;
    }
    sync(&sam, &relay);
    let place = ana.transfers.relays_to_ask(&ana.app.identity(), later).unwrap().remove(0);
    Visit::at(&ana, &relay, place).run();
    sync(&sam, &relay);
    assert_eq!(sam.statuses(), WAITING);
}

/// Without a file it's asked soon too, because the keys of Sam's other devices are there.
#[test]
fn a_new_persons_relay_is_asked_a_few_times_without_a_file() {
    let relay = TestRelay::named("far-early", "sams");
    let [ana, _sam] = friends_at("early", None, Some(&relay));
    let mut later = now();
    for pause in [10, 40, 160, 60 * 60] {
        let place = ana.transfers.relays_to_ask(&ana.app.identity(), later).unwrap().remove(0);
        assert!(Visit::at(&ana, &relay, place).run() == [RelayStep::Ended { problem: RelayProblem::Refused }]);
        later = now() + pause;
        assert!(Visit::due(&ana, &relay, later - 3).is_none());
        later += 1;
    }
}

#[test]
fn a_relay_is_only_asked_when_there_is_a_reason() {
    let (relay, [ana, sam]) = sam_at_home("reason");
    const HOUR: u64 = 60 * 60;
    let is_due = |hours| Visit::due(&ana, &relay, now() + hours * HOUR).is_some();
    // It can't be reached.
    let offline = Visit::away(&ana, &relay).unwrap();
    let Some(RelayStep::Ask { request }) = offline.waiting.first() else { panic!() };
    assert!(offline.connection.failed(request.number) == [RelayStep::Ended { problem: RelayProblem::Offline }]);
    assert!(!is_due(0) && is_due(2));
    // Creating a connection counts as trying, so this isn't the moment for the others.
    let place = ana.transfers.relays_to_ask(&ana.app.identity(), now() + 2 * HOUR).unwrap().remove(0);
    let told = Visit::at(&ana, &relay, place.clone()).run();
    assert!(told == [RelayStep::Connected, RelayStep::PeopleChanged, RelayStep::Done], "{}", told.len());
    assert!(!is_due(0) && !is_due(23) && is_due(25));

    // A file is a reason, for as long as something can become of it.
    ana.send(&sam, "One.txt", b"one").unwrap();
    assert!(is_due(0));
    let mut away = Visit::away(&ana, &relay).unwrap();
    assert!(away.run_for(usize::MAX) && away.held.is_some());
    assert!(is_due(0));
    sync(&sam, &relay);
    sam.decline();
    sync(&sam, &relay);
    away.wake();
    assert!(away.told.contains(&RelayStep::Done));
    assert!(!is_due(0) && is_due(25));

    let mut wrong = place;
    wrong.relay = "other.example".into();
    let connect = |place| RelayConnection::to_person(&ana.app.identity(), ana.signer(), place, ana.transfers.clone()).err();
    assert_eq!(connect(wrong), Some(BoundError::Changed));
}

#[test]
fn a_file_can_be_cancelled_until_somebody_gets_it() {
    let (relay, [ana, sam]) = sam_at_home("cancel");
    ana.send(&sam, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    sync(&sam, &relay);
    ana.transfers.cancel(ana.list()[0].id.clone()).unwrap();
    let told = visit(&ana, &relay);
    assert!(!told.iter().any(|step| matches!(step, RelayStep::TooLate { .. })));
    assert_eq!((ana.list()[0].relay_copy, relay.parts()), (RelayCopy::Over, 0));
    sync(&sam, &relay);
    sam.accept();
    sync(&sam, &relay);
    assert!(sam.inbox().is_empty());

    let sent = ana.send(&sam, "Two.txt", b"two").unwrap().id;
    visit(&ana, &relay);
    sync(&sam, &relay);
    sam.accept();
    let mut at_sam = Visit::home(&sam, &relay);
    at_sam.run_until(|step| matches!(step, RelayStep::Download { .. }));
    ana.transfers.cancel(sent.clone()).unwrap();
    let told = visit(&ana, &relay);
    assert_eq!(told.iter().filter(|step| **step == RelayStep::TooLate { transfer: sent.clone() }).count(), 1);
    assert!(at_sam.run_for(usize::MAX));
    visit(&ana, &relay);
    assert_eq!((ana.list()[0].status, sam.inbox().len()), (TransferStatus::Delivered, 1));
}

#[test]
fn a_file_that_does_not_fit_waits_here_and_the_app_knows_why() {
    let (relay, [ana, sam]) = sam_at_home("small");
    let refused = |device: &Device| device.list()[0].refusal;
    let told_of = |told: &[RelayStep], refusal| {
        told.iter().filter(|step| matches!(step, RelayStep::NotTaken { refusal: other, .. } if *other == refusal)).count()
    };
    ana.send(&sam, "Large.bin", &vec![1; 4_500_000]).unwrap();
    let told = visit(&ana, &relay);
    assert_eq!((told_of(&told, RelayRefusal::TooLarge), refused(&ana), relay.count("transfer")), (1, Some(RelayRefusal::TooLarge), 0));
    assert!(told.contains(&RelayStep::Done) && Visit::away(&ana, &relay).is_none(), "nothing can become of it there");

    ana.send(&sam, "First.bin", &vec![1; 1_500_000]).unwrap();
    ana.send(&sam, "Second.bin", &vec![1; 1_500_000]).unwrap();
    let told = visit(&ana, &relay);
    assert_eq!((told_of(&told, RelayRefusal::Full), refused(&ana), relay.count("transfer")), (1, Some(RelayRefusal::Full), 1));
    // There's room again.
    sync(&sam, &relay);
    sam.accept();
    sync(&sam, &relay);
    visit(&ana, &relay);
    assert_eq!((refused(&ana), ana.list()[0].relay_copy), (None, RelayCopy::Everything));
}

#[test]
fn the_system_uploads_and_downloads_for_people_too() {
    let (relay, [ana, sam]) = sam_at_home("system");
    let sent = ana.send(&sam, "One.txt", b"one").unwrap().id;
    let mut away = Visit::away(&ana, &relay).unwrap();
    away.connection.use_system_uploads(vec![]);
    assert!(away.connection.update_transfers(vec![]).is_empty(), "Ana's note comes first");
    assert!(away.run_for(usize::MAX));
    assert_eq!((away.uploads.len(), relay.count("transfer")), (2, 0));
    let mut system = std::mem::take(&mut away.uploads);
    drop(away);

    // The app is closed while the first part goes, and open again for the other.
    assert_eq!(relay.upload(&system.remove(0).1).0, 202);
    let mut away = Visit::away(&ana, &relay).unwrap();
    away.connection.use_system_uploads(vec![sent.clone()]);
    assert!(away.run_for(usize::MAX) && away.uploads.is_empty());
    let (status, body) = relay.upload(&system[0].1);
    let steps = away.connection.system_finished(sent.clone(), 1, Some(status), &body, 0);
    away.waiting.extend(steps);
    assert!(away.run_for(usize::MAX));
    assert_eq!(ana.list()[0].relay_copy, RelayCopy::Everything);
    drop(away);

    // A process that shows a notification knows only the transfer.
    let mut small = Visit::home(&sam, &relay);
    small.connection.use_system_downloads(vec![]);
    small.waiting = small.connection.start_with(sent.clone());
    assert!(small.run_for(usize::MAX));
    drop(small);
    assert_eq!(sam.statuses(), WAITING);

    sam.accept();
    let mut at_home = Visit::home(&sam, &relay);
    at_home.connection.use_system_downloads(vec![]);
    assert!(at_home.run_for(usize::MAX));
    let [(id, download)] = std::mem::take(&mut at_home.downloads).try_into().unwrap_or_else(|_| panic!());
    let (status, part) = relay.fetch(&download);
    std::fs::write(&download.path, part).unwrap();
    let steps = at_home.connection.system_downloaded(id, download.part, Some(status), 0);
    at_home.waiting.extend(steps);
    assert!(at_home.run_for(usize::MAX));
    assert_eq!(sam.inbox(), [("One.txt".into(), b"one".to_vec())]);
    visit(&ana, &relay);
    assert_eq!(ana.statuses(), DELIVERED);
}

/// The Mac was only ever at the relay after it was added.
#[test]
fn own_devices_share_people_through_their_relay() {
    let (relay, [_ana, mut phone]) = sam_at_home("list");
    let mut mac = Device::new(another("list-mac", 14, &mut phone.app), "list-mac");
    mac.app.now = now();
    assert_eq!(names(&mac.app), [""; 0]);
    sync(&phone, &relay);
    assert!(sync(&mac, &relay).contains(&RelayStep::PeopleChanged));
    assert_eq!(names(&mac.app), ["Ana"]);
    assert_eq!(relay.count("drop_box"), 1, "both use the same");
    sync(&phone, &relay);
    relay.take_asked();
    sync(&phone, &relay);
    sync(&mac, &relay);
    let asked = relay.take_asked();
    assert!(!asked.iter().any(|(asked, _)| asked.contains(" PUT ")), "nothing is new: {asked:?}");

    // Both changed something, and the phone is faster.
    let id = people(&phone.app).people[0].id.clone();
    phone.app.identity().rename_person(&phone.app.store, phone.signer(), id.clone(), Some("Annie".into())).unwrap();
    let mut kim = somebody("list-kim", 21, "Kim");
    add(&mut mac.app, &mut kim, false);
    let mut at_mac = Visit::home(&mac, &relay);
    at_mac.run_until(|step| matches!(step, RelayStep::Ask { request } if request.method == "PUT" && request.url.ends_with("/v2/people")));
    sync(&phone, &relay);
    assert!(at_mac.run_for(usize::MAX));
    drop(at_mac);
    assert!(relay.take_asked().contains(&("Bound-Request PUT /v2/people".into(), 409)));
    sync(&phone, &relay);
    for device in [&phone, &mac] {
        let mut names = names(&device.app);
        names.sort();
        assert_eq!(names, ["Annie", "Kim"]);
    }
    assert_eq!(relay.count("drop_box"), 2);

    phone.app.identity().remove_person(&phone.app.store, phone.signer(), id).unwrap();
    sync(&phone, &relay);
    assert!(sync(&mac, &relay).contains(&RelayStep::PeopleChanged));
    assert_eq!(names(&mac.app), ["Kim"]);
    assert_eq!(relay.count("drop_box WHERE deleted_at IS NULL"), 1);
}

#[test]
fn whoever_was_removed_hears_that_their_file_is_no_longer_wanted() {
    let (relay, [ana, sam]) = sam_at_home("gone");
    let sent = ana.send(&sam, "One.txt", b"one").unwrap().id;
    visit(&ana, &relay);
    sam.app.identity().remove_person(&sam.app.store, sam.signer(), ana.id()).unwrap();
    sync(&sam, &relay);
    assert!(sam.list().is_empty());
    let told = visit(&ana, &relay);
    assert!(told.contains(&RelayStep::NotTaken { transfer: sent, refusal: RelayRefusal::Gone }));
    assert!(told.last() == Some(&RelayStep::Done));
    assert_eq!((ana.statuses(), ana.list()[0].refusal), (WAITING.into(), Some(RelayRefusal::Gone)));
    ana.send(&sam, "Two.txt", b"two").unwrap();
    for later in [0, 24 * 60 * 60 * 3] {
        assert!(Visit::due(&ana, &relay, now() + later).is_none(), "it isn't asked again");
    }
    // Files that the owner gave up on can go.
    for file in ana.list() {
        ana.transfers.cancel(file.id.clone()).unwrap();
        ana.transfers.forget(file.id, true).unwrap();
    }
}

#[test]
fn a_device_that_the_recipient_removed_gets_nothing_more() {
    let (relay, [ana, mut phone, mac]) = sams_devices("their-removal");
    ana.send(&phone, "Before.txt", b"before").unwrap();
    visit(&ana, &relay);
    sync(&mac, &relay);
    assert_eq!(mac.statuses(), WAITING);
    remove(&mut phone, &mac);
    sync(&phone, &relay);
    mac.accept();
    assert!(Visit::home(&mac, &relay).run() == [RelayStep::Ended { problem: RelayProblem::Refused }]);
    assert!(mac.inbox().is_empty());

    assert!(visit(&ana, &relay).contains(&RelayStep::PeopleChanged));
    assert_eq!(people(&ana.app).people[0].devices, 1);
    let after = ana.send(&phone, "After.txt", b"after").unwrap().id;
    let offer = ana.data().offer(Direction::Sending, TransferId(after.try_into().unwrap())).unwrap().unwrap();
    assert_eq!(decode_person_offer(&offer).unwrap().keys.len(), 1);
    for _ in 0..2 {
        visit(&ana, &relay);
        sync(&phone, &relay);
        for file in phone.list().into_iter().filter(|file| file.status == TransferStatus::Waiting) {
            phone.transfers.accept(file.id).unwrap();
        }
    }
    sync(&phone, &relay);
    assert_eq!(phone.inbox().len(), 2, "what was sent before arrives as well");
}

#[test]
fn a_file_of_a_device_that_the_sender_removed_is_not_shown() {
    let (relay, [mut ana, sam]) = sam_at_home("own-removal");
    let mac = with_another("own-removal-mac", 4, &mut ana);
    mac.send(&sam, "One.txt", b"one").unwrap();
    visit(&mac, &relay);
    sync(&sam, &relay);
    assert_eq!((sam.statuses(), sam.list()[0].device.clone()), (WAITING.into(), device_id(&mac)));
    mac.send(&sam, "Two.txt", b"two").unwrap();
    visit(&mac, &relay);

    remove(&mut ana, &mac);
    visit_later(&ana, &relay, 25 * 60 * 60);
    let told = sync(&sam, &relay);
    assert!(told.contains(&RelayStep::PeopleChanged) && told.contains(&TRANSFERS));
    assert!(sam.list().is_empty(), "neither what was here nor what's new: {:?}", sam.list());
    assert_eq!(people(&sam.app).people[0].devices, 1);
    // The phone still can.
    ana.send(&sam, "Three.txt", b"three").unwrap();
    visit(&ana, &relay);
    sync(&sam, &relay);
    assert_eq!(sam.list().into_iter().map(|file| file.name).collect::<Vec<_>>(), ["Three.txt"]);
}

/// Sam's relay hides that Ana's new Mac left a note.
#[test]
fn a_file_from_an_unknown_device_waits_for_its_note() {
    let (relay, [mut ana, sam]) = sam_at_home("unknown");
    let mac = with_another("unknown-mac", 4, &mut ana);
    mac.send(&sam, "One.txt", b"one").unwrap();
    visit(&mac, &relay);
    let hide = |_: &RelayRequest, (status, body): Answer| match bound_wire::decode_inbox(&body) {
        Ok((inbox, people, any)) => (status, bound_wire::encode_inbox(&inbox, &bound_wire::PeopleInbox { notes: vec![], ..people }, &any)),
        Err(_) => (status, body),
    };
    let mut at_home = Visit::home(&sam, &relay);
    at_home.lie = Some(&hide);
    assert!(at_home.run_for(usize::MAX));
    drop(at_home);
    assert!(sam.list().is_empty() && relay.count("transfer WHERE ended_at IS NULL") == 1);
    sync(&sam, &relay);
    assert_eq!(sam.statuses(), WAITING);
}

#[test]
fn a_relay_that_lies_about_a_file_changes_nothing() {
    let (relay, [ana, sam]) = sam_at_home("lies");
    ana.send(&sam, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    for (answer, problem) in [
        ((200, b"<html>".to_vec()), RelayProblem::Damaged),
        ((302, vec![]), RelayProblem::Damaged),
        ((503, vec![]), RelayProblem::Offline),
        ((401, b"unauthorized".to_vec()), RelayProblem::Refused),
    ] {
        let lie = |_: &RelayRequest, _: Answer| answer.clone();
        let mut away = Visit::away(&ana, &relay).unwrap();
        away.lie = Some(&lie);
        assert!(away.run_for(usize::MAX));
        assert!(away.told == [RelayStep::Ended { problem }]);
    }
    assert!(Visit::away(&ana, &relay).is_none(), "refused, so it's left alone for a while");

    // Sam's devices never answered.
    for said in [bound_wire::RelayStatus::Answered(vec![1; 200]), bound_wire::RelayStatus::Answered(vec![])] {
        let lie = |request: &RelayRequest, answer: Answer| {
            if request.url.ends_with("/status") { (200, bound_wire::encode_relay_status(&said)) } else { answer }
        };
        visit_later(&ana, &relay, 11 * 60);
        let mut away = Visit::away(&ana, &relay).unwrap();
        away.lie = Some(&lie);
        assert!(away.run_for(usize::MAX));
        drop(away);
        assert_eq!((ana.list()[0].status, ana.list()[0].refusal), (TransferStatus::Waiting, Some(RelayRefusal::Gone)));
        ana.send(&sam, "Two.txt", b"two").unwrap();
    }
}

#[test]
fn a_relay_cannot_bring_anything_back() {
    let (relay, [ana, sam]) = sam_at_home("back");
    let read = |what: &str| relay.records().query_row(what, [], |row| row.get::<_, Vec<u8>>(0)).unwrap();
    let old = read("SELECT list FROM people");
    sam.app.identity().remove_person(&sam.app.store, sam.signer(), ana.id()).unwrap();
    sync(&sam, &relay);
    for list in [old, vec![7; 100]] {
        relay.records().execute("UPDATE people SET list = ?1, hash = ?2", (&list, bound_client::hash_of(&list))).unwrap();
        sync(&sam, &relay);
        assert_eq!(names(&sam.app), [""; 0]);
        assert_ne!(read("SELECT list FROM people"), list, "it was replaced");
    }

    // An older note, and one that nobody can read.
    let (relay, [ana, sam]) = sam_at_home("back-note");
    ana.send(&sam, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    let old: Vec<u8> = relay.records().query_row("SELECT sealed FROM note WHERE is_owners = 0", [], |row| row.get(0)).unwrap();
    ana.app.identity().set_own_name(&ana.app.store, ana.signer(), "Anna".into()).unwrap();
    visit(&ana, &relay);
    sync(&sam, &relay);
    assert_eq!(people(&sam.app).people[0].new_name.as_deref(), Some("Anna"));
    for note in [old, vec![7; 5000]] {
        let sql = "UPDATE note SET sealed = ?1, number = number + 100 WHERE is_owners = 0";
        relay.records().execute(sql, [note]).unwrap();
        relay.records().execute("UPDATE counter SET last = last + 200", []).unwrap();
        assert!(sync(&sam, &relay).contains(&RelayStep::Connected));
        assert_eq!(people(&sam.app).people[0].new_name.as_deref(), Some("Anna"));
    }
    assert_eq!(sam.statuses(), WAITING);
}

#[test]
fn a_relay_that_is_too_old_does_nothing_until_it_is_updated() {
    let mut relay = TestRelay::named("far-old", "sams");
    let [ana, sam] = friends_at("old", None, Some(&relay));
    sync(&sam, &relay);
    relay.is_old = true;
    let too_old = [RelayStep::Ended { problem: RelayProblem::TooOld }];
    assert!(sync(&sam, &relay) == too_old);
    ana.send(&sam, "One.txt", b"one").unwrap();
    relay.take_asked();
    assert!(visit(&ana, &relay) == too_old);
    assert_eq!((ana.statuses(), relay.take_asked().len()), (WAITING.into(), 1));
    assert!(Visit::away(&ana, &relay).is_none(), "it's left alone for a while");
    // Near each other, all works.
    let mut near = link(&ana, &sam);
    sam.accept();
    near.update([&ana, &sam]);
    assert_eq!(ana.statuses(), DELIVERED);

    // Sam updates the relay.
    relay.is_old = false;
    ana.send(&sam, "Two.txt", b"two").unwrap();
    assert!(sync(&sam, &relay).contains(&RelayStep::Connected));
    visit_later(&ana, &relay, 11 * 60);
    sync(&sam, &relay);
    assert_eq!(sam.list()[0].status, TransferStatus::Waiting);
}

#[test]
fn an_operator_can_turn_people_off() {
    let relay = TestRelay::named("far-nobody", "sams");
    let [ana, sam] = friends_at("nobody", None, Some(&relay));
    let told = sync(&sam, &relay);
    assert_eq!(told.iter().filter(|step| **step == RelayStep::PeopleOff).count(), 1);
    assert!(told.contains(&RelayStep::Connected));
    assert_eq!((relay.count("people"), relay.count("drop_box")), (1, 0), "own devices still share the list");
    ana.send(&sam, "One.txt", b"one").unwrap();
    assert!(visit(&ana, &relay) == [RelayStep::Ended { problem: RelayProblem::Refused }]);
}

/// A new phone that comes with Sam's words, and removes all others.
fn recover(relay: &TestRelay, words: &str, test: &str) -> App {
    recover_and_remove(relay, words, test, true)
}
/// The same, but the others may stay.
fn recover_and_remove(relay: &TestRelay, words: &str, test: &str, removes: bool) -> App {
    let recovery = Recovery::start(words, "sams.example").unwrap();
    let found = loop {
        let (status, body) = relay.ask(&recovery.request(now()).unwrap());
        if let Some(found) = recovery.answered(status, &body).unwrap() {
            break found;
        }
    };
    let joining = found.join(keys(17), "New iPhone".into(), now(), signs(17)).unwrap();
    let mut app = App::new(17, store(test).0, joining.secrets.into_iter().map(|secret| secret.bytes).collect());
    change(&app, &joining.change);
    for lost in found.devices().into_iter().filter(|_| removes) {
        let removal = app.identity().remove_device(lost.id, now()).unwrap();
        app.secrets.push(removal.new_secret().unwrap().bytes);
        change(&app, &removal);
    }
    app
}
/// The owner confirms that these people stay.
fn approve(device: &Device) {
    let pending = device.app.identity().approve_people(&device.app.store, device.signer()).unwrap().unwrap();
    let signatures = pending.to_sign().iter().map(|bytes| sign_bytes(device.app.first_key, bytes)).collect();
    pending.finish(&device.app.store, signatures).unwrap();
}
fn checked(device: &Device, seen: &[&Device]) -> Result<(), BoundError> {
    device.app.identity().people_checked(&device.app.store, device.signer(), seen.iter().map(|person| person.id()).collect())
}

/// Sam lost the phone, and only the relay has the list.
#[test]
fn recovery_brings_people_back_with_new_keys() {
    let relay = TestRelay::named("far-recovery", "sams");
    let (mut sam, words) = person_and_words("recovery-sam", 11, "Sam");
    let mut ana = somebody("recovery-ana", 1, "Ana");
    sam.now = now();
    use_relay(&sam, &relay);
    add(&mut ana, &mut sam, false);
    let (ana, lost) = (Device::new(ana, "recovery-ana"), Device::new(sam, "recovery-sam"));
    sync(&lost, &relay);
    ana.send(&lost, "Before.txt", b"before").unwrap();
    visit(&ana, &relay);

    let app = recover(&relay, &words, "recovery-new");
    let new = Device::new(app, "recovery-new");
    assert!(sync(&new, &relay).contains(&RelayStep::PeopleChanged));
    let [person] = people(&new.app).people.try_into().unwrap();
    assert_eq!((person.name.as_str(), person.status), ("Ana", PersonStatus::NeedsApproval));
    approve(&new);
    checked(&new, &[&ana]).unwrap();
    sync(&new, &relay);
    assert_eq!(people(&new.app).people[0].status, PersonStatus::Ready);
    assert!(new.list().is_empty(), "nobody can open what was waiting");
    assert!(Visit::home(&lost, &relay).run() == [RelayStep::Ended { problem: RelayProblem::Refused }]);

    // Ana hears of the new phone at the drop that she knows, and what she sends then arrives.
    assert!(visit(&ana, &relay).contains(&RelayStep::PeopleChanged));
    let shown: Vec<_> = people(&ana.app).people[0].changes.iter().map(|change| change.kind).collect();
    assert_eq!(shown, [PersonDeviceChangeKind::AddedWithRecoveryKey, PersonDeviceChangeKind::Removed]);
    let drops = own_people(&new).reachable()[&hash(&ana.id())].drops();
    assert_eq!((drops.len(), relay.count("drop_box WHERE deleted_at IS NULL")), (2, 2), "the old one stays for a while");
    ana.send(&new, "After.txt", b"after").unwrap();
    visit(&ana, &relay);
    sync(&new, &relay);
    let shown: Vec<_> = new.list().into_iter().map(|file| (file.name, file.status)).collect();
    assert_eq!(shown, [("After.txt".into(), TransferStatus::Waiting)]);
    new.accept();
    sync(&new, &relay);
    assert_eq!(new.inbox(), [("After.txt".into(), b"after".to_vec())]);
}

/// Until Sam looked through the people that the relay brought back, nothing goes to them or comes from them.
#[test]
fn after_a_recovery_nothing_goes_to_people_until_they_were_looked_through() {
    let relay = TestRelay::named("far-check", "sams");
    let (mut sam, words) = person_and_words("check-sam", 11, "Sam");
    let (mut ana, mut kim) = (somebody("check-ana", 1, "Ana"), somebody("check-kim", 31, "Kim"));
    sam.now = now();
    use_relay(&sam, &relay);
    add(&mut ana, &mut sam, false);
    add(&mut kim, &mut sam, false);
    let (ana, kim, lost) = (Device::new(ana, "check-ana"), Device::new(kim, "check-kim"), Device::new(sam, "check-sam"));
    sync(&lost, &relay);
    let mut new = Device::new(recover(&relay, &words, "check-new"), "check-new");
    assert!(!people(&new.app).needs_check, "nothing came yet");
    let mut home = Visit::home(&new, &relay);
    assert!(home.run_for(usize::MAX));
    assert!(home.told.contains(&RelayStep::PeopleChanged));

    let shown = people(&new.app);
    assert!(shown.needs_check);
    let all: Vec<_> = shown.people.iter().map(|person| (person.name.as_str(), person.status, person.added > 0)).collect();
    assert_eq!(all, [("Ana", PersonStatus::NeedsApproval, true), ("Kim", PersonStatus::NeedsApproval, true)]);
    approve(&new);
    let is_quiet = |new: &Device| {
        let shown = people(&new.app);
        assert!(shown.needs_check && shown.people.iter().all(|person| person.status == PersonStatus::NeedsApproval));
        assert_eq!(new.send(&ana, "No.txt", b"no").err(), Some(BoundError::NotAllowed));
        assert!(new.finds(&ana.advertised(now()), now()).is_none() && ana.finds(&new.advertised(now()), now()).is_none());
        assert_eq!(new.transfers.relays_to_ask(&new.app.identity(), now()).unwrap().len(), 0);
        assert!(new.list().is_empty() && new.inbox().is_empty());
    };
    is_quiet(&new);

    // Ana's first phone still counts the lost one, and leaves something at the drop that she knows.
    relay.take_asked();
    ana.send(&new, "Waits.txt", b"waits").unwrap();
    visit(&ana, &relay);
    home.wake();
    home.update();
    let asked = relay.take_asked();
    let by_sam: Vec<_> = asked.iter().filter(|(asked, _)| asked.starts_with("Bound-Request ")).collect();
    assert!(!by_sam.is_empty() && by_sam.iter().all(|(asked, _)| !asked.contains("/v2/drops")), "{by_sam:?}");
    is_quiet(&new);
    drop(home);

    // The app was closed.
    let path = new.folder.with_added_extension("sqlite").to_str().unwrap().to_owned();
    new.app.store = BoundStore::open(path).unwrap();
    new.transfers = Transfers::new(new.app.store.clone(), new.folder.to_str().unwrap()).unwrap();
    sync(&new, &relay);
    is_quiet(&new);

    assert_eq!(checked(&new, &[&ana]), Err(BoundError::Changed), "Kim wasn't shown");
    new.app.identity().remove_person(&new.app.store, new.signer(), kim.id()).unwrap();
    let mut home = Visit::home(&new, &relay);
    assert!(home.run_for(usize::MAX));
    is_quiet(&new);
    checked(&new, &[&ana]).unwrap();
    let shown = people(&new.app);
    assert!(!shown.needs_check);
    assert_eq!((names(&new.app), shown.people[0].status), (vec!["Ana".into()], PersonStatus::Ready));
    home.update();
    drop(home);
    visit(&ana, &relay);
    ana.send(&new, "After.txt", b"after").unwrap();
    visit(&ana, &relay);
    sync(&new, &relay);
    assert!(new.list().iter().any(|file| file.name == "After.txt" && file.status == TransferStatus::Waiting));
    new.send(&ana, "Back.txt", b"back").unwrap();

    // It's asked once.
    sync(&new, &relay);
    assert!(!people(&new.app).needs_check);
}

/// The first phone turned up again and shared the people before the relay did, and a file from Ana was all here
/// when Sam was asked.
#[test]
fn a_file_that_arrived_before_the_question_is_saved_after_the_answer() {
    let relay = TestRelay::named("far-arrived", "sams");
    let (mut sam, words) = person_and_words("arrived-sam", 11, "Sam");
    let mut ana = somebody("arrived-ana", 1, "Ana");
    sam.now = now();
    use_relay(&sam, &relay);
    add(&mut ana, &mut sam, false);
    let (ana, first) = (Device::new(ana, "arrived-ana"), Device::new(sam, "arrived-sam"));
    sync(&first, &relay);
    let new = Device::new(recover_and_remove(&relay, &words, "arrived-new", false), "arrived-new");
    share(&first.app, &new.app);
    assert!(!people(&new.app).needs_check);
    link(&ana, &new);
    ana.send(&new, "Early.txt", b"early").unwrap();
    let mut near = link(&ana, &new);
    new.accept();
    for (side, waiting) in near.sides.iter().zip(&mut near.waiting) {
        waiting.extend(side.update_transfers().unwrap());
    }
    while !matches!(near.waiting[1].first(), Some(NearbyStep::PlaceFile { .. })) {
        near.step([&ana, &new]);
    }
    // Bound was closed at that moment.
    drop(near);

    let mut home = Visit::home(&new, &relay);
    home.connection.use_system_downloads(vec![]);
    assert!(home.run_for(usize::MAX));
    assert!(people(&new.app).needs_check);
    home.update();
    assert!(new.inbox().is_empty());
    checked(&new, &[&ana]).unwrap();
    home.update();
    assert_eq!(new.inbox(), [("Early.txt".into(), b"early".to_vec())]);
}

/// The relay had no list at first. Its answer comes while Sam gets a file.
#[test]
fn a_download_that_ends_before_the_answer_is_saved_after_it() {
    let (relay, [ana, sam]) = sam_at_home("download");
    ana.send(&sam, "Early.txt", b"early").unwrap();
    visit(&ana, &relay);
    sync(&sam, &relay);
    sam.accept();
    let mut home = Visit::home(&sam, &relay);
    home.run_until(|step| matches!(step, RelayStep::Download { .. }));
    let records = rusqlite::Connection::open(sam.folder.with_added_extension("sqlite")).unwrap();
    records.execute("UPDATE people_list SET to_check = 2, version = version + 1", []).unwrap();
    assert!(home.run_for(usize::MAX));
    home.update();
    assert!(people(&sam.app).needs_check && sam.inbox().is_empty());
    checked(&sam, &[&ana]).unwrap();
    home.update();
    assert_eq!(sam.inbox(), [("Early.txt".into(), b"early".to_vec())]);
}

#[test]
fn recovery_without_people_asks_nothing() {
    let relay = TestRelay::named("far-alone", "sams");
    let (sam, words) = person_and_words("alone-sam", 11, "Sam");
    use_relay(&sam, &relay);
    let lost = Device::new(sam, "alone-sam");
    sync(&lost, &relay);
    let new = Device::new(recover(&relay, &words, "alone-new"), "alone-new");
    sync(&new, &relay);
    assert!(!people(&new.app).needs_check);
    checked(&new, &[]).unwrap();
}

/// Sam deletes his identity while a file from Ana waits. She hears what she would hear from a relay that never
/// knew him.
#[test]
fn somebody_who_deleted_their_identity_gets_nothing_more() {
    let (relay, [ana, sam]) = sam_at_home("deleted");
    ana.send(&sam, "Before.txt", b"before").unwrap();
    visit(&ana, &relay);
    let deletion = sam.app.identity().deletions(sam.signer()).remove(0);
    assert!(relay.delete(&deletion, sam.app.first_key + 2) == DeletionStep::Gone);
    assert_eq!((relay.count("drop_box"), relay.count("transfer"), relay.count("identity"), relay.parts()), (0, 0, 0, 0));

    let refused = [RelayStep::Ended { problem: RelayProblem::Refused }];
    assert!(visit(&ana, &relay) == refused);
    ana.send(&sam, "After.txt", b"after").unwrap();
    assert!(visit_later(&ana, &relay, 11 * 60).ends_with(&refused));
    assert!(relay.take_asked().iter().rev().take(2).all(|(asked, status)| asked.starts_with("Bound-Drop ") && *status == 401));
    assert_eq!(ana.statuses(), [TransferStatus::Waiting; 2], "they expire like any that nobody gets");
    assert_eq!(people(&ana.app).people.len(), 1, "Ana keeps what she has");
    assert_eq!((relay.count("transfer"), relay.parts()), (0, 0));
}

/// A key that was replaced long ago is still needed for files that wait at the relay.
#[test]
fn old_keys_are_kept_until_the_relay_was_asked() {
    const DAY: u64 = 24 * 60 * 60;
    let (relay, [_ana, sam]) = sam_at_home("keys");
    let records = rusqlite::Connection::open(sam.folder.with_added_extension("sqlite")).unwrap();
    let long_ago = |days: u64| (now() - days * DAY) as i64;
    let older = "UPDATE person_prekey SET time = ?1 WHERE sender IS NULL";
    records.execute(older, [long_ago(60)]).unwrap();
    let next = "INSERT INTO person_prekey SELECT person, randomblob(16), NULL, ?1, secret, sealed FROM person_prekey WHERE sender IS NULL";
    records.execute(next, [long_ago(40)]).unwrap();
    let is_there = || {
        sam.transfers.spent_prekeys(&sam.app.identity()).unwrap();
        let sql = "SELECT count(*) FROM person_prekey WHERE sender IS NULL AND time < ?1";
        records.query_row(sql, [long_ago(50)], |row| row.get::<_, u32>(0)).unwrap() == 1
    };
    records.execute("UPDATE people_read SET time = ?1", [long_ago(35)]).unwrap();
    assert!(is_there());
    sync(&sam, &relay);
    assert!(!is_there());
}
