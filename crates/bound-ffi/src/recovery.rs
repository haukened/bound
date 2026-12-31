//! Getting an identity back with its recovery key, after losing every device.
use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use bound_client::{LogFromRelay, RecoveryKey};
use bound_domain::{DeviceId, DeviceName, IdentityLog, OwnerSecret, signable};

use crate::{
    BoundError, DeviceKeys, DeviceSigner, NewSecret, PendingChange, RelayProblem, RelayRequest, Rest, conflict::name_in, number, prove,
    relay::is_too_old, relay::problem, rng,
};

/// Why recovering stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum RecoveryError {
    /// The words can't be a recovery key. A typo is found before the relay hears anything.
    WrongWords,
    /// This can't be a relay's address.
    WrongAddress,
    /// The relay has nothing for this recovery key.
    NotFound,
    /// The relay has a version before v0.5: "Update your relay".
    TooOld,
    /// The relay can't be reached, or has a problem of its own. Try again later.
    Offline,
    /// This device's clock is wrong, or the relay's.
    WrongTime,
    /// The relay said something that makes no sense.
    Damaged,
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for RecoveryError {}

/// The search for the owner's identity at a relay.
#[derive(uniffi::Object)]
pub struct Recovery {
    key: RecoveryKey,
    relay: String,
    arriving: Mutex<LogFromRelay>,
}

/// Whether these can be a recovery key, without asking anyone.
#[uniffi::export]
pub fn are_recovery_words(words: &str) -> bool {
    RecoveryKey::from_words(words).is_ok()
}

#[uniffi::export]
impl Recovery {
    /// Starts with the 24 words, separated by spaces, and the relay's address as the owner has it on
    /// paper.
    #[uniffi::constructor]
    pub fn start(words: &str, address: &str) -> Result<Arc<Self>, RecoveryError> {
        let key = RecoveryKey::from_words(words).map_err(|_| RecoveryError::WrongWords)?;
        let relay = bound_client::read_relay_address(address).ok_or(RecoveryError::WrongAddress)?;
        Ok(Arc::new(Self { key, relay, arriving: Mutex::default() }))
    }

    /// What to ask the relay next. The recovery key signs it, as this device isn't known yet. Call
    /// `answered` with the answer.
    pub fn request(&self, now: u64) -> Result<RelayRequest, RecoveryError> {
        let from = self.arriving.lock().unwrap_or_else(PoisonError::into_inner).next();
        let (path, proof) = bound_client::recovery_request(&self.key, &self.relay, from as u64, now).map_err(|_| RecoveryError::WrongWords)?;
        let url = format!("{}{path}", self.relay);
        Ok(RelayRequest { number: 0, method: "GET".into(), url, proof, body: Vec::new(), waits: 0, header: "Bound-Request".into() })
    }

    /// Takes the relay's answer. Returns `None` if there's more to ask for.
    pub fn answered(&self, status: u16, body: &[u8]) -> Result<Option<Arc<FoundIdentity>>, RecoveryError> {
        if is_too_old(status, body) {
            return Err(RecoveryError::TooOld);
        }
        if status != 200 {
            return Err(match (status, problem(status, body)) {
                (404, _) => RecoveryError::NotFound,
                (_, RelayProblem::Offline) => RecoveryError::Offline,
                (_, RelayProblem::WrongTime) => RecoveryError::WrongTime,
                _ => RecoveryError::Damaged,
            });
        }
        let mut arriving = self.arriving.lock().unwrap_or_else(PoisonError::into_inner);
        if !arriving.add(body).map_err(|_| RecoveryError::Damaged)? {
            return Ok(None);
        }
        let log = core::mem::take(&mut *arriving).into_log().map_err(|_| RecoveryError::Damaged)?;
        // This also checks that the log belongs to this key.
        let secrets = bound_client::recovered_secrets(&log, &self.key, &mut rng()).map_err(|_| RecoveryError::Damaged)?;
        Ok(Some(Arc::new(FoundIdentity { key: self.key.clone(), log, secrets })))
    }
}

/// The owner's identity, before this device is in it. Dropping it changes nothing.
#[derive(uniffi::Object)]
pub struct FoundIdentity {
    key: RecoveryKey,
    log: IdentityLog,
    secrets: Vec<OwnerSecret>,
}

/// A device that the owner had.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct OldDevice {
    /// Its ID, 32 bytes.
    pub id: Vec<u8>,
    /// Its name, or `None` if it can't be read.
    pub name: Option<String>,
}

/// This device's way into the identity. Save the secrets before finishing the change.
#[derive(uniffi::Record)]
pub struct Rejoining {
    /// Sign and finish this.
    pub change: Arc<PendingChange>,
    /// All the owner's secrets, oldest first.
    pub secrets: Vec<NewSecret>,
}

#[uniffi::export]
impl FoundIdentity {
    /// The devices in it, in the order they were added.
    pub fn devices(&self) -> Vec<OldDevice> {
        let active = self.log.devices().filter(|(id, _)| self.log.active(id).is_some());
        let mut devices: Vec<_> = active.map(|(id, record)| (record.claimed_added, *id)).collect();
        devices.sort_unstable();
        devices.into_iter().map(|(_, id)| OldDevice { id: id.0.to_vec(), name: name_in(&self.log, &self.secrets, &id) }).collect()
    }

    /// Starts adding this device. `signer` has the signing key of `keys`, and proves it. `Unavailable` if it
    /// can't be used now.
    pub fn join(&self, keys: DeviceKeys, name: String, now: u64, signer: Arc<dyn DeviceSigner>) -> Result<Rejoining, BoundError> {
        let name = DeviceName::cleaned(&name).ok_or(BoundError::Invalid)?;
        let device = keys.to_device()?;
        let (mut change, secrets) = bound_client::recover(&self.log, &self.key, &device, &name, now, &mut rng())?;
        prove(&mut change, &*signer)?;
        let to_save = secrets.iter().enumerate().map(|(place, secret)| NewSecret { number: number(place), bytes: secret.0.to_vec() }).collect();
        let change = PendingChange {
            to_sign: signable(change.to_sign()).into_owned(),
            new_secret: None,
            // Nothing was saved on this device before.
            rest: Mutex::new(Some(Rest { change, before: None, me: DeviceId::of(&device.signing_key), secrets })),
        };
        Ok(Rejoining { change: Arc::new(change), secrets: to_save })
    }
}
