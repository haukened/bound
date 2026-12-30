//! Direct connections to the owner's other devices on the same network.
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use bound_client::{Advertisement, Contact, ContactStore, NewPrekeys, PeopleStore, PrekeyBatch, PrekeySecret, PrekeyStore, Synced, removed_people};
use bound_domain::{DeviceId, IdentityLog, People, PublicKey, Signature, TransferId};
use bound_lan::{Me, Role, Session, Step};

use crate::{
    BoundError, BoundStore, Identity, Transfers,
    exchange::{Exchange, PlaceResult, SealedFileKey},
    number,
    people::change,
    rng,
};

/// Signs with this device's signing key, which stays in secure hardware.
#[uniffi::export(with_foreign)]
pub trait DeviceSigner: Send + Sync {
    /// Signs with ECDSA and SHA-256. Returns Apple's 64-byte `rawRepresentation`, or `None` if the
    /// key can't be used now.
    fn sign(&self, message: Vec<u8>) -> Option<Vec<u8>>;
}

/// An owner secret that only this device's agreement key can open.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SealedOwnerSecret {
    /// Its place among the owner's secrets, from 0.
    pub number: u32,
    /// The HPKE key share, 65 bytes.
    pub encapsulated_key: Vec<u8>,
    /// The HPKE ciphertext. Its `info` is `bound/v1/owner-secrets`.
    pub ciphertext: Vec<u8>,
}

/// What an app found for a [`SealedFileKey`].
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct OpenedFileKey {
    /// What was inside the ciphertext.
    pub inner: Vec<u8>,
    /// The private half of the prekey, 32 bytes.
    pub prekey: Vec<u8>,
}

/// The private halves of new prekeys.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct NewPrekeySecrets {
    /// The device that may send with them.
    pub sender: Vec<u8>,
    /// When they were made, in seconds since 1970.
    pub time: u64,
    /// Whether it's one fallback, not a batch of one-time prekeys.
    pub is_fallback: bool,
    /// The keys, 32 bytes each, one after the other.
    pub keys: Vec<u8>,
}

impl NewPrekeySecrets {
    pub(crate) fn of(sender: DeviceId, new: &NewPrekeys) -> Self {
        let keys = new.secrets.iter().flat_map(|secret| secret.0).collect();
        Self { sender: sender.0.into(), time: new.time(), is_fallback: new.is_fallback(), keys }
    }
}

/// What the app should do next, in order.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NearbyStep {
    /// Send these bytes.
    Send {
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// Send what's waiting, then close the connection.
    Close,
    /// Open these and save them in the keychain, then call `save`. There may be none.
    Save {
        /// The secrets, oldest first.
        secrets: Vec<SealedOwnerSecret>,
    },
    /// The connection is with the device of this ID, and both now know the same.
    Ready {
        /// The device.
        device: Vec<u8>,
    },
    /// The other device has been removed from the identity.
    OtherRemoved,
    /// This device has been removed from the identity.
    ThisRemoved,
    /// Two devices made changes while apart. Only the recovery key can settle it.
    Conflict,
    /// The other device has saved what this one knows.
    OtherIsCurrent,
    /// Save these in the keychain, then call `send_prekeys`.
    SavePrekeys {
        /// The keys.
        secrets: Vec<NewPrekeySecrets>,
    },
    /// Call `keep_prekeys`.
    KeepPrekeys,
    /// The other device's list of people arrived. Call `exchange_people`.
    PeopleArrived,
    /// The list of people changed. Load it again, and call `exchange_people` on other connections.
    PeopleChanged,
    /// The list of transfers changed. Load it again.
    TransfersChanged,
    /// Open this with the agreement key, find the prekey in the keychain, and call
    /// `file_key_opened`. If the keys can't be used now, do nothing: the file waits.
    OpenFileKey {
        /// What to open.
        key: SealedFileKey,
    },
    /// A file is about to go or arrive on this connection. If that ends before the transfer does, another
    /// connection has to go on with it.
    Started {
        /// The transfer.
        transfer: Vec<u8>,
    },
    /// Once the network has taken everything before this, call `send_more`.
    SendMore,
    /// More of a file has gone or arrived.
    Progress {
        /// The transfer.
        transfer: Vec<u8>,
        /// Whether this device sends it.
        is_sending: bool,
        /// How much of the file.
        bytes: u64,
    },
    /// A file is here and genuine. Move it to its folder with `place_file`, then call `placed`.
    PlaceFile {
        /// The transfer.
        transfer: Vec<u8>,
        /// Where it is.
        path: String,
        /// The name to give it.
        name: String,
    },
}

/// How this device appears to its owner's others, and how it knows them.
#[uniffi::export]
impl Identity {
    /// A name to advertise as a `_bound._tcp` service, which only the owner's devices recognize.
    /// Take a new one every 15 minutes. `now` is in seconds since 1970.
    pub fn advertised_name(&self, now: u64) -> Result<String, BoundError> {
        let newest = self.secrets.last().ok_or(BoundError::Damaged)?;
        Ok(Advertisement::new(newest, now, &mut rng())?.0)
    }

    /// Whether one of the owner's devices advertises this name. Returns the number to connect with.
    pub fn recognize(&self, name: &str, now: u64) -> Option<u32> {
        bound_client::recognize(name, &self.secrets, now).map(number)
    }
}

/// One connection to another device.
#[derive(uniffi::Object)]
pub struct NearbyConnection(Mutex<Running>);

struct Running {
    session: Session,
    started: Instant,
    /// The log this device had saved.
    before: IdentityLog,
    first: Vec<Step>,
    /// Prekeys that arrived and aren't saved yet.
    arrived: Vec<PrekeyBatch>,
    /// Lists of people that arrived and aren't merged yet, encrypted.
    lists: Vec<Vec<u8>>,
    /// The list of people that the other device was last sent here.
    sent: Option<People>,
    signer: Arc<dyn DeviceSigner>,
    exchange: Exchange,
}

#[uniffi::export]
impl NearbyConnection {
    /// For a connection that this device makes, with the number from `recognize`.
    #[uniffi::constructor]
    pub fn connecting(identity: &Identity, signer: Arc<dyn DeviceSigner>, secret: u32, transfers: Arc<Transfers>) -> Result<Arc<Self>, BoundError> {
        Self::start(Role::Connecting(secret as usize), identity, signer, transfers)
    }

    /// For a connection that another device made to this one.
    #[uniffi::constructor]
    pub fn accepting(identity: &Identity, signer: Arc<dyn DeviceSigner>, transfers: Arc<Transfers>) -> Result<Arc<Self>, BoundError> {
        Self::start(Role::Listening, identity, signer, transfers)
    }

    /// The connection is open. Works once.
    pub fn opened(&self) -> Vec<NearbyStep> {
        let mut running = self.lock();
        let first = core::mem::take(&mut running.first);
        running.translate(first)
    }

    /// Bytes arrived.
    pub fn received(&self, bytes: &[u8]) -> Vec<NearbyStep> {
        let mut running = self.lock();
        let now = running.started.elapsed();
        let steps = running.session.received(bytes, now);
        running.translate(steps)
    }

    /// The keychain has everything from `Save`. Saves the log.
    pub fn save(&self, store: &BoundStore) -> Result<Vec<NearbyStep>, BoundError> {
        let mut running = self.lock();
        let log = running.session.log().clone();
        bound_client::save_identity(&mut *store.lock(), Some(&running.before), &log)?;
        running.before = log;
        let steps = running.session.saved();
        Ok(running.translate(steps))
    }

    /// Tells the other device how many of its prekeys are left. Call on `Ready`.
    pub fn say_prekeys_left(&self, store: &BoundStore) -> Result<Vec<NearbyStep>, BoundError> {
        let mut running = self.lock();
        let Some(other) = running.session.other() else {
            return Ok(Vec::new());
        };
        let left = store.lock().prekeys_left(other)?;
        let steps = running.session.say_prekeys_left(left);
        Ok(running.translate(steps))
    }

    /// The keychain has everything from `SavePrekeys`.
    pub fn send_prekeys(&self) -> Vec<NearbyStep> {
        let mut running = self.lock();
        let steps = running.session.send_prekeys();
        running.translate(steps)
    }

    /// Saves the prekeys that arrived.
    pub fn keep_prekeys(&self, store: &BoundStore) -> Result<(), BoundError> {
        let mut running = self.lock();
        let Some(other) = running.session.other() else {
            return Ok(());
        };
        for batch in core::mem::take(&mut running.arrived) {
            store.lock().keep_prekeys(other, &batch)?;
        }
        Ok(())
    }

    /// Takes in the other device's list of people if it arrived, and sends this one's if the other
    /// device doesn't have it. Call it on `Ready` and `PeopleArrived`, and after any change to the
    /// people, with the identity as it's saved now. Does nothing if the other device has an older
    /// version of Bound.
    pub fn exchange_people(&self, store: &BoundStore, identity: &Identity) -> Result<Vec<NearbyStep>, BoundError> {
        let running = &mut *self.lock();
        let Some(other) = running.session.other().filter(|_| running.session.shares_people()) else { return Ok(Vec::new()) };
        // Another connection brought a change of the devices. The next one starts from there.
        if identity.log.head() != running.session.log().head() {
            return Ok(Vec::new());
        }
        let lists = core::mem::take(&mut running.lists);
        let people = change(store, identity.keeper(running.signer.clone()), |people| {
            for list in &lists {
                // A thief's removal can leave the devices with different secrets until the next one.
                let Ok(theirs) = people.open(list) else { continue };
                people.merge(theirs, unix_now(), &mut rng())?;
            }
            Ok(())
        })?;
        if let Some(theirs) = lists.last().and_then(|list| people.open(list).ok()) {
            store.lock().note_known_removals(other, &removed_people(&theirs))?;
        }
        let mut steps = Vec::new();
        let ours = people.people();
        if running.sent.as_ref() != Some(&ours) {
            let sealed = people.sealed(&mut rng())?;
            let sent = running.session.send_people(&sealed);
            steps = running.translate(sent);
            running.sent = Some(ours);
        }
        // Also if it's the same, because then the other device is up to date.
        if !lists.is_empty() {
            steps.push(NearbyStep::PeopleChanged);
        }
        Ok(steps)
    }

    /// Says and asks for whatever is new in the list of transfers. Call on `Ready`, and after the
    /// owner did something. A connection that isn't ready does nothing.
    pub fn update_transfers(&self) -> Result<Vec<NearbyStep>, BoundError> {
        let Running { session, exchange, .. } = &mut *self.lock();
        exchange.update(session, unix_now())
    }

    /// The network has taken what was sent. Sends more of the file.
    pub fn send_more(&self) -> Vec<NearbyStep> {
        let Running { session, exchange, started, .. } = &mut *self.lock();
        exchange.send_more(session, started.elapsed())
    }

    /// The answer to `OpenFileKey`: what the agreement key found inside, and the 32 bytes of the
    /// prekey. If there's no such prekey, or the agreement key refused, `opened` is `None`, and the
    /// sender learns that the file can't be opened. With `save_automatically`, a new file is
    /// accepted without asking.
    pub fn file_key_opened(&self, transfer: Vec<u8>, opened: Option<OpenedFileKey>, save_automatically: bool) -> Result<Vec<NearbyStep>, BoundError> {
        let Running { session, exchange, .. } = &mut *self.lock();
        let id = TransferId(transfer.try_into().map_err(|_| BoundError::Invalid)?);
        let found = match &opened {
            Some(opened) => Some((opened.inner.as_slice(), PrekeySecret(opened.prekey.as_slice().try_into().map_err(|_| BoundError::Invalid)?))),
            None => None,
        };
        exchange.opened(session, id, found, save_automatically, unix_now())
    }

    /// The answer to `PlaceFile`.
    pub fn placed(&self, result: PlaceResult) -> Result<Vec<NearbyStep>, BoundError> {
        let Running { session, exchange, .. } = &mut *self.lock();
        exchange.placed(session, result, unix_now())
    }

    /// Keeps the other device's version of the log for the owner to look at. Call on `Conflict`.
    pub fn note_conflict(&self, store: &BoundStore) -> Result<(), BoundError> {
        let running = self.lock();
        let Some(other) = running.session.conflicting() else {
            return Ok(());
        };
        Ok(bound_client::save_conflicting(&mut *store.lock(), other)?)
    }

    /// Notes that the devices were in contact. Call on `Ready` and `OtherIsCurrent`.
    pub fn note_contact(&self, store: &BoundStore, now: u64) -> Result<(), BoundError> {
        let running = self.lock();
        let Some(device) = running.session.other() else {
            return Ok(());
        };
        Ok(store.lock().note_contact(device, Contact { time: now, head: running.session.others_head() })?)
    }

    /// Call every second or so.
    pub fn tick(&self) -> Vec<NearbyStep> {
        let mut running = self.lock();
        let now = running.started.elapsed();
        let steps = running.session.tick(now);
        running.translate(steps)
    }

    /// Ends the connection. Call it also when the network did, so that another one can go on with a file.
    pub fn close(&self) -> Vec<NearbyStep> {
        let mut running = self.lock();
        running.exchange.stop();
        let steps = running.session.close();
        running.translate(steps)
    }
}

impl NearbyConnection {
    fn start(role: Role, identity: &Identity, signer: Arc<dyn DeviceSigner>, transfers: Arc<Transfers>) -> Result<Arc<Self>, BoundError> {
        let public = identity.log.active(&identity.me).ok_or(BoundError::Invalid)?.device.signing_key;
        let me = Me {
            id: identity.me,
            log: identity.log.clone(),
            secrets: identity.secrets.clone(),
            key: Arc::new(ForeignKey { public, signer: signer.clone() }),
        };
        let exchange = Exchange::new(transfers, signer.clone(), identity.me);
        let started = Instant::now();
        let (session, first) = Session::new(role, me, &mut rng(), started.elapsed());
        let running =
            Running { session, started, before: identity.log.clone(), first, arrived: Vec::new(), lists: Vec::new(), sent: None, signer, exchange };
        Ok(Arc::new(Self(Mutex::new(running))))
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Running {
    fn translate(&mut self, steps: Vec<Step>) -> Vec<NearbyStep> {
        steps.into_iter().flat_map(|step| self.translate_one(step)).collect()
    }

    fn translate_one(&mut self, step: Step) -> Vec<NearbyStep> {
        let translated = match step {
            Step::Send(bytes) => NearbyStep::Send { bytes },
            Step::Close => NearbyStep::Close,
            Step::Save { sealed_secrets } => NearbyStep::Save { secrets: sealed_secrets.into_iter().filter_map(split).collect() },
            Step::Synced(Synced::Ready) => NearbyStep::Ready { device: self.session.other().map(|other| other.0.to_vec()).unwrap_or_default() },
            Step::Synced(Synced::OtherRemoved) => NearbyStep::OtherRemoved,
            Step::Synced(Synced::ThisRemoved) => NearbyStep::ThisRemoved,
            Step::Synced(Synced::Conflict) => NearbyStep::Conflict,
            Step::OtherIsCurrent => NearbyStep::OtherIsCurrent,
            Step::TopUp => {
                let secrets = self.new_prekeys();
                if secrets.is_empty() {
                    return Vec::new();
                }
                NearbyStep::SavePrekeys { secrets }
            }
            Step::KeepPrekeys(batch) => {
                self.arrived.push(batch);
                NearbyStep::KeepPrekeys
            }
            Step::People(sealed) => {
                self.lists.push(sealed);
                NearbyStep::PeopleArrived
            }
            step => {
                let result = self.exchange.handle(&mut self.session, step, unix_now());
                // If the store fails, starting over on another connection may help.
                return result.unwrap_or_else(|_| {
                    let steps = self.session.close();
                    self.translate(steps)
                });
            }
        };
        vec![translated]
    }

    fn new_prekeys(&mut self) -> Vec<NewPrekeySecrets> {
        let Some(other) = self.session.other() else {
            return Vec::new();
        };
        let new = self.session.make_prekeys(unix_now(), &mut rng()).iter().map(|new| NewPrekeySecrets::of(other, new));
        new.collect()
    }
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// An HPKE message is the key share, then the ciphertext.
pub(crate) fn split((place, sealed): (usize, Vec<u8>)) -> Option<SealedOwnerSecret> {
    let (encapsulated_key, ciphertext) = sealed.split_at_checked(65)?;
    Some(SealedOwnerSecret { number: number(place), encapsulated_key: encapsulated_key.into(), ciphertext: ciphertext.into() })
}

struct ForeignKey {
    public: PublicKey,
    signer: Arc<dyn DeviceSigner>,
}

impl bound_lan::SigningKey for ForeignKey {
    fn public(&self) -> PublicKey {
        self.public
    }
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        Some(Signature(self.signer.sign(message.into())?.try_into().ok()?))
    }
}
