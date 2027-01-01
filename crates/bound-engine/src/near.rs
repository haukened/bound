//! Keeps the owner's devices on the network knowing the same, and carries files between them. Also finds people,
//! and what goes to and comes from them are only files. `Nearby.swift` has the same rules.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::{SocketAddr, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

use bound_ffi::*;

use crate::{
    failure::{Done, Failure},
    hellos::{Decision, Hellos, MOST_RECORDS, Tags, Turns},
    log::Detail,
    net::{Event, Service},
    vault::{Vault, now},
    work::{Own, Work},
};

/// More than an owner has devices and people nearby. Further connections are refused.
pub const MOST_CONNECTIONS: usize = 32;
/// Before the next one in a crowd of people has their turn.
const HELLO: Duration = Duration::from_secs(5);
/// How long a name lasts. Others accept it for one more period.
const PERIOD: u64 = 900;

/// Who's on the other side: one of the owner's devices, or any device of a person.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OtherSide {
    Device(Vec<u8>),
    Person(Vec<u8>),
}

/// Whose a name is, as far as this device can tell from the name and its tags.
#[derive(Clone)]
enum Owner {
    Own { secret: u32 },
    Person(FoundPerson),
    Stranger,
}

/// A name on the network.
struct Advertised {
    places: Vec<SocketAddr>,
    /// What it has now.
    tags: Tags,
    /// The tags that it has had, the last ones first. With very many people, it takes turns with a few.
    records: VecDeque<Tags>,
    /// Looking at a name takes some work, and there can be hundreds of strangers.
    owner: Option<Owner>,
}

#[derive(Default)]
pub struct Near {
    /// Whether this device looks for others and is found.
    is_on: bool,
    port: Option<u16>,
    version: Vec<u8>,
    sessions: BTreeMap<u64, Session>,
    /// Whom to recognize besides the owner's devices. `None` if the owner doesn't want to be seen.
    known: Option<Arc<NearbyPeople>>,
    names: BTreeMap<String, Advertised>,
    /// Names that were connected to already, with whose they are once that's known.
    tried: BTreeMap<String, Option<OtherSide>>,
    connecting: BTreeSet<String>,
    hellos: Hellos,
    /// The names of people in a crowd whom this device didn't connect to.
    deferred: BTreeSet<String>,
    period: u64,
    own_name: String,
    /// The tags that go with it.
    turns: Turns,
    /// Also earlier ones, which are still seen for a while.
    own_names: BTreeSet<String>,
    /// When to take a new one, in seconds since 1970.
    next_name: u64,
    /// The connection that brought the change that's being loaded.
    source: Option<u64>,
    /// How often in a row a connection to somebody broke before anything of a file went over it.
    failures: BTreeMap<OtherSide, u32>,
    /// How often in a row a connection to a name ended before it was known whose it is. A person whose devices
    /// changed twice stays unknown until that's settled.
    unknown: BTreeMap<String, u32>,
}

struct Session {
    connection: Arc<NearbyConnection>,
    /// The advertised name it was made to, or the one that it stands for if a person connected.
    name: Option<String>,
    other: Option<OtherSide>,
    /// Both were compared, and there's nothing to do until one changes.
    is_settled: bool,
    /// Whether a file went over it or was about to, and whether anything of one did.
    has_files: bool,
    has_moved: bool,
    /// A file that came over it is being put in its place.
    is_placing: bool,
}

impl Near {
    /// The devices that can be reached directly now.
    pub fn devices(&self) -> BTreeSet<Vec<u8>> {
        self.others().filter_map(|other| if let OtherSide::Device(id) = other { Some(id.clone()) } else { None }).collect()
    }

    /// The people who can be reached directly now.
    pub fn people(&self) -> BTreeSet<Vec<u8>> {
        self.others().filter_map(|other| if let OtherSide::Person(id) = other { Some(id.clone()) } else { None }).collect()
    }

    /// Keeps only what the network says just once.
    pub fn forget_all(&mut self) {
        let Self { port, names, own_names, connecting, .. } = std::mem::take(self);
        *self = Self { port, names, own_names, connecting, ..Self::default() };
    }

    fn others(&self) -> impl Iterator<Item = &OtherSide> {
        self.tried.values().flatten().chain(self.sessions.values().filter_map(|session| session.other.as_ref()))
    }

    fn note_name(&mut self, name: String, places: Vec<SocketAddr>, tags: Tags) {
        let new = || Advertised { places: vec![], tags: vec![], records: VecDeque::new(), owner: None };
        let known = self.names.entry(name).or_insert_with(new);
        known.places = places;
        if known.tags != tags {
            // Whoever was recognized by one record still is while another has its turn.
            known.owner.take_if(|owner| !matches!(owner, Owner::Person(_)));
        }
        if !tags.is_empty() && known.records.front() != Some(&tags) {
            known.records.retain(|record| *record != tags);
            known.records.push_front(tags.clone());
            known.records.truncate(MOST_RECORDS);
        }
        known.tags = tags;
    }

    fn forget_owners(&mut self) {
        self.names.values_mut().for_each(|name| name.owner = None);
    }

    fn owner(&mut self, name: &str, identity: &Identity) -> Owner {
        let Some(advertised) = self.names.get_mut(name) else { return Owner::Stranger };
        let look = || {
            if let Some(secret) = identity.recognize(name, now()) {
                return Owner::Own { secret };
            }
            let found = |people: &Arc<NearbyPeople>| advertised.records.iter().find_map(|tags| people.recognize(name, tags.clone(), now()));
            self.known.as_ref().and_then(found).map_or(Owner::Stranger, Owner::Person)
        };
        if let Some(owner) = &advertised.owner {
            return owner.clone();
        }
        let owner = look();
        advertised.owner = Some(owner.clone());
        owner
    }

    /// How many different people are near, going by their tags.
    fn count_people(&mut self, identity: &Identity) -> usize {
        let names: Vec<_> = self.names.keys().filter(|name| !self.own_names.contains(*name)).cloned().collect();
        let people = names.iter().filter_map(|name| if let Owner::Person(found) = self.owner(name, identity) { Some(found.person) } else { None });
        people.collect::<BTreeSet<_>>().len()
    }
}

/// Longer with every try.
fn pause(tries: u32, most: u32) -> Duration {
    Duration::from_secs(5 << tries.min(most))
}

/// Tests keep devices on one computer apart, so that files go through a relay. A release can't be told to.
fn is_apart() -> bool {
    cfg!(any(debug_assertions, feature = "testing")) && std::env::var_os("BOUND_TEST_APART").is_some()
}

fn random(below: u64) -> u64 {
    let mut byte = [0];
    let _ = getrandom::fill(&mut byte);
    u64::from(byte[0]) % below
}

impl Work {
    /// Starts looking, or goes on with a newer identity or list of people.
    pub fn use_near(&mut self) -> Done {
        let identity = self.vault.identity()?;
        // With no other device ever, and no people, there's nobody to look for. A removed device still has to hear
        // about it.
        if !identity.had_others() && self.people.is_empty() || is_apart() {
            self.stop_near();
            return Ok(());
        }
        let known = self.nearby_people();
        let is_same = self.near.version == identity.version() && self.near.known.is_some() == known.is_some();
        let is_known_by_same = match (&self.near.known, &known) {
            (Some(before), Some(now)) => before.advertises_same(now),
            _ => true,
        };
        (self.near.version, self.near.known) = (identity.version(), known);
        self.near.forget_owners();
        self.near.deferred.clear();
        if !is_same || !is_known_by_same {
            self.near.hellos.has_news();
        }
        if self.near.port.is_none() {
            self.near.port = Some(self.net.listen(Service::Bound)?);
            self.net.browse(Service::Bound)?;
        }
        if !self.near.is_on {
            self.near.is_on = true;
            self.log.add("nearby", "Looking for devices", &[]);
            self.advertise()?;
        } else if is_same {
            // Lets go at once of whoever was removed.
            self.tick_sessions();
            self.forget_strangers();
            if !is_known_by_same {
                self.advertise()?;
            }
        } else {
            // Tells everyone what changed, except the device that it came from.
            let source = self.near.source;
            for number in self.near.sessions.keys().copied().filter(|number| Some(*number) != source).collect::<Vec<_>>() {
                self.net.close(number);
                self.let_go(number);
            }
            let kept: Vec<_> = self.near.sessions.values().filter_map(|session| session.name.clone()).collect();
            self.near.tried.retain(|name, _| kept.contains(name));
            self.advertise()?;
        }
        // Whoever stays connected hears what changed about people.
        for number in self.near.sessions.keys().copied().collect::<Vec<_>>() {
            self.exchange_people(number);
        }
        self.connect();
        Ok(())
    }

    /// Without this, no person can see this device, and it doesn't look for them.
    fn nearby_people(&mut self) -> Option<Arc<NearbyPeople>> {
        if !self.is_shown_to_people() {
            return None;
        }
        let found = self.vault.with_people(|identity, store, signer| identity.nearby_people(store, signer));
        found.map_err(|error| self.log.add("app", "Not looking for people", &[Detail::Error(&error)])).ok()
    }

    pub fn stop_near(&mut self) {
        if !self.near.is_on {
            return;
        }
        self.near.is_on = false;
        self.net.stop_advertising(Service::Bound, &self.near.own_name);
        for number in self.near.sessions.keys().copied().collect::<Vec<_>>() {
            self.net.close(number);
            self.let_go(number);
        }
        self.near.tried.clear();
        self.near.failures.clear();
        self.near.unknown.clear();
        self.near.deferred.clear();
        self.near.forget_owners();
        (self.near.known, self.near.hellos) = (None, Hellos::default());
    }

    /// Forgets people who were here and wouldn't be recognized any more.
    fn forget_strangers(&mut self) {
        let Some(identity) = self.identity.clone() else { return };
        let people = self.near.tried.iter().filter(|(_, other)| matches!(other, Some(OtherSide::Person(_))));
        for name in people.map(|(name, _)| name.clone()).collect::<Vec<_>>() {
            if !matches!(self.near.owner(&name, &identity), Owner::Person(_)) {
                self.near.tried.remove(&name);
            }
        }
    }

    /// Takes a new name, which only the owner's devices recognize, and new tags, which only people do.
    fn advertise(&mut self) -> Done {
        let (identity, now) = (self.vault.identity()?, now());
        // If all devices did it at once, they would all connect at once too.
        self.near.next_name = (now / PERIOD + 1) * PERIOD + random(121);
        let name = identity.advertised_name(now)?;
        let records = identity.advertised_records(name.clone(), self.near.known.clone(), now)?;
        self.net.stop_advertising(Service::Bound, &self.near.own_name);
        self.near.own_names.insert(name.clone());
        self.near.own_name = name;
        self.near.turns = Turns::new(records, Instant::now());
        self.advertise_tags(&self.near.turns.current())
    }

    fn advertise_tags(&mut self, tags: &Tags) -> Done {
        self.net.advertise(Service::Bound, &self.near.own_name, self.near.port.unwrap_or_default(), tags)
    }

    pub fn tick_near(&mut self) {
        if !self.near.is_on {
            return;
        }
        let now = now();
        if now / PERIOD != self.near.period {
            self.near.period = now / PERIOD;
            self.near.forget_owners();
        }
        // The clock may have been set back.
        if now >= self.near.next_name || now + 2 * PERIOD < self.near.next_name {
            self.note(Self::advertise);
        } else if let Some(tags) = self.near.turns.next(Instant::now()) {
            self.note(|work| work.advertise_tags(&tags));
        }
        self.connect();
        self.tick_sessions();
    }

    fn tick_sessions(&mut self) {
        for number in self.near.sessions.keys().copied().collect::<Vec<_>>() {
            self.on(number, |connection| Ok(connection.tick()));
        }
    }

    pub fn near_network(&mut self, event: Event<Own>) -> Done {
        match event {
            Event::Found(_, name, places, tags) => {
                let is_new = !self.near.names.contains_key(&name);
                self.near.note_name(name, places, tags);
                if is_new {
                    self.log_names();
                }
                self.connect();
            }
            Event::Gone(_, name) => {
                if self.near.names.remove(&name).is_some() {
                    self.log_names();
                }
                self.near.tried.remove(&name);
                self.near.unknown.remove(&name);
                self.near.deferred.remove(&name);
                self.near.hellos.forget(&name);
                if name != self.near.own_name {
                    self.near.own_names.remove(&name);
                }
            }
            Event::Accepted(_, stream) => {
                if !self.near.is_on || self.near.sessions.len() >= MOST_CONNECTIONS {
                    return Ok(());
                }
                let (identity, transfers) = (self.vault.identity()?, self.vault.transfers()?);
                match NearbyConnection::accepting(&identity, self.vault.signer()?, transfers, self.near.known.clone()) {
                    Ok(connection) => self.begin(stream, connection, None),
                    // The other device tries again soon.
                    Err(error) => self.cannot_begin(error),
                }
            }
            Event::Connected(_, name, stream) => {
                self.near.connecting.remove(&name);
                if !self.near.is_on {
                    return Ok(());
                }
                let identity = self.vault.identity()?;
                let Some(stream) = stream else {
                    self.not_connected(name);
                    return Ok(());
                };
                let (signer, transfers) = (self.vault.signer()?, self.vault.transfers()?);
                let connection = match (self.near.owner(&name, &identity), self.near.known.clone()) {
                    (Owner::Own { secret }, _) => NearbyConnection::connecting(&identity, signer, secret, transfers),
                    (Owner::Person(found), Some(known)) => NearbyConnection::to_person(&identity, signer, known, found, transfers),
                    _ => {
                        self.not_connected(name);
                        return Ok(());
                    }
                };
                match connection {
                    Ok(connection) => self.begin(stream, connection, Some(name)),
                    Err(error) => {
                        self.not_connected(name);
                        self.cannot_begin(error);
                    }
                }
            }
            Event::Received(number, bytes) => self.on(number, |connection| Ok(connection.received(&bytes))),
            Event::Drained(number) => self.on(number, |connection| Ok(connection.send_more())),
            Event::Closed(number) => self.ended(number),
            Event::Own(_) => {}
        }
        Ok(())
    }

    /// Something may have been saved meanwhile. With that, a connection can begin.
    fn cannot_begin(&mut self, error: BoundError) {
        if error == BoundError::Changed {
            self.after(Duration::from_secs(1), |work| {
                work.is_outdated = true;
                Ok(())
            });
        } else {
            self.log.add("nearby", "Not connected", &[Detail::Error(&error.into())]);
        }
    }

    fn log_names(&self) {
        self.log.add("nearby", "Names nearby", &[Detail::Number(self.near.names.len() as u64)]);
    }

    /// Connects to every device of the owner that hasn't been tried, and to those of people that have a file for
    /// this one or the reverse, or that are due for a hello. With own devices, both sides do, because only the one
    /// that connects learns which name belongs to whom.
    fn connect(&mut self) {
        let Some(identity) = self.identity.clone().filter(|_| self.near.is_on) else { return };
        let near = &self.near;
        let is_new = |name: &&String| {
            !near.own_names.contains(*name)
                && !near.connecting.contains(*name)
                && (!near.tried.contains_key(*name) || near.hellos.awaits(name) || near.deferred.contains(*name))
        };
        let (new, mut people) = (near.names.keys().filter(is_new).cloned().collect::<Vec<_>>(), None);
        for name in new {
            let person = match self.near.owner(&name, &identity) {
                Owner::Stranger => continue,
                Owner::Own { .. } => {
                    self.connect_to(name);
                    continue;
                }
                Owner::Person(found) => found.person,
            };
            let other = OtherSide::Person(person.clone());
            let decision = if !self.near.tried.contains_key(&name) && self.files.has_work_with(&other) {
                self.near.hellos.connect_now(&name, &person)
            } else {
                let people = *people.get_or_insert_with(|| self.near.count_people(&identity));
                self.near.hellos.decide(&name, &person, people, &self.near.own_name, Instant::now())
            };
            match decision {
                Decision::Connect => {
                    self.near.deferred.remove(&name);
                    self.connect_to(name);
                }
                Decision::Wait => drop(self.near.tried.insert(name, None)),
                Decision::Met => drop(self.near.tried.insert(name, Some(other))),
                Decision::Leave => {
                    self.near.deferred.insert(name.clone());
                    self.near.tried.insert(name, Some(other));
                }
            }
        }
    }

    fn connect_to(&mut self, name: String) {
        let Some(advertised) = self.near.names.get(&name) else { return };
        let begun = self.net.connect(Service::Bound, &name, &advertised.places);
        self.near.tried.entry(name.clone()).or_default();
        match begun {
            Ok(()) => drop(self.near.connecting.insert(name)),
            Err(error) => self.cannot_carry(&error, Some(name)),
        }
    }

    fn not_connected(&mut self, name: String) {
        self.near.hellos.ended(&name, false, Instant::now());
        self.retry(name);
    }

    /// This device has too much to do now.
    fn cannot_carry(&mut self, error: &Failure, name: Option<String>) {
        self.log.add("nearby", "Not connected", &[Detail::Error(error)]);
        name.into_iter().for_each(|name| self.not_connected(name));
    }

    fn begin(&mut self, stream: TcpStream, connection: Arc<NearbyConnection>, name: Option<String>) {
        let number = match self.net.start(stream) {
            Ok(number) => number,
            Err(error) => return self.cannot_carry(&error, name),
        };
        self.log.add("nearby", if name.is_some() { "Connecting" } else { "Another device connected" }, &[Detail::Number(number)]);
        let session = Session { connection, name, other: None, is_settled: false, has_files: false, has_moved: false, is_placing: false };
        self.near.sessions.insert(number, session);
        self.on(number, |connection| Ok(connection.opened()));
    }

    /// Nobody knows yet whose this name is, and connecting to it didn't work.
    fn retry(&mut self, name: String) {
        let tries = self.near.unknown.entry(name.clone()).or_default();
        let time = pause(*tries, 4);
        *tries += 1;
        self.after(time, move |work| {
            let is_connected = work.near.sessions.values().any(|session| session.name.as_ref() == Some(&name));
            if work.near.tried.get(&name) == Some(&None) && !is_connected {
                work.near.tried.remove(&name);
                work.connect();
            }
            Ok(())
        });
    }

    fn ended(&mut self, number: u64) {
        let Some(session) = self.let_go(number) else { return };
        self.log.add("nearby", "Connection ended", &[Detail::Number(number)]);
        if let Some(name) = &session.name {
            self.near.hellos.ended(name, session.other.is_some(), Instant::now());
        }
        match (session.other, session.name) {
            (Some(other), _) if session.has_files => {
                // It may have broken off in the middle of a file, or just before. Others that are open go on.
                let same = self.near.sessions.iter().filter(|(_, session)| session.other.as_ref() == Some(&other));
                for number in same.map(|(number, _)| *number).collect::<Vec<_>>() {
                    self.on(number, |connection| connection.update_transfers());
                }
                let tries = if session.has_moved { 0 } else { self.near.failures.get(&other).copied().unwrap_or_default() };
                self.near.failures.insert(other.clone(), if session.has_moved { 0 } else { tries + 1 });
                self.after(pause(tries, 6), move |work| {
                    if work.files.has_work_with(&other) {
                        work.update_transfers();
                    }
                    Ok(())
                });
            }
            (None, Some(name)) if !session.is_settled => self.retry(name),
            _ => {}
        }
    }

    /// Lets other connections go on with the files of this one. While a file is put in its place, that waits.
    fn let_go(&mut self, number: u64) -> Option<Session> {
        let session = self.near.sessions.remove(&number)?;
        if !session.is_placing {
            session.connection.close();
        }
        Some(session)
    }

    /// The owner sent, accepted or stopped something. Tells the devices that are connected, and connects to the
    /// others that it concerns.
    pub fn update_transfers(&mut self) {
        for number in self.near.sessions.keys().copied().collect::<Vec<_>>() {
            self.on(number, |connection| connection.update_transfers());
        }
        let (near, files) = (&mut self.near, &self.files);
        // Nobody waits for the other side to connect if there's a file.
        for (name, person) in near.hellos.awaited() {
            if files.has_work_with(&OtherSide::Person(person.clone())) {
                near.tried.remove(name);
            }
        }
        near.tried.retain(|name, other| {
            let Some(other) = other.as_ref().filter(|other| files.has_work_with(other)) else { return true };
            near.connecting.contains(name)
                || near.sessions.values().any(|session| match other {
                    OtherSide::Device(_) => session.other.as_ref() == Some(other),
                    // Each of a person's devices should hear of it.
                    OtherSide::Person(_) => session.name.as_ref() == Some(name),
                })
        });
        self.connect();
        self.update_relay();
        self.ask_their_relays(None);
    }

    /// The other side of a connection proved who it is.
    fn knows(&mut self, number: u64, other: OtherSide) {
        let Some(session) = self.near.sessions.get_mut(&number) else { return };
        session.other = Some(other.clone());
        if let OtherSide::Person(person) = &other
            && session.name.is_none()
        {
            session.name = self.near.hellos.heard(person, Instant::now());
        }
        let Some(name) = session.name.clone() else { return };
        self.near.unknown.remove(&name);
        // It can be gone from the network by now. Then nothing would take it out again.
        if self.near.names.contains_key(&name) {
            self.near.tried.insert(name.clone(), Some(other.clone()));
        }
        if !self.near.hellos.is_current(&name) {
            return;
        }
        // The next one waits for this.
        self.after(HELLO, move |work| {
            let is_idle = work.near.sessions.get(&number).is_some_and(|session| !session.has_files);
            if is_idle && !work.files.has_work_with(&other) {
                work.net.close(number);
                work.ended(number);
            } else {
                work.near.hellos.ended(&name, true, Instant::now());
            }
            Ok(())
        });
    }

    /// Has a connection do this, and then what that leads to. If it fails, a later connection may do better.
    fn on(&mut self, number: u64, act: impl FnOnce(&NearbyConnection) -> Result<Vec<NearbyStep>, BoundError>) {
        let Some(session) = self.near.sessions.get(&number) else { return };
        match act(&session.connection.clone()) {
            Ok(steps) => self.go_on(number, steps),
            Err(error) => self.log.add("nearby", "Not done", &[Detail::Error(&error.into())]),
        }
    }

    fn go_on(&mut self, number: u64, steps: Vec<NearbyStep>) {
        let mut steps = VecDeque::from(steps);
        while let Some(step) = steps.pop_front() {
            let Some(connection) = self.near.sessions.get(&number).map(|session| session.connection.clone()) else { return };
            match self.step(number, &connection, step) {
                // What a step leads to comes before the steps after it.
                Ok(more) => more.into_iter().rev().for_each(|step| steps.push_front(step)),
                Err(error) => self.log.add("nearby", "Not done", &[Detail::Error(&error)]),
            }
        }
    }

    fn step(&mut self, number: u64, connection: &Arc<NearbyConnection>, step: NearbyStep) -> Done<Vec<NearbyStep>> {
        let Some(session) = self.near.sessions.get_mut(&number) else { return Ok(vec![]) };
        match step {
            NearbyStep::Send { bytes } => self.net.send(number, bytes),
            NearbyStep::Close => {
                self.net.close(number);
                self.ended(number);
            }
            NearbyStep::Save { secrets } => {
                let saved = self.vault.keep_sealed(&secrets).and_then(|()| Ok(connection.save(&*self.vault.store()?)?));
                let steps = match saved {
                    Ok(steps) => steps,
                    // Usually another connection saved the same change first.
                    Err(error) => {
                        self.log.add("nearby", "Not saved", &[Detail::Error(&error)]);
                        return Ok(connection.close());
                    }
                };
                self.go_on(number, steps);
                // The others hear of it over new connections, and this one stays.
                self.near.source = Some(number);
                self.load();
                self.near.source = None;
            }
            NearbyStep::Ready { device } => {
                self.log.add("nearby", "Knows the device", &[Detail::Number(number), Detail::Device(&device)]);
                self.knows(number, OtherSide::Device(device));
                self.note_contact(connection);
                let steps = connection.say_prekeys_left(&*self.vault.store()?)?;
                self.go_on(number, steps);
                self.exchange_people(number);
                return Ok(connection.update_transfers()?);
            }
            NearbyStep::OtherIsCurrent => self.note_contact(connection),
            NearbyStep::Conflict => {
                session.is_settled = true;
                connection.note_conflict(&*self.vault.store()?)?;
                self.is_outdated = true;
            }
            NearbyStep::OtherRemoved | NearbyStep::ThisRemoved => session.is_settled = true,
            NearbyStep::SavePrekeys { secrets } => {
                self.vault.keep_prekeys(&secrets, Vault::MOST_NEARBY)?;
                return Ok(connection.send_prekeys());
            }
            NearbyStep::KeepPrekeys => connection.keep_prekeys(&*self.vault.store()?)?,
            NearbyStep::PeopleArrived => self.exchange_people(number),
            NearbyStep::PeopleChanged => self.is_outdated = true,
            NearbyStep::TransfersChanged => self.refresh_files(),
            NearbyStep::OpenFileKey { key } => {
                // If the system refuses now, the file waits.
                let opened = self.vault.open_file_key(&key)?;
                return Ok(connection.file_key_opened(key.transfer, opened, self.saves_automatically())?);
            }
            NearbyStep::Started { .. } => session.has_files = true,
            NearbyStep::SendMore => self.net.say_when_drained(number),
            NearbyStep::Progress { transfer, bytes, .. } => {
                session.has_moved = true;
                self.files.note_moved(transfer, bytes);
            }
            NearbyStep::PlaceFile { transfer, path, name } => {
                session.is_placing = true;
                let connection = connection.clone();
                self.place(transfer, path, name, move |work, result| {
                    let steps = connection.placed(result);
                    match work.near.sessions.get_mut(&number) {
                        Some(session) => {
                            session.is_placing = false;
                            work.go_on(number, steps?);
                        }
                        // It ended meanwhile, and says nothing about the file.
                        None => {
                            connection.close();
                            work.refresh_files();
                            steps?;
                        }
                    }
                    Ok(())
                });
            }
            NearbyStep::ReadyWithPerson { person } => {
                self.log.add("nearby", "Knows the person", &[Detail::Number(number), Detail::Person(&person)]);
                self.knows(number, OtherSide::Person(person));
                // They may have left keys for a file that waits.
                self.send_awaited();
                return Ok(connection.update_transfers()?);
            }
            NearbyStep::AskOwnRelay => self.update_relay(),
            NearbyStep::AskTheirRelay { person } => self.ask_their_relays(Some(person)),
        }
        Ok(vec![])
    }

    fn note_contact(&mut self, connection: &NearbyConnection) {
        self.try_to("nearby", "Not noted", |work| {
            connection.note_contact(&*work.vault.store()?, now())?;
            work.is_outdated = true;
            Ok(())
        });
    }

    /// Takes in the other device's list of people, and sends this one's if the other lacks it. Only the owner's
    /// devices share it.
    fn exchange_people(&mut self, number: u64) {
        if self.near.sessions.get(&number).is_none_or(|session| !matches!(session.other, Some(OtherSide::Device(_)))) {
            return;
        }
        let Ok((store, identity)) = self.vault.store().and_then(|store| Ok((store, self.vault.identity()?))) else { return };
        self.on(number, |connection| connection.exchange_people(&store, &identity));
    }
}
