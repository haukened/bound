//! The thread that decides everything. Whatever takes long is a job on another thread, which hands its result
//! back here.
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::RecvTimeoutError,
    },
    thread,
    time::{Duration, Instant},
};

use bound_ffi::*;

use crate::{
    Screen,
    adding::{Around, Visit},
    carrier::Links,
    failure::{Done, Failure},
    files::Files,
    log::{Detail, Log},
    near::Near,
    net::{Event, Net, on_a_thread},
    notices::Notices,
    people::OwnersPeople,
    platform::{OwnersKeyState, Platform},
    push::Pushing,
    recover::Recovering,
    relay::Relay,
    shown::*,
    their_relays::TheirRelays,
    vault::{Asking, Vault, hex, random_name},
};

/// Something to do later, on this thread.
pub type Then = Box<dyn FnOnce(&mut Work) -> Done + Send>;

/// What to do once the owner has confirmed it. Whoever signs for them needs the [`Asking`], and lets go of it when
/// that's over.
type Confirmed = Box<dyn FnOnce(&mut Work, &Arc<Asking>) -> Done + Send>;

/// What else can arrive, besides what the network says.
pub enum Own {
    /// A screen asked for something.
    Look,
    /// A job is done.
    Then(Then),
}

/// What a screen can ask for.
pub enum Asked {
    Act(Act),
    Stop,
}

/// What screens asked for, in order. They never wait for room, which what comes from the network has to.
pub type Asks = Arc<Mutex<VecDeque<Asked>>>;

/// Something that the owner has to confirm first.
struct Pending {
    asks: AsksOwner,
    /// What to say if it doesn't work, such as "Not removed".
    failure: &'static str,
    /// Whether it's of no use once adding a device ends.
    is_for_adding: bool,
    act: Confirmed,
    asking: Arc<Asking>,
}

pub struct Work {
    pub platform: Platform,
    pub vault: Vault,
    pub net: Net<Own>,
    pub log: Log,
    pub stage: Stage,
    pub identity: Option<Arc<Identity>>,
    pub near: Near,
    pub files: Files,
    pub notices: Notices,
    /// The owner's relay.
    pub relay: Relay,
    pub push: Pushing,
    pub their_relays: TheirRelays,
    /// Connections to relays.
    pub links: Links,
    /// The device is on a network that costs something.
    pub is_metered: bool,
    pub recovering: Recovering,
    pub around: Around,
    pub adding: Option<Visit>,
    pub people: OwnersPeople,
    /// Only while the owner's identity is being deleted.
    pub deletion: Option<Deletion>,
    pub problem: Option<Problem>,
    /// The recovery words, while they're on screen.
    pub words: Option<Vec<String>>,
    pub is_recovery_key_saved: bool,
    /// What the safe said last.
    pub owners_key: OwnersKeyState,
    /// Something was saved, so it has to be read again.
    pub is_outdated: bool,
    pending: Option<Pending>,
    /// How often the owner was asked.
    asked: u32,
    /// Whether what they were asked last is over. It can go on after they've confirmed it.
    is_asking_over: Arc<AtomicBool>,
    timers: Vec<(Instant, Then)>,
    /// How often something broke. Jobs from before that don't count any more.
    round: u32,
    pub asks: Asks,
    shown: Arc<Mutex<Shown>>,
    pub screen: Arc<dyn Screen>,
}

/// How often a connection wants to know that time passes.
const SECOND: Duration = Duration::from_secs(1);
/// Between two changes on screen. A file that moves makes thousands.
const SHORTEST_LOOK: Duration = Duration::from_millis(50);

impl Work {
    pub fn new(folder: PathBuf, received: PathBuf, shown: Arc<Mutex<Shown>>, screen: Arc<dyn Screen>, platform: Platform) -> Done<Self> {
        let vault = Vault::new(&folder, &platform)?;
        Ok(Self {
            files: Files::new(received, &vault.settings),
            notices: Notices::new(random_name()?),
            people: OwnersPeople::new(&vault.settings),
            deletion: None,
            log: vault.log.clone(),
            vault,
            net: Net::new(&platform),
            stage: Stage::Loading,
            identity: None,
            near: Near::default(),
            relay: Relay::default(),
            push: Pushing::default(),
            their_relays: TheirRelays::default(),
            links: Links::new(platform.carrier.clone()),
            is_metered: platform.phone.as_ref().is_some_and(|phone| phone.is_metered),
            recovering: Recovering::default(),
            around: Around::default(),
            adding: None,
            problem: None,
            words: None,
            is_recovery_key_saved: true,
            owners_key: OwnersKeyState::There,
            is_outdated: true,
            pending: None,
            asked: 0,
            is_asking_over: Arc::new(true.into()),
            timers: vec![],
            round: 0,
            asks: Asks::default(),
            shown,
            screen,
            platform,
        })
    }

    /// Returns once the owner quits. After an error in Bound itself, they see that it can't go on, and can try again.
    pub fn run(&mut self) {
        self.is_whole(Self::settle_leftovers);
        while !self.is_whole(Self::decide) {}
        self.is_whole(Self::say_goodbye);
    }

    /// Does this, and returns whether there was no error in Bound itself.
    fn is_whole(&mut self, act: impl FnOnce(&mut Self)) -> bool {
        let is_whole = catch_unwind(AssertUnwindSafe(|| act(self))).is_ok();
        if !is_whole {
            self.break_off();
            // If it comes again at once, there's time for something else.
            thread::sleep(Duration::from_millis(250));
        }
        is_whole
    }

    /// Nothing that's in memory can be relied on now, so it's all let go. What's saved is read when the owner tries
    /// again.
    fn break_off(&mut self) {
        self.round += 1;
        self.log.add("app", "Stopped by an error", &[]);
        for stop in [Self::stop_adding, Self::stop_near, Self::forget_relay, Self::stop_their_relays, Self::stop_recovering] {
            // That may be what went wrong.
            let _ = catch_unwind(AssertUnwindSafe(|| stop(self)));
        }
        self.net.close_all();
        self.near.forget_all();
        self.files.forget_all();
        self.vault.close();
        (self.adding, self.pending, self.words, self.identity, self.deletion) = (None, None, None, None, None);
        self.people = OwnersPeople::new(&self.vault.settings);
        self.timers.clear();
        (self.is_outdated, self.stage) = (false, Stage::Failed);
    }

    fn decide(&mut self) {
        let (mut ticked, mut shown, mut has_news) = (Instant::now(), None::<Instant>, true);
        loop {
            if std::mem::take(&mut self.is_outdated) {
                let before = self.stage;
                self.load();
                if self.stage != before {
                    self.look_at_owners_key();
                }
            }
            let now = Instant::now();
            let look = has_news.then(|| shown.map_or(now, |shown| shown + SHORTEST_LOOK));
            if look.is_some_and(|look| look <= now) {
                self.show();
                self.tell_news();
                (shown, has_news) = (Some(now), false);
            }
            let tick = ticked + if self.adding.is_some() { SECOND / 4 } else { SECOND };
            let next = [Some(tick), look.filter(|_| has_news), self.timers.iter().map(|(time, _)| *time).min()];
            let wait = next.into_iter().flatten().min().unwrap_or(tick).saturating_duration_since(now);
            match self.net.next(wait) {
                Err(RecvTimeoutError::Disconnected) => return,
                Ok(Event::Own(Own::Look)) => {}
                Ok(Event::Own(Own::Then(then))) => self.note(|work| then(work)),
                Ok(event) => self.note(|work| work.network(event)),
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Also after any other event: if there was no room to say that something was asked, there are others.
            while let Some(asked) = self.next_asked() {
                match asked {
                    Asked::Act(act) => self.act(act),
                    Asked::Stop => return,
                }
            }
            has_news |= look.is_none_or(|look| look > now) || self.is_outdated;
            let now = Instant::now();
            let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.timers).into_iter().partition(|(time, _)| *time <= now);
            self.timers = later;
            for (_, then) in due {
                self.note(|work| then(work));
            }
            if ticked + if self.adding.is_some() { SECOND / 4 } else { SECOND } <= now {
                ticked = now;
                self.note(Self::tick);
            }
        }
    }

    fn next_asked(&self) -> Option<Asked> {
        self.asks.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }

    fn say_goodbye(&mut self) {
        self.pending = None;
        self.stop_adding();
        self.stop_near();
        self.stop_relay();
        self.stop_their_relays();
        self.net.stop();
        // What was sent last needs a moment to leave.
        thread::sleep(Duration::from_millis(500));
    }

    fn tick(&mut self) -> Done {
        if self.adding.is_some() {
            self.tick_adding();
        }
        self.tick_near();
        self.tick_relay();
        self.tick_their_relays();
        self.tick_files();
        Ok(())
    }

    fn network(&mut self, event: Event<Own>) -> Done {
        match event {
            Event::Received(number, bytes) if self.is_adding_on(number) => self.adding_received(number, &bytes),
            Event::Closed(number) if self.is_adding_on(number) => self.adding_closed(number),
            Event::Found(crate::net::Service::Pairing, ..)
            | Event::Gone(crate::net::Service::Pairing, ..)
            | Event::Accepted(crate::net::Service::Pairing, ..)
            | Event::Connected(crate::net::Service::Pairing, ..) => self.adding_network(event),
            event => return self.near_network(event),
        }
        Ok(())
    }

    // MARK: Doing things

    /// Nobody asked for this just now, so what goes wrong is only for the log.
    pub fn note(&mut self, act: impl FnOnce(&mut Self) -> Done) {
        self.try_to("app", "Not done", act);
    }

    /// The same, where the log has its own words for what goes wrong.
    pub fn try_to(&mut self, category: &'static str, failure: &'static str, act: impl FnOnce(&mut Self) -> Done) {
        if let Err(error) = act(self) {
            self.log.add(category, failure, &[Detail::Error(&error)]);
        }
    }

    /// The owner asked for this, and hears if it doesn't work.
    pub fn attempt(&mut self, failure: &'static str, act: impl FnOnce(&mut Self) -> Done) {
        if let Err(error) = act(self) {
            self.fail(failure, &error);
        }
    }

    pub fn fail(&mut self, failure: &'static str, error: &Failure) {
        self.problem = Some(self.problem_with(failure, error));
    }

    /// Says what failed, and what to do about it if there's anything.
    pub fn problem_with(&self, failure: &'static str, error: &Failure) -> Problem {
        self.log.add("app", failure, &[Detail::Error(error)]);
        if matches!(error, Failure::Bound(BoundError::DiskFull)) {
            return Problem::new(format!("{failure}, storage full"));
        }
        Problem::with(failure, self.platform.wording.restart())
    }

    /// Has the screen check that the owner is there, and then does this.
    pub fn confirm(&mut self, what: impl Into<String>, failure: &'static str, act: impl FnOnce(&mut Self, &Arc<Asking>) -> Done + Send + 'static) {
        if self.can_confirm() {
            self.ask_owner(what.into(), true, failure, false, Box::new(act));
        }
    }

    /// The same for something that signs nothing. On a phone whose owner's key can't be used, it goes on without asking if
    /// there's nothing to ask for.
    pub fn confirm_presence(
        &mut self,
        what: impl Into<String>,
        failure: &'static str,
        act: impl FnOnce(&mut Self, &Arc<Asking>) -> Done + Send + 'static,
    ) {
        self.ask_owner(what.into(), false, failure, false, Box::new(act));
    }

    /// The same for adding a device. If the owner isn't there, nothing is added.
    pub fn confirm_adding(&mut self, what: String, act: impl FnOnce(&mut Self, &Arc<Asking>) -> Done + Send + 'static) {
        self.pending = None;
        if let Some(problem) = self.why_not_confirmed() {
            return self.give_up_adding(problem);
        }
        if !self.ask_owner(what, true, "Not added", true, Box::new(act)) {
            self.cancel_adding();
        }
    }

    /// Returns whether they're asked.
    fn ask_owner(&mut self, what: String, opens_key: bool, failure: &'static str, is_for_adding: bool, act: Confirmed) -> bool {
        // One thing at a time. What was confirmed before may still go on, and its yes isn't for this.
        if self.pending.is_some() || !self.is_asking_over.load(Ordering::Acquire) {
            return false;
        }
        self.asked += 1;
        let asking = self.vault.asking(self.asked);
        self.is_asking_over = asking.is_over();
        self.pending = Some(Pending { asks: AsksOwner { number: self.asked, what, opens_key }, failure, is_for_adding, act, asking });
        true
    }

    /// Adding ended, so there's nothing left to confirm.
    pub fn forget_confirming_adding(&mut self) {
        self.pending = self.pending.take().filter(|pending| !pending.is_for_adding);
    }

    fn confirmed(&mut self, number: u32, presence: Presence) {
        let Some(pending) = self.pending.take_if(|pending| pending.asks.number == number) else { return };
        let opens_key = pending.asks.opens_key;
        if presence != Presence::Confirmed {
            self.look_at_owners_key();
        }
        // Without a screen lock, nobody could ever say yes. This signs nothing.
        let can_do_without = presence == Presence::NoPin && !opens_key && self.owners_key != OwnersKeyState::There;
        let presence = if can_do_without { Presence::Confirmed } else { presence };
        match presence {
            Presence::Confirmed => {
                let result = (pending.act)(self, &pending.asking);
                // Only now, or later if a job has it too.
                drop(pending.asking);
                if result.is_err() {
                    self.look_at_owners_key();
                }
                match result {
                    Ok(()) => {}
                    Err(_) if opens_key && self.why_not_confirmed().is_some() => self.say_why_not(pending.is_for_adding),
                    Err(Failure::NotConfirmed) if pending.is_for_adding => self.cancel_adding(),
                    Err(Failure::NotConfirmed) => {}
                    Err(error) if pending.is_for_adding => {
                        let problem = self.problem_with(pending.failure, &error);
                        self.give_up_adding(problem);
                    }
                    Err(error) => self.fail(pending.failure, &error),
                }
            }
            Presence::Refused | Presence::NoPin if opens_key && self.why_not_confirmed().is_some() => self.say_why_not(pending.is_for_adding),
            // The owner cancelled, so there's nothing to tell them.
            Presence::Refused if pending.is_for_adding => self.cancel_adding(),
            Presence::Refused => {}
            Presence::NoPin => {
                let wording = self.platform.wording;
                let problem = Problem::with(format!("{}, {}", pending.failure, wording.nothing_to_confirm_with), wording.how_to_confirm);
                if pending.is_for_adding { self.give_up_adding(problem) } else { self.problem = Some(problem) }
            }
        }
    }

    /// What they were asked for needs their key, and that can't be used.
    fn say_why_not(&mut self, is_for_adding: bool) {
        match self.why_not_confirmed() {
            Some(problem) if is_for_adding => self.give_up_adding(problem),
            problem => self.problem = problem,
        }
    }

    /// Does something long on another thread, and the rest here once that's done.
    pub fn job<T: Send + 'static>(&mut self, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Self, T) -> Done + Send + 'static) {
        let (events, round) = (self.net.events(), self.round);
        self.spawn(Box::new(move || {
            let result = work();
            let then: Then = Box::new(move |work| if work.round == round { then(work, result) } else { Ok(()) });
            let _ = events.send(Event::Own(Own::Then(then)));
        }));
    }

    /// Does this on another thread, as soon as the system has room for one. An error in Bound itself counts here too.
    pub fn spawn(&mut self, act: Box<dyn FnOnce() + Send>) {
        let (events, act) = (self.net.events(), Arc::new(Mutex::new(Some(act))));
        let take = move || act.lock().unwrap_or_else(PoisonError::into_inner).take();
        let started = on_a_thread({
            let take = take.clone();
            move || {
                let Some(act) = take() else { return };
                if let Err(error) = catch_unwind(AssertUnwindSafe(act)) {
                    let _ = events.send(Event::Own(Own::Then(Box::new(|_| resume_unwind(error)))));
                }
            }
        });
        if started.is_err() {
            self.after(SECOND, move |work| {
                take().into_iter().for_each(|act| work.spawn(act));
                Ok(())
            });
        }
    }

    pub fn after(&mut self, time: Duration, act: impl FnOnce(&mut Self) -> Done + Send + 'static) {
        self.timers.push((Instant::now() + time, Box::new(act)));
    }

    // MARK: What the owner asked for

    fn act(&mut self, act: Act) {
        match act {
            Act::SetUp { name } => self.set_up(name),
            Act::Join { name } => self.join(name),
            Act::ShowWords => self.show_words(),
            Act::WordsSaved => self.attempt("Not saved", Self::words_saved),
            Act::WordsLater => self.words = None,
            Act::ReplaceRecoveryKey { words } => self.replace_recovery_key(words),
            Act::Confirm { number, presence } => self.confirmed(number, presence),
            Act::SawProblem => self.problem = None,
            Act::OpenAgain => self.is_outdated = true,
            Act::StartAgain => self.start_again(),
            Act::AddDevice => self.add_device(),
            Act::ChooseEntry { entry } => self.choose_entry(entry),
            Act::TypeDigits { digits } => self.type_digits(digits),
            Act::TakeScanned { text } => self.take_scanned(&text),
            Act::Answer { yes } => {
                if yes {
                    self.accept_adding()
                } else {
                    self.stop_adding()
                }
            }
            Act::StopAdding => self.stop_adding(),
            Act::RemoveDevice { device } => self.remove_device(device),
            Act::Limit { device, sends, receives, uses_relay } => self.limit_device(device, DeviceRules { sends, receives, uses_relay }),
            Act::Pick { files, receiver } => self.pick(files, receiver),
            Act::Send { receiver, hours, number } => self.send(receiver, hours, number),
            Act::Unpick => self.files.unpick(),
            Act::Cancel { file } => self.change_file("Not cancelled, already received", |transfers| transfers.cancel(file)),
            Act::Retry { file } => self.retry_file(file),
            Act::Save { file } => self.change_file("Not saved, no longer available", |transfers| transfers.accept(file)),
            Act::Decline { file } => self.decline(file),
            Act::Clear => self.attempt("Not cleared", Self::clear_files),
            Act::UseFolder { folder } => self.attempt("Not changed", |work| work.use_folder(&folder)),
            Act::SaveAutomatically { on } => self.attempt("Not changed", |work| work.vault.settings.turn(crate::files::SAVES_AUTOMATICALLY, on)),
            Act::ExpireAfter { hours } => self.attempt("Not changed", |work| work.vault.settings.set(crate::files::HOURS, Some(&hours.to_string()))),
            Act::UseCellular { most } => self.attempt("Not changed", |work| work.use_cellular(most)),
            Act::GoNow { file } => self.attempt("Not changed", |work| work.go_now(&file)),
            Act::Metered { on } => self.note_metered(on),
            Act::Notify { on } => self.attempt("Not changed", |work| {
                work.vault.settings.turn(crate::notices::IS_QUIET, !on)?;
                work.update_push()
            }),
            Act::SetReach { reach } => self.set_reach(reach),
            Act::See { sight } => {
                let (before, now) = (self.notices.sight == Sight::Closed, sight == Sight::Closed);
                if before != now {
                    self.log.add("app", if now { "Left the screen" } else { "On screen" }, &[]);
                }
                self.notices.sight = sight;
                if before && !now {
                    self.look_at_owners_key();
                }
                // While the system asks the owner to confirm something, Bound isn't on screen either.
                if now && self.platform.phone.is_some() && self.pending.is_none() {
                    self.left_adding();
                }
            }
            Act::StartLog { version } => self.attempt("Not changed", |work| work.log.start(&version)),
            Act::StopLog => self.attempt("Not changed", |work| work.log.stop()),
            Act::AddRelay => self.add_relay(),
            Act::TakeRelayCode { text } => self.take_relay_code(&text),
            Act::TypeRelayCode => self.type_relay_code(),
            Act::AnswerRelay { yes } => self.answer_relay(yes),
            Act::StopAddingRelay => self.stop_adding_relay(),
            Act::RemoveRelay => self.remove_relay(),
            Act::AskRelayUsage => self.ask_relay_usage(),
            Act::FindDevices { words, address } => self.find_devices(&words, &address),
            Act::Recover { name, lost } => self.recover(name, lost),
            Act::StopRecovering => self.stop_recovering(),
            Act::Woke => {
                self.is_outdated = true;
                self.stop_near();
                self.rest_relay();
                self.stop_their_relays();
            }

            Act::Preview { file, on } => self.files.show_preview(file, on),
            Act::AddPerson => self.add_person(),
            Act::SetOwnName { name } => self.set_own_name(name),
            Act::StopAskingOwnName => self.people.asks_own_name = false,
            Act::RenamePerson { person, name } => self.rename_person(person, name),
            Act::UseNewName { person } => self.use_new_name(person),
            Act::RemovePerson { person } => self.remove_person(person),
            Act::ApprovePeople => self.approve_people(),
            Act::KeepPeople => self.keep_people(),
            Act::SawPerson { person } => self.note(|work| work.saw_person(&person)),
            Act::FinishAddingPerson => self.people.just_added = None,
            Act::ShowToPeople { on } => self.attempt("Not changed", |work| work.show_to_people(on)),

            Act::Settle { keep_this, words } => self.settle(keep_this, &words),
            Act::DeleteIdentity => self.delete_identity(),
            Act::DeleteOnlyHere => self.delete_only_here(),
            Act::StopDeleting => self.attempt("Not changed", Self::stop_deleting),
        }
    }

    // MARK: Opening

    /// Reads everything again that was saved.
    pub fn load(&mut self) {
        self.log.add("app", "Opening", &[]);
        match self.vault.open() {
            Ok(None) => {
                self.stop_near();
                self.forget_relay();
                self.stop_their_relays();
                (self.stage, self.identity) = (Stage::New, None);
                self.files.forget();
                self.note(Self::forget_people);
            }
            Ok(Some(identity)) => {
                if let Ok(is_saved) = self.vault.is_recovery_key_saved() {
                    self.is_recovery_key_saved = is_saved;
                }
                let is_removed = identity.is_removed();
                self.identity = Some(identity);
                if is_removed {
                    self.stop_near();
                    self.forget_relay();
                    self.stop_their_relays();
                    self.stop_adding();
                    self.stage = Stage::Removed;
                    self.note(Self::forget_people);
                    return;
                }
                self.stage = Stage::Ready;
                self.resume_deleting();
                self.refresh_files();
                self.settle_photos();
                self.settle_copies();
                self.load_people();
                // Nothing may come or go while the owner's identity is being deleted.
                if self.deletion.is_none() {
                    self.note(Self::use_relay);
                    self.note(Self::use_their_relays);
                    self.try_to("nearby", "Not looking for devices", Self::use_near);
                }
            }
            Err(error) => {
                self.log.add("app", "Opening failed", &[Detail::Error(&error)]);
                self.stop_near();
                self.stop_relay();
                self.stop_their_relays();
                self.stage = Stage::Failed;
            }
        }
    }

    // MARK: What's shown

    fn show(&mut self) {
        let mut new = self.now_shown();
        new.is_idle = crate::idle::is_idle(&new);
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if *shown != new {
            *shown = new;
            drop(shown);
            self.screen.changed();
        }
    }

    pub fn now_shown(&self) -> Shown {
        Shown {
            stage: self.stage,
            is_busy: self.pending.is_some() || self.files.is_busy() || self.relay.is_registering || self.recovering.is_busy(),
            problem: self.problem.clone(),
            asks_owner: self.pending.as_ref().map(|pending| pending.asks.clone()),
            words: self.words.clone(),
            adding: self.adding.as_ref().map(Visit::shown),
            to_send: self.shown_to_send(),
            home: self.identity.as_ref().filter(|_| self.stage == Stage::Ready).map(|identity| self.shown_home(identity)),
            choices: self.choices(),
            adding_relay: self.relay.adding.clone(),
            recovery: self.recovering.shown.clone(),
            deletion: self.deletion.clone(),
            is_idle: false,
            push: self.shown_push(),
        }
    }

    fn shown_home(&self, identity: &Identity) -> Home {
        let near = self.near.devices();
        let mut devices: Vec<_> = identity.devices().into_iter().map(|device| self.shown_device(device, &near)).collect();
        devices.sort_by_key(|device| !device.is_this_device);
        let files = self.shown_files(identity);
        Home {
            id: shown_id(&identity.id()),
            recovery_key_saved: self.is_recovery_key_saved,
            can_change_devices: identity.can_change_devices(),
            can_send: self.can_send(identity),
            is_in_conflict: identity.conflict().is_some(),
            conflict: identity.conflict().map(|conflict| crate::conflict::shown(conflict, self.platform.wording.device)),
            people: self.shown_people(identity),
            key_place: self.vault.key_place(),
            cannot_confirm: self.cannot_confirm(),
            devices,
            menu: crate::menu::menu(&self.files.all, &files),
            files,
            relay: self.shown_relay(),
        }
    }

    /// Whether there's anybody or anything to send to.
    pub fn can_send(&self, identity: &Identity) -> bool {
        !receivers(identity).is_empty() || self.receiving_people().iter().any(|person| person.status == PersonStatus::Ready)
    }

    /// Whether `Act::Send` can send to this one of the owner's devices now.
    fn can_send_to_device(&self, device: &[u8]) -> bool {
        let can_receive = |identity: &Arc<Identity>| receivers(identity).iter().any(|one| one.id == device);
        self.why_not_sent().is_none() && self.identity.as_ref().is_some_and(can_receive)
    }

    pub fn shown_device(&self, device: DeviceInfo, near: &std::collections::BTreeSet<Vec<u8>>) -> ShownDevice {
        ShownDevice {
            name: shown_name(&device),
            is_this_device: device.is_this_device,
            is_nearby: near.contains(&device.id),
            added: device.added,
            last_contact: device.last_contact,
            in_hardware: device.in_hardware,
            can_send: self.can_send_to_device(&device.id),
            is_outdated: device.may_miss_a_removal || self.people.is_outdated_on(&device.id),
            sends: device.rules.sends,
            receives: device.rules.receives,
            uses_relay: device.rules.uses_relay,
            id: device.id,
        }
    }
}

/// In groups of four, as it's printed.
fn shown_id(id: &[u8]) -> String {
    id.chunks(2).map(hex).collect::<Vec<_>>().join(" ")
}

pub fn shown_name(device: &DeviceInfo) -> String {
    device.name.clone().unwrap_or_else(|| "Unknown device".into())
}

/// The other devices that this one may send to.
pub fn receivers(identity: &Identity) -> Vec<DeviceInfo> {
    let devices = identity.devices();
    if !devices.iter().any(|device| device.is_this_device && device.rules.sends) {
        return vec![];
    }
    devices.into_iter().filter(|device| !device.is_this_device && device.rules.receives).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
