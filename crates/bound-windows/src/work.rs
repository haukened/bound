//! The thread that does everything: it carries out what the core says is next.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bound_ffi::*;

use crate::{
    Adding, FileState, Screen, Shown, ShownDevice, ShownFile,
    device::{Device, text},
    net::{Event, Net, Service},
};

pub enum Asked {
    SetUp(String),
    ShowDigits(String),
    TypeDigits(String, String),
    Answer(bool),
    StopAdding,
    Send(Vec<u8>, String),
    Wake,
    Stop,
}

struct Silent;
impl SealingProgress for Silent {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}

/// A connection to one of the owner's devices.
struct Near {
    connection: Arc<NearbyConnection>,
    /// What it advertises, if this device connected.
    name: Option<String>,
    device: Option<Vec<u8>>,
}

struct Pair {
    pairing: Arc<Pairing>,
    /// What this device advertises, if it shows the digits.
    name: Option<String>,
    connections: BTreeSet<u64>,
    is_connecting: bool,
    finished: Option<Instant>,
}

/// A name that's on the network.
struct Seen {
    places: Vec<SocketAddr>,
    /// When to connect to it next. Not while there's a connection.
    due: Option<Instant>,
}

pub struct Work {
    device: Device,
    net: Net<Asked>,
    shown: Arc<Mutex<Shown>>,
    screen: Arc<dyn Screen>,
    identity: Option<Arc<Identity>>,
    transfers: Arc<Transfers>,
    /// Where this device listens, for its owner's others and for adding one.
    ports: (u16, u16),
    /// What it advertises, and until when.
    own: Option<(String, Instant)>,
    /// Earlier names, which others may still see for a while.
    own_before: BTreeSet<String>,
    seen: BTreeMap<String, Seen>,
    seen_pairing: BTreeMap<String, Vec<SocketAddr>>,
    near: BTreeMap<u64, Near>,
    pair: Option<Pair>,
    adding: Option<Adding>,
    problem: Option<String>,
    /// How much of each file is there.
    done: BTreeMap<Vec<u8>, u64>,
    is_stopping: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Bound in a simulator puts something before every name of a device that shows a code.
fn mark() -> String {
    std::env::var("BOUND_MARK").unwrap_or_default()
}

type Steps = VecDeque<(u64, NearbyStep)>;

impl Work {
    pub fn new(device: Device, net: Net<Asked>, shown: Arc<Mutex<Shown>>, screen: Arc<dyn Screen>) -> Result<Self, String> {
        let ports = (net.listen(Service::Bound)?, net.listen(Service::Pairing)?);
        net.browse(Service::Bound)?;
        net.browse(Service::Pairing)?;
        let transfers = Transfers::new(device.store.clone(), &device.part("transfers")).map_err(text)?;
        let mut work = Self {
            identity: device.identity()?,
            device,
            net,
            shown,
            screen,
            transfers,
            ports,
            own: None,
            own_before: BTreeSet::new(),
            seen: BTreeMap::new(),
            seen_pairing: BTreeMap::new(),
            near: BTreeMap::new(),
            pair: None,
            adding: None,
            problem: None,
            done: BTreeMap::new(),
            is_stopping: false,
        };
        work.advertise()?;
        work.show();
        Ok(work)
    }

    pub fn run(&mut self) {
        let mut ticked = Instant::now();
        while !self.is_stopping {
            let result = match self.net.arriving.recv_timeout(Duration::from_millis(200)) {
                Ok(event) => self.handle(event),
                Err(_) => Ok(()),
            };
            let result = result.and_then(|()| if ticked.elapsed() < Duration::from_secs(1) { Ok(()) } else { self.tick() });
            if ticked.elapsed() >= Duration::from_secs(1) {
                ticked = Instant::now();
            }
            if let Err(problem) = result {
                self.problem = Some(problem);
            }
            self.show();
        }
        for near in self.near.values() {
            near.connection.close();
        }
        self.net.stop();
        // What was sent last needs a moment to leave.
        std::thread::sleep(Duration::from_millis(500));
    }

    fn handle(&mut self, event: Event<Asked>) -> Result<(), String> {
        match event {
            Event::Asked(asked) => {
                self.problem = None;
                self.carry_out(asked)?;
            }
            Event::Found(Service::Bound, name, places) => {
                let seen = self.seen.entry(name).or_insert(Seen { places: vec![], due: Some(Instant::now()) });
                seen.places = places;
                self.connect();
            }
            Event::Found(Service::Pairing, name, places) => {
                self.seen_pairing.insert(name, places);
                self.connect_pairing();
            }
            Event::Gone(Service::Bound, name) => {
                self.seen.remove(&name);
            }
            Event::Gone(Service::Pairing, name) => {
                self.seen_pairing.remove(&name);
            }
            Event::Accepted(Service::Bound, stream) => {
                let Some(identity) = self.identity.clone() else { return Ok(()) };
                let connection = NearbyConnection::accepting(&identity, self.device.signer(), self.transfers.clone(), None).map_err(text)?;
                self.begin(stream, connection, None)?;
            }
            Event::Connected(Service::Bound, name, Some(stream)) => {
                let Some((identity, secret)) = self.identity.clone().and_then(|identity| Some((identity.clone(), identity.recognize(&name, now())?)))
                else {
                    return Ok(());
                };
                let connection = NearbyConnection::connecting(&identity, self.device.signer(), secret, self.transfers.clone()).map_err(text)?;
                self.begin(stream, connection, Some(name))?;
            }
            Event::Connected(Service::Bound, name, None) => self.retry(&name),
            Event::Accepted(Service::Pairing, stream) | Event::Connected(Service::Pairing, _, Some(stream)) => {
                let Some(pair) = &mut self.pair else { return Ok(()) };
                pair.is_connecting = false;
                let Some(number) = self.net.start(stream) else { return Ok(()) };
                pair.connections.insert(number);
                let steps = pair.pairing.opened(number);
                self.go_on_pairing(steps)?;
            }
            Event::Connected(Service::Pairing, _, None) => {
                if let Some(pair) = &mut self.pair {
                    pair.is_connecting = false;
                }
            }
            Event::Received(number, bytes) => {
                if let Some(near) = self.near.get(&number) {
                    let steps = near.connection.received(&bytes);
                    self.go_on(number, steps)?;
                } else if let Some(pair) = self.pair.as_ref().filter(|pair| pair.connections.contains(&number)) {
                    let steps = pair.pairing.received(number, &bytes);
                    self.go_on_pairing(steps)?;
                }
            }
            Event::Drained(number) => {
                if let Some(near) = self.near.get(&number) {
                    let steps = near.connection.send_more();
                    self.go_on(number, steps)?;
                }
            }
            Event::Closed(number) => {
                self.ended(number);
                if let Some(pair) = &mut self.pair {
                    if pair.connections.remove(&number) {
                        pair.pairing.closed(number);
                    }
                }
            }
        }
        Ok(())
    }

    fn carry_out(&mut self, asked: Asked) -> Result<(), String> {
        match asked {
            Asked::SetUp(name) => {
                let new = new_identity(self.device.public.clone(), name, now(), self.device.signer()).map_err(text)?;
                if let Some(secret) = new.change.new_secret() {
                    self.device.keep_secret(secret.number, &secret.bytes)?;
                }
                let signature = self.device.sign_as_admin(&new.change.to_sign())?;
                self.identity = Some(new.change.finish(&self.device.store, signature).map_err(text)?);
                self.advertise()?;
            }
            Asked::ShowDigits(name) => {
                self.stop_pairing();
                let names = self.seen_pairing.keys().filter_map(|name| name.strip_prefix(&mark()).map(Into::into)).collect();
                let pairing = Pairing::show_digits(&*self.party(name)?, names, vec![]).map_err(text)?;
                let name = pairing.service_name().map(|name| mark() + &name);
                if let Some(name) = &name {
                    self.net.advertise(Service::Pairing, name, self.ports.1)?;
                }
                self.adding = pairing.digits().map(|digits| Adding::Digits { code: digits });
                self.pair = Some(Pair { pairing, name, connections: BTreeSet::new(), is_connecting: false, finished: None });
            }
            Asked::TypeDigits(digits, name) => {
                self.stop_pairing();
                let pairing = Pairing::typed(&*self.party(name)?, &digits, None).map_err(text)?;
                self.adding = Some(Adding::Looking);
                self.pair = Some(Pair { pairing, name: None, connections: BTreeSet::new(), is_connecting: false, finished: None });
                self.connect_pairing();
            }
            Asked::Answer(is_right) => {
                let Some(pair) = &self.pair else { return Ok(()) };
                let steps = if is_right { pair.pairing.accept(now()) } else { pair.pairing.cancel() };
                self.go_on_pairing(steps)?;
            }
            Asked::StopAdding => {
                let Some(pair) = &self.pair else { return Ok(()) };
                let steps = pair.pairing.cancel();
                self.go_on_pairing(steps)?;
                self.stop_pairing();
            }
            Asked::Send(device, path) => {
                let Some(identity) = self.identity.clone() else { return Ok(()) };
                let name = Path::new(&path).file_name().ok_or("That's not a file.")?.to_string_lossy().into_owned();
                let media_type = "application/octet-stream".into();
                let file = FileToSend { path, name, media_type, thumbnail: None, expires_at: now() + 86_400 };
                // A real app does this on another thread, and shows how far it is.
                self.transfers.send(&identity, device, file, now(), self.device.signer(), Arc::new(Silent)).map_err(|error| match error {
                    BoundError::NoPrekeys => "These devices haven't been connected yet.".into(),
                    error => text(error),
                })?;
                self.update_transfers()?;
            }
            // The network may be another one. Connections that didn't survive close by themselves.
            Asked::Wake => {
                self.net.browse(Service::Bound)?;
                self.net.browse(Service::Pairing)?;
                self.advertise()?;
            }
            Asked::Stop => self.is_stopping = true,
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), String> {
        if self.own.as_ref().is_some_and(|(_, until)| *until < Instant::now()) {
            self.advertise()?;
        }
        for (number, connection) in self.near.iter().map(|(number, near)| (*number, near.connection.clone())).collect::<Vec<_>>() {
            self.go_on(number, connection.tick())?;
        }
        self.connect();
        let Some(pair) = &self.pair else { return Ok(()) };
        let steps = pair.pairing.tick();
        let is_over = pair.finished.is_some_and(|since| since.elapsed() > Duration::from_secs(5) || pair.connections.is_empty());
        self.go_on_pairing(steps)?;
        if is_over {
            self.stop_pairing();
        }
        self.connect_pairing();
        Ok(())
    }

    // MARK: The owner's devices

    /// Takes a new name, which only the owner's devices recognize.
    fn advertise(&mut self) -> Result<(), String> {
        if let Some((old, _)) = self.own.take() {
            self.net.stop_advertising(Service::Bound, &old);
        }
        let Some(identity) = &self.identity else { return Ok(()) };
        let name = identity.advertised_name(now()).map_err(text)?;
        self.net.advertise(Service::Bound, &name, self.ports.0)?;
        self.own_before.insert(name.clone());
        self.own = Some((name, Instant::now() + Duration::from_secs(900)));
        Ok(())
    }

    fn connect(&mut self) {
        let Some(identity) = &self.identity else { return };
        for (name, seen) in &mut self.seen {
            if self.own_before.contains(name) || seen.due.is_none_or(|due| due > Instant::now()) || identity.recognize(name, now()).is_none() {
                continue;
            }
            seen.due = None;
            self.net.connect(Service::Bound, name, &seen.places);
        }
    }

    fn retry(&mut self, name: &str) {
        if let Some(seen) = self.seen.get_mut(name) {
            seen.due = Some(Instant::now() + Duration::from_secs(5));
        }
    }

    fn begin(&mut self, stream: std::net::TcpStream, connection: Arc<NearbyConnection>, name: Option<String>) -> Result<(), String> {
        let Some(number) = self.net.start(stream) else { return Ok(()) };
        let steps = connection.opened();
        self.near.insert(number, Near { connection, name, device: None });
        self.go_on(number, steps)
    }

    fn ended(&mut self, number: u64) {
        if let Some(near) = self.near.remove(&number) {
            near.connection.close();
            if let Some(name) = near.name {
                self.retry(&name);
            }
        }
    }

    fn update_transfers(&mut self) -> Result<(), String> {
        for (number, connection) in self.near.iter().map(|(number, near)| (*number, near.connection.clone())).collect::<Vec<_>>() {
            self.go_on(number, connection.update_transfers().map_err(text)?)?;
        }
        Ok(())
    }

    /// The identity changed, so everybody has to hear it over a new connection.
    fn changed(&mut self, except: Option<u64>) -> Result<(), String> {
        self.identity = self.device.identity()?;
        for number in self.near.keys().copied().filter(|number| Some(*number) != except).collect::<Vec<_>>() {
            self.net.close(number);
            self.ended(number);
        }
        self.advertise()
    }

    fn go_on(&mut self, number: u64, steps: Vec<NearbyStep>) -> Result<(), String> {
        let mut steps: Steps = steps.into_iter().map(|step| (number, step)).collect();
        while let Some((number, step)) = steps.pop_front() {
            let Some(connection) = self.near.get(&number).map(|near| near.connection.clone()) else { continue };
            // What a step leads to comes before the steps after it.
            for step in self.step(number, &connection, step)?.into_iter().rev() {
                steps.push_front((number, step));
            }
        }
        Ok(())
    }

    fn step(&mut self, number: u64, connection: &Arc<NearbyConnection>, step: NearbyStep) -> Result<Vec<NearbyStep>, String> {
        let more = match step {
            NearbyStep::Send { bytes } => {
                self.net.send(number, bytes);
                Ok(vec![])
            }
            NearbyStep::Close => {
                self.net.close(number);
                self.ended(number);
                Ok(vec![])
            }
            NearbyStep::Save { secrets } => {
                for secret in secrets {
                    let opened = self.device.unseal(SealedFor::OwnerSecret, &secret.encapsulated_key, &secret.ciphertext, &[]);
                    self.device.keep_secret(secret.number, &opened.ok_or("A secret can't be opened.")?)?;
                }
                let steps = connection.save(&self.device.store).map_err(text)?;
                self.changed(Some(number))?;
                Ok(steps)
            }
            NearbyStep::Ready { device } => {
                if let Some(near) = self.near.get_mut(&number) {
                    near.device = Some(device);
                }
                connection.note_contact(&self.device.store, now()).map_err(text)?;
                let mut steps = connection.say_prekeys_left(&self.device.store).map_err(text)?;
                steps.extend(self.exchange_people(connection)?);
                steps.extend(connection.update_transfers().map_err(text)?);
                Ok(steps)
            }
            NearbyStep::OtherIsCurrent => connection.note_contact(&self.device.store, now()).map(|()| vec![]),
            NearbyStep::Conflict => connection.note_conflict(&self.device.store).map(|()| vec![]),
            NearbyStep::SavePrekeys { secrets } => {
                for new in &secrets {
                    self.device.keep_prekeys(new)?;
                }
                Ok(connection.send_prekeys())
            }
            NearbyStep::KeepPrekeys => connection.keep_prekeys(&self.device.store).map(|()| vec![]),
            NearbyStep::PeopleArrived => return self.exchange_people(connection),
            NearbyStep::OpenFileKey { key } => connection.file_key_opened(key.transfer.clone(), self.device.open_file_key(&key), true),
            NearbyStep::SendMore => {
                self.net.say_when_drained(number);
                Ok(vec![])
            }
            NearbyStep::Progress { transfer, bytes, .. } => {
                self.done.insert(transfer, bytes);
                Ok(vec![])
            }
            NearbyStep::PlaceFile { path, name, .. } => {
                let placed = place_file(&path, &self.device.part("Received"), &name);
                connection.placed(if placed.is_ok() { PlaceResult::Done } else { PlaceResult::Unavailable })
            }
            // The prototype has no people and no relay.
            _ => Ok(vec![]),
        };
        more.map_err(text)
    }

    fn exchange_people(&self, connection: &NearbyConnection) -> Result<Vec<NearbyStep>, String> {
        let Some(identity) = &self.identity else { return Ok(vec![]) };
        connection.exchange_people(&self.device.store, identity).map_err(text)
    }

    // MARK: Adding a device

    fn party(&self, name: String) -> Result<Arc<PairingParty>, String> {
        match &self.identity {
            Some(identity) => PairingParty::existing(identity.clone()),
            None => PairingParty::new_device(self.device.public.clone(), name, self.device.signer()),
        }
        .map_err(text)
    }

    fn stop_pairing(&mut self) {
        self.adding = None;
        let Some(pair) = self.pair.take() else { return };
        if let Some(name) = pair.name {
            self.net.stop_advertising(Service::Pairing, &name);
        }
        for number in pair.connections {
            self.net.close(number);
        }
    }

    /// Whoever typed the digits connects, one device at a time.
    fn connect_pairing(&mut self) {
        let Some(pair) = &mut self.pair else { return };
        if pair.name.is_some() || pair.is_connecting || !pair.connections.is_empty() || pair.finished.is_some() {
            return;
        }
        let mark = mark();
        let other = self.seen_pairing.iter().find(|(name, _)| name.strip_prefix(&mark).is_some_and(|name| pair.pairing.may_be_other(name)));
        if let Some((name, places)) = other {
            pair.is_connecting = true;
            self.net.connect(Service::Pairing, name, places);
        }
    }

    fn go_on_pairing(&mut self, steps: Vec<PairingStep>) -> Result<(), String> {
        let mut steps = VecDeque::from(steps);
        while let Some(step) = steps.pop_front() {
            let Some(pair) = &mut self.pair else { return Ok(()) };
            let pairing = pair.pairing.clone();
            let more = match step {
                PairingStep::Send { connection, bytes } => {
                    self.net.send(connection, bytes);
                    vec![]
                }
                PairingStep::Close { connection } => {
                    pair.connections.remove(&connection);
                    self.net.close(connection);
                    vec![]
                }
                PairingStep::HideCode => {
                    self.adding = Some(Adding::Looking);
                    vec![]
                }
                PairingStep::AskToAdd { name, .. } | PairingStep::AskToJoin { name } => {
                    self.adding = Some(Adding::Asking { name });
                    vec![]
                }
                PairingStep::WaitFor { name } => {
                    self.adding = Some(Adding::WaitingFor { name });
                    vec![]
                }
                PairingStep::Sign { bytes } => pairing.signed(self.device.sign_as_admin(&bytes)?),
                PairingStep::Save { secrets } => {
                    for secret in secrets {
                        self.device.keep_secret(secret.number, &secret.bytes)?;
                    }
                    pairing.save(&self.device.store).map_err(text)?
                }
                PairingStep::Finished => {
                    pair.finished = Some(Instant::now());
                    self.adding = None;
                    self.changed(None)?;
                    vec![]
                }
                PairingStep::Ended { ending } => {
                    self.stop_pairing();
                    return match ending {
                        PairingEnding::Cancelled => Ok(()),
                        PairingEnding::WrongCode => Err("That code is wrong. Show a new one.".into()),
                        PairingEnding::Declined => Err("The other device said no.".into()),
                        PairingEnding::Expired => Err("Time ran out.".into()),
                        other => Err(format!("Not added: {other:?}")),
                    };
                }
                PairingStep::AskToAddPerson { .. } => vec![],
            };
            for step in more.into_iter().rev() {
                steps.push_front(step);
            }
        }
        Ok(())
    }

    // MARK: What's shown

    fn show(&mut self) {
        let new = self.now_shown();
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if *shown != new {
            *shown = new;
            drop(shown);
            self.screen.changed();
        }
    }

    fn now_shown(&self) -> Shown {
        let key_place = self.device.key_place().to_owned();
        let (adding, problem) = (self.adding.clone(), self.problem.clone());
        let Some(identity) = &self.identity else { return Shown { key_place, adding, problem, ..Shown::default() } };
        let near: BTreeSet<_> = self.near.values().filter_map(|near| near.device.clone()).collect();
        let devices: Vec<_> = identity
            .devices()
            .into_iter()
            .map(|device| ShownDevice {
                is_nearby: near.contains(&device.id),
                name: device.name.unwrap_or_default(),
                is_this_device: device.is_this_device,
                id: device.id,
            })
            .collect();
        let files = self.transfers.list(identity, now()).unwrap_or_default().into_iter().map(|file| {
            let done = self.done.get(&file.id).copied().unwrap_or(0);
            let (state, done) = match file.status {
                TransferStatus::Delivered => (FileState::Done, file.size),
                TransferStatus::Waiting | TransferStatus::Accepted if done > 0 => (FileState::Moving, done),
                TransferStatus::Waiting | TransferStatus::Accepted => (FileState::Waiting, 0),
                _ => (FileState::Failed, done),
            };
            let device = devices.iter().find(|device| device.id == file.device).map(|device| device.name.clone()).unwrap_or_default();
            ShownFile { id: file.id, name: file.name, is_sending: file.is_sending, device, size: file.size, done, state }
        });
        Shown { is_set_up: true, key_place, files: files.collect(), devices, adding, problem }
    }
}
