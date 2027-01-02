//! A phone and a real relay. Google isn't needed: the tests say what it would.
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use bound_relay::http;
use bound_relay::store::SqliteStore;
use bound_relay_core::{RelayStore as _, hash_invite};
use bound_wire::{Invite, write_relay_code};

use super::*;
use crate::{
    Engine, Notice, Screen,
    platform::{Carrier, Exchange, Head, Platform, Target},
    shown::{Act, AddingRelayStep, Presence},
    tests::{phone, platform, stand_ins},
    web::tests::relay::common::relay::TestRelay,
};

struct Nobody;
impl Screen for Nobody {
    fn changed(&self) {}
    fn tell(&self, _: Notice) {}
    fn take_back(&self, _: Vec<u8>) {}
}

/// The way to the relay.
#[derive(Default)]
struct Way {
    port: Mutex<u16>,
    /// The next request about push goes there twice, and only the second answer comes back. Android does so when a
    /// connection breaks.
    repeats: AtomicBool,
    is_cut: AtomicBool,
    /// The next request about push gets there, but its answer doesn't come back, and then the way is cut.
    loses: AtomicBool,
    /// What was asked about push.
    asked: Mutex<Vec<String>>,
}

struct Over(Arc<Way>);

impl Carrier for Over {
    fn open(&self, head: &Head, body: Vec<u8>) -> io::Result<Box<dyn Exchange>> {
        if self.0.is_cut.load(SeqCst) {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        let Head { method, target, headers, length, patience } = head;
        let open = || {
            let target = Target { host: "127.0.0.1".into(), port: *self.0.port.lock().unwrap(), path: target.path.clone(), is_plain: true };
            (stand_ins::platform().carrier)()?
                .open(&Head { method, target, headers: headers.clone(), length: *length, patience: *patience }, body.clone())
        };
        if target.path.contains("/push") {
            assert!(target.path.ends_with("/push/google"));
            self.0.asked.lock().unwrap().push((*method).into());
            if self.0.repeats.swap(false, SeqCst) {
                let mut first = open()?;
                first.send()?;
                first.answer()?;
            }
            if self.0.loses.swap(false, SeqCst) {
                let mut lost = open()?;
                lost.send()?;
                lost.answer()?;
                self.0.is_cut.store(true, SeqCst);
                return Err(io::ErrorKind::ConnectionReset.into());
            }
        }
        open()
    }
}

struct Mine {
    folder: PathBuf,
    way: Arc<Way>,
    engine: Arc<Engine>,
    asked: u32,
}

impl Mine {
    fn start(folder: PathBuf, way: Arc<Way>) -> Self {
        let carrier = way.clone();
        let platform = Platform { phone: Some(phone(false).0), carrier: Arc::new(move || Ok(Box::new(Over(carrier.clone())))), ..platform() };
        let path = |folder: PathBuf| folder.to_string_lossy().into_owned();
        let engine = Engine::start(path(folder.clone()), path(folder.join("Received")), Arc::new(Nobody), platform).unwrap();
        Self { folder, way, engine, asked: 0 }
    }

    fn new(name: &str, relay: &TestRelay) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-push-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut new = Self::start(folder, Arc::default());
        new.say(Act::SetUp { name: "Phone".into() });
        new.confirm();
        new.until(|shown| shown.words.is_some());
        new.say(Act::WordsSaved);
        new.use_relay(relay, 1);
        new
    }

    /// Closes Bound and opens it again.
    fn again(mut self) -> Self {
        self.engine.stop();
        Self::start(std::mem::take(&mut self.folder), self.way.clone())
    }

    fn use_relay(&mut self, relay: &TestRelay, code: u8) {
        *self.way.port.lock().unwrap() = relay.serve().rsplit_once(':').unwrap().1.parse().unwrap();
        let mut store = SqliteStore::open(&relay.folder.join("relay.sqlite")).unwrap();
        store.add_invite(hash_invite(&[code; 16]), http::now() + 60).unwrap();
        self.say(Act::AddRelay);
        self.until(|shown| matches!(&shown.adding_relay, Some(adding) if matches!(adding.step, AddingRelayStep::Code { .. })));
        self.say(Act::TakeRelayCode { text: write_relay_code(&Invite { relay: relay.address.clone(), code: [code; 16] }) });
        self.say(Act::AnswerRelay { yes: true });
        self.confirm();
        self.until(|shown| matches!(&shown.adding_relay, Some(adding) if matches!(adding.step, AddingRelayStep::Added { .. })));
        self.say(Act::StopAddingRelay);
    }

    fn say(&self, act: Act) {
        self.engine.act(act);
    }

    fn reach(&self, id: &str) {
        self.say(Act::SetReach { reach: Reach::At { id: id.into() } });
    }

    fn confirm(&mut self) {
        self.asked += 1;
        let number = self.asked;
        self.until(|shown| shown.asks_owner.as_ref().is_some_and(|asks| asks.number == number));
        self.say(Act::Confirm { number, presence: Presence::Confirmed });
    }

    #[track_caller]
    fn until(&self, is_so: impl Fn(&crate::Shown) -> bool) {
        wait(|| is_so(&self.engine.shown()), || format!("{:?}", self.engine.shown()));
    }

    #[track_caller]
    fn becomes(&self, push: PushState) {
        self.until(|shown| shown.push == push);
    }

    #[track_caller]
    fn is_online(&self) {
        self.until(|shown| shown.home.as_ref().and_then(|home| home.relay.as_ref()).is_some_and(|relay| relay.state == RelayState::Online));
    }

    fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut self.way.asked.lock().unwrap())
    }
}

impl Drop for Mine {
    fn drop(&mut self) {
        self.engine.stop();
        // It's empty once Bound was opened again.
        if !self.folder.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

#[track_caller]
fn wait(is_so: impl Fn() -> bool, what: impl Fn() -> String) {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < Duration::from_secs(20), "{}", what());
        thread::sleep(Duration::from_millis(10));
    }
}

/// The IDs that the relay has.
fn ids(relay: &TestRelay) -> Vec<String> {
    let records = relay.records();
    let mut all = records.prepare("SELECT token FROM push_token").unwrap();
    let ids = all.query_map([], |row| row.get::<_, Vec<u8>>(0)).unwrap();
    ids.map(|id| String::from_utf8(id.unwrap()).unwrap()).collect()
}

#[track_caller]
fn has(relay: &TestRelay, wanted: &[&str]) {
    wait(|| ids(relay) == wanted, || format!("{:?}", ids(relay)));
}

#[test]
fn a_relay_knows_how_to_reach_a_phone_while_its_owner_wants_that() {
    let relay = TestRelay::new("push-phone");
    let phone = Mine::new("phone", &relay);
    phone.is_online();
    assert_eq!((phone.engine.shown().push, phone.take_asked()), (PushState::Unknown, vec![]), "nobody has said whether Google is here");

    // Google is asked only once the relay has said that it can use it.
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Wanted);
    assert_eq!(phone.take_asked(), ["DELETE"]);
    phone.reach("first");
    phone.becomes(PushState::On);
    has(&relay, &["first"]);
    // Google often says the same again.
    phone.reach("first");
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.reach("first");
    phone.reach("second");
    has(&relay, &["second"]);
    // What's shown can still be from the first one, until it shows something that came later.
    phone.say(Act::SaveAutomatically { on: true });
    phone.until(|shown| shown.choices.saves_automatically && shown.push == PushState::On);
    assert_eq!(phone.take_asked(), ["PUT", "PUT"]);

    // At the next start it's known at once, also if the relay can't be reached, and the relay isn't told again.
    phone.way.is_cut.store(true, SeqCst);
    let mut phone = phone.again();
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::On);
    phone.way.is_cut.store(false, SeqCst);
    phone.say(Act::Woke);
    phone.is_online();
    phone.reach("second");
    phone.say(Act::Woke);
    phone.is_online();
    assert_eq!(phone.take_asked(), [""; 0]);

    // After an update, Google can have another.
    phone.reach("third");
    has(&relay, &["third"]);
    phone.becomes(PushState::On);

    // The owner turns notifications off, here or in Android.
    phone.say(Act::Notify { on: false });
    phone.becomes(PushState::Off);
    has(&relay, &[]);
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.say(Act::Notify { on: true });
    phone.becomes(PushState::Wanted);
    phone.reach("fourth");
    has(&relay, &["fourth"]);
    phone.becomes(PushState::On);
    phone.say(Act::SetReach { reach: Reach::Never });
    phone.becomes(PushState::Off);
    has(&relay, &[]);
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Wanted);
    phone.reach("fifth");
    has(&relay, &["fifth"]);
    phone.becomes(PushState::On);

    // The relay that the owner leaves forgets it.
    phone.say(Act::RemoveRelay);
    phone.confirm();
    phone.becomes(PushState::Off);
    has(&relay, &[]);
}

#[test]
fn nothing_changes_if_a_request_comes_twice() {
    let relay = TestRelay::new("push-twice");
    let phone = Mine::new("twice", &relay);
    let twice = |act: &dyn Fn()| {
        phone.way.repeats.store(true, SeqCst);
        act();
    };
    // The relay refuses the second one. Bound can't know that the first did it, and asks again on the next connection.
    twice(&|| phone.say(Act::SetReach { reach: Reach::Possible }));
    phone.becomes(PushState::Wanted);
    assert_eq!(phone.take_asked(), ["DELETE", "DELETE"]);
    twice(&|| phone.reach("first"));
    has(&relay, &["first"]);
    phone.becomes(PushState::On);
    assert_eq!((phone.take_asked(), ids(&relay)), (vec!["PUT".into(), "PUT".into()], vec!["first".into()]));
    twice(&|| phone.say(Act::Notify { on: false }));
    has(&relay, &[]);
    wait(|| phone.way.asked.lock().unwrap().len() == 2, || "asked once".into());
    phone.until(|shown| shown.push == PushState::Off);
    assert_eq!(phone.take_asked(), ["DELETE", "DELETE"]);
}

#[test]
fn without_push_at_the_relay_google_is_never_needed() {
    let relay = TestRelay::new("without-google");
    let phone = Mine::new("without", &relay);
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Off);
    assert_eq!(phone.take_asked(), ["DELETE"]);
}

#[test]
fn what_was_turned_off_without_a_connection_ends_later() {
    let relay = TestRelay::new("push-later");
    let phone = Mine::new("later", &relay);
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Wanted);
    phone.reach("first");
    has(&relay, &["first"]);
    phone.becomes(PushState::On);
    phone.way.is_cut.store(true, SeqCst);
    phone.say(Act::Woke);
    phone.say(Act::Notify { on: false });
    phone.becomes(PushState::Off);
    assert_eq!(ids(&relay), ["first"]);
    let phone = phone.again();
    phone.way.is_cut.store(false, SeqCst);
    phone.say(Act::SetReach { reach: Reach::Never });
    has(&relay, &[]);
}

#[test]
fn bound_asks_again_if_it_ended_before_the_relay_answered() {
    let relay = TestRelay::new("push-unanswered");
    let phone = Mine::new("unanswered", &relay);
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Wanted);
    phone.way.loses.store(true, SeqCst);
    phone.reach("first");
    has(&relay, &["first"]);
    wait(|| phone.way.is_cut.load(SeqCst), || "the answer came".into());
    let phone = phone.again();
    phone.way.is_cut.store(false, SeqCst);
    // The app knows no ID after it started, until it has asked Google.
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Wanted);
    phone.reach("first");
    phone.becomes(PushState::On);
    assert_eq!(ids(&relay), ["first"]);
}

#[test]
fn deleting_the_identity_ends_it() {
    let relay = TestRelay::new("push-delete");
    let mut phone = Mine::new("delete", &relay);
    phone.say(Act::SetReach { reach: Reach::Possible });
    phone.becomes(PushState::Wanted);
    phone.reach("first");
    has(&relay, &["first"]);
    phone.say(Act::DeleteIdentity);
    phone.confirm();
    phone.until(|shown| shown.stage == Stage::New);
    phone.becomes(PushState::Off);
    has(&relay, &[]);
}

#[test]
fn a_pc_says_nothing_about_push() {
    let relay = TestRelay::new("push-pc");
    let phone = Mine::new("pc", &relay);
    phone.is_online();
    phone.say(Act::Notify { on: false });
    phone.say(Act::Notify { on: true });
    phone.say(Act::Woke);
    phone.is_online();
    assert_eq!((phone.engine.shown().push, phone.take_asked()), (PushState::Unknown, vec![]));
}
