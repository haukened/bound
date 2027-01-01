//! Adding one of the owner's devices, with a code that one of the two shows. `PairingModel.swift` and
//! `PairingLink.swift` have the same rules.
use std::{
    collections::{BTreeMap, VecDeque},
    net::{IpAddr, SocketAddr, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

use bound_ffi::*;

use crate::{
    bluetooth::{Bluetooth, Stream},
    failure::Done,
    log::{Detail, Log},
    net::{Event, Service, attached_networks, networks_around},
    shown::{Adding, AddingStep, Entry, Problem, Purpose, ShownDevice},
    vault::now,
    work::{Own, Work},
};

/// What's there of other devices that add one, whether or not this one does.
#[derive(Default)]
pub struct Around {
    port: Option<u16>,
    /// The names of those that show a code, and where.
    names: BTreeMap<String, Vec<SocketAddr>>,
    /// After a wrong typed code, the next is only tried then, also if adding was left meanwhile. So nobody nearby
    /// gets many guesses.
    next_try: Option<Instant>,
}

/// One visit to "Add a device", which may take several attempts.
pub struct Visit {
    purpose: Purpose,
    pub entry: Entry,
    pub step: AddingStep,
    /// This device's side. It's the same for every attempt.
    party: Arc<PairingParty>,
    /// Tells this attempt from others.
    pub attempt: u32,
    pub pairing: Option<Arc<Pairing>>,
    pub bluetooth: Bluetooth,
    /// What this device is found as, while it shows a code.
    service: Option<String>,
    addresses: Vec<IpAddr>,
    /// Where the other device is, if a scanned code says so. They have names as those that are found.
    invited: BTreeMap<String, Vec<SocketAddr>>,
    /// The last one with typed digits. If the same are typed again, the core tries another device first.
    last_typed: Option<Arc<Pairing>>,
    /// The other device.
    name: Option<String>,
    /// The owner's other devices before this one came, as it may have replaced one of them.
    others: Vec<ShownDevice>,
    connections: BTreeMap<u64, Connection>,
    /// Names that are connected to, or were a moment ago.
    pub trying: BTreeMap<String, u32>,
    /// How often `Pairing` closed a connection to each.
    closings: BTreeMap<String, u32>,
    is_saving: bool,
    /// Whether this attempt had a network, or anything connected.
    has_reached: bool,
}

struct Connection {
    /// Whom this device connected to.
    name: Option<String>,
    has_answered: bool,
    is_bluetooth: bool,
    opened: Instant,
    /// When bytes last came or went, and how many did.
    last: Instant,
    sent: usize,
    received: usize,
}

impl Connection {
    /// How it went, without the time in which nothing came or went at the end.
    fn note(&self, log: &Log) {
        let Self { sent, received: received @ 1.., opened, last, .. } = self else { return };
        let way = if self.is_bluetooth { "Used Bluetooth: bytes sent, received, ms" } else { "Used the network: bytes sent, received, ms" };
        let time = last.duration_since(*opened).as_millis();
        log.add("adding", way, &[*sent as u64, *received as u64, time as u64].map(Detail::Number));
    }
}

/// An open way to another device that adds one.
pub enum Link {
    Network(TcpStream),
    Bluetooth(Stream),
}

/// How long to look around before digits are shown. Two devices mustn't show the same.
const LOOK: Duration = Duration::from_millis(800);

impl Visit {
    pub fn shown(&self) -> Adding {
        Adding { purpose: self.purpose, entry: self.entry, step: self.step.clone() }
    }
}

/// Bound in a simulator puts something before every name of a device that shows a code. Tests set the same here.
fn mark() -> String {
    std::env::var("BOUND_MARK").unwrap_or_default()
}

pub fn ended(problem: Problem) -> AddingStep {
    AddingStep::Ended { problem, can_start_again: true }
}

fn warning(title: &str, detail: &str) -> AddingStep {
    AddingStep::Warning { title: title.into(), detail: detail.into() }
}

const DAMAGED: &str = "Not added, code damaged";

/// What to say about a scanned code. `this` is what the owner calls this device.
fn not_usable(why: CodeError, this: &str) -> AddingStep {
    ended(match why {
        CodeError::ForPerson => return warning("This code adds a person", "Nothing was added."),
        CodeError::ForDevice => return warning("This code adds a device", "It's only for your own devices. Nothing was added."),
        CodeError::NewerVersion => Problem::with("Not added, Bound is out of date", format!("Update Bound on this {this}.")),
        CodeError::OlderVersion => Problem::with("Not added, Bound is out of date on the other device", "Update Bound there."),
        CodeError::BothSetUp => Problem::new("Not added, both already set up"),
        CodeError::NeitherSetUp => Problem::with("Not added, neither is set up", "Choose Set up on one of them first."),
        CodeError::Damaged | CodeError::NotBound => Problem::new(DAMAGED),
    })
}

impl Work {
    /// Adds another device to this one's identity.
    pub fn add_device(&mut self) {
        let Some(identity) = self.identity.clone().filter(|_| self.can_confirm()) else { return };
        let most = most_devices();
        if identity.devices().len() >= most as usize {
            self.problem = Some(Problem::with(format!("Not added, {most} devices at most"), "Remove one that you no longer use."));
            return;
        }
        self.attempt("Not added", |work| {
            work.relay.note_adding_device(&identity);
            work.begin_adding(Purpose::OwnDevice, PairingParty::existing(identity)?);
            Ok(())
        });
    }

    /// Adds this device to an identity on another one.
    pub fn join(&mut self, name: String) {
        if !self.can_confirm() {
            return;
        }
        self.attempt("Not added", |work| {
            let party = work.vault.prepare_to_join(&name)?;
            work.begin_adding(Purpose::ThisDevice, party);
            Ok(())
        });
    }

    pub fn begin_adding(&mut self, purpose: Purpose, party: Arc<PairingParty>) {
        self.stop_adding();
        let entry = match &self.platform.phone {
            None => Entry::ShowCode,
            Some(phone) if phone.scans => Entry::Scan,
            Some(_) => Entry::Type,
        };
        self.adding = Some(Visit {
            purpose,
            entry,
            step: AddingStep::Preparing,
            party,
            attempt: 0,
            pairing: None,
            bluetooth: Bluetooth::default(),
            service: None,
            addresses: vec![],
            invited: BTreeMap::new(),
            last_typed: None,
            name: None,
            others: vec![],
            connections: BTreeMap::new(),
            trying: BTreeMap::new(),
            closings: BTreeMap::new(),
            is_saving: false,
            has_reached: false,
        });
        self.choose_entry(entry);
    }

    /// Starts again, showing or taking this kind of code.
    pub fn choose_entry(&mut self, entry: Entry) {
        self.end_attempt();
        if let Err(error) = self.look_around().and_then(|()| self.renew_party()) {
            let problem = self.problem_with("Not added", &error);
            return self.end_adding(ended(problem));
        }
        let Some(visit) = &mut self.adding else { return };
        (visit.entry, visit.name) = (entry, None);
        visit.step = match entry {
            Entry::Type => AddingStep::Typing,
            Entry::Scan => AddingStep::Scanning,
            Entry::ShowCode | Entry::ShowDigits => AddingStep::Preparing,
        };
        let attempt = visit.attempt;
        let show = move |work: &mut Self| {
            if let Err(error) = work.show_code(attempt) {
                let problem = work.problem_with("Not added", &error);
                work.end_adding(ended(problem));
            }
            Ok(())
        };
        match entry {
            Entry::Type | Entry::Scan => {}
            Entry::ShowCode => self.note(show),
            Entry::ShowDigits => {
                self.use_bluetooth();
                self.after(LOOK, show);
            }
        }
    }

    /// What a person gets from this device is made for one attempt only.
    fn renew_party(&mut self) -> Done {
        if let Some(visit) = self.adding.as_mut().filter(|visit| visit.purpose == Purpose::Person && visit.attempt > 1) {
            visit.party = self.vault.person_party()?;
        }
        Ok(())
    }

    fn look_around(&mut self) -> Done {
        if self.around.port.is_none() {
            self.around.port = Some(self.net.listen(Service::Pairing)?);
            self.net.browse(Service::Pairing)?;
        }
        Ok(())
    }

    fn show_code(&mut self, attempt: u32) -> Done {
        let Some(visit) = self.adding.as_mut().filter(|visit| visit.attempt == attempt) else { return Ok(()) };
        let mark = mark();
        let pairing = if visit.entry == Entry::ShowCode {
            Pairing::show_code(&visit.party)?
        } else {
            Pairing::show_digits(
                &visit.party,
                self.around.names.keys().filter_map(|name| name.strip_prefix(&mark).map(Into::into)).collect(),
                visit.bluetooth.services.iter().map(Into::into).collect(),
            )?
        };
        if let (Some(name), Some(port)) = (pairing.service_name(), self.around.port) {
            let name = mark + &name;
            self.net.advertise(Service::Pairing, &name, port, &vec![])?;
            self.log.add("pairing", "Listening", &[]);
            visit.service = Some(name);
        }
        visit.pairing = Some(pairing);
        visit.addresses = attached_networks(&self.platform);
        visit.has_reached = !visit.addresses.is_empty();
        self.use_bluetooth();
        self.refresh_code();
        Ok(())
    }

    /// The code on screen changes every few seconds.
    fn refresh_code(&mut self) {
        let Some(visit) = &mut self.adding else { return };
        let Some(pairing) = visit.pairing.as_ref().filter(|_| matches!(visit.entry, Entry::ShowCode | Entry::ShowDigits)) else { return };
        if !matches!(visit.step, AddingStep::Preparing | AddingStep::Code { .. } | AddingStep::Digits { .. }) {
            return;
        }
        if visit.entry == Entry::ShowDigits {
            if let Some(digits) = pairing.digits() {
                visit.step = AddingStep::Digits { digits };
            }
            return;
        }
        let port = self.around.port.unwrap_or_default();
        let addresses = visit.addresses.iter().map(|ip| PairingAddress { ip: ip.to_string(), port }).collect();
        if let Some(text) = pairing.code_text(addresses) {
            visit.step = AddingStep::Code { text };
        }
    }

    pub fn type_digits(&mut self, digits: String) {
        let Some(visit) = self.adding.as_mut().filter(|visit| visit.step == AddingStep::Typing) else { return };
        visit.step = AddingStep::Connecting;
        let attempt = visit.attempt;
        let wait = self.around.next_try.map_or(Duration::ZERO, |next| next.saturating_duration_since(Instant::now()));
        self.after(wait, move |work| {
            // The owner may have left or started again meanwhile.
            let Some(visit) = work.adding.as_mut().filter(|visit| visit.attempt == attempt) else { return Ok(()) };
            match Pairing::typed(&visit.party, &digits, visit.last_typed.clone()) {
                Ok(pairing) => {
                    visit.last_typed = Some(pairing.clone());
                    work.look_for_other(pairing);
                }
                Err(_) => work.end_adding(ended(Problem::new(DAMAGED))),
            }
            Ok(())
        });
    }

    /// The camera saw a code. If it isn't one of Bound's, it goes on looking.
    pub fn take_scanned(&mut self, text: &str) {
        let Some(visit) = self.adding.as_mut().filter(|visit| visit.step == AddingStep::Scanning) else {
            return self.take_scanned_relay_code(text);
        };
        match Pairing::scanned(&visit.party, text) {
            Ok(pairing) => {
                visit.step = AddingStep::Connecting;
                let places = pairing.nearby_addresses(networks_around(&self.platform)).into_iter();
                let places = places.filter_map(|place| Some(SocketAddr::new(place.ip.parse().ok()?, place.port)));
                visit.invited = places.map(|place| (place.to_string(), vec![place])).collect();
                self.look_for_other(pairing);
            }
            Err(CodeError::NotBound) => {}
            Err(why) => {
                self.log.add("pairing", "Code not used", &[Detail::State(&why)]);
                self.end_adding(not_usable(why, self.platform.wording.device));
            }
        }
    }

    /// The owner entered its code.
    fn look_for_other(&mut self, pairing: Arc<Pairing>) {
        let Some(visit) = &mut self.adding else { return };
        visit.pairing = Some(pairing);
        visit.has_reached = !attached_networks(&self.platform).is_empty();
        self.use_bluetooth();
        self.connect_to_other();
    }

    pub fn accept_adding(&mut self) {
        let Some(visit) = self.adding.as_mut().filter(|visit| matches!(visit.step, AddingStep::Asking { .. })) else { return };
        visit.step = AddingStep::Working;
        if let Some(pairing) = visit.pairing.clone() {
            self.go_on_adding(&pairing, pairing.accept(now()));
        }
    }

    /// Says no, and leaves nothing behind.
    pub fn stop_adding(&mut self) {
        if self.adding.is_none() {
            return;
        }
        self.cancel_adding();
        self.end_attempt();
        self.adding = None;
        // The device may be saved already.
        self.is_outdated = true;
    }

    /// A phone's app that isn't on screen can't answer the other device. What came of it stays to be read.
    pub fn left_adding(&mut self) {
        let is_over = |step: &AddingStep| matches!(step, AddingStep::Added { .. } | AddingStep::Warning { .. } | AddingStep::Ended { .. });
        if self.adding.as_ref().is_some_and(|visit| !is_over(&visit.step)) {
            self.stop_adding();
        }
    }

    /// The owner didn't confirm.
    pub fn cancel_adding(&mut self) {
        if let Some(pairing) = self.adding.as_ref().and_then(|visit| visit.pairing.clone()) {
            self.go_on_adding(&pairing, pairing.cancel());
        }
    }

    pub fn give_up_adding(&mut self, problem: Problem) {
        self.cancel_adding();
        self.end_adding(ended(problem));
    }

    /// Stays on screen until the owner closes it or starts again.
    pub fn end_adding(&mut self, step: AddingStep) {
        self.end_attempt();
        if let Some(visit) = &mut self.adding {
            visit.step = step;
        }
    }

    fn end_attempt(&mut self) {
        self.forget_confirming_adding();
        let Some(visit) = &mut self.adding else { return };
        visit.attempt += 1;
        (visit.pairing, visit.is_saving, visit.bluetooth) = (None, false, Bluetooth::default());
        visit.trying.clear();
        visit.closings.clear();
        visit.invited.clear();
        if let Some(name) = visit.service.take() {
            self.net.stop_advertising(Service::Pairing, &name);
        }
        for (number, connection) in std::mem::take(&mut visit.connections) {
            connection.note(&self.log);
            self.net.close(number);
        }
    }

    pub fn tick_adding(&mut self) {
        self.refresh_code();
        if let Some(pairing) = self.adding.as_ref().and_then(|visit| visit.pairing.clone()) {
            self.go_on_adding(&pairing, pairing.tick());
        }
    }

    // MARK: The network

    pub fn is_adding_on(&self, number: u64) -> bool {
        self.adding.as_ref().is_some_and(|visit| visit.connections.contains_key(&number))
    }

    pub fn adding_network(&mut self, event: Event<Own>) {
        match event {
            Event::Found(_, name, places, _) => {
                self.around.names.insert(name, places);
                self.connect_to_other();
            }
            Event::Gone(_, name) => {
                self.around.names.remove(&name);
            }
            Event::Accepted(_, stream) => {
                // Only whoever shows a code is connected to.
                if self.adding.as_ref().is_some_and(|visit| visit.service.is_some()) {
                    self.adding_opened(Link::Network(stream), None);
                }
            }
            Event::Connected(_, name, stream) => {
                if self.adding.as_ref().is_none_or(|visit| !visit.trying.contains_key(&name)) {
                    return;
                }
                match stream {
                    Some(stream) => self.adding_opened(Link::Network(stream), Some(name)),
                    None => self.try_later(name, Duration::from_millis(500)),
                }
            }
            _ => {}
        }
    }

    /// Connects to every device that may have shown the code.
    fn connect_to_other(&mut self) {
        let Some(visit) = self.adding.as_mut().filter(|visit| matches!(visit.entry, Entry::Type | Entry::Scan)) else { return };
        let Some(pairing) = &visit.pairing else { return };
        let (mark, mut failed) = (mark(), vec![]);
        let found = self.around.names.iter().filter(|(name, _)| name.strip_prefix(&mark).is_some_and(|name| pairing.may_be_other(name)));
        for (name, places) in visit.invited.iter().chain(found) {
            if !visit.trying.contains_key(name) {
                visit.trying.insert(name.clone(), visit.attempt);
                if self.net.connect(Service::Pairing, name, places).is_err() {
                    failed.push(name.clone());
                }
            }
        }
        failed.into_iter().for_each(|name| self.try_later(name, Duration::from_millis(500)));
    }

    /// A device that was found over Bluetooth is found again if it's still there.
    pub fn try_later(&mut self, name: String, time: Duration) {
        let Some(attempt) = self.adding.as_ref().map(|visit| visit.attempt) else { return };
        self.after(time, move |work| {
            if let Some(visit) = work.adding.as_mut().filter(|visit| visit.attempt == attempt) {
                visit.trying.remove(&name);
                work.connect_to_other();
            }
            Ok(())
        });
    }

    pub fn adding_opened(&mut self, link: Link, name: Option<String>) {
        let Some((visit, pairing)) = self.adding.as_mut().and_then(|visit| visit.pairing.clone().map(|pairing| (visit, pairing))) else { return };
        let is_bluetooth = matches!(link, Link::Bluetooth(_));
        let number = match link {
            Link::Network(stream) => self.net.start(stream),
            Link::Bluetooth(stream) => self.net.start_bluetooth(stream),
        };
        let number = match number {
            Ok(number) => number,
            Err(error) => {
                self.log.add("pairing", "Not connected", &[Detail::Error(&error)]);
                name.into_iter().for_each(|name| self.try_later(name, Duration::from_millis(500)));
                return;
            }
        };
        visit.has_reached = true;
        self.log.add("pairing", "Connected", &[Detail::Number(number)]);
        // There's little room on Bluetooth, so nobody may keep it by doing nothing.
        let patience = match (is_bluetooth, name.is_some()) {
            (false, false) => None,
            (true, true) => Some(10),
            _ => Some(5),
        };
        let now = Instant::now();
        visit.connections.insert(number, Connection { name, has_answered: false, is_bluetooth, opened: now, last: now, sent: 0, received: 0 });
        self.go_on_adding(&pairing, if is_bluetooth { pairing.opened_over_bluetooth(number) } else { pairing.opened(number) });
        if let Some(seconds) = patience {
            // Something else may be at an old address. If it says nothing, it mustn't always be first.
            self.after(Duration::from_secs(seconds), move |work| {
                let Some(visit) = &mut work.adding else { return Ok(()) };
                if visit.connections.get(&number).is_none_or(|connection| connection.has_answered) {
                    return Ok(());
                }
                let name = visit.connections.remove(&number).and_then(|connection| connection.name);
                work.net.close(number);
                pairing.closed(number);
                if let Some(name) = name {
                    work.try_later(name, Duration::from_secs(10));
                }
                Ok(())
            });
        }
    }

    pub fn adding_received(&mut self, number: u64, bytes: &[u8]) {
        let Some(visit) = &mut self.adding else { return };
        if let Some(connection) = visit.connections.get_mut(&number) {
            (connection.has_answered, connection.last) = (true, Instant::now());
            connection.received += bytes.len();
        }
        if let Some(pairing) = visit.pairing.clone() {
            self.go_on_adding(&pairing, pairing.received(number, bytes));
        }
    }

    pub fn adding_closed(&mut self, number: u64) {
        let Some(visit) = &mut self.adding else { return };
        let connection = visit.connections.remove(&number);
        connection.iter().for_each(|connection| connection.note(&self.log));
        if let Some(pairing) = &visit.pairing {
            pairing.closed(number);
        }
        if let Some(name) = connection.and_then(|connection| connection.name) {
            self.try_later(name, Duration::from_millis(500));
        }
    }

    // MARK: What the core says is next

    fn go_on_adding(&mut self, pairing: &Arc<Pairing>, steps: Vec<PairingStep>) {
        let mut steps = VecDeque::from(steps);
        while let Some(step) = steps.pop_front() {
            // An attempt that's over does nothing more.
            let Some(visit) = self.adding.as_mut().filter(|visit| visit.pairing.as_ref().is_some_and(|own| Arc::ptr_eq(own, pairing))) else {
                return;
            };
            match step {
                PairingStep::Send { connection, bytes } => {
                    if let Some(connection) = visit.connections.get_mut(&connection) {
                        connection.last = Instant::now();
                        connection.sent += bytes.len();
                    }
                    self.net.send(connection, bytes);
                }
                PairingStep::Close { connection } => {
                    self.net.close(connection);
                    // The device may still be the right one.
                    let connection = visit.connections.remove(&connection);
                    connection.iter().for_each(|connection| connection.note(&self.log));
                    if let Some(name) = connection.and_then(|connection| connection.name) {
                        let before = visit.closings.entry(name.clone()).or_default();
                        let time = Duration::from_millis((500 << (*before).min(4)).min(5000));
                        *before += 1;
                        self.try_later(name, time);
                    }
                }
                PairingStep::HideCode => visit.step = AddingStep::Connecting,
                PairingStep::AskToAdd { name, in_hardware } => {
                    visit.name = Some(name.clone());
                    let keys = if in_hardware { "" } else { "\nSoftware keys" };
                    visit.step = AddingStep::Asking {
                        title: format!("Add {name}?"),
                        detail: Some(format!("It joins your devices.{keys}")),
                        yes: "Add".into(),
                    };
                }
                PairingStep::AskToJoin { name } => {
                    visit.name = Some(name.clone());
                    visit.step = AddingStep::Asking { title: format!("Join {name}?"), detail: None, yes: "Join".into() };
                }
                PairingStep::AskToAddPerson { name, is_known } => {
                    visit.name = Some(name.clone());
                    visit.step = if is_known {
                        let detail = format!("{name} is already added. Do this if sending doesn't work.");
                        AddingStep::Asking { title: format!("Add {name} again?"), detail: Some(detail), yes: "Add".into() }
                    } else {
                        AddingStep::Asking { title: format!("Add {name}?"), detail: Some("You can send each other files.".into()), yes: "Add".into() }
                    };
                }
                PairingStep::WaitFor { name } => {
                    visit.name = Some(name.clone());
                    visit.step = AddingStep::WaitingFor { name };
                }
                PairingStep::Sign { bytes } => {
                    visit.step = AddingStep::Working;
                    let what = match visit.purpose {
                        Purpose::ThisDevice => format!("add this {}", self.platform.wording.device),
                        _ => format!("add {}", visit.name.as_deref().unwrap_or("a device")),
                    };
                    let pairing = pairing.clone();
                    self.confirm_adding(what, move |work, asking| {
                        let signature = work.vault.sign_change(asking, &bytes)?;
                        work.go_on_adding(&pairing, pairing.signed(signature));
                        Ok(())
                    });
                }
                PairingStep::Save { secrets } => {
                    (visit.step, visit.is_saving) = (AddingStep::Working, true);
                    let purpose = visit.purpose;
                    if let (Purpose::OwnDevice, Some(identity)) = (purpose, &self.identity) {
                        let near = self.near.devices();
                        let others = identity.devices().into_iter().filter(|device| !device.is_this_device);
                        let others = others.map(|device| self.shown_device(device, &near)).collect();
                        if let Some(visit) = &mut self.adding {
                            visit.others = others;
                        }
                    }
                    match self.vault.finish_pairing(pairing, &secrets) {
                        Ok(more) => more.into_iter().rev().for_each(|step| steps.push_front(step)),
                        Err(error) => {
                            if let Some(visit) = &mut self.adding {
                                visit.is_saving = false;
                            }
                            let problem = self.problem_with("Not added", &error);
                            return self.give_up_adding(problem);
                        }
                    }
                }
                PairingStep::Finished => return self.finish_adding(),
                PairingStep::Ended { ending } => return self.adding_ended(ending),
            }
        }
    }

    fn finish_adding(&mut self) {
        self.log.add("pairing", "Finished", &[]);
        let Some(visit) = &mut self.adding else { return };
        let (connections, others) = (std::mem::take(&mut visit.connections), std::mem::take(&mut visit.others));
        let (name, purpose) = (visit.name.clone().unwrap_or_default(), visit.purpose);
        if let Some(added) = visit.pairing.as_ref().and_then(|pairing| pairing.added_person()) {
            self.people.just_added = Some(added);
        }
        if others.is_empty() {
            self.end_attempt();
            self.adding = None;
        } else {
            self.end_adding(AddingStep::Added { name, others });
        }
        // A new device's last message must still arrive.
        self.after(Duration::from_secs(5), move |work| {
            for (number, connection) in connections {
                connection.note(&work.log);
                work.net.close(number);
            }
            Ok(())
        });
        self.is_outdated = true;
        if purpose == Purpose::OwnDevice {
            self.offer_relay();
        }
    }

    fn adding_ended(&mut self, ending: PairingEnding) {
        self.log.add("pairing", "Ended", &[Detail::State(&ending)]);
        let Some(visit) = &self.adding else { return };
        let is_wrong = matches!(ending, PairingEnding::WrongCode | PairingEnding::WrongCodeOthersNear);
        if visit.entry == Entry::Type && is_wrong {
            self.around.next_try = Some(Instant::now() + Duration::from_secs(10));
        }
        // What is being saved stays, even if the other side left meanwhile.
        let ending = if visit.is_saving && visit.purpose != Purpose::ThisDevice { PairingEnding::Unfinished } else { ending };
        let step = match ending {
            PairingEnding::CodeUsedTwice => warning("Someone else used this code", "Someone may be interfering. Nothing was added."),
            PairingEnding::WrongCode => warning("Wrong code", "Check that you're both adding the same thing. Nothing was added."),
            PairingEnding::WrongCodeOthersNear => warning("Wrong code", "Another device nearby answered. Type the code again."),
            PairingEnding::Declined => ended(Problem::new("Not added, declined")),
            // Over Bluetooth, this only finds iPhones and Macs. It can't know what the other device is.
            PairingEnding::Expired if !visit.has_reached && attached_networks(&self.platform).is_empty() => {
                ended(Problem::with("Not added, no network", "Connect both devices to the same network, then try again."))
            }
            PairingEnding::Expired => ended(Problem::new("Not added, code expired")),
            PairingEnding::Unfinished if visit.purpose == Purpose::Person => {
                ended(Problem::with("Not finished", format!("Add {} again.", visit.name.as_deref().unwrap_or("them"))))
            }
            PairingEnding::Unfinished => {
                let detail = format!("Remove {}, then add it again.", visit.name.as_deref().unwrap_or("the device"));
                AddingStep::Ended { problem: Problem::with("Not finished", detail), can_start_again: false }
            }
            PairingEnding::AnotherAnswered => ended(Problem::with(
                "Not added, another device answered",
                match &self.platform.phone {
                    Some(phone) if phone.scans => "Show a new code, or scan it instead.".into(),
                    _ => format!("Show a new code, or a QR code on this {}.", self.platform.wording.device),
                },
            )),
            PairingEnding::Yourself => ended(Problem::new("Not added, that's you")),
            PairingEnding::TooManyPeople => ended(Problem::with("Not added, 500 people at most", "Remove somebody first.")),
            PairingEnding::TwoHistories => ended(Problem::with("Not added, their devices changed twice", "They have to settle it in Bound.")),
            PairingEnding::Cancelled | PairingEnding::Failed => ended(Problem::new("Not added")),
        };
        self.end_adding(step);
        self.is_outdated = true;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests;
