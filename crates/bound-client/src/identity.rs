//! Creating an identity and changing who's in it.
use alloc::{vec, vec::Vec};

use bound_domain::{
    Change, DeviceId, DeviceName, EntryContent, EntryHash, IdentityLog, NewDevice, OwnerSecret, Policy, SealedSecret, Signature, Signed, Signer,
};
use bound_wire::UnsignedEntry;
use rand_core::CryptoRng;

use crate::{
    channel::Refused,
    recovery::RecoveryKey,
    secrets::{new_secret, seal_name, seal_secrets},
};

/// An entry waiting for this device's admin key, which asks for Face ID, Touch ID or passcode.
/// Dropping it changes nothing.
pub struct PendingChange {
    /// `None` when this entry starts a new log.
    log: Option<IdentityLog>,
    entry: UnsignedEntry,
    /// The device whose signature is missing.
    signer: DeviceId,
    /// The other signatures that this change needs.
    signed: Vec<Signed>,
    adds_me: bool,
}

impl PendingChange {
    fn new(log: &IdentityLog, signer: DeviceId, claimed_time: u64, change: Change) -> Self {
        let content = EntryContent { sequence: log.entries().len() as u64, previous: log.head(), claimed_time, change };
        Self { log: Some(log.clone()), entry: UnsignedEntry::new(content), signer, signed: Vec::new(), adds_me: false }
    }

    fn signed_by(mut self, by: Signer, recovery: &RecoveryKey) -> Result<Self, Refused> {
        let signature = recovery.sign(self.entry.signed_bytes())?;
        self.signed.push(Signed { by, signature });
        Ok(self)
    }

    /// What to sign.
    pub fn to_sign(&self) -> &[u8] {
        self.entry.signed_bytes()
    }

    /// What to sign with the signing key too, if this change adds this device. Then call
    /// [`PendingChange::prove`].
    pub fn to_prove(&self) -> Option<Vec<u8>> {
        self.adds_me.then(|| self.entry.device_to_sign())
    }

    /// Adds the signature by the signing key.
    pub fn prove(&mut self, signature: Signature) {
        self.signed.push(Signed { by: Signer::NewDevice, signature });
    }

    /// Adds the signature by the admin key, checks everything, and returns the log to save.
    pub fn finish(mut self, signature: Signature) -> Result<IdentityLog, Refused> {
        self.signed.insert(0, Signed { by: Signer::Device(self.signer), signature });
        let entry = self.entry.with_signatures(self.signed);
        let Some(mut log) = self.log else { return IdentityLog::start(entry).map_err(|_| Refused) };
        log.append(entry).map_err(|_| Refused)?;
        Ok(log)
    }
}

/// A new identity, before its first entry is signed.
pub struct NewIdentity {
    /// The first entry.
    pub pending: PendingChange,
    /// Show this to the owner. Erase it once they've saved it.
    pub recovery: RecoveryKey,
    /// Save this with the log.
    pub secret: OwnerSecret,
}

impl NewIdentity {
    /// Starts an identity with this device as its first.
    pub fn new(device: &NewDevice, name: &DeviceName, claimed_time: u64, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        let (recovery, secret) = (RecoveryKey::new(rng), new_secret(rng));
        let public = recovery.public()?;
        let id = DeviceId::of(&device.signing_key);
        let change = Change::Create {
            device: device.with_sealed_name(seal_name(&secret, &id, name, rng)?),
            recovery: public.clone(),
            sealed_secrets: seal_secrets(core::slice::from_ref(&secret), &public.agreement_key, rng)?,
        };
        let entry = UnsignedEntry::new(EntryContent { sequence: 0, previous: EntryHash::NONE, claimed_time, change });
        let pending = PendingChange { log: None, entry, signer: id, signed: Vec::new(), adds_me: true }.signed_by(Signer::Recovery, &recovery)?;
        Ok(Self { pending, recovery, secret })
    }
}

/// Removes a device. Returns the new owner secret too: save it with the log.
pub fn remove_device(
    log: &IdentityLog,
    me: DeviceId,
    remove: DeviceId,
    claimed_time: u64,
    rng: &mut impl CryptoRng,
) -> Result<(PendingChange, OwnerSecret), Refused> {
    let secret = new_secret(rng);
    let sealed_secrets = log
        .readers_without(&remove)
        .map(|to| {
            let key = match to {
                Signer::Recovery => log.recovery().agreement_key.clone(),
                Signer::Device(id) => log.active(&id).ok_or(Refused)?.device.agreement_key.clone(),
                Signer::NewRecovery | Signer::NewDevice => return Err(Refused),
            };
            Ok(SealedSecret { to, sealed: seal_secrets(core::slice::from_ref(&secret), &key, rng)? })
        })
        .collect::<Result<_, Refused>>()?;
    let change = Change::Revoke { device: remove, sealed_secrets };
    Ok((PendingChange::new(log, me, claimed_time, change), secret))
}

/// Changes what a device may do.
pub fn set_policy(log: &IdentityLog, me: DeviceId, device: DeviceId, policy: Policy, claimed_time: u64) -> PendingChange {
    PendingChange::new(log, me, claimed_time, Change::SetPolicy { device, policy })
}

/// Changes the relay, with its details from [`seal_relay`](crate::seal_relay), or stops using one.
pub fn set_relay(log: &IdentityLog, me: DeviceId, sealed_relay: Option<Vec<u8>>, claimed_time: u64) -> PendingChange {
    PendingChange::new(log, me, claimed_time, Change::SetRelay { sealed_relay })
}

/// Replaces the recovery key. Needs the current one, and all the owner's secrets, oldest first.
/// Returns the new key to show to the owner. The old one works until the change is finished.
pub fn replace_recovery_key(
    log: &IdentityLog,
    me: DeviceId,
    current: &RecoveryKey,
    secrets: &[OwnerSecret],
    claimed_time: u64,
    rng: &mut impl CryptoRng,
) -> Result<(PendingChange, RecoveryKey), Refused> {
    if current.public()? != *log.recovery() || secrets.len() != log.secret_number(log.entries().len()) + 1 {
        return Err(Refused);
    }
    let new = RecoveryKey::new(rng);
    let recovery = new.public()?;
    let sealed_secrets = seal_secrets(secrets, &recovery.agreement_key, rng)?;
    let change = Change::ReplaceRecoveryKey { recovery, sealed_secrets };
    Ok((PendingChange::new(log, me, claimed_time, change).signed_by(Signer::Recovery, current)?.signed_by(Signer::NewRecovery, &new)?, new))
}

/// Joins an identity with its recovery key, after losing every device. Returns the owner's secrets
/// too, oldest first: save them with the log.
pub fn recover(
    log: &IdentityLog,
    recovery: &RecoveryKey,
    device: &NewDevice,
    name: &DeviceName,
    claimed_time: u64,
    rng: &mut impl CryptoRng,
) -> Result<(PendingChange, Vec<OwnerSecret>), Refused> {
    let secrets = recovered_secrets(log, recovery, rng)?;
    let id = DeviceId::of(&device.signing_key);
    let sealed_name = seal_name(secrets.last().ok_or(Refused)?, &id, name, rng)?;
    let change = Change::Enroll { device: device.with_sealed_name(sealed_name), policy: Policy::UNRESTRICTED };
    let pending = PendingChange { adds_me: true, ..PendingChange::new(log, id, claimed_time, change) };
    Ok((pending.signed_by(Signer::Recovery, recovery)?, secrets))
}

/// All the owner's secrets, oldest first. The current recovery key can open those in the entry that
/// introduced it, and one more in each removal since.
///
/// A thief can remove a device with an entry that holds rubbish instead of a secret. A new one takes
/// its place, which fits nothing made with the real one, but the words still work, and the next
/// removal brings everyone a good one.
pub fn recovered_secrets(log: &IdentityLog, recovery: &RecoveryKey, rng: &mut impl CryptoRng) -> Result<Vec<OwnerSecret>, Refused> {
    if recovery.public()? != *log.recovery() {
        return Err(Refused);
    }
    let mut secrets = vec![];
    let start = log.entries().iter().rposition(|e| matches!(e.content().change, Change::Create { .. } | Change::ReplaceRecoveryKey { .. }));
    for entry in log.entries().iter().skip(start.ok_or(Refused)?) {
        match &entry.content().change {
            Change::Create { sealed_secrets, .. } | Change::ReplaceRecoveryKey { sealed_secrets, .. } => {
                secrets.extend(recovery.open(sealed_secrets)?);
            }
            Change::Revoke { sealed_secrets, .. } => {
                let sealed = sealed_secrets.iter().find(|s| s.to == Signer::Recovery).ok_or(Refused)?;
                let opened = recovery.open(&sealed.sealed).ok().filter(|opened| opened.len() == 1);
                secrets.extend(opened.unwrap_or_else(|| vec![new_secret(rng)]));
            }
            _ => {}
        }
    }
    // One from the start, and one for each removal.
    if secrets.len() != log.secret_number(log.entries().len()) + 1 {
        return Err(Refused);
    }
    Ok(secrets)
}
