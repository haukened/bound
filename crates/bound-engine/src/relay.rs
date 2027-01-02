//! Stays in touch with the owner's relay for as long as there's one, adds it and removes it. `RelayLink.swift` has
//! the same rules.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use bound_ffi::*;

use crate::{
    carrier::Whose,
    failure::Done,
    files::{decimal_size, shown_size},
    log::Detail,
    platform::Wording,
    shown::*,
    vault::{Vault, now},
    web::Cancel,
    work::Work,
};

#[derive(Default)]
pub struct Relay {
    /// The relay in use, without `https://`.
    pub address: Option<String>,
    pub state: RelayState,
    /// Known once the relay was asked.
    usage: Option<Usage>,
    /// Files that the relay doesn't take.
    pub not_taken: BTreeMap<Vec<u8>, RelayRefusal>,
    /// The relay takes nothing from people, and whether this connection's relay has said so.
    has_people_off: bool,
    has_refused_people: bool,
    /// Which identity the connection is for. Empty while there's none.
    version: Vec<u8>,
    link: Option<u64>,
    /// When the current connection began to work.
    online_since: Option<Instant>,
    /// When files may go, and whether they may by now.
    ready_at: Option<Instant>,
    is_ready: bool,
    retry: Option<Instant>,
    /// How often in a row it couldn't be reached.
    failures: u32,
    /// Whom files could go to directly when the connection last heard of that.
    near: BTreeSet<Vec<u8>>,
    /// When to talk to a relay that the owner left, in seconds since 1970.
    next_farewell: Option<u64>,

    /// Adding a relay, while that's on screen.
    pub adding: Option<AddingRelay>,
    code: Option<Arc<RelayCode>>,
    /// A relay is being asked to let the owner in.
    pub is_registering: bool,
    /// The device that's being added is the owner's second.
    is_setup: bool,
}

struct Usage {
    used: u64,
    allowed: u64,
    largest_file: u64,
}

/// Other devices get a moment to be found first, as files go to them directly.
pub const MOMENT: Duration = Duration::from_secs(2);
/// After this long, any file that waited at the relay has been opened.
const INBOX: Duration = Duration::from_secs(600);
/// How long to leave a relay alone that couldn't be told that the owner left it, in seconds.
const FAREWELL_PAUSE: u64 = 600;
/// For the log.
const CONFLICT: &str = "Conflict not saved";
/// The relay was told.
const TOLD: u64 = u64::MAX;

/// Somewhere from 0 to 1.
pub fn random_part() -> f64 {
    let mut byte = [0];
    let _ = getrandom::fill(&mut byte);
    f64::from(byte[0]) / 255.0
}

/// How long to wait after a relay couldn't be reached this often in a row, in seconds.
pub fn pause(failures: u32) -> f64 {
    (2.5 * f64::from(1 << failures.min(6))).min(60.0)
}

impl Relay {
    pub fn largest_file(&self) -> Option<u64> {
        self.usage.as_ref().map(|usage| usage.largest_file)
    }

    /// Whether any file that waited at the relay has been opened by now.
    pub fn has_checked_inbox(&self) -> bool {
        self.online_since.is_some_and(|since| since.elapsed() > INBOX)
    }

    /// Another device is about to be added.
    pub fn note_adding_device(&mut self, identity: &Identity) {
        self.is_setup = !identity.had_others();
    }
}

impl Work {
    // MARK: Staying in touch

    /// Connects to the identity's relay, if it has one. Called again whenever the identity may have changed.
    pub fn use_relay(&mut self) -> Done {
        let identity = self.vault.identity()?;
        let address = identity.relay();
        let is_new = address != self.relay.address;
        if is_new {
            (self.relay.usage, self.relay.has_people_off) = (None, false);
        }
        if is_new || self.relay.version.is_empty() {
            self.relay.state = RelayState::Connecting;
        }
        self.relay.address = address;
        self.note_other_added_relay();
        if !identity.devices().iter().any(|device| device.is_this_device && device.rules.uses_relay) {
            self.stop_relay();
            self.relay.state = RelayState::TurnedOff;
            return Ok(());
        }
        self.note(Self::say_farewells);
        if self.relay.address.is_none() {
            self.rest_relay();
            return Ok(());
        }
        // Only people changed, or nothing did.
        if self.relay.version == identity.version() && self.relay.link.is_some() {
            self.update_relay();
            return Ok(());
        }
        (self.relay.version, self.relay.failures) = (identity.version(), 0);
        self.connect_to_relay()
    }

    /// Ends every connection. The address stays, to be shown.
    pub fn stop_relay(&mut self) {
        self.rest_relay();
        for link in self.links.farewells().into_values() {
            self.end_link(link);
        }
        self.relay.next_farewell = None;
    }

    /// Ends the connection to the relay in use. The next time that it's used, it starts afresh.
    pub fn rest_relay(&mut self) {
        self.end_relay();
        self.relay.version.clear();
    }

    /// This device belongs to no owner now.
    pub fn forget_relay(&mut self) {
        self.stop_relay();
        self.relay = Relay::default();
    }

    fn connect_to_relay(&mut self) -> Done {
        self.end_relay();
        self.log.add("relay", "Connecting", &[]);
        let (identity, signer, transfers) = (self.vault.identity()?, self.vault.signer()?, self.vault.transfers()?);
        self.relay.has_refused_people = false;
        let Ok(connection) = RelayConnection::open(&identity, signer, transfers) else {
            // The owner decided that this device doesn't use it.
            self.relay.state = RelayState::Refused;
            return Ok(());
        };
        let opened = self.open_link(Whose::Own, connection);
        if opened.is_err() {
            self.relay.state = RelayState::Offline;
            self.connect_again(60.0);
        }
        self.relay.link = Some(opened?);
        Ok(())
    }

    fn end_relay(&mut self) {
        if let Some(link) = self.relay.link.take() {
            self.end_link(link);
        }
        let relay = &mut self.relay;
        (relay.retry, relay.ready_at, relay.is_ready, relay.online_since) = (None, None, false, None);
        self.push.forget_relay();
    }

    fn connect_again(&mut self, seconds: f64) {
        self.log.add("relay", "Next try, in seconds", &[Detail::Number(seconds as u64)]);
        // Not all devices at the same moment.
        self.relay.retry = Some(Instant::now() + Duration::from_secs_f64(seconds * (0.8 + 0.4 * random_part())));
    }

    /// The system didn't open a key. The next connection asks for it again.
    pub fn try_keys_again(&mut self) {
        if self.relay.link.is_some() && self.relay.retry.is_none() {
            self.connect_again(60.0);
        }
    }

    /// The owner sent or stopped something, or another device came near or went.
    pub fn update_relay(&mut self) {
        let Some(link) = self.relay.link.filter(|_| self.relay.is_ready) else { return };
        let near = self.near_for_relay();
        self.relay.near.clone_from(&near);
        self.ask_link(link, move |connection| connection.update_transfers(near.into_iter().collect()));
    }

    /// The connection to the relay, if it works.
    pub fn online_relay(&self) -> Option<u64> {
        self.relay.link.filter(|_| self.relay.online_since.is_some())
    }

    /// Whom files can go to directly, or come from.
    fn near_for_relay(&self) -> BTreeSet<Vec<u8>> {
        self.near.devices().into_iter().chain(self.near.people()).collect()
    }

    /// Finds out how much of the relay is in use.
    pub fn ask_relay_usage(&mut self) {
        if let Some(link) = self.relay.link {
            self.ask_link(link, RelayConnection::ask_usage);
        }
    }

    pub fn tick_relay(&mut self) {
        let now_is = Instant::now();
        if self.relay.retry.is_some_and(|time| time <= now_is) {
            self.note(Self::connect_to_relay);
        }
        if self.relay.ready_at.take_if(|time| *time <= now_is).is_some() {
            self.relay.is_ready = true;
            self.relay.has_people_off &= self.relay.has_refused_people;
            self.update_relay();
        }
        if self.relay.is_ready && self.near_for_relay() != self.relay.near {
            self.update_relay();
        }
        if self.relay.next_farewell.is_some_and(|time| time <= now()) {
            self.note(Self::say_farewells);
        }
    }

    /// What only a connection to the owner's own relay asks for.
    pub fn own_relay_step(&mut self, link: u64, step: RelayStep) -> Done {
        match step {
            RelayStep::Connected => {
                self.log.add("relay", "Connected", &[]);
                let now = Instant::now();
                let relay = &mut self.relay;
                (relay.state, relay.failures, relay.online_since, relay.ready_at) = (RelayState::Online, 0, Some(now), Some(now + MOMENT));
                // It may have been updated, and take what it didn't before.
                relay.not_taken.clear();
                self.refresh_files();
                self.note(Self::begin_push);
            }
            RelayStep::Save { secrets } => {
                self.try_to("relay", "Not saved", |work| work.save_from_relay(link, &secrets));
                // Otherwise it's read again later.
                if self.links.is_open(link) {
                    self.relay_ended(RelayProblem::Offline);
                }
            }
            RelayStep::Conflict => {
                let is_known = self.identity.as_ref().is_some_and(|identity| identity.conflict().is_some());
                self.try_to("relay", CONFLICT, |work| work.note_conflict_at_relay(link));
                if !is_known {
                    self.load();
                }
                if self.links.is_open(link) {
                    // Nothing more to do until the owner has settled it, here or on another device.
                    self.relay.state = RelayState::Online;
                    self.end_relay();
                    self.connect_again(60.0);
                }
            }
            RelayStep::Usage { used, allowed, largest_file } => self.relay.usage = Some(Usage { used, allowed, largest_file }),
            RelayStep::NotTaken { transfer, refusal } => {
                self.log.add("relay", "Not taken", &[Detail::File(&transfer), Detail::State(&refusal)]);
                self.relay.not_taken.insert(transfer, refusal);
                // The list says so of files for any device.
                self.refresh_files();
                self.ask_relay_usage();
            }
            RelayStep::SavePrekeys { secrets } => self.try_to("relay", "Keys not saved", |work| {
                if work.vault.keep_prekeys(&secrets, Vault::MOST_THROUGH_RELAY)? {
                    work.ask_link(link, RelayConnection::publish_prekeys);
                }
                Ok(())
            }),
            RelayStep::PeopleChanged => self.is_outdated = true,
            RelayStep::PeopleOff => (self.relay.has_people_off, self.relay.has_refused_people) = (true, true),
            // A device had it before the owner cancelled.
            RelayStep::TooLate { .. } => self.problem = Some(Problem::new("Not cancelled, already received")),
            RelayStep::PushTokenSaved | RelayStep::PushTokenDeleted | RelayStep::NoPush => self.push_answered(&step)?,
            RelayStep::Ended { problem } => self.relay_ended(problem),
            // The rest is for the system's own uploads and downloads on an iPhone.
            _ => {}
        }
        Ok(())
    }

    /// Saves what the relay knew about the owner's devices and this one didn't.
    fn save_from_relay(&mut self, link: u64, secrets: &[SealedOwnerSecret]) -> Done {
        let Some(connection) = self.links.connection(link) else { return Ok(()) };
        self.vault.keep_sealed(secrets)?;
        connection.save(&*self.vault.store()?)?;
        // This connects again, with the new identity.
        self.load();
        Ok(())
    }

    fn note_conflict_at_relay(&mut self, link: u64) -> Done {
        let Some(connection) = self.links.connection(link) else { return Ok(()) };
        Ok(connection.note_conflict(&*self.vault.store()?)?)
    }

    fn relay_ended(&mut self, problem: RelayProblem) {
        self.log.add("relay", "Ended", &[Detail::State(&problem)]);
        self.end_relay();
        if let (RelayProblem::Unknown, Some(address)) = (problem, self.relay.address.clone()) {
            self.note(|work| work.forget_push_at(&address));
        }
        self.relay.failures += 1;
        let before = self.relay.state;
        let (state, wait) = after(problem, before, self.relay.failures);
        self.relay.state = state;
        self.connect_again(wait);
    }

    // MARK: Leaving a relay

    /// Tells each relay that the owner left which one is used now, or that there's none, once. The owner's other
    /// devices and people read it there. If that fails, they can still learn it when they're near.
    fn say_farewells(&mut self) -> Done {
        let (identity, time) = (self.vault.identity()?, now());
        let used = identity.relay().unwrap_or_default();
        let marked = |old: Arc<Identity>| Some((format!("{} {used}", old.relay()?), old));
        let left: BTreeMap<_, _> = identity.relays_left(time).into_iter().filter_map(marked).collect();
        for (mark, link) in self.links.farewells() {
            if !left.contains_key(&mark) {
                self.end_link(link);
            }
        }
        let before = self.vault.farewells()?;
        let mut due = before.clone();
        // One that's used again, and then left again, has to be told again.
        due.retain(|mark, _| left.contains_key(mark));
        let open = self.links.farewells();
        for (mark, old) in left {
            if open.contains_key(&mark) || due.get(&mark).is_some_and(|due| *due > time) {
                continue;
            }
            // Bound may be closed before it's done.
            due.insert(mark.clone(), time + FAREWELL_PAUSE);
            self.try_to("relay", "Not left", |work| {
                let connection = RelayConnection::leave(&old, &identity, work.vault.signer()?, work.vault.transfers()?)?;
                work.open_link(Whose::Left(mark), connection).map(|_| ())
            });
        }
        if due != before {
            self.vault.keep_farewells(&due)?;
        }
        let open = self.links.farewells();
        let next = due.iter().filter(|(mark, _)| !open.contains_key(*mark)).map(|(_, due)| *due).min().filter(|next| *next != TOLD);
        // Not all devices at the same moment.
        self.relay.next_farewell = next.map(|next| next.max(time) + 1 + (59.0 * random_part()) as u64);
        Ok(())
    }

    pub fn farewell_step(&mut self, link: u64, mark: String, step: RelayStep) -> Done {
        let relay = mark.split(' ').next().unwrap_or_default();
        match &step {
            RelayStep::Connected => self.log.add("relay", "Left", &[]),
            RelayStep::Ended { problem } => self.log.add("relay", "Not left", &[Detail::State(problem)]),
            _ => {}
        }
        let (next, has_changed) = match step {
            // It may still know how to reach this phone.
            RelayStep::Connected if self.platform.phone.is_some() => {
                self.ask_link(link, RelayConnection::delete_push_id);
                return Ok(());
            }
            // If it doesn't know the owner, nobody can read it there.
            RelayStep::Connected | RelayStep::PushTokenDeleted | RelayStep::NoPush | RelayStep::Ended { problem: RelayProblem::Unknown } => {
                self.note(|work| work.forget_push_at(relay));
                (TOLD, false)
            }
            RelayStep::Ended { .. } => (now() + FAREWELL_PAUSE, false),
            // It knew more about the owner's devices than this one does. It's told once that's loaded.
            RelayStep::Save { secrets } => match self.links.connection(link) {
                Some(connection) => {
                    let saved = self.vault.keep_sealed(&secrets).and_then(|()| Ok(connection.save(&*self.vault.store()?)?));
                    match saved {
                        Ok(()) => (now(), true),
                        Err(error) => {
                            self.log.add("relay", "Not saved", &[Detail::Error(&error)]);
                            (now() + FAREWELL_PAUSE, false)
                        }
                    }
                }
                None => return Ok(()),
            },
            RelayStep::Conflict => {
                self.try_to("relay", CONFLICT, |work| work.note_conflict_at_relay(link));
                (now() + FAREWELL_PAUSE, true)
            }
            _ => return Ok(()),
        };
        self.end_link(link);
        let mut due = self.vault.farewells()?;
        due.insert(mark, next);
        self.vault.keep_farewells(&due)?;
        if has_changed {
            // This comes back to the farewells.
            self.load();
            return Ok(());
        }
        self.say_farewells()
    }

    // MARK: Adding and removing

    /// The owner wants to add a relay.
    pub fn add_relay(&mut self) {
        if self.stage != Stage::Ready || self.relay.address.is_some() {
            return;
        }
        // The relay is for the day when all devices are lost, and only the key helps then.
        if !self.is_recovery_key_saved {
            self.problem = Some(Problem::new("Save your recovery key first"));
            return;
        }
        if self.can_confirm() {
            self.ask_for_code(false);
        }
    }

    fn ask_for_code(&mut self, is_offered: bool) {
        self.relay.code = None;
        let scans = self.platform.phone.as_ref().is_some_and(|phone| phone.scans);
        let step = if scans { AddingRelayStep::Scanning } else { AddingRelayStep::Code { problem: None } };
        self.relay.adding = Some(AddingRelay { is_offered, step });
    }

    /// The owner would rather paste it.
    pub fn type_relay_code(&mut self) {
        if let Some(adding) = self.relay.adding.as_mut().filter(|adding| adding.step == AddingRelayStep::Scanning) {
            adding.step = AddingRelayStep::Code { problem: None };
        }
    }

    /// The camera saw a code. If it isn't one of Bound's, it goes on looking.
    pub fn take_scanned_relay_code(&mut self, text: &str) {
        let Some(adding) = self.relay.adding.as_mut().filter(|adding| adding.step == AddingRelayStep::Scanning) else { return };
        match RelayCode::read(text) {
            Ok(code) => self.ask_about_relay(code),
            Err(RelayCodeError::NotBound) => {}
            Err(error) => adding.step = AddingRelayStep::Wrong { title: code_problem(error).into() },
        }
    }

    fn ask_about_relay(&mut self, code: Arc<RelayCode>) {
        let Some(adding) = &mut self.relay.adding else { return };
        adding.step = AddingRelayStep::Asking {
            title: format!("Use {}?", code.name()),
            detail: "It keeps files until your devices get them. It can't read them.".into(),
        };
        self.relay.code = Some(code);
    }

    pub fn take_relay_code(&mut self, text: &str) {
        let Some(adding) = self.relay.adding.as_mut().filter(|_| !self.relay.is_registering) else { return };
        match RelayCode::read(&clean(text)) {
            Ok(code) => self.ask_about_relay(code),
            Err(error) => adding.step = AddingRelayStep::Code { problem: Some(code_problem(error).into()) },
        }
    }

    /// Asks the relay to let the owner in, and then has all the owner's devices use it.
    pub fn answer_relay(&mut self, yes: bool) {
        let Some(is_offered) = self.relay.adding.as_ref().filter(|_| !self.relay.is_registering).map(|adding| adding.is_offered) else { return };
        let Some(code) = self.relay.code.clone().filter(|_| yes) else { return self.ask_for_code(is_offered) };
        // The relay takes each code only once.
        if !self.can_confirm() {
            return;
        }
        self.attempt("Not added", |work| {
            let (identity, signer, web) = (work.vault.identity()?, work.vault.signer()?, work.links.web()?);
            let request = code.registration(&identity, signer)?;
            work.relay.is_registering = true;
            work.job(
                move || web.send(request, &Cancel::default()),
                move |work, answer| {
                    work.relay.is_registering = false;
                    // The owner may have left meanwhile.
                    if !work.relay.code.as_ref().is_some_and(|now| Arc::ptr_eq(now, &code)) {
                        return Ok(());
                    }
                    let problem = answer.map_or(Some(RelayProblem::Offline), |answer| registration_problem(answer.status, &answer.body));
                    match problem {
                        Some(problem) => work.problem = Some(why_not_added(problem, work.platform.wording)),
                        None => work.confirm(format!("use {}", code.name()), "Not added", move |work, asking| {
                            work.vault.use_relay(asking, &code)?;
                            work.show_relay_added(code.name());
                            work.is_outdated = true;
                            Ok(())
                        }),
                    }
                    Ok(())
                },
            );
            Ok(())
        });
    }

    fn show_relay_added(&mut self, address: String) {
        if let Some(adding) = &mut self.relay.adding {
            let detail = "If you lose all your devices, you need this address and your recovery key.".into();
            adding.step = AddingRelayStep::Added { address, detail };
        }
    }

    /// Another device can add one meanwhile, and that's as good.
    fn note_other_added_relay(&mut self) {
        let Some(address) = self.relay.address.clone() else { return };
        if self.relay.adding.as_ref().is_some_and(|adding| !matches!(adding.step, AddingRelayStep::Added { .. })) {
            self.relay.code = None;
            self.show_relay_added(address);
        }
    }

    pub fn stop_adding_relay(&mut self) {
        (self.relay.adding, self.relay.code) = (None, None);
    }

    pub fn remove_relay(&mut self) {
        self.confirm("remove your relay", "Not removed", |work, asking| {
            work.vault.stop_using_relay(asking)?;
            work.is_outdated = true;
            Ok(())
        });
    }

    /// The last step of setting up, after the owner's second device was added.
    pub fn offer_relay(&mut self) {
        let has_relay = self.identity.as_ref().is_none_or(|identity| identity.relay().is_some());
        if std::mem::take(&mut self.relay.is_setup) && self.is_recovery_key_saved && !has_relay {
            self.ask_for_code(true);
        }
    }

    // MARK: What the owner reads

    pub fn shown_relay(&self) -> Option<ShownRelay> {
        let address = self.relay.address.clone()?;
        let state = self.relay.state;
        let on_the_way = match self.files.count_sent() {
            0 => "",
            1 => "A file you sent hasn't arrived yet. ",
            count => &format!("{count} files you sent haven't arrived yet. "),
        };
        Some(ShownRelay {
            state,
            status: status(state).into(),
            help: help(state, self.platform.wording),
            storage: self.relay.usage.as_ref().map(storage),
            note: self.relay.has_people_off.then(|| "This relay only takes files from your own devices".into()),
            remove_title: format!("Remove {address}?"),
            remove_detail: format!("{on_the_way}Your devices can then send only when they're near each other."),
            address,
        })
    }
}

/// How the relay is after a connection ended, and when to try again, in seconds.
fn after(problem: RelayProblem, before: RelayState, failures: u32) -> (RelayState, f64) {
    match problem {
        // One lost connection is normal, for example while changing networks.
        RelayProblem::Offline if failures < 2 && before == RelayState::Online => (before, pause(failures)),
        RelayProblem::Offline => (RelayState::Offline, pause(failures)),
        RelayProblem::WrongTime => (RelayState::WrongTime, 60.0),
        RelayProblem::Refused | RelayProblem::CodeUsed => (RelayState::Refused, 600.0),
        RelayProblem::Unknown => (RelayState::Unknown, 600.0),
        RelayProblem::TooOld => (RelayState::TooOld, 600.0),
        RelayProblem::Damaged => (RelayState::Offline, 600.0),
    }
}

/// Terminals break long lines, and copying keeps the breaks.
fn clean(text: &str) -> String {
    text.lines().collect::<String>().trim().into()
}

fn code_problem(error: RelayCodeError) -> &'static str {
    match error {
        RelayCodeError::ForPairing => "This code isn't for a relay",
        RelayCodeError::NewerVersion => "Update Bound to use this code",
        RelayCodeError::OlderVersion => "Update your relay, then get a new code from it",
        RelayCodeError::Damaged => "This code is incomplete",
        RelayCodeError::NotBound => "Not a code from a relay",
    }
}

fn why_not_added(problem: RelayProblem, wording: Wording) -> Problem {
    match problem {
        RelayProblem::Offline => Problem::new("Not added, relay offline"),
        RelayProblem::CodeUsed => Problem::with("Not added, code expired", "Get a new code from the relay."),
        RelayProblem::WrongTime => Problem::with("Not added, clock is wrong", wording.check_clock()),
        RelayProblem::TooOld => Problem::with("Not added, relay too old", "Update your relay, then get a new code from it."),
        RelayProblem::Refused | RelayProblem::Damaged | RelayProblem::Unknown => Problem::new("Not added, relay refused"),
    }
}

fn status(state: RelayState) -> &'static str {
    match state {
        RelayState::Connecting => "Connecting",
        RelayState::Online => "Online",
        RelayState::Offline => "Offline",
        RelayState::Refused => "Not allowed",
        RelayState::Unknown => "Doesn't know you",
        RelayState::WrongTime => "Clock is wrong",
        RelayState::TooOld => "Too old",
        RelayState::TurnedOff => "Turned off",
    }
}

fn help(state: RelayState, wording: Wording) -> Option<String> {
    let help = match state {
        RelayState::Refused => "Remove the relay, then add it again with a new code.",
        RelayState::Unknown => {
            "If you deleted your identity on another device, delete it here too. If not, remove the relay, then add it again with a new code."
        }
        RelayState::TurnedOff => return Some(format!("Another of your devices turned it off for this {}.", wording.device)),
        RelayState::WrongTime => return Some(wording.check_clock()),
        RelayState::TooOld => "Update your relay. Then remove it here, and add it again with a new code.",
        RelayState::Connecting | RelayState::Online | RelayState::Offline => return None,
    };
    Some(help.into())
}

/// Such as "1.2 of 20 GB".
fn storage(usage: &Usage) -> String {
    if usage.used == 0 {
        return format!("0 of {}", decimal_size(usage.allowed));
    }
    let (used, allowed) = (decimal_size(usage.used), decimal_size(usage.allowed));
    match (used.split_once(' '), allowed.split_once(' ')) {
        (Some((number, unit)), Some((_, other))) if unit == other => format!("{number} of {allowed}"),
        _ => format!("{used} of {allowed}"),
    }
}

/// What a file is called that the relay doesn't take.
pub fn too_large(limit: Option<u64>) -> String {
    limit.map_or_else(|| "Not sent, too large".into(), |limit| format!("Not sent, over {}", shown_size(limit)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_grow_up_to_a_minute() {
        assert_eq!([1, 2, 3, 4, 5, 6, 99].map(pause), [5.0, 10.0, 20.0, 40.0, 60.0, 60.0, 60.0]);
    }

    #[test]
    fn one_lost_connection_is_not_shown() {
        assert_eq!(after(RelayProblem::Offline, RelayState::Online, 1), (RelayState::Online, 5.0));
        assert_eq!(after(RelayProblem::Offline, RelayState::Online, 2).0, RelayState::Offline);
        assert_eq!(after(RelayProblem::Offline, RelayState::Connecting, 1).0, RelayState::Offline);
        assert_eq!(after(RelayProblem::Refused, RelayState::Online, 1), (RelayState::Refused, 600.0));
    }

    #[test]
    fn a_code_survives_a_terminal() {
        assert_eq!(clean("  BOUND:AB\r\nCD\nEF \n"), "BOUND:ABCDEF");
    }

    #[test]
    fn storage_names_the_unit_once() {
        let text = |used, allowed| storage(&Usage { used, allowed, largest_file: 0 });
        assert_eq!(text(0, 20_000_000_000), "0 of 20 GB");
        assert_eq!(text(1_234_000_000, 20_000_000_000), "1.2 of 20 GB");
        assert_eq!(text(3_000_000, 20_000_000_000), "3 MB of 20 GB");
    }
}
