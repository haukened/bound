//! What the apps can call. It chooses the client's adapters and holds no rules of its own.
//!
//! Private keys never come through here. For each change the app gets bytes to sign, signs them
//! with its own secure hardware, and hands back the signature.
//!
//! An app must save a change's `new_secret` before it finishes the change. A secret nobody needs
//! does no harm, but a log without its secret can't be read.

mod conflict;
mod deletion;
mod exchange;
mod farewell;
mod given;
mod hardware;
mod nearby;
mod pairing;
mod people;
mod people_nearby;
mod recovery;
mod relay;
mod relay_files;
mod relay_inbox;
mod relay_people;
mod relay_visits;
mod settled;
mod transfers;

pub use conflict::*;
pub use deletion::*;
pub use exchange::{PlaceResult, SealedFileKey};
pub use hardware::{SealedFor, open_sealed};
pub use nearby::*;
pub use pairing::*;
pub use people::{PendingPeople, People, PersonDeviceChange, PersonDeviceChangeKind, PersonInfo, PersonStatus};
pub use people_nearby::{FoundPerson, NearbyPeople};
pub use recovery::*;
pub use relay::*;
pub use relay_people::SealedNoteKey;
pub use relay_visits::PersonRelay;
pub use settled::{Elsewhere, ElsewhereState};
pub use transfers::*;

use std::{
    collections::BTreeMap,
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use bound_client::{Contact, ContactStore, LoadError, RecoveryKey, StoreError};
use bound_domain::{
    Change, DeviceId, DeviceName, IdentityLog, KeyProtection, MAX_DEVICES, NewDevice, OwnerSecret, Policy, RecoveryKeys, SealingKey, VerifyingKey,
    signable,
};
use bound_store::SqliteStore;
use getrandom::SysRng;
use rand_core::UnwrapErr;

uniffi::setup_scaffolding!();

/// Why a call failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum BoundError {
    /// Another process saved first. Load the identity again.
    Changed,
    /// The disk is full.
    DiskFull,
    /// The data can't be reached now, for example before the first unlock.
    Unavailable,
    /// The saved data is damaged, or belongs to a newer version of Bound.
    Damaged,
    /// Something passed in isn't valid, such as an empty name or a wrong signature.
    Invalid,
    /// These aren't the recovery words in use.
    WrongWords,
    /// This object has already done its one job.
    Finished,
    /// The devices may not send to each other, or one was removed. Or sending to a person is paused.
    NotAllowed,
    /// There's no key to encrypt a file with for the other device, or for any of a person's. Connecting
    /// to one brings some.
    NoPrekeys,
    /// Something in a folder can't be read.
    Unreadable,
    /// A folder has too many files in it.
    TooManyItems,
    /// Something in a folder is in too many other folders, or their names are too long together.
    PathTooLong,
}

impl fmt::Display for BoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for BoundError {}

impl From<StoreError> for BoundError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Changed => Self::Changed,
            StoreError::Full => Self::DiskFull,
            StoreError::Unavailable => Self::Unavailable,
            StoreError::Damaged => Self::Damaged,
        }
    }
}

impl From<bound_client::Refused> for BoundError {
    fn from(_: bound_client::Refused) -> Self {
        Self::Invalid
    }
}

/// This device's public keys.
#[derive(Clone, Debug, uniffi::Record)]
pub struct DeviceKeys {
    /// Signs transfers, receipts and requests. An ML-DSA-65 key, 1,952 bytes.
    pub signing: Vec<u8>,
    /// Opens file keys and secrets. An ML-KEM-768 key, then a P-256 key as Apple's `x963Representation`:
    /// 1,249 bytes.
    pub agreement: Vec<u8>,
    /// Signs changes, with the user present. Like `signing`.
    pub admin: Vec<u8>,
    /// Whether the private keys are in secure hardware.
    pub in_hardware: bool,
}

impl DeviceKeys {
    fn to_device(&self) -> Result<NewDevice, BoundError> {
        let key = |bytes: &[u8]| VerifyingKey::new(bytes).map_err(|_| BoundError::Invalid);
        Ok(NewDevice {
            signing_key: key(&self.signing)?,
            agreement_key: SealingKey::new(&self.agreement).map_err(|_| BoundError::Invalid)?,
            admin_key: key(&self.admin)?,
            protection: if self.in_hardware { KeyProtection::Hardware } else { KeyProtection::Software },
        })
    }
}

/// A device in the owner's identity.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DeviceInfo {
    /// Its ID, 32 bytes.
    pub id: Vec<u8>,
    /// Its name, or `None` if this device lacks the secret that hides it.
    pub name: Option<String>,
    /// When it was added, in seconds since 1970, as the device that added it claimed.
    pub added: u64,
    /// Whether it says its keys are in secure hardware.
    pub in_hardware: bool,
    /// Whether it's the device this runs on.
    pub is_this_device: bool,
    /// The last direct connection with it, in seconds since 1970.
    pub last_contact: Option<u64>,
    /// Whether it may not have heard yet that another device was removed.
    pub may_miss_a_removal: bool,
    /// What the owner lets it do.
    pub rules: DeviceRules,
}

/// What a device may do. Every device and the relay enforce it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DeviceRules {
    /// May send files.
    pub sends: bool,
    /// May receive files.
    pub receives: bool,
    /// May use the owner's relay.
    pub uses_relay: bool,
}

/// Bound's data on this device. Make one per process.
#[derive(uniffi::Object)]
pub struct BoundStore(Mutex<SqliteStore>);

#[uniffi::export]
impl BoundStore {
    /// Opens the file, or creates it. Its folder must exist. A file from before v0.5 is `Damaged`, so use
    /// another name than those did.
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>, BoundError> {
        Ok(Arc::new(Self(Mutex::new(SqliteStore::open(Path::new(&path))?))))
    }

    /// The identity this device is in, or `None` if it isn't set up. `secrets` are the ones the
    /// app saved, in order of their numbers. Extra ones, from changes that never finished, are ignored.
    pub fn identity(&self, keys: DeviceKeys, secrets: Vec<Vec<u8>>) -> Result<Option<Arc<Identity>>, BoundError> {
        let log = bound_client::load_identity(&*self.lock()).map_err(|error| match error {
            LoadError::Store(error) => error.into(),
            LoadError::Invalid => BoundError::Damaged,
        })?;
        let me = keys.to_device()?.with_sealed_name(Vec::new()).id();
        let secrets = secrets.into_iter().map(|s| s.try_into().map(OwnerSecret).map_err(|_| BoundError::Invalid));
        let mut secrets = secrets.collect::<Result<Vec<_>, _>>()?;
        let Some(log) = log else { return Ok(None) };
        secrets.truncate(newest_secret(&log) + 1);
        Ok(Some(Identity::with(self, log, me, secrets)?))
    }
}

impl BoundStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, SqliteStore> {
        // A panic elsewhere can't leave SQLite's data half changed.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The owner's devices, as this device knew them when this was loaded.
#[derive(Debug, uniffi::Object)]
pub struct Identity {
    log: IdentityLog,
    me: DeviceId,
    secrets: Vec<OwnerSecret>,
    /// Since when this device knows that each of them was replaced.
    replaced: Vec<u64>,
    contacts: BTreeMap<DeviceId, Contact>,
    /// Another version of the log, if the owner must choose.
    conflicting: Option<IdentityLog>,
}

#[uniffi::export]
impl Identity {
    /// Whether another device removed this one. It can then only be set up again.
    pub fn is_removed(&self) -> bool {
        self.log.active(&self.me).is_none()
    }

    /// The permanent ID, 32 bytes.
    pub fn id(&self) -> Vec<u8> {
        self.log.id().0.to_vec()
    }

    /// Changes whenever the identity does.
    pub fn version(&self) -> Vec<u8> {
        // Settling a conflict changes who signed, but not the hashes.
        let settled = self.log.entries().iter().filter(|entry| entry.overrules()).count();
        self.log.head().0.into_iter().chain((settled as u64).to_be_bytes()).collect()
    }

    /// Whether to offer the choice "Any of my devices": there have to be two others that may receive.
    pub fn can_send_to_any(&self) -> bool {
        self.conflicting.is_none() && bound_client::any_receivers(&self.log, self.me).nth(1).is_some()
    }

    /// The devices in it now: this one first, then the others in the order they were added.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let mut devices: Vec<_> = self.log.entries().iter().filter_map(|entry| self.describe(&entry.content().change)).collect();
        devices.sort_by_key(|device| !device.is_this_device);
        devices
    }

    /// Whether any other device was ever added. Look for them even if all were removed: a removed
    /// device only learns of it from the others.
    pub fn had_others(&self) -> bool {
        self.log.entries().iter().any(|entry| matches!(entry.content().change, Change::Enroll { .. }))
    }

    /// Which recovery key is in use, as [`NewRecoveryKey::key_id`] names it.
    pub fn recovery_key_id(&self) -> String {
        key_id(self.log.recovery())
    }

    /// Starts replacing the recovery key, given the current 24 words separated by spaces.
    pub fn replace_recovery_key(&self, words: &str, now: u64) -> Result<NewRecoveryKey, BoundError> {
        let current = recovery_key(words, &self.log)?;
        let (change, new) = bound_client::replace_recovery_key(&self.log, self.me, &current, &self.secrets, now, &mut rng())?;
        let change = Arc::new(PendingChange {
            to_sign: signable(change.to_sign()).into_owned(),
            new_secret: None,
            rest: Mutex::new(Some(Rest { change, before: Some(self.log.clone()), me: self.me, secrets: self.secrets.clone() })),
        });
        NewRecoveryKey::new(change, &new)
    }

    /// Whether this device may change the owner's devices and relay. One with any limit may not, so
    /// that it can't lift its own.
    pub fn can_change_devices(&self) -> bool {
        self.log.active(&self.me).is_some_and(|me| !me.policy.is_restricted())
    }

    /// Starts changing what a device may do.
    pub fn set_rules(&self, device: Vec<u8>, rules: DeviceRules, now: u64) -> Result<Arc<PendingChange>, BoundError> {
        if !self.can_change_devices() {
            return Err(BoundError::NotAllowed);
        }
        let device = DeviceId(device.try_into().map_err(|_| BoundError::Invalid)?);
        self.log.active(&device).ok_or(BoundError::Invalid)?;
        let policy = Policy { may_send: rules.sends, may_receive: rules.receives, may_use_relay: rules.uses_relay };
        let change = bound_client::set_policy(&self.log, self.me, device, policy, now);
        Ok(Arc::new(PendingChange {
            to_sign: signable(change.to_sign()).into_owned(),
            new_secret: None,
            rest: Mutex::new(Some(Rest { change, before: Some(self.log.clone()), me: self.me, secrets: self.secrets.clone() })),
        }))
    }

    /// Starts removing a device.
    pub fn remove_device(&self, device: Vec<u8>, now: u64) -> Result<Arc<PendingChange>, BoundError> {
        let device = DeviceId(device.try_into().map_err(|_| BoundError::Invalid)?);
        self.log.active(&device).ok_or(BoundError::Invalid)?;
        let (change, secret) = bound_client::remove_device(&self.log, self.me, device, now, &mut rng())?;
        let mut secrets = self.secrets.clone();
        secrets.push(secret.clone());
        Ok(Arc::new(PendingChange {
            to_sign: signable(change.to_sign()).into_owned(),
            new_secret: Some(NewSecret { number: number(newest_secret(&self.log) + 1), bytes: secret.0.to_vec() }),
            rest: Mutex::new(Some(Rest { change, before: Some(self.log.clone()), me: self.me, secrets })),
        }))
    }
}

impl Identity {
    fn with(store: &BoundStore, log: IdentityLog, me: DeviceId, secrets: Vec<OwnerSecret>) -> Result<Arc<Self>, BoundError> {
        let mut store = store.lock();
        let contacts = store.contacts()?.into_iter().collect();
        let replaced = bound_client::secrets_replaced(&mut *store, &log, me, nearby::unix_now())?;
        let conflicting = bound_client::load_conflicting(&*store, &log)?;
        Ok(Arc::new(Self { log, me, secrets, replaced, contacts, conflicting }))
    }

    fn describe(&self, change: &Change) -> Option<DeviceInfo> {
        let (Change::Create { device, .. } | Change::Enroll { device, .. }) = change else { return None };
        let id = device.id();
        let record = self.log.active(&id)?;
        let contact = self.contacts.get(&id);
        Some(DeviceInfo {
            id: id.0.to_vec(),
            name: name_in(&self.log, &self.secrets, &id),
            added: record.claimed_added,
            in_hardware: device.protection == KeyProtection::Hardware,
            is_this_device: id == self.me,
            last_contact: contact.map(|contact| contact.time),
            may_miss_a_removal: id != self.me && bound_client::may_miss_a_removal(&self.log, contact.and_then(|contact| contact.head)),
            rules: DeviceRules { sends: record.policy.may_send, receives: record.policy.may_receive, uses_relay: record.policy.may_use_relay },
        })
    }
}

/// An owner secret to keep in the keychain. If one with this number is there already, replace it:
/// it's from a change that never finished.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct NewSecret {
    /// Its place among the owner's secrets, from 0.
    pub number: u32,
    /// The secret itself, 32 bytes.
    pub bytes: Vec<u8>,
}

/// A change waiting for this device's admin key. Dropping it changes nothing.
#[derive(uniffi::Object)]
pub struct PendingChange {
    to_sign: Vec<u8>,
    new_secret: Option<NewSecret>,
    rest: Mutex<Option<Rest>>,
}

struct Rest {
    change: bound_client::PendingChange,
    before: Option<IdentityLog>,
    me: DeviceId,
    secrets: Vec<OwnerSecret>,
}

#[uniffi::export]
impl PendingChange {
    /// What to sign with the admin key, using ML-DSA-65 without a context.
    pub fn to_sign(&self) -> Vec<u8> {
        self.to_sign.clone()
    }

    /// A secret to save before finishing, if there is one.
    pub fn new_secret(&self) -> Option<NewSecret> {
        self.new_secret.clone()
    }

    /// Checks the signature, 3,309 bytes, and saves. Works once.
    pub fn finish(&self, store: &BoundStore, signature: Vec<u8>) -> Result<Arc<Identity>, BoundError> {
        let signature = hardware::signature(&signature)?;
        let rest = self.rest.lock().unwrap_or_else(PoisonError::into_inner).take().ok_or(BoundError::Finished)?;
        let log = rest.change.finish(signature)?;
        bound_client::save_identity(&mut *store.lock(), rest.before.as_ref(), &log)?;
        Identity::with(store, log, rest.me, rest.secrets)
    }
}

/// A change that brings a new recovery key, before this device signs it.
#[derive(uniffi::Record)]
pub struct NewRecoveryKey {
    /// Sign and finish this.
    pub change: Arc<PendingChange>,
    /// Its 24 words. Keep them only until the owner has saved them.
    pub words: Vec<String>,
    /// Names the key without revealing it. Kept words are in use if this is the identity's
    /// `recovery_key_id`. Otherwise, they're from a change that never finished.
    pub key_id: String,
}

impl NewRecoveryKey {
    fn new(change: Arc<PendingChange>, key: &RecoveryKey) -> Result<Self, BoundError> {
        Ok(Self { change, words: key.words().into_iter().map(Into::into).collect(), key_id: key_id(&key.public()?) })
    }
}

/// Starts an identity with this device as its first. Nothing is saved until the change is finished.
/// `signer` has the signing key of `keys`, and proves it. `Unavailable` if it can't be used now.
#[uniffi::export]
pub fn new_identity(keys: DeviceKeys, name: String, now: u64, signer: Arc<dyn DeviceSigner>) -> Result<NewRecoveryKey, BoundError> {
    let name = DeviceName::cleaned(&name).ok_or(BoundError::Invalid)?;
    let device = keys.to_device()?;
    let mut new = bound_client::NewIdentity::new(&device, &name, now, &mut rng())?;
    prove(&mut new.pending, &*signer)?;
    let change = PendingChange {
        to_sign: signable(new.pending.to_sign()).into_owned(),
        new_secret: Some(NewSecret { number: 0, bytes: new.secret.0.to_vec() }),
        rest: Mutex::new(Some(Rest { change: new.pending, before: None, me: DeviceId::of(&device.signing_key), secrets: vec![new.secret] })),
    };
    NewRecoveryKey::new(Arc::new(change), &new.recovery)
}

/// Has this device prove its signing key in a change that adds it.
fn prove(change: &mut bound_client::PendingChange, signer: &dyn DeviceSigner) -> Result<(), BoundError> {
    if let Some(bytes) = change.to_prove() {
        change.prove(hardware::sign(signer, bytes).ok_or(BoundError::Unavailable)?);
    }
    Ok(())
}

/// How many devices an owner can have at once.
#[uniffi::export]
pub fn most_devices() -> u32 {
    number(MAX_DEVICES)
}

/// Whether a name can be used, so that the button can wait until it can.
#[uniffi::export]
pub fn is_usable_name(name: String) -> bool {
    DeviceName::cleaned(&name).is_some()
}

fn key_id(keys: &RecoveryKeys) -> String {
    DeviceId::of(&keys.signing_key).0[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads the words, if they're the recovery key of this log.
fn recovery_key(words: &str, log: &IdentityLog) -> Result<RecoveryKey, BoundError> {
    let key = RecoveryKey::from_words(words).map_err(|_| BoundError::WrongWords)?;
    if key.public()? == *log.recovery() { Ok(key) } else { Err(BoundError::WrongWords) }
}

fn newest_secret(log: &IdentityLog) -> usize {
    log.secret_number(log.entries().len())
}

fn number(position: usize) -> u32 {
    // A log can't hold anywhere near this many entries.
    u32::try_from(position).unwrap_or(u32::MAX)
}

fn rng() -> UnwrapErr<SysRng> {
    UnwrapErr(SysRng)
}
