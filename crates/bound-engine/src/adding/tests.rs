//! Two PCs that add each other with Bluetooth alone, where one of them shows the code and the other enters it. Neither
//! advertises, so a device between them does, and passes everything on. The radio is the one of `bound-stand-ins`.
use std::{
    net::TcpListener,
    path::PathBuf,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
        mpsc::channel,
    },
    thread::{self, sleep},
};

use super::*;
use crate::{
    Act, Engine, Home, Notice, Presence, Screen, Shown,
    bluetooth::{Reader, Writer},
    platform::{OwnersKeyState, Phone, Platform},
    shown::{AddingRelayStep, CannotConfirm, Cellular, Picked, Question, RelayState, ShownButton, ShownDevice, Sight, Stage},
    tests::{KEY_LOST, Opening, platform, stand_ins::radio},
    work::Own,
};

/// The air is the same for all tests.
static ALONE: Mutex<()> = Mutex::new(());

struct Nobody;
impl Screen for Nobody {
    fn changed(&self) {}
    fn tell(&self, _: Notice) {}
    fn take_back(&self, _: Vec<u8>) {}
}

struct Pc {
    folder: PathBuf,
    engine: Arc<Engine>,
    safe: Opening,
    /// How often the owner was asked.
    asked: AtomicU32,
    /// Their yes doesn't open the key.
    stays_closed: AtomicBool,
}

impl Pc {
    fn new(name: &str) -> Self {
        Self::with(name, None)
    }

    fn with(name: &str, phone: Option<Phone>) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-adding-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = |folder: PathBuf| folder.to_string_lossy().into_owned();
        let mut platform = Platform { phone, ..platform() };
        let safe = Opening::new(&mut platform);
        let engine = Engine::start(path(folder.clone()), path(folder.join("Received")), Arc::new(Nobody), platform).unwrap();
        // It believes that it listens on the network already, so it neither does nor looks there.
        let prepare = |work: &mut Work| {
            work.around.port = Some(9);
            work.log.start("A test")
        };
        assert!(engine.events.send(Event::Own(Own::Then(Box::new(prepare)))).is_ok());
        Self { folder, engine, safe, asked: AtomicU32::new(0), stays_closed: AtomicBool::new(false) }
    }

    fn set_up(name: &str) -> Self {
        Self::new(name).ready(name)
    }

    fn ready(self, name: &str) -> Self {
        let pc = self;
        pc.engine.act(Act::SetUp { name: name.into() });
        wait(&[&pc], || pc.shown().words.is_some());
        pc.engine.act(Act::WordsSaved);
        wait(&[&pc], || pc.home().is_some_and(|home| home.recovery_key_saved));
        pc
    }

    fn shown(&self) -> Shown {
        self.engine.shown()
    }

    fn home(&self) -> Option<Home> {
        self.shown().home
    }

    fn step(&self) -> Option<AddingStep> {
        self.shown().adding.map(|adding| adding.step)
    }

    /// Shows new ones.
    fn digits(&self) -> String {
        let digits = || if let Some(AddingStep::Digits { digits }) = self.step() { Some(digits) } else { None };
        let before = digits();
        self.engine.act(Act::ChooseEntry { entry: Entry::ShowDigits });
        wait(&[self], || digits().is_some_and(|now| Some(now) != before));
        digits().unwrap()
    }

    /// Has a device between this PC and another advertise what both look for now.
    fn meet_between(&self) {
        let (tell, service) = channel();
        let ask = move |work: &mut Work| {
            let pairing = work.adding.as_ref().and_then(|visit| visit.pairing.clone());
            let _ = tell.send(pairing.map(|pairing| pairing.bluetooth_service()));
            Ok(())
        };
        assert!(self.engine.events.send(Event::Own(Own::Then(Box::new(ask)))).is_ok());
        let service = service.recv().unwrap().unwrap().try_into().unwrap();
        let first = Mutex::new(None::<Stream>);
        radio::advertise(service, move |new| {
            let mut first = first.lock().unwrap();
            match first.take() {
                None => *first = Some(new),
                Some(one) => {
                    thread::spawn(|| pass_on(one.reader, new.writer));
                    thread::spawn(|| pass_on(new.reader, one.writer));
                }
            }
        });
    }

    /// Shows a QR code, and returns what it says.
    fn code(&self) -> String {
        self.engine.act(Act::ChooseEntry { entry: Entry::ShowCode });
        // A PC shows one right away, which ends with this. `shown` can still have that.
        let code = || if let Some(AddingStep::Code { text }) = self.now().adding.map(|adding| adding.step) { Some(text) } else { None };
        wait(&[self], || code().is_some());
        code().unwrap()
    }

    /// Returns what's shown once everything asked before is done.
    fn now(&self) -> Shown {
        let (tell, told) = channel();
        let look = move |work: &mut Work| {
            let _ = tell.send(work.now_shown());
            Ok(())
        };
        assert!(self.engine.events.send(Event::Own(Own::Then(Box::new(look)))).is_ok());
        told.recv().unwrap()
    }

    fn scan(&self, text: &str) -> Shown {
        self.engine.act(Act::TakeScanned { text: text.into() });
        self.now()
    }

    fn type_digits(&self, digits: String) {
        self.engine.act(Act::ChooseEntry { entry: Entry::Type });
        self.engine.act(Act::TypeDigits { digits });
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.folder.join("debug-log/Bound log.txt")).unwrap_or_default()
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.engine.stop();
        if !thread::panicking() {
            // Everything they confirmed is over, and the key signed for nothing else.
            let counts = self.safe.counts();
            assert_eq!((counts.ends, counts.refused), (self.asked.load(SeqCst), self.stays_closed.load(SeqCst).into()));
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn pass_on(mut from: Reader, mut to: Writer) {
    while let Some(bytes) = from.read() {
        if !to.write(&bytes) {
            return;
        }
    }
    to.finish();
}

/// Agrees to everything until this is so.
fn wait(pcs: &[&Pc], is_so: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !is_so() {
        for pc in pcs {
            let shown = pc.shown();
            if let Some(asks) = shown.asks_owner.filter(|asks| pc.asked.swap(asks.number, SeqCst) != asks.number) {
                if !pc.stays_closed.load(SeqCst) {
                    pc.safe.open_key();
                }
                pc.engine.act(Act::Confirm { number: asks.number, presence: Presence::Confirmed });
            }
            if let Some(AddingStep::Asking { .. }) = pc.step() {
                pc.engine.act(Act::Answer { yes: true });
            }
        }
        let shown = || pcs.iter().map(|pc| format!("{:?}\n{}", pc.shown(), pc.log())).collect::<Vec<_>>().join("\n");
        assert!(Instant::now() < end, "Time ran out.\n{}", shown());
        sleep(Duration::from_millis(50));
    }
}

fn used_bluetooth(pcs: &[&Pc]) {
    wait(pcs, || pcs.iter().all(|pc| pc.log().contains("Used Bluetooth: ")));
    for pc in pcs {
        assert!(!pc.log().contains("Used the network"), "{}", pc.log());
    }
}

#[test]
fn adds_a_device_over_bluetooth_once_it_is_on() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let one = Pc::set_up("one");
    let two = Pc::new("two");
    two.engine.act(Act::Join { name: "two".into() });
    wait(&[&two], || two.step().is_some());

    radio::IS_OFF.store(true, SeqCst);
    two.engine.act(Act::ChooseEntry { entry: Entry::ShowDigits });
    wait(&[&two], || matches!(two.step(), Some(AddingStep::Digits { .. } | AddingStep::Ended { .. })));
    if attached_networks(&crate::tests::platform()).is_empty() {
        let Some(AddingStep::Ended { problem, .. }) = two.step() else { panic!("{:?}", two.step()) };
        assert_eq!(problem.title, "Not added, Wi-Fi and Bluetooth off");
    } else {
        // The network still does. It's tried again in between, and said once.
        sleep(Duration::from_secs(6));
        assert!(matches!(two.step(), Some(AddingStep::Digits { .. })));
    }
    assert_eq!(two.log().matches("bluetooth Not used bluetooth off").count(), 1, "{}", two.log());
    radio::IS_OFF.store(false, SeqCst);

    let digits = two.digits();
    two.meet_between();
    one.engine.act(Act::AddDevice);
    one.type_digits(digits);
    let has_both = |pc: &Pc| pc.step().is_none() && pc.home().is_some_and(|home| home.devices.len() == 2);
    wait(&[&one, &two], || has_both(&one) && has_both(&two));
    used_bluetooth(&[&one, &two]);
}

#[test]
fn says_that_there_was_no_network() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let pc = Pc::set_up("alone");
    for reaches in [false, true] {
        pc.engine.act(Act::AddDevice);
        pc.digits();
        let run_out = move |work: &mut Work| {
            if let Some(visit) = &mut work.adding {
                visit.has_reached = reaches;
            }
            work.adding_ended(PairingEnding::Expired);
            Ok(())
        };
        assert!(pc.engine.events.send(Event::Own(Own::Then(Box::new(run_out)))).is_ok());
        wait(&[&pc], || matches!(pc.step(), Some(AddingStep::Ended { .. })));
        let Some(AddingStep::Ended { problem, .. }) = pc.step() else { panic!() };
        // This computer may have one.
        let is_alone = !reaches && attached_networks(&crate::tests::platform()).is_empty();
        assert_eq!(problem.title, if is_alone { "Not added, no network" } else { "Not added, code expired" });
    }
}

#[test]
fn adds_a_person_over_bluetooth() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (one, two) = (Pc::set_up("her"), Pc::set_up("him"));
    for (pc, name) in [(&one, "Ada"), (&two, "Ben")] {
        pc.engine.act(Act::AddPerson);
        wait(&[pc], || pc.home().is_some_and(|home| home.people.asks_own_name));
        pc.engine.act(Act::SetOwnName { name: name.into() });
        wait(&[pc], || pc.step().is_some());
    }
    let digits = two.digits();
    two.meet_between();
    one.type_digits(digits);
    let added = |pc: &Pc| pc.step().is_none().then(|| pc.home()?.people.just_added).flatten().map(|added| added.name);
    wait(&[&one, &two], || added(&one).as_deref() == Some("Ben") && added(&two).as_deref() == Some("Ada"));
    used_bluetooth(&[&one, &two]);
}

#[test]
fn adds_nothing_if_the_key_was_not_open() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    for is_own in [true, false] {
        let (one, two) = (Pc::set_up("open"), Pc::new("closed"));
        let closed = if is_own { &one } else { &two };
        closed.stays_closed.store(true, SeqCst);
        two.engine.act(Act::Join { name: "two".into() });
        wait(&[&two], || two.step().is_some());
        let digits = two.digits();
        two.meet_between();
        one.engine.act(Act::AddDevice);
        one.type_digits(digits);
        // As if they had said no.
        let other = if is_own { &two } else { &one };
        let ended = |pc: &Pc, title| matches!(pc.step(), Some(AddingStep::Ended { problem, .. }) if problem.title == title);
        wait(&[&one, &two], || ended(closed, "Not added") && ended(other, "Not added, declined"));
        assert!(closed.shown().problem.is_none());
        assert_eq!(one.home().unwrap().devices.len(), 1);
        assert!(two.home().is_none());
    }
}

const A_RELAY: &str = "BOUND2R:DPG-$EMWEW9E0G7-:5: CNEC.%5$9FQ$DTVDB5ACY0CY0CY0CY0CY0CY0CY060";

fn phone() -> Option<Phone> {
    Some(crate::tests::phone(true).0)
}

fn step_of(shown: Shown) -> AddingStep {
    shown.adding.unwrap().step
}

#[test]
fn a_phone_scans_first_and_ignores_other_codes() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    a_pc_and_a_phone("scans");
}

/// Adds them to each other.
fn a_pc_and_a_phone(name: &str) -> (Pc, Pc) {
    let (pc, phone) = (Pc::set_up(&format!("pc-{name}")), Pc::with(name, phone()));
    add_a_phone(&pc, &phone);
    (pc, phone)
}

fn add_a_phone(pc: &Pc, phone: &Pc) {
    phone.engine.act(Act::Join { name: "scans".into() });
    wait(&[phone], || phone.step() == Some(AddingStep::Scanning));
    for other in ["", "https://example.com", "WIFI:S:Home;;", A_RELAY] {
        assert_eq!(step_of(phone.scan(other)), AddingStep::Scanning, "{other}");
    }
    pc.engine.act(Act::AddDevice);
    let code = pc.code();
    pc.meet_between();
    phone.engine.act(Act::TakeScanned { text: code.clone() });
    // The camera still sees it.
    phone.engine.act(Act::TakeScanned { text: code });
    let has_both = |pc: &Pc| pc.step().is_none() && pc.home().is_some_and(|home| home.devices.len() == 2);
    wait(&[pc, phone], || has_both(pc) && has_both(phone));
}

/// Has one find the other on the network, and connect.
fn meet_nearby(one: &Pc, other: &Pc) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (tell, name) = channel();
    let ask = move |work: &mut Work| {
        let _ = tell.send(work.vault.identity()?.advertised_name(now())?);
        Ok(())
    };
    assert!(other.engine.events.send(Event::Own(Own::Then(Box::new(ask)))).is_ok());
    let found = Event::Found(Service::Bound, name.recv().unwrap(), vec![listener.local_addr().unwrap()], vec![]);
    assert!(one.engine.events.send(found).is_ok());
    let (stream, _) = listener.accept().unwrap();
    assert!(other.engine.events.send(Event::Accepted(Service::Bound, stream)).is_ok());
}

/// The owner comes back to Bound on a phone, and their key is like this now.
fn come_back(phone: &Pc, key: OwnersKeyState) -> Option<CannotConfirm> {
    phone.safe.counts().key = key;
    for sight in [Sight::Closed, Sight::InFront] {
        phone.engine.act(Act::See { sight });
    }
    phone.now().home.unwrap().cannot_confirm
}

fn other_device(pc: &Pc) -> ShownDevice {
    pc.now().home.unwrap().devices.into_iter().find(|device| !device.is_this_device).unwrap()
}

#[test]
fn each_pick_is_on_its_own() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (pc, _phone) = a_pc_and_a_phone("picks");
    let id = other_device(&pc).id;
    let pick = |folder: &str, content: &str, receiver: Option<Vec<u8>>| {
        let before = pc.now().to_send.map(|to_send| to_send.pick);
        let folder = pc.folder.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("image.jpg");
        std::fs::write(&path, content).unwrap();
        let text = |path: &PathBuf| path.to_string_lossy().into_owned();
        let picked = Picked { path: text(&path), thumbnail: Some(content.into()), copied_to: Some(text(&folder)) };
        pc.engine.act(Act::Pick { files: vec![picked], receiver });
        wait(&[&pc], || pc.now().to_send.is_some_and(|to_send| Some(to_send.pick) != before));
        (pc.now().to_send.unwrap(), folder)
    };
    let (first, one) = pick("one", "first", Some(id.clone()));
    let (second, two) = pick("two", "the second", None);
    assert_eq!((second.thumbnail.as_deref(), second.detail.as_str()), (Some(&b"the second"[..]), "10 bytes"));
    // Nothing needs the first one anymore.
    wait(&[&pc], || !one.exists());
    assert!(two.exists());

    // What the owner saw was the first one, so the second doesn't go.
    pc.engine.act(Act::Send { receiver: id.clone(), hours: 24, number: first.pick });
    pc.engine.act(Act::Notify { on: false });
    wait(&[&pc], || !pc.now().choices.notifies);
    assert_eq!(pc.now().to_send, Some(second.clone()));

    // One that can't go stays, and so does its copy.
    pc.engine.act(Act::Send { receiver: id.clone(), hours: 24, number: second.pick });
    wait(&[&pc], || pc.now().problem.is_some());
    assert_eq!(pc.now().problem.unwrap().title, "Not sent, scans not nearby");
    assert_eq!(pc.now().to_send.unwrap().pick, second.pick);
    assert!(two.join("image.jpg").exists());
    pc.engine.act(Act::SawProblem);
    pc.engine.act(Act::Unpick);
    wait(&[&pc], || !two.exists());
}

#[test]
fn a_phone_that_lost_the_key_is_removed_and_comes_back() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (pc, phone) = a_pc_and_a_phone("comes-back");
    let lost = come_back(&phone, KEY_LOST).unwrap();
    assert_eq!((lost.title.as_str(), lost.detail.as_str()), ("This PC can't confirm changes anymore", "Its lock is gone."));
    assert_eq!((lost.way_on.as_deref(), lost.button), (Some("Remove this PC on another of your devices, then add it again."), None));
    let why = "The key for that is gone.";
    assert_eq!(come_back(&phone, OwnersKeyState::Lost { why }).unwrap().detail, why);
    let signed = phone.safe.counts().signed;

    pc.engine.act(Act::RemoveDevice { device: other_device(&pc).id });
    wait(&[&pc], || pc.home().unwrap().devices.len() == 1);
    meet_nearby(&pc, &phone);
    wait(&[&phone], || phone.shown().stage == Stage::Removed);
    phone.engine.act(Act::StartAgain);
    wait(&[&phone], || phone.shown().stage == Stage::New);
    assert_eq!(phone.safe.counts().signed, signed);

    // It makes new keys.
    phone.safe.counts().key = OwnersKeyState::There;
    add_a_phone(&pc, &phone);
    assert_eq!(phone.now().home.unwrap().cannot_confirm, None);
}

#[test]
fn says_which_device_a_file_can_go_to() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (pc, phone) = a_pc_and_a_phone("can-send");
    let has = |act: fn(&mut Work)| {
        let act = move |work: &mut Work| {
            act(work);
            Ok(())
        };
        assert!(pc.engine.events.send(Event::Own(Own::Then(Box::new(act)))).is_ok());
    };
    let file = pc.folder.join("Hello.txt");
    std::fs::write(&file, "Hello").unwrap();
    let id = other_device(&pc).id;
    // Sending does what the device says.
    let sends = || {
        let before = pc.now().home.unwrap().files.len();
        let path = file.to_string_lossy().into_owned();
        pc.engine.act(Act::Pick { files: vec![Picked { path, thumbnail: None, copied_to: None }], receiver: Some(id.clone()) });
        wait(&[&pc], || pc.now().to_send.is_some() || pc.now().problem.is_some());
        let pick = pc.now().to_send.map_or(0, |to_send| to_send.pick);
        pc.engine.act(Act::Send { receiver: id.clone(), hours: 24, number: pick });
        wait(&[&pc], || pc.now().problem.is_some() || pc.now().home.unwrap().files.len() > before);
        let problem = pc.now().problem.map(|problem| problem.title);
        pc.engine.act(Act::SawProblem);
        pc.engine.act(Act::Unpick);
        // It may, and only has to come near first.
        let may_send = problem.as_deref() == Some("Not sent, scans not nearby") || pc.now().home.unwrap().files.len() > before;
        assert_eq!(may_send, other_device(&pc).can_send, "{problem:?}");
        may_send
    };
    assert!(sends());
    assert!(!pc.now().home.unwrap().devices.into_iter().any(|device| device.is_this_device && device.can_send));

    has(|work| work.deletion = Some(crate::Deletion::Stopped { left: vec![] }));
    assert!(!sends());
    has(|work| work.deletion = None);
    assert!(sends());
    for receives in [false, true] {
        pc.engine.act(Act::Limit { device: id.clone(), sends: true, receives, uses_relay: true });
        wait(&[&pc], || other_device(&pc).receives == receives);
        assert_eq!(sends(), receives);
    }
    // This device may not send.
    let this = pc.now().home.unwrap().devices.into_iter().find(|device| device.is_this_device).unwrap().id;
    pc.engine.act(Act::Limit { device: this, sends: false, receives: true, uses_relay: true });
    wait(&[&pc], || pc.now().home.unwrap().devices.iter().any(|device| device.is_this_device && !device.sends));
    assert!(!sends());
    drop(phone);
}

#[test]
fn a_phone_that_lost_the_key_says_what_is_left() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (_pc, phone) = a_pc_and_a_phone("left");
    let without = come_back(&phone, OwnersKeyState::NoScreenLock).unwrap();
    assert_eq!((without.title.as_str(), without.detail.as_str()), ("No screen lock", "Without one, this PC can't confirm changes."));
    assert!(without.way_on.is_none() && without.button.is_none());

    // Another device with any limit can't remove this one.
    let device = other_device(&phone).id;
    for (sends, receives, uses_relay) in [(false, true, true), (true, false, true), (true, true, false)] {
        assert_eq!(come_back(&phone, OwnersKeyState::There), None);
        phone.engine.act(Act::Limit { device: device.clone(), sends, receives, uses_relay });
        let is_so = |other: ShownDevice| (other.sends, other.receives, other.uses_relay) == (sends, receives, uses_relay);
        wait(&[&phone], || phone.home().is_some_and(|home| home.devices.into_iter().any(is_so)));
        let lost = come_back(&phone, KEY_LOST).unwrap();
        let way_on = "Nothing can bring your identity back without your recovery key and a relay. Bound has to start over, and people have to \
                      add you again. Files already saved stay.";
        assert_eq!(lost.way_on.as_deref(), Some(way_on));
        assert_eq!(lost.button, Some(ShownButton { label: "Start over".into(), asks: None, act: Act::StartAgain }));
    }

    assert_eq!(come_back(&phone, OwnersKeyState::There), None);
    let use_relay = |work: &mut Work| {
        work.confirm("use a relay", "Not added", |work, asking| {
            work.vault.use_relay(asking, &RelayCode::read(A_RELAY).unwrap())?;
            work.identity = Some(work.vault.identity()?);
            Ok(())
        });
        Ok(())
    };
    assert!(phone.engine.events.send(Event::Own(Own::Then(Box::new(use_relay)))).is_ok());
    wait(&[&phone], || phone.safe.counts().ends > 4);
    let address = RelayCode::read(A_RELAY).unwrap().name();
    let lost = come_back(&phone, KEY_LOST).unwrap();
    assert_eq!(lost.way_on, Some(format!("Set up this PC again with your recovery key and your relay's address, {address}.")));
    let asks = Question {
        title: "Do you have your recovery key?".into(),
        text: format!("You need all 24 words and your relay's address, {address}. Without them, nothing can bring your identity back."),
    };
    assert_eq!(lost.button, Some(ShownButton { label: "Set up again".into(), asks: Some(asks), act: Act::StartAgain }));
    // Recovering takes the address as it's written there.
    let words = Pc::new("words");
    words.engine.act(Act::SetUp { name: "words".into() });
    wait(&[&words], || words.shown().words.is_some());
    assert!(Recovery::start(&words.shown().words.unwrap().join(" "), &address).is_ok());

    let forget = |work: &mut Work| {
        work.is_recovery_key_saved = false;
        Ok(())
    };
    assert!(phone.engine.events.send(Event::Own(Own::Then(Box::new(forget)))).is_ok());
    let lost = phone.now().home.unwrap().cannot_confirm.unwrap();
    assert!(lost.way_on.unwrap().ends_with("stay. Your relay may keep your IDs and waiting files until the operator removes you."));
    assert_eq!(lost.button.unwrap().label, "Start over");

    // The relay doesn't know them, so it has nothing, whether or not they have the recovery key.
    for is_saved in [false, true] {
        let forget = move |work: &mut Work| {
            (work.is_recovery_key_saved, work.relay.state) = (is_saved, RelayState::Unknown);
            Ok(())
        };
        assert!(phone.engine.events.send(Event::Own(Own::Then(Box::new(forget)))).is_ok());
        let lost = phone.now().home.unwrap().cannot_confirm.unwrap();
        assert!(lost.way_on.unwrap().ends_with("Files already saved stay."));
        assert_eq!(lost.button.unwrap().label, "Start over");
    }
}

#[test]
fn leaving_a_phone_ends_adding_but_not_what_came_of_it() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let leave = |pc: &Pc| {
        for sight in [Sight::InFront, Sight::Open, Sight::Closed] {
            assert!(pc.now().adding.is_some());
            pc.engine.act(Act::See { sight });
        }
        pc.now().adding.map(|adding| adding.step)
    };
    let phone = Pc::with("leaves", phone()).ready("leaves");
    for entry in [Entry::Scan, Entry::Type, Entry::ShowCode] {
        phone.engine.act(Act::AddDevice);
        phone.engine.act(Act::ChooseEntry { entry });
        assert_eq!(leave(&phone), None, "{entry:?}");
    }
    phone.engine.act(Act::AddDevice);
    let code = phone.code();
    phone.engine.act(Act::ChooseEntry { entry: Entry::Scan });
    let damaged = step_of(phone.scan(code.get(..code.len() - 8).unwrap()));
    assert!(matches!(damaged, AddingStep::Ended { .. }));
    assert_eq!(leave(&phone), Some(damaged));

    // The window of a PC can be closed meanwhile.
    let pc = Pc::set_up("stays");
    pc.engine.act(Act::AddDevice);
    pc.code();
    assert!(matches!(leave(&pc), Some(AddingStep::Code { .. })));

    // The system's own screen for the fingerprint or PIN is in front of Bound.
    phone.engine.act(Act::AddDevice);
    let (tell, told) = channel();
    let ask = move |work: &mut Work| {
        work.confirm_adding("add PC".into(), move |_, _| {
            let _ = tell.send(());
            Ok(())
        });
        Ok(())
    };
    assert!(phone.engine.events.send(Event::Own(Own::Then(Box::new(ask)))).is_ok());
    let number = phone.now().asks_owner.unwrap().number;
    phone.asked.fetch_add(1, SeqCst);
    assert_eq!(leave(&phone), Some(AddingStep::Scanning));
    phone.engine.act(Act::Confirm { number, presence: Presence::Confirmed });
    told.recv().unwrap();
    assert_eq!(leave(&phone), None);
}

/// What the owner reads about a file at a relay, and whether it can go now.
type About = (String, bool);

#[test]
fn large_files_wait_for_wifi_on_a_phone() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (pc, phone) = a_pc_and_a_phone("cellular");
    let look = |pc: &Pc, act: fn(&mut Work) -> Done| -> [About; 3] {
        let (tell, told) = channel();
        let look = move |work: &mut Work| {
            work.near.forget_all();
            (work.relay.address, work.relay.state) = (Some("relay.example".into()), RelayState::Online);
            let identity = work.vault.identity()?;
            let other = identity.devices().into_iter().find(|device| !device.is_this_device).unwrap().id;
            let file = |number, is_sending, size, status| TransferInfo {
                id: vec![number; 16],
                device: other.clone(),
                size,
                relay_copy: RelayCopy::Something,
                ..crate::files::tests::file(is_sending, 2, None, status)
            };
            work.files.all = vec![
                file(1, true, 200_000_001, TransferStatus::Waiting),
                file(2, true, 200_000_000, TransferStatus::Waiting),
                file(3, false, 300_000_000, TransferStatus::Accepted),
            ];
            act(work)?;
            let shown = work.shown_files(&identity).into_iter().map(|file| (file.status, file.can_go_now)).collect::<Vec<_>>();
            let _ = tell.send(shown.try_into().unwrap());
            Ok(())
        };
        assert!(pc.engine.events.send(Event::Own(Own::Then(Box::new(look)))).is_ok());
        told.recv().unwrap()
    };
    let waits = |can_go: bool| ("Waiting for Wi-Fi".to_owned(), can_go);
    let (sending, receiving) = (("Sending".to_owned(), false), ("Receiving".to_owned(), false));
    let all_go = [sending.clone(), sending.clone(), receiving.clone()];
    assert_eq!(phone.now().choices.cellular, Some(Cellular::UpTo200MB));
    assert_eq!(look(&phone, |_| Ok(())), all_go);
    phone.engine.act(Act::Metered { on: true });
    assert_eq!(look(&phone, |_| Ok(())), [waits(true), sending.clone(), waits(true)]);
    assert_eq!(look(&phone, |work| work.go_now(&[1; 16])), [sending.clone(), sending.clone(), waits(true)]);
    assert_eq!(look(&phone, |work| work.go_now(&[3; 16])), all_go);
    // Off is off, also for those.
    phone.engine.act(Act::UseCellular { most: Cellular::Off });
    assert_eq!(look(&phone, |work| work.go_now(&[2; 16])), [waits(false), waits(false), waits(false)]);
    phone.engine.act(Act::UseCellular { most: Cellular::UpTo50MB });
    assert_eq!(look(&phone, |_| Ok(())), [sending.clone(), waits(true), receiving]);
    for most in [Cellular::UpTo1GB, Cellular::AnySize] {
        phone.engine.act(Act::UseCellular { most });
        assert_eq!(look(&phone, |_| Ok(())), all_go);
        assert_eq!(phone.now().choices.cellular, Some(most));
    }
    phone.engine.act(Act::UseCellular { most: Cellular::Off });
    phone.engine.act(Act::Metered { on: false });
    assert_eq!(look(&phone, |_| Ok(())), all_go);

    // Without any network, they're called what the owner can do about it.
    let cut_off = |work: &mut Work| {
        (work.relay.address, work.files.has_network) = (None, false);
        Ok(())
    };
    let words = |pc: &Pc| look(pc, cut_off).map(|(status, _)| status);
    assert_eq!(words(&phone), ["Not sent, Wi-Fi off", "Not sent, Wi-Fi off", "Not received, Wi-Fi off"]);
    assert_eq!(words(&pc), ["Not sent, no network", "Not sent, no network", "Not received, no network"]);

    // A PC has none of the rest.
    pc.engine.act(Act::UseCellular { most: Cellular::Off });
    pc.engine.act(Act::Metered { on: true });
    assert_eq!(look(&pc, |work| work.go_now(&[1; 16])), all_go);
    assert_eq!(pc.now().choices.cellular, None);
}

#[test]
fn a_scanned_code_for_something_else_ends_it() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (pc, other, phone) = (Pc::set_up("device"), Pc::new("new"), Pc::with("person", phone()).ready("person"));
    for (pc, name) in [(&pc, "Ada"), (&phone, "Ben")] {
        pc.engine.act(Act::AddPerson);
        wait(&[pc], || pc.home().is_some_and(|home| home.people.asks_own_name));
        pc.engine.act(Act::SetOwnName { name: name.into() });
        wait(&[pc], || pc.step().is_some());
    }
    let (for_person, damaged) = (pc.code(), |code: &str| code.get(..code.len() - 8).unwrap().to_owned());
    other.engine.act(Act::Join { name: "new".into() });
    wait(&[&other], || other.step().is_some());
    let from_new = other.code();
    pc.engine.act(Act::AddDevice);
    wait(&[&pc], || pc.shown().adding.is_some_and(|adding| adding.purpose == Purpose::OwnDevice));
    let from_owner = pc.code();

    // It adds a person now.
    assert_eq!(phone.step(), Some(AddingStep::Scanning));
    let warns = |step, warning: &str| assert!(matches!(&step, AddingStep::Warning { title, .. } if title == warning), "{step:?}");
    let ends = |step, why: &str| assert!(matches!(&step, AddingStep::Ended { problem, .. } if problem.title == why), "{step:?}");
    warns(step_of(phone.scan(&from_new)), "This code adds a device");
    // What's seen after that changes nothing.
    warns(step_of(phone.scan(&for_person)), "This code adds a device");
    phone.engine.act(Act::ChooseEntry { entry: Entry::Scan });
    ends(step_of(phone.scan(&damaged(&for_person))), "Not added, code damaged");

    phone.engine.act(Act::AddDevice);
    warns(step_of(phone.scan(&for_person)), "This code adds a person");
    phone.engine.act(Act::ChooseEntry { entry: Entry::Scan });
    ends(step_of(phone.scan(&from_owner)), "Not added, both already set up");
    assert!(!phone.log().contains("BOUND"), "{}", phone.log());
}

#[test]
fn a_phone_without_a_camera_types_and_a_pc_shows() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let pcs = [(None, Entry::ShowCode), (Some(crate::tests::phone(false).0), Entry::Type)];
    for (phone, entry) in pcs {
        let pc = Pc::with("first", phone).ready("first");
        pc.engine.act(Act::AddDevice);
        assert_eq!(pc.now().adding.unwrap().entry, entry);
        pc.engine.act(Act::AddRelay);
        assert_eq!(pc.now().adding_relay.unwrap().step, AddingRelayStep::Code { problem: None });
    }
}

#[test]
fn a_phone_scans_the_code_of_a_relay() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let phone = Pc::with("relay", phone()).ready("relay");
    let relay = |shown: Shown| shown.adding_relay.unwrap().step;
    phone.engine.act(Act::AddRelay);
    for other in ["", "https://example.com", "WIFI:S:Home;;"] {
        assert_eq!(relay(phone.scan(other)), AddingRelayStep::Scanning, "{other}");
    }
    let wrong = |title: &str| AddingRelayStep::Wrong { title: title.into() };
    let pairing = {
        let pc = Pc::new("pairing");
        pc.engine.act(Act::Join { name: "pairing".into() });
        pc.code()
    };
    for (code, title) in [(&A_RELAY[..40], "This code is incomplete"), (&pairing[..], "This code isn't for a relay")] {
        assert_eq!(relay(phone.scan(code)), wrong(title));
        assert_eq!(relay(phone.scan(A_RELAY)), wrong(title), "Only after the owner starts again");
        phone.engine.act(Act::AnswerRelay { yes: false });
        assert_eq!(relay(phone.now()), AddingRelayStep::Scanning);
    }
    assert!(matches!(relay(phone.scan(A_RELAY)), AddingRelayStep::Asking { title, .. } if title.starts_with("Use ")));
    phone.engine.act(Act::AnswerRelay { yes: false });
    phone.engine.act(Act::TypeRelayCode);
    assert_eq!(relay(phone.now()), AddingRelayStep::Code { problem: None });
    // The camera is off now.
    assert_eq!(relay(phone.scan(A_RELAY)), AddingRelayStep::Code { problem: None });
}
