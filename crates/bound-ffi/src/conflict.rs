//! Two versions of the device list, and settling which is right.
use std::sync::Arc;

use bound_domain::{Change, DeviceId, IdentityLog, OwnerSecret, Signer};

use crate::{BoundError, BoundStore, Identity, SealedOwnerSecret, nearby::split, recovery_key};

/// Devices made changes while apart. Sending stops until the owner chooses one version.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Conflict {
    /// What this device has.
    pub this_device: ListVersion,
    /// What another device has.
    pub other: ListVersion,
}

/// One version of the device list, from where the two part.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ListVersion {
    /// The changes, oldest first.
    pub changes: Vec<ListChange>,
    /// Whether it can be chosen. If neither can, the recovery key has already approved both, and
    /// one of the devices must be set up again.
    pub can_keep: bool,
}

/// One change to the device list.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ListChange {
    /// What changed.
    pub kind: ListChangeKind,
    /// The name of the device it's about, or `None` if there's none or it can't be read here.
    pub device: Option<String>,
    /// Who made it.
    pub by: ListChangeAuthor,
    /// When, in seconds since 1970, as that device claims.
    pub time: u64,
}

/// What a change does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ListChangeKind {
    /// Added a device.
    Added,
    /// Removed a device.
    Removed,
    /// Changed what a device may do.
    PolicyChanged,
    /// Replaced the recovery key.
    RecoveryKeyReplaced,
    /// Changed the relay.
    RelayChanged,
}

/// Who made a change.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ListChangeAuthor {
    /// This device.
    ThisDevice,
    /// Another one, with its name if it can be read here.
    Other {
        /// The name.
        name: Option<String>,
    },
    /// The recovery key.
    RecoveryKey,
}

#[uniffi::export]
impl Identity {
    /// The two versions, if there's a conflict to settle.
    pub fn conflict(&self) -> Option<Conflict> {
        let other = self.conflicting.as_ref()?;
        Some(Conflict { this_device: self.list_version(&self.log, other), other: self.list_version(other, &self.log) })
    }

    /// Chooses this device's version or the other one, given the 24 words separated by spaces.
    pub fn settle(&self, keep_this: bool, words: &str) -> Result<Arc<Settlement>, BoundError> {
        let other = self.conflicting.as_ref().ok_or(BoundError::Finished)?;
        let (keep, drop) = if keep_this { (&self.log, other) } else { (other, &self.log) };
        let settled = bound_client::settle(keep, drop, &recovery_key(words, keep)?)?;
        let known = if keep_this { self.log.entries().len() } else { self.log.shared_with(other) };
        let secrets = bound_client::sealed_secrets(&settled, self.me, self.log.secret_number(known))?;
        Ok(Arc::new(Settlement { before: self.log.clone(), settled, secrets: secrets.into_iter().filter_map(split).collect() }))
    }
}

impl Identity {
    fn list_version(&self, log: &IdentityLog, other: &IdentityLog) -> ListVersion {
        let from = log.shared_with(other);
        let changes = log.entries().iter().skip(from).map(|entry| {
            let content = entry.content();
            let (kind, device) = match &content.change {
                Change::Create { device, .. } | Change::Enroll { device, .. } => (ListChangeKind::Added, Some(device.id())),
                Change::Revoke { device, .. } => (ListChangeKind::Removed, Some(*device)),
                Change::SetPolicy { device, .. } => (ListChangeKind::PolicyChanged, Some(*device)),
                Change::ReplaceRecoveryKey { .. } => (ListChangeKind::RecoveryKeyReplaced, None),
                Change::SetRelay { .. } => (ListChangeKind::RelayChanged, None),
            };
            // A new device signs too, but someone else added it.
            let added = device.filter(|_| kind == ListChangeKind::Added);
            let signer = entry.signatures().iter().find_map(|signed| match signed.by {
                Signer::Device(id) if Some(id) != added => Some(id),
                _ => None,
            });
            let by = match signer {
                None => ListChangeAuthor::RecoveryKey,
                Some(id) if id == self.me => ListChangeAuthor::ThisDevice,
                Some(id) => ListChangeAuthor::Other { name: name_in(log, &self.secrets, &id) },
            };
            ListChange { kind, device: device.and_then(|id| name_in(log, &self.secrets, &id)), by, time: content.claimed_time }
        });
        ListVersion { changes: changes.collect(), can_keep: bound_client::can_keep(log, other) }
    }
}

/// Only the right secret opens a name, so trying them all needs no order.
pub(crate) fn name_in(log: &IdentityLog, secrets: &[OwnerSecret], id: &DeviceId) -> Option<String> {
    let (_, record) = log.devices().find(|(device, _)| *device == id)?;
    let name = secrets.iter().find_map(|secret| bound_client::open_name(secret, id, &record.device.sealed_name).ok())?;
    Some(name.as_str().into())
}

/// The version that the owner chose, before it's saved. Dropping it changes nothing.
#[derive(uniffi::Object)]
pub struct Settlement {
    before: IdentityLog,
    settled: IdentityLog,
    secrets: Vec<SealedOwnerSecret>,
}

#[uniffi::export]
impl Settlement {
    /// Open these and save them in the keychain first, replacing any with the same number.
    pub fn sealed_secrets(&self) -> Vec<SealedOwnerSecret> {
        self.secrets.clone()
    }

    /// Saves the version. Load the identity again afterwards.
    pub fn finish(&self, store: &BoundStore) -> Result<(), BoundError> {
        Ok(bound_client::save_identity(&mut *store.lock(), Some(&self.before), &self.settled)?)
    }
}
