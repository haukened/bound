//! Two PCs that add each other with Bluetooth alone, where one of them shows the code and the other enters it. Neither
//! advertises, so a device between them does, and passes everything on. The radio is the one of `bound-stand-ins`.
use std::{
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
    tests::{Opening, platform, stand_ins::radio},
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
        let folder = std::env::temp_dir().join(format!("bound-adding-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = |folder: PathBuf| folder.to_string_lossy().into_owned();
        let mut platform = platform();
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
        let pc = Self::new(name);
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
    if attached_networks().is_empty() {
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
        let is_alone = !reaches && attached_networks().is_empty();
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
