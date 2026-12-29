//! Direct connections to the owner's other devices on the same network.
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use bound_client::{Advertisement, Contact, ContactStore, PrekeyBatch, PrekeyStore, Synced};
use bound_domain::{IdentityLog, PublicKey, Signature};
use bound_lan::{Me, Role, Session, Step};

use crate::{BoundError, BoundStore, Identity, number, rng};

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
}

#[uniffi::export]
impl NearbyConnection {
    /// For a connection that this device makes, with the number from `recognize`.
    #[uniffi::constructor]
    pub fn connecting(identity: &Identity, signer: Arc<dyn DeviceSigner>, secret: u32) -> Result<Arc<Self>, BoundError> {
        Self::start(Role::Connecting(secret as usize), identity, signer)
    }

    /// For a connection that another device made to this one.
    #[uniffi::constructor]
    pub fn accepting(identity: &Identity, signer: Arc<dyn DeviceSigner>) -> Result<Arc<Self>, BoundError> {
        Self::start(Role::Listening, identity, signer)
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
        let Some(other) = running.session.other() else { return Ok(Vec::new()) };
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
        let Some(other) = running.session.other() else { return Ok(()) };
        for batch in core::mem::take(&mut running.arrived) {
            store.lock().keep_prekeys(other, &batch)?;
        }
        Ok(())
    }

    /// Keeps the other device's version of the log for the owner to look at. Call on `Conflict`.
    pub fn note_conflict(&self, store: &BoundStore) -> Result<(), BoundError> {
        let running = self.lock();
        let Some(other) = running.session.conflicting() else { return Ok(()) };
        Ok(bound_client::save_conflicting(&mut *store.lock(), other)?)
    }

    /// Notes that the devices were in contact. Call on `Ready` and `OtherIsCurrent`.
    pub fn note_contact(&self, store: &BoundStore, now: u64) -> Result<(), BoundError> {
        let running = self.lock();
        let Some(device) = running.session.other() else { return Ok(()) };
        Ok(store.lock().note_contact(device, Contact { time: now, head: running.session.others_head() })?)
    }

    /// Call every second or so.
    pub fn tick(&self) -> Vec<NearbyStep> {
        let mut running = self.lock();
        let now = running.started.elapsed();
        let steps = running.session.tick(now);
        running.translate(steps)
    }

    /// Ends the connection.
    pub fn close(&self) -> Vec<NearbyStep> {
        let mut running = self.lock();
        let steps = running.session.close();
        running.translate(steps)
    }
}

impl NearbyConnection {
    fn start(role: Role, identity: &Identity, signer: Arc<dyn DeviceSigner>) -> Result<Arc<Self>, BoundError> {
        let public = identity.log.active(&identity.me).ok_or(BoundError::Invalid)?.device.signing_key;
        let me = Me {
            id: identity.me,
            log: identity.log.clone(),
            secrets: identity.secrets.clone(),
            key: Arc::new(ForeignKey { public, signer }),
        };
        let started = Instant::now();
        let (session, first) = Session::new(role, me, &mut rng(), started.elapsed());
        Ok(Arc::new(Self(Mutex::new(Running { session, started, before: identity.log.clone(), first, arrived: Vec::new() }))))
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Running {
    fn translate(&mut self, steps: Vec<Step>) -> Vec<NearbyStep> {
        let mut translate = |step| {
            Some(match step {
                Step::Send(bytes) => NearbyStep::Send { bytes },
                Step::Close => NearbyStep::Close,
                Step::Save { sealed_secrets } => NearbyStep::Save { secrets: sealed_secrets.into_iter().filter_map(split).collect() },
                Step::Synced(Synced::Ready) => NearbyStep::Ready { device: self.session.other()?.0.to_vec() },
                Step::Synced(Synced::OtherRemoved) => NearbyStep::OtherRemoved,
                Step::Synced(Synced::ThisRemoved) => NearbyStep::ThisRemoved,
                Step::Synced(Synced::Conflict) => NearbyStep::Conflict,
                Step::OtherIsCurrent => NearbyStep::OtherIsCurrent,
                Step::TopUp => {
                    let secrets = self.new_prekeys();
                    if secrets.is_empty() {
                        return None;
                    }
                    NearbyStep::SavePrekeys { secrets }
                }
                Step::KeepPrekeys(batch) => {
                    self.arrived.push(batch);
                    NearbyStep::KeepPrekeys
                }
            })
        };
        steps.into_iter().filter_map(&mut translate).collect()
    }

    fn new_prekeys(&mut self) -> Vec<NewPrekeySecrets> {
        let Some(other) = self.session.other() else { return Vec::new() };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let new = self.session.make_prekeys(now, &mut rng()).iter().map(|new| NewPrekeySecrets {
            sender: other.0.to_vec(),
            time: new.time(),
            is_fallback: new.is_fallback(),
            keys: new.secrets.iter().flat_map(|secret| secret.0).collect(),
        });
        new.collect()
    }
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
