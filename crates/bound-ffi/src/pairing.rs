//! Adding a device or a person. The app moves bytes and shows screens; [`Pairing`] says when.
use std::{
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use bound_client::{
    Adding, Carrier, Ending, Keeper, Moment, NewPerson, OwnPeople, PairingSession, Party, Step, UnreadableCode, WrongCodes, read_device_code,
    read_person_code, read_relay_code,
};
use bound_domain::{Address, DeviceName, EntryHash, IdentityLog, Invitation, KeyProtection, Network, NewDevice, Role, Signature, TypedCode};

use crate::{BoundError, BoundStore, DeviceKeys, DeviceSigner, Identity, NewSecret, nearby::unix_now, number, people::change, rng};

/// Why a scanned code can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum CodeError {
    /// Not one of Bound's. Keep scanning.
    NotBound,
    /// It needs a newer version of Bound.
    NewerVersion,
    /// It's for adding a person, not a device. Show the full-screen warning.
    ForPerson,
    /// It's for adding a device, not a person. Show the full-screen warning.
    ForDevice,
    /// It can't be read, or not all eight digits are there.
    Damaged,
    /// Both devices are already set up, so neither can join the other.
    BothSetUp,
    /// Neither device is set up, so there's nothing to join.
    NeitherSetUp,
    /// There were five wrong typed codes within an hour. Until the first is an hour old, only QR codes work.
    TooManyWrongCodes,
}

impl std::fmt::Display for CodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for CodeError {}

/// What the app does next. Do these in order.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PairingStep {
    /// Send these bytes.
    Send {
        /// Where to.
        connection: u64,
        /// What to send.
        bytes: Vec<u8>,
    },
    /// Close this connection, once everything before is sent.
    Close {
        /// Which one.
        connection: u64,
    },
    /// Stop showing the code, because a device has used it.
    HideCode,
    /// Ask whether to add this device. Then call `accept` or `cancel`.
    AskToAdd {
        /// What it calls itself.
        name: String,
        /// Whether it says its keys are in secure hardware.
        in_hardware: bool,
    },
    /// Ask whether to join this device. Then call `accept` or `cancel`.
    AskToJoin {
        /// What it calls itself.
        name: String,
    },
    /// Ask whether to add this person. Then call `accept` or `cancel`.
    AskToAddPerson {
        /// What they call themselves.
        name: String,
        /// Whether they're there already. Adding them again only renews the keys.
        is_known: bool,
    },
    /// Show that this device, or the person with this name, must approve.
    WaitFor {
        /// What it calls itself.
        name: String,
    },
    /// Sign these bytes with the admin key. Then call `signed`, or `cancel` if the owner doesn't confirm.
    Sign {
        /// What to sign.
        bytes: Vec<u8>,
    },
    /// Save these in the keychain, and this device's keys if it's new. Then call `save`.
    Save {
        /// Empty if there are no new ones.
        secrets: Vec<NewSecret>,
    },
    /// The device or person is added. Keep the session for a few seconds or until the connection
    /// closes, so that the other device hears it too.
    Finished,
    /// The session is over without success.
    Ended {
        /// Why.
        ending: PairingEnding,
    },
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PairingEnding {
    /// This device's user stopped it.
    Cancelled,
    /// The other device's user said no.
    Declined,
    /// The typed code was wrong, or two devices tried it.
    WrongCode,
    /// The answer to the typed code was wrong, but another device nearby showed a code that begins the
    /// same: "Another device nearby answered. Type the code again." Give this session to `typed` then.
    WrongCodeOthersNear,
    /// As `CodeError::TooManyWrongCodes`, if another session used up the last one meanwhile.
    TooManyWrongCodes,
    /// A second device knew the code. Show the full-screen warning.
    CodeUsedTwice,
    /// Five minutes passed.
    Expired,
    /// Five minutes passed. Some device showed a code that begins like the typed one, but none gave an
    /// answer that could be checked.
    AnotherAnswered,
    /// The other device stopped, or broke the rules.
    Failed,
    /// The new device is listed, but never said that it finished. With a person: they're listed here,
    /// but may not have this owner. Adding them again repairs it.
    Unfinished,
    /// The person's code belongs to this owner.
    Yourself,
    /// There are 500 people already.
    TooManyPeople,
    /// The person's device list has two histories, which only they can settle.
    TwoHistories,
}

/// An address to connect to.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PairingAddress {
    /// An IPv4 or IPv6 address.
    pub ip: String,
    /// The port.
    pub port: u16,
}

/// A Wi-Fi or wired network this device is directly attached to. Never a VPN or cellular one.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AttachedNetwork {
    /// This device's address on it.
    pub ip: String,
    /// How many leading bits all its addresses share.
    pub prefix: u8,
}

/// How long ago this device last started.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Uptime {
    /// Another text after each restart, such as Apple's `kern.bootsessionuuid`.
    pub restart: String,
    /// How many seconds ago it was, with those that the device slept (Apple's `CLOCK_MONOTONIC_RAW`).
    pub seconds: u64,
}

/// Keeps count of wrong typed codes in the app's settings. A device that isn't set up yet has no other
/// place. The app only carries this. It mustn't call Bound from here.
#[uniffi::export(with_foreign)]
pub trait WrongCodeCount: Send + Sync {
    /// What `keep` got last, also before a restart. Empty if there was nothing.
    fn kept(&self) -> Vec<u8>;
    /// Keeps this instead.
    fn keep(&self, count: Vec<u8>);
    /// The time that setting the clock doesn't change.
    fn uptime(&self) -> Uptime;
}

fn moment(count: &dyn WrongCodeCount) -> Moment {
    let uptime = count.uptime();
    Moment::new(&uptime.restart, uptime.seconds, unix_now())
}

/// What this device brings to a pairing session.
#[derive(uniffi::Object)]
pub struct PairingParty(PartyData);

#[derive(Clone)]
enum PartyData {
    Existing { identity: Arc<Identity>, name: DeviceName },
    New { me: NewDevice, name: DeviceName },
    Person(Box<Adding>, Keeper),
}

/// Somebody who was just added.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AddedPerson {
    /// Their identity's ID.
    pub id: Vec<u8>,
    /// What they call themselves.
    pub name: String,
    /// The IDs of others who are shown with the same name: "Did they replace one of these?"
    pub same_name: Vec<Vec<u8>>,
}

#[uniffi::export]
impl PairingParty {
    /// This device is already in an identity.
    #[uniffi::constructor]
    pub fn existing(identity: Arc<Identity>) -> Result<Arc<Self>, BoundError> {
        let name = identity.devices().into_iter().find(|device| device.is_this_device).and_then(|device| device.name);
        let name = name.and_then(|name| DeviceName::new(&name)).ok_or(BoundError::Damaged)?;
        Ok(Arc::new(Self(PartyData::Existing { identity, name })))
    }

    /// This device isn't set up yet.
    #[uniffi::constructor]
    pub fn new_device(keys: DeviceKeys, name: String) -> Result<Arc<Self>, BoundError> {
        let name = DeviceName::cleaned(&name).ok_or(BoundError::Invalid)?;
        Ok(Arc::new(Self(PartyData::New { me: keys.to_device()?, name })))
    }

    /// The owner adds a person. Make a new one for every attempt. `NotAllowed` if this device has a
    /// limit or was removed, or if the owner's devices are in conflict. `Invalid` if the owner has no
    /// name yet: see `set_own_name`.
    #[uniffi::constructor]
    pub fn person(identity: Arc<Identity>, store: &BoundStore, signer: Arc<dyn DeviceSigner>) -> Result<Arc<Self>, BoundError> {
        if !identity.can_change_devices() || identity.conflicting.is_some() {
            return Err(BoundError::NotAllowed);
        }
        let keeper = identity.keeper(signer);
        let people = change(store, keeper.clone(), |_| Ok(()))?;
        Ok(Arc::new(Self(PartyData::Person(Box::new(Adding::new(people)?), keeper))))
    }
}

impl PairingParty {
    fn party(&self) -> Party {
        match self.0.clone() {
            PartyData::Existing { identity, name } => {
                Party::Existing { me: identity.me, name, log: identity.log.clone(), secrets: identity.secrets.clone() }
            }
            PartyData::New { me, name } => Party::New { me, name },
            PartyData::Person(adding, _) => Party::Person(adding),
        }
    }

    fn start(&self, session: PairingSession, code: Option<Invitation>, started: Instant) -> Arc<Pairing> {
        let (before, keeper) = match &self.0 {
            PartyData::Existing { identity, .. } => (Some(identity.log.clone()), None),
            PartyData::New { .. } => (None, None),
            PartyData::Person(_, keeper) => (None, Some(keeper.clone())),
        };
        Arc::new(Pairing(Mutex::new(Running { session, code, count: None, started, before, keeper, to_save: None, added: None })))
    }
}

/// One attempt to add a device or a person.
#[derive(uniffi::Object)]
pub struct Pairing(Mutex<Running>);

struct Running {
    session: PairingSession,
    /// The scanned code.
    code: Option<Invitation>,
    /// Only for a typed code.
    count: Option<Arc<dyn WrongCodeCount>>,
    started: Instant,
    /// The log this device had saved when the session started.
    before: Option<IdentityLog>,
    /// Only for adding a person.
    keeper: Option<Keeper>,
    to_save: Option<ToSave>,
    added: Option<AddedPerson>,
}

enum ToSave {
    Log(IdentityLog),
    Person(Box<NewPerson>),
}

#[uniffi::export]
impl Pairing {
    /// Shows a QR code.
    #[uniffi::constructor]
    pub fn show_code(party: &PairingParty) -> Result<Arc<Self>, BoundError> {
        let session = PairingSession::show_code(party.party(), &mut rng(), Duration::ZERO)?;
        Ok(party.start(session, None, Instant::now()))
    }

    /// Shows eight digits. So that they begin unlike those on other devices nearby, look around first, for
    /// at most a second. `names` are those of all `_bound-pair._tcp` services, and `services` the UUIDs of
    /// all Bluetooth services, each as 16 bytes. Others among them do no harm. Without any, the digits can
    /// begin with anything.
    #[uniffi::constructor(default(names = [], services = []))]
    pub fn show_digits(party: &PairingParty, names: Vec<String>, services: Vec<Vec<u8>>) -> Result<Arc<Self>, BoundError> {
        let services: Vec<_> = services.into_iter().filter_map(|service| service.try_into().ok()).collect();
        let session = PairingSession::show_digits(party.party(), &names, &services, &mut rng(), Duration::ZERO)?;
        Ok(party.start(session, None, Instant::now()))
    }

    /// Uses the text of a scanned QR code.
    #[uniffi::constructor]
    pub fn scanned(party: &PairingParty, text: &str) -> Result<Arc<Self>, CodeError> {
        let unreadable = |error| match error {
            UnreadableCode::NotBound => CodeError::NotBound,
            UnreadableCode::NewerVersion => CodeError::NewerVersion,
            // It adds nobody.
            UnreadableCode::OtherPurpose if read_relay_code(text) != Err(UnreadableCode::OtherPurpose) => CodeError::NotBound,
            UnreadableCode::OtherPurpose if matches!(party.0, PartyData::Person(..)) => CodeError::ForDevice,
            UnreadableCode::OtherPurpose => CodeError::ForPerson,
            UnreadableCode::Damaged => CodeError::Damaged,
        };
        if let PartyData::Person(adding, _) = &party.0 {
            let code = read_person_code(text).map_err(unreadable)?;
            let session = PairingSession::scanned_person((**adding).clone(), &code, &mut rng(), Duration::ZERO).map_err(|_| CodeError::Damaged)?;
            return Ok(party.start(session, Some(code.invitation), Instant::now()));
        }
        let code = read_device_code(text).map_err(unreadable)?;
        let session = PairingSession::scanned(party.party(), &code, &mut rng(), Duration::ZERO).map_err(|same| match same.0 {
            Role::Existing => CodeError::BothSetUp,
            Role::New => CodeError::NeitherSetUp,
        })?;
        Ok(party.start(session, Some(code.invitation), Instant::now()))
    }

    /// Uses eight digits someone typed. Connect to every service that may be the other, over Wi-Fi and
    /// Bluetooth, and again after a connection closes. `before` is the last session with typed digits, if
    /// there was one. If they're the same digits, a device that wasn't checked then comes first.
    #[uniffi::constructor]
    pub fn typed(party: &PairingParty, digits: &str, count: Arc<dyn WrongCodeCount>, before: Option<Arc<Pairing>>) -> Result<Arc<Self>, CodeError> {
        let code = TypedCode::parse(digits).ok_or(CodeError::Damaged)?;
        if !WrongCodes::from_bytes(&count.kept()).may_type(&moment(&*count)) {
            return Err(CodeError::TooManyWrongCodes);
        }
        let session = match before {
            Some(before) => PairingSession::typed_again(party.party(), code, &mut before.lock().session, Duration::ZERO),
            None => PairingSession::typed(party.party(), code, Duration::ZERO),
        };
        let pairing = party.start(session, None, Instant::now());
        pairing.lock().count = Some(count);
        Ok(pairing)
    }

    /// The text for the QR code now, or `None` if there's nothing to show. It changes every five
    /// seconds. `addresses` are where this device listens, best first. Unusable ones are left out.
    pub fn code_text(&self, addresses: Vec<PairingAddress>) -> Option<String> {
        let addresses: Vec<_> = addresses.iter().filter_map(|a| Address::new(a.ip.parse::<IpAddr>().ok()?, a.port).ok()).collect();
        let mut running = self.lock();
        let now = running.now();
        running.session.code_text(&addresses, &mut rng(), now)
    }

    /// The digits to show now, or `None` if there's nothing to show.
    pub fn digits(&self) -> Option<String> {
        let running = self.lock();
        running.session.digits(running.now()).map(|code| code.digits().iter().copied().map(char::from).collect())
    }

    /// The name to advertise as a `_bound-pair._tcp` service while showing a code.
    pub fn service_name(&self) -> Option<String> {
        self.lock().session.service_name()
    }

    /// Whether to connect to a `_bound-pair._tcp` service with this name.
    pub fn may_be_other(&self, service_name: &str) -> bool {
        self.lock().session.may_be_other(service_name)
    }

    /// The 16 bytes of the UUID of the Bluetooth service to advertise while showing a code, and to
    /// look for otherwise.
    pub fn bluetooth_service(&self) -> Vec<u8> {
        self.lock().session.bluetooth_service().into()
    }

    /// The addresses in the scanned code that are on one of these networks. Connect to no others.
    pub fn nearby_addresses(&self, networks: Vec<AttachedNetwork>) -> Vec<PairingAddress> {
        let networks: Vec<_> = networks.iter().filter_map(|n| Network::new(n.ip.parse().ok()?, n.prefix).ok()).collect();
        let running = self.lock();
        let nearby = running.code.iter().flat_map(|invitation| invitation.nearby(&networks));
        nearby.map(|address| PairingAddress { ip: address.ip().to_string(), port: address.port() }).collect()
    }

    /// Call every second or so.
    pub fn tick(&self) -> Vec<PairingStep> {
        self.with(|session, now| session.tick(now))
    }

    /// A connection over Wi-Fi or a cable opened, in either direction. Give each its own number.
    pub fn opened(&self, connection: u64) -> Vec<PairingStep> {
        self.with(|session, now| session.opened(connection, Carrier::Network, now))
    }

    /// The same over Bluetooth, which gets more time.
    pub fn opened_over_bluetooth(&self, connection: u64) -> Vec<PairingStep> {
        self.with(|session, now| session.opened(connection, Carrier::Bluetooth, now))
    }

    /// A connection closed or couldn't be used. Open another if the session isn't over.
    pub fn closed(&self, connection: u64) {
        self.lock().session.closed(connection);
    }

    /// Bytes arrived.
    pub fn received(&self, connection: u64, bytes: &[u8]) -> Vec<PairingStep> {
        self.with(|session, now| session.received(connection, bytes, &mut rng(), now))
    }

    /// The user agreed. `now` is in seconds since 1970.
    pub fn accept(&self, now: u64) -> Vec<PairingStep> {
        self.with(|session, _| session.accept(now, &mut rng()))
    }

    /// The bytes are signed, using ECDSA and SHA-256. Takes Apple's 64-byte `rawRepresentation`.
    pub fn signed(&self, signature: Vec<u8>) -> Vec<PairingStep> {
        self.with(|session, _| match signature.try_into() {
            Ok(signature) => session.signed(Signature(signature), &mut rng()),
            Err(_) => session.cancel(),
        })
    }

    /// The keychain has everything from `Save`. Saves the log or the person, which makes the change final
    /// here.
    pub fn save(&self, store: &BoundStore) -> Result<Vec<PairingStep>, BoundError> {
        let mut running = self.lock();
        match (running.to_save.take().ok_or(BoundError::Finished)?, &running.keeper) {
            (ToSave::Person(new), Some(keeper)) => running.added = Some(save_person(store, keeper, &new)?),
            (ToSave::Log(log), _) => {
                bound_client::save_identity(&mut *store.lock(), running.before.as_ref(), &log)?;
                running.before = Some(log);
            }
            _ => return Err(BoundError::Finished),
        }
        // A right code, so the count starts again.
        if let Some(count) = &running.count {
            count.keep(Vec::new());
        }
        let steps = running.session.saved();
        Ok(running.translate(steps))
    }

    /// The person who was added, once `save` has returned.
    pub fn added_person(&self) -> Option<AddedPerson> {
        self.lock().added.clone()
    }

    /// The user said no, left, or didn't confirm that it's them, or saving failed.
    pub fn cancel(&self) -> Vec<PairingStep> {
        self.with(|session, _| session.cancel())
    }
}

fn save_person(store: &BoundStore, keeper: &Keeper, new: &NewPerson) -> Result<AddedPerson, BoundError> {
    let mut store = store.lock();
    let mut people = OwnPeople::load(&*store, keeper.clone())?;
    people.renew(unix_now(), &mut rng())?;
    people.add(new);
    people.save(&mut *store, Some(new), &mut rng())?;
    let shown = |id: &EntryHash| {
        let details = people.everybody().get(id)?.details.as_ref()?.details.content();
        Some(details.own_name_for_them.as_ref().unwrap_or(&details.name).shown())
    };
    let others = people.everybody().iter().map(|(id, _)| id).filter(|id| **id != new.person);
    let same_name = others.filter(|id| shown(id) == Some(new.name.shown())).map(|id| id.0.into()).collect();
    Ok(AddedPerson { id: new.person.0.into(), name: new.name.shown(), same_name })
}

impl Pairing {
    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with(&self, act: impl FnOnce(&mut PairingSession, Duration) -> Vec<Step>) -> Vec<PairingStep> {
        let mut running = self.lock();
        let now = running.now();
        let steps = act(&mut running.session, now);
        running.translate(steps)
    }
}

impl Running {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    /// Counts the answer as wrong before it looks, so that no crash gives anybody a guess that
    /// wasn't counted.
    fn check_answer(&mut self) -> Vec<Step> {
        let Some(count) = &self.count else { return self.session.refuse_answer() };
        let mut wrong = WrongCodes::from_bytes(&count.kept());
        if !wrong.count(moment(&**count)) {
            return self.session.refuse_answer();
        }
        count.keep(wrong.to_bytes());
        let steps = self.session.check_answer();
        if self.session.has_joined() {
            wrong.take_back();
            count.keep(wrong.to_bytes());
        }
        steps
    }

    fn translate(&mut self, steps: Vec<Step>) -> Vec<PairingStep> {
        steps.into_iter().flat_map(|step| self.translate_one(step)).collect()
    }

    fn translate_one(&mut self, step: Step) -> Vec<PairingStep> {
        vec![match step {
            Step::CheckAnswer => {
                let steps = self.check_answer();
                return self.translate(steps);
            }
            Step::Send(connection, bytes) => PairingStep::Send { connection, bytes },
            Step::Close(connection) => PairingStep::Close { connection },
            Step::HideCode => PairingStep::HideCode,
            Step::AskToAdd { name, protection } => PairingStep::AskToAdd { name: name.shown(), in_hardware: protection == KeyProtection::Hardware },
            Step::AskToJoin(name) => PairingStep::AskToJoin { name: name.shown() },
            Step::AskToAddPerson { name, is_known } => PairingStep::AskToAddPerson { name: name.shown(), is_known },
            Step::WaitFor(name) => PairingStep::WaitFor { name: name.shown() },
            Step::Sign(bytes) => PairingStep::Sign { bytes },
            Step::SaveLog(log) => {
                self.to_save = Some(ToSave::Log(log));
                PairingStep::Save { secrets: Vec::new() }
            }
            Step::SavePerson(new) => {
                self.to_save = Some(ToSave::Person(new));
                PairingStep::Save { secrets: Vec::new() }
            }
            Step::SaveIdentity { log, secrets } => {
                self.to_save = Some(ToSave::Log(log));
                let numbered = secrets.iter().enumerate();
                PairingStep::Save { secrets: numbered.map(|(n, s)| NewSecret { number: number(n), bytes: s.0.to_vec() }).collect() }
            }
            Step::Finished => PairingStep::Finished,
            Step::Ended(ending) => PairingStep::Ended {
                ending: match ending {
                    Ending::Cancelled => PairingEnding::Cancelled,
                    Ending::Declined => PairingEnding::Declined,
                    Ending::WrongCode => PairingEnding::WrongCode,
                    Ending::WrongCodeOthersNear => PairingEnding::WrongCodeOthersNear,
                    Ending::TooManyWrongCodes => PairingEnding::TooManyWrongCodes,
                    Ending::CodeUsedTwice => PairingEnding::CodeUsedTwice,
                    Ending::Expired => PairingEnding::Expired,
                    Ending::AnotherAnswered => PairingEnding::AnotherAnswered,
                    Ending::Failed => PairingEnding::Failed,
                    Ending::Unfinished => PairingEnding::Unfinished,
                    Ending::Yourself => PairingEnding::Yourself,
                    Ending::TooManyPeople => PairingEnding::TooManyPeople,
                    Ending::TwoHistories => PairingEnding::TwoHistories,
                },
            },
        }]
    }
}
