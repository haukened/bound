//! Keeps the owner's devices on the network knowing the same, and carries files between them. `Nearby.swift` has
//! the same rules.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::{SocketAddr, TcpStream},
    sync::Arc,
    time::Duration,
};

use bound_ffi::*;

use crate::{
    failure::Done,
    net::{Event, Service},
    vault::{Vault, now},
    work::{Own, Work},
};

/// Far more than any owner has devices. Whoever makes more is somebody else.
const MOST_CONNECTIONS: usize = 200;
/// How long a name lasts. Others accept it for one more period.
const PERIOD: u64 = 900;

#[derive(Default)]
pub struct Near {
    /// Whether this device looks for others and is found.
    is_on: bool,
    port: Option<u16>,
    version: Vec<u8>,
    sessions: BTreeMap<u64, Session>,
    /// The names on the network, and where.
    names: BTreeMap<String, Vec<SocketAddr>>,
    /// Names that were connected to already, with whose they are once that's known.
    tried: BTreeMap<String, Option<Vec<u8>>>,
    connecting: BTreeSet<String>,
    /// Names that this device can't tell whose they are, in this period.
    strangers: BTreeSet<String>,
    period: u64,
    own_name: String,
    /// Also earlier ones, which are still seen for a while.
    own_names: BTreeSet<String>,
    /// When to take a new one, in seconds since 1970.
    next_name: u64,
    /// The connection that brought the change that's being loaded.
    source: Option<u64>,
    /// How often in a row a connection to a device broke before anything of a file went over it.
    failures: BTreeMap<Vec<u8>, u32>,
    /// How often in a row a connection to a name ended before it was known whose it is.
    unknown: BTreeMap<String, u32>,
}

struct Session {
    connection: Arc<NearbyConnection>,
    /// The advertised name, if this device connected.
    name: Option<String>,
    device: Option<Vec<u8>>,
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
        self.tried.values().flatten().chain(self.sessions.values().filter_map(|session| session.device.as_ref())).cloned().collect()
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
    /// Starts looking, or goes on with a newer identity.
    pub fn use_near(&mut self) -> Done {
        let identity = self.vault.identity()?;
        // With no other device ever, there's nobody to look for. A removed device still has to hear about it.
        if !identity.had_others() || is_apart() {
            self.stop_near();
            return Ok(());
        }
        let is_same = self.near.version == identity.version();
        self.near.version = identity.version();
        self.near.strangers.clear();
        if self.near.port.is_none() {
            self.near.port = Some(self.net.listen(Service::Bound)?);
            self.net.browse(Service::Bound)?;
        }
        if !self.near.is_on {
            self.near.is_on = true;
            self.advertise()?;
        } else if is_same {
            // Lets go at once of whoever was removed.
            self.tick_sessions();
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
        for number in self.near.sessions.keys().copied().collect::<Vec<_>>() {
            self.exchange_people(number);
        }
        self.connect();
        Ok(())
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
    }

    /// Takes a new name, which only the owner's devices recognize.
    fn advertise(&mut self) -> Done {
        let (identity, now) = (self.vault.identity()?, now());
        // If all devices did it at once, they would all connect at once too.
        self.near.next_name = (now / PERIOD + 1) * PERIOD + random(121);
        let name = identity.advertised_name(now)?;
        self.net.stop_advertising(Service::Bound, &self.near.own_name);
        self.near.own_names.insert(name.clone());
        self.near.own_name.clone_from(&name);
        Ok(self.net.advertise(Service::Bound, &name, self.near.port.unwrap_or_default())?)
    }

    pub fn tick_near(&mut self) {
        if !self.near.is_on {
            return;
        }
        let now = now();
        if now / PERIOD != self.near.period {
            self.near.period = now / PERIOD;
            self.near.strangers.clear();
        }
        // The clock may have been set back.
        if now >= self.near.next_name || now + 2 * PERIOD < self.near.next_name {
            self.note(Self::advertise);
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
            Event::Found(_, name, places) => {
                self.near.names.insert(name, places);
                self.connect();
            }
            Event::Gone(_, name) => {
                self.near.names.remove(&name);
                self.near.tried.remove(&name);
                self.near.unknown.remove(&name);
                self.near.strangers.remove(&name);
                if name != self.near.own_name {
                    self.near.own_names.remove(&name);
                }
            }
            Event::Accepted(_, stream) => {
                if !self.near.is_on || self.near.sessions.len() >= MOST_CONNECTIONS {
                    return Ok(());
                }
                let (identity, transfers) = (self.vault.identity()?, self.vault.transfers()?);
                let connection = NearbyConnection::accepting(&identity, self.vault.signer()?, transfers, None)?;
                self.begin(stream, connection, None);
            }
            Event::Connected(_, name, stream) => {
                self.near.connecting.remove(&name);
                if !self.near.is_on {
                    return Ok(());
                }
                let identity = self.vault.identity()?;
                let Some((stream, secret)) = stream.zip(identity.recognize(&name, now())) else {
                    self.retry(name);
                    return Ok(());
                };
                let transfers = self.vault.transfers()?;
                match NearbyConnection::connecting(&identity, self.vault.signer()?, secret, transfers) {
                    Ok(connection) => self.begin(stream, connection, Some(name)),
                    // Something was saved meanwhile. With that, it can begin.
                    Err(error) => {
                        self.is_outdated |= error == BoundError::Changed;
                        self.retry(name);
                        return Err(error.into());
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

    /// Connects to every device of the owner that hasn't been tried. Both sides do, because only the one that
    /// connects learns which name belongs to whom.
    fn connect(&mut self) {
        let Some(identity) = self.identity.as_ref().filter(|_| self.near.is_on) else { return };
        let near = &mut self.near;
        for (name, places) in &near.names {
            if near.own_names.contains(name) || near.tried.contains_key(name) || near.connecting.contains(name) || near.strangers.contains(name) {
                continue;
            }
            if identity.recognize(name, now()).is_none() {
                near.strangers.insert(name.clone());
                continue;
            }
            near.tried.insert(name.clone(), None);
            near.connecting.insert(name.clone());
            self.net.connect(Service::Bound, name, places);
        }
    }

    fn begin(&mut self, stream: TcpStream, connection: Arc<NearbyConnection>, name: Option<String>) {
        let Some(number) = self.net.start(stream) else { return };
        let session = Session { connection, name, device: None, is_settled: false, has_files: false, has_moved: false, is_placing: false };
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
        match (session.device, session.name) {
            (Some(device), _) if session.has_files => {
                // It may have broken off in the middle of a file, or just before. Others that are open go on.
                for number in self
                    .near
                    .sessions
                    .iter()
                    .filter(|(_, other)| other.device.as_ref() == Some(&device))
                    .map(|(number, _)| *number)
                    .collect::<Vec<_>>()
                {
                    self.on(number, |connection| connection.update_transfers());
                }
                let tries = if session.has_moved { 0 } else { self.near.failures.get(&device).copied().unwrap_or_default() };
                self.near.failures.insert(device.clone(), if session.has_moved { 0 } else { tries + 1 });
                self.after(pause(tries, 6), move |work| {
                    if work.files.has_work_with(&device) {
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
        let connected: Vec<_> = self.near.sessions.values().filter_map(|session| session.device.clone()).collect();
        let files = &self.files;
        self.near.tried.retain(|_, device| device.as_ref().is_none_or(|device| connected.contains(device) || !files.has_work_with(device)));
        self.connect();
        self.update_relay();
    }

    /// Has a connection do this, and then what that leads to. If it fails, a later connection may do better.
    fn on(&mut self, number: u64, act: impl FnOnce(&NearbyConnection) -> Result<Vec<NearbyStep>, BoundError>) {
        let Some(session) = self.near.sessions.get(&number) else { return };
        match act(&session.connection.clone()) {
            Ok(steps) => self.go_on(number, steps),
            Err(error) => self.log.note("Connection", &error),
        }
    }

    fn go_on(&mut self, number: u64, steps: Vec<NearbyStep>) {
        let mut steps = VecDeque::from(steps);
        while let Some(step) = steps.pop_front() {
            let Some(connection) = self.near.sessions.get(&number).map(|session| session.connection.clone()) else { return };
            match self.step(number, &connection, step) {
                // What a step leads to comes before the steps after it.
                Ok(more) => more.into_iter().rev().for_each(|step| steps.push_front(step)),
                Err(error) => self.log.note("Connection", &error),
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
                        self.log.note("Not saved", &error);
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
                session.device = Some(device.clone());
                if let Some(name) = session.name.clone() {
                    self.near.unknown.remove(&name);
                    // It can be gone from the network by now. Then nothing would take it out again.
                    if self.near.names.contains_key(&name) {
                        self.near.tried.insert(name, Some(device));
                    }
                }
                self.note_contact(connection)?;
                let steps = connection.say_prekeys_left(&*self.vault.store()?)?;
                self.go_on(number, steps);
                self.exchange_people(number);
                return Ok(connection.update_transfers()?);
            }
            NearbyStep::OtherIsCurrent => self.note_contact(connection)?,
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
                // If Windows refuses now, the file waits.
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
            NearbyStep::AskOwnRelay => self.update_relay(),
            // There are no people yet.
            NearbyStep::ReadyWithPerson { .. } | NearbyStep::AskTheirRelay { .. } => {}
        }
        Ok(vec![])
    }

    fn note_contact(&mut self, connection: &NearbyConnection) -> Done {
        connection.note_contact(&*self.vault.store()?, now())?;
        self.is_outdated = true;
        Ok(())
    }

    /// Takes in the other device's list of people, and sends this one's if the other lacks it.
    fn exchange_people(&mut self, number: u64) {
        if self.near.sessions.get(&number).is_none_or(|session| session.device.is_none()) {
            return;
        }
        let Ok((store, identity)) = self.vault.store().and_then(|store| Ok((store, self.vault.identity()?))) else { return };
        self.on(number, |connection| connection.exchange_people(&store, &identity));
    }
}
