use alloc::{collections::BTreeMap, collections::BTreeSet, vec::Vec};

use crate::{
    Change, Device, DeviceId, Entry, EntryHash, Policy, RecoveryKeys, SealedSecret, Signer, VerifyingKey, entry::KeyHash, new_device_to_sign,
};

/// The most entries in a log.
pub const MAX_LOG_ENTRIES: usize = 256;
/// The most bytes in a log. Every log that the other rules allow is shorter, so this never stops a removal.
pub const MAX_LOG_BYTES: usize = 8 * 1024 * 1024;
/// From here on, devices can only remove devices and replace the recovery key, so that a device
/// can't fill the log to keep itself from being removed.
const LAST_ORDINARY_ENTRY: usize = MAX_LOG_ENTRIES / 2;

/// The most devices at once. A removal holds a secret for each one that stays, so without a limit a
/// thief could add so many that no removal fits in an entry any more.
pub const MAX_DEVICES: usize = 16;
/// With the recovery key there can be more, so that a thief who filled the list can't keep the
/// owner out.
const MAX_DEVICES_RECOVERING: usize = 2 * MAX_DEVICES;

/// Why an entry can't join a log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectedEntry {
    /// The first entry doesn't create an identity, or a later one does.
    MisplacedCreate,
    /// The sequence number doesn't continue the log.
    WrongSequence,
    /// It names a different predecessor.
    WrongPrevious,
    /// The signers aren't exactly the ones this change needs.
    WrongSigners,
    /// A signer isn't an active device.
    InactiveSigner,
    /// A restricted device tried to change devices, policy or the relay.
    RestrictedSigner,
    /// A signature doesn't match.
    BadSignature,
    /// A key is already used in this log, or twice in this entry.
    KeyReused,
    /// The device to change isn't active.
    NoSuchDevice,
    /// The log has no more room for this kind of entry.
    Full,
    /// There are as many devices as there can be. Remove one first.
    TooManyDevices,
    /// A new secret isn't encrypted for exactly the devices that remain and the recovery key.
    WrongReaders,
    /// Sealed secrets don't have the length that belongs there.
    WrongSecrets,
}

/// Why a whole log was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectedLog {
    /// There are no entries.
    Empty,
    /// The entry at this position is invalid.
    Entry(usize, RejectedEntry),
}

/// What merging another copy of a log did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum MergeOutcome {
    /// The other copy had nothing newer.
    Unchanged,
    /// Newer entries were added, or the recovery key's word on ones already here.
    Extended,
    /// The recovery key overruled entries here, and they were replaced.
    Replaced,
    /// Entries here outrank the other copy, which was ignored.
    KeptOurs,
    /// The copies disagree and nothing outranks. Stop using the log for new transfers until the
    /// recovery key settles it. This copy is unchanged.
    Conflict,
    /// The other copy belongs to a different identity. This copy is unchanged.
    DifferentIdentity,
}

/// A device and its standing in the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRecord {
    /// The device.
    pub device: Device,
    /// What it may do.
    pub policy: Policy,
    /// Whether it's still part of the identity.
    pub active: bool,
    /// When it was added, as the signing device claimed.
    pub claimed_added: u64,
}

/// One person's devices: a chain of signed entries, every one of which has been checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityLog {
    entries: Vec<Entry>,
    devices: BTreeMap<DeviceId, DeviceRecord>,
    recovery: RecoveryKeys,
    /// Every key ever used, so that none can return in another role.
    used_keys: BTreeSet<KeyHash>,
    sealed_relay: Option<Vec<u8>>,
}

impl IdentityLog {
    /// Starts a log from its first entry.
    pub fn start(first: Entry) -> Result<Self, RejectedEntry> {
        Self::start_with(first, check_signatures)
    }

    fn start_with(first: Entry, check_signatures: CheckSignatures) -> Result<Self, RejectedEntry> {
        let content = first.content();
        let Change::Create { device, recovery, sealed_secrets } = &content.change else {
            return Err(RejectedEntry::MisplacedCreate);
        };
        if content.sequence != 0 {
            return Err(RejectedEntry::WrongSequence);
        }
        if content.previous != EntryHash::NONE {
            return Err(RejectedEntry::WrongPrevious);
        }
        let mut log =
            Self { devices: BTreeMap::new(), recovery: recovery.clone(), used_keys: BTreeSet::new(), sealed_relay: None, entries: Vec::new() };
        log.claim_keys(&recovery.keys())?;
        log.claim_keys(&device.keys())?;
        if sealed_secrets.len() != SealedSecret::BYTES {
            return Err(RejectedEntry::WrongSecrets);
        }
        let [admin, proof] = newcomer(device);
        check_signatures(&first, &[admin, proof, (Signer::Recovery, recovery.signing_key.clone())])?;
        log.add_device(device, Policy::UNRESTRICTED, content.claimed_time);
        log.entries.push(first);
        Ok(log)
    }

    /// Checks a complete log.
    pub fn from_entries(entries: impl IntoIterator<Item = Entry>) -> Result<Self, RejectedLog> {
        let mut entries = entries.into_iter();
        let first = entries.next().ok_or(RejectedLog::Empty)?;
        let mut log = Self::start(first).map_err(|e| RejectedLog::Entry(0, e))?;
        for (i, entry) in entries.enumerate() {
            log.append(entry).map_err(|e| RejectedLog::Entry(i + 1, e))?;
        }
        Ok(log)
    }

    /// Checks entries that follow the first few of this log. They can be others than it has. Signatures that
    /// it has too aren't checked again, as that takes most of the time.
    pub fn branch(&self, after: usize, entries: impl IntoIterator<Item = Entry>) -> Result<Self, RejectedLog> {
        // An entry names the one before it, so where one is the same, everything before it is too.
        let check =
            |at: usize, entry: &Entry| -> CheckSignatures { if self.entries.get(at) == Some(entry) { |_, _| Ok(()) } else { check_signatures } };
        let mut entries = (after..).zip(entries);
        let mut log = if after == 0 {
            let (at, first) = entries.next().ok_or(RejectedLog::Empty)?;
            let check = check(at, &first);
            Self::start_with(first, check).map_err(|why| RejectedLog::Entry(at, why))?
        } else {
            self.first(after).ok_or(RejectedLog::Entry(after, RejectedEntry::WrongSequence))?
        };
        for (at, entry) in entries {
            let check = check(at, &entry);
            log.append_with(entry, check).map_err(|why| RejectedLog::Entry(at, why))?;
        }
        Ok(log)
    }

    /// Adds the next entry. A rejected entry leaves the log unchanged.
    pub fn append(&mut self, entry: Entry) -> Result<(), RejectedEntry> {
        self.append_with(entry, check_signatures)
    }

    fn append_with(&mut self, entry: Entry, check_signatures: CheckSignatures) -> Result<(), RejectedEntry> {
        let content = entry.content();
        let may_use_the_rest = entry.is_recovery_signed() || matches!(content.change, Change::Revoke { .. });
        if self.entries.len() >= if may_use_the_rest { MAX_LOG_ENTRIES } else { LAST_ORDINARY_ENTRY } {
            return Err(RejectedEntry::Full);
        }
        if self.entries.iter().map(Entry::size).sum::<usize>() + entry.size() > MAX_LOG_BYTES {
            return Err(RejectedEntry::Full);
        }
        if content.sequence != self.entries.len() as u64 {
            return Err(RejectedEntry::WrongSequence);
        }
        if content.previous != self.head() {
            return Err(RejectedEntry::WrongPrevious);
        }
        let time = content.claimed_time;
        match &content.change {
            Change::Create { .. } => return Err(RejectedEntry::MisplacedCreate),
            Change::Enroll { device, policy } => {
                // The new device signs too, which proves that it holds both keys.
                let [admin, proof] = newcomer(device);
                let approver = self.sole_signer(&entry, &[admin.0, proof.0], true)?;
                let most = if entry.is_recovery_signed() { MAX_DEVICES_RECOVERING } else { MAX_DEVICES };
                if self.devices.values().filter(|d| d.active).count() >= most {
                    return Err(RejectedEntry::TooManyDevices);
                }
                self.check_unused(&device.keys())?;
                check_signatures(&entry, &[approver, admin, proof])?;
                self.claim_keys(&device.keys())?;
                self.add_device(device, *policy, time);
            }
            Change::Revoke { device, sealed_secrets } => {
                let approver = self.sole_signer(&entry, &[], true)?;
                self.active(device).ok_or(RejectedEntry::NoSuchDevice)?;
                if !sealed_secrets.iter().map(|s| s.to).eq(self.readers_without(device)) {
                    return Err(RejectedEntry::WrongReaders);
                }
                if sealed_secrets.iter().any(|s| s.sealed.len() != SealedSecret::BYTES) {
                    return Err(RejectedEntry::WrongSecrets);
                }
                check_signatures(&entry, &[approver])?;
                if let Some(record) = self.devices.get_mut(device) {
                    record.active = false;
                }
            }
            Change::SetPolicy { device, policy } => {
                let approver = self.sole_signer(&entry, &[], true)?;
                self.active(device).ok_or(RejectedEntry::NoSuchDevice)?;
                check_signatures(&entry, &[approver])?;
                if let Some(record) = self.devices.get_mut(device) {
                    record.policy = *policy;
                }
            }
            Change::ReplaceRecoveryKey { recovery, sealed_secrets } => {
                let approver = entry.signatures().iter().map(|s| s.by).find(|by| matches!(by, Signer::Device(_)));
                let approver = self.may_sign(approver.ok_or(RejectedEntry::WrongSigners)?, false)?;
                self.check_unused(&recovery.keys())?;
                // The first secret, and one from each removal.
                if sealed_secrets.len() != SealedSecret::BYTES + 32 * self.secret_number(self.entries.len()) {
                    return Err(RejectedEntry::WrongSecrets);
                }
                // Otherwise someone could pass off another person's recovery key as theirs.
                let (old, new) = ((Signer::Recovery, self.recovery.signing_key.clone()), (Signer::NewRecovery, recovery.signing_key.clone()));
                check_signatures(&entry, &[approver, old, new])?;
                self.claim_keys(&recovery.keys())?;
                self.recovery = recovery.clone();
            }
            Change::SetRelay { sealed_relay } => {
                let approver = self.sole_signer(&entry, &[], true)?;
                check_signatures(&entry, &[approver])?;
                self.sealed_relay = sealed_relay.clone();
            }
        }
        self.entries.push(entry);
        Ok(())
    }

    /// Takes what's newer from another checked copy, following the rules for disagreements.
    pub fn merge(&mut self, other: &Self) -> MergeOutcome {
        let shared = self.shared_with(other);
        if shared == 0 {
            return MergeOutcome::DifferentIdentity;
        }
        let ours = self.entries.get(shared..).unwrap_or_default();
        let theirs = other.entries.get(shared..).unwrap_or_default();
        let Some(their_first) = theirs.first() else {
            return if self.adopt_approvals(other) { MergeOutcome::Extended } else { MergeOutcome::Unchanged };
        };
        if ours.is_empty() {
            self.become_copy(other);
            return MergeOutcome::Extended;
        }
        // An accepted recovery key replacement is final, even against the old recovery key.
        if ours.iter().any(|e| matches!(e.content().change, Change::ReplaceRecoveryKey { .. })) {
            return MergeOutcome::KeptOurs;
        }
        match (ours.iter().any(Entry::is_recovery_signed), theirs.iter().any(Entry::is_recovery_signed)) {
            // Only an entry right after the shared part overrules what follows it. Otherwise a
            // thief's entries could come along underneath a later recovery-signed one.
            (false, true) if their_first.is_recovery_signed() => {
                self.become_copy(other);
                MergeOutcome::Replaced
            }
            (true, false) if ours.first().is_some_and(Entry::is_recovery_signed) => MergeOutcome::KeptOurs,
            _ => MergeOutcome::Conflict,
        }
    }

    /// How many entries this log and another have in common.
    pub fn shared_with(&self, other: &Self) -> usize {
        self.entries.iter().zip(&other.entries).take_while(|(a, b)| a.hash() == b.hash()).count()
    }

    fn become_copy(&mut self, other: &Self) {
        let before = core::mem::replace(self, other.clone());
        self.adopt_approvals(&before);
    }

    /// The same entry can be signed by a device in one copy and by the recovery key in another.
    /// The recovery key's signature counts for more, so it's kept and passed on. Both copies are
    /// checked, and equal up to here, so nothing else changes. Returns whether there was any.
    fn adopt_approvals(&mut self, other: &Self) -> bool {
        let mut adopted = false;
        for (ours, theirs) in self.entries.iter_mut().zip(&other.entries).take_while(|(a, b)| a.hash() == b.hash()) {
            if theirs.overrules() && !ours.overrules() {
                *ours = theirs.clone();
                adopted = true;
            }
        }
        adopted
    }

    /// Entries that both copies have can differ in their signatures. Takes the ones that rank higher,
    /// the recovery key's first, so that both come out the same.
    pub(crate) fn agree_on_signatures(&mut self, other: &Self) {
        let rank = |entry: &Entry| (entry.overrules(), entry.signatures().iter().map(|s| (s.by, s.signature.clone())).collect::<Vec<_>>());
        for (ours, theirs) in self.entries.iter_mut().zip(&other.entries).take_while(|(a, b)| a.hash() == b.hash()) {
            if rank(theirs) > rank(ours) {
                *ours = theirs.clone();
            }
        }
    }

    /// The identity's permanent ID.
    pub fn id(&self) -> EntryHash {
        self.entries.first().map_or(EntryHash::NONE, Entry::hash)
    }

    /// The hash of the newest entry.
    pub fn head(&self) -> EntryHash {
        self.entries.last().map_or(EntryHash::NONE, Entry::hash)
    }

    /// Every entry, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The first part of this log, for writing an entry that overrules what follows. `None` if
    /// `length` is 0 or more than the log has.
    pub fn first(&self, length: usize) -> Option<Self> {
        let mut part = self.entries.get(..length)?.iter().cloned();
        // They were checked when they joined, and checking takes most of the time.
        let mut log = Self::start_with(part.next()?, |_, _| Ok(())).ok()?;
        for entry in part {
            log.append_with(entry, |_, _| Ok(())).ok()?;
        }
        Some(log)
    }

    /// Every device ever added, including removed ones.
    pub fn devices(&self) -> impl Iterator<Item = (&DeviceId, &DeviceRecord)> {
        self.devices.iter()
    }

    /// A device, if it's part of the identity now.
    pub fn active(&self, id: &DeviceId) -> Option<&DeviceRecord> {
        self.devices.get(id).filter(|d| d.active)
    }

    /// The current recovery key.
    pub fn recovery(&self) -> &RecoveryKeys {
        &self.recovery
    }

    /// Which owner secret encrypts names and relay details in the entry at this position. Each
    /// removal makes a new secret, which is used from the next entry on.
    pub fn secret_number(&self, position: usize) -> usize {
        self.entries.iter().take(position).filter(|e| matches!(e.content().change, Change::Revoke { .. })).count()
    }

    /// Who must be able to open the new secret when this device is removed: the remaining devices
    /// in order of their IDs, then the recovery key.
    pub fn readers_without(&self, removed: &DeviceId) -> impl Iterator<Item = Signer> {
        let remaining = self.devices.iter().filter(move |(id, record)| record.active && *id != removed);
        remaining.map(|(id, _)| Signer::Device(*id)).chain([Signer::Recovery])
    }

    /// The relay's details, encrypted for the owner's devices.
    pub fn sealed_relay(&self) -> Option<&[u8]> {
        self.sealed_relay.as_deref()
    }

    /// The one signer besides those `expected`, who must be there too. Checks that it may sign
    /// this kind of change, but not its signature.
    fn sole_signer(&self, entry: &Entry, expected: &[Signer], changes_devices: bool) -> Result<(Signer, VerifyingKey), RejectedEntry> {
        let mut others = entry.signatures().iter().map(|s| s.by).filter(|by| !expected.contains(by));
        let (Some(signer), None) = (others.next(), others.next()) else {
            return Err(RejectedEntry::WrongSigners);
        };
        self.may_sign(signer, changes_devices)
    }

    /// The key of someone who may sign this kind of change.
    fn may_sign(&self, signer: Signer, changes_devices: bool) -> Result<(Signer, VerifyingKey), RejectedEntry> {
        match signer {
            Signer::NewRecovery | Signer::NewDevice => Err(RejectedEntry::WrongSigners),
            Signer::Recovery => Ok((signer, self.recovery.signing_key.clone())),
            Signer::Device(id) => {
                let record = self.active(&id).ok_or(RejectedEntry::InactiveSigner)?;
                if changes_devices && record.policy.is_restricted() {
                    return Err(RejectedEntry::RestrictedSigner);
                }
                Ok((signer, record.device.admin_key.clone()))
            }
        }
    }

    fn check_unused(&self, keys: &[KeyHash]) -> Result<(), RejectedEntry> {
        let distinct: BTreeSet<_> = keys.iter().collect();
        if distinct.len() != keys.len() || keys.iter().any(|k| self.used_keys.contains(k)) {
            return Err(RejectedEntry::KeyReused);
        }
        Ok(())
    }

    fn claim_keys(&mut self, keys: &[KeyHash]) -> Result<(), RejectedEntry> {
        self.check_unused(keys)?;
        self.used_keys.extend(keys);
        Ok(())
    }

    fn add_device(&mut self, device: &Device, policy: Policy, claimed_added: u64) {
        let record = DeviceRecord { device: device.clone(), policy, active: true, claimed_added };
        self.devices.insert(device.id(), record);
    }
}

/// What a new device signs with, and as whom.
fn newcomer(device: &Device) -> [(Signer, VerifyingKey); 2] {
    [(Signer::Device(device.id()), device.admin_key.clone()), (Signer::NewDevice, device.signing_key.clone())]
}

/// Checks that an entry has exactly these signatures and that all are valid.
type CheckSignatures = fn(&Entry, &[(Signer, VerifyingKey)]) -> Result<(), RejectedEntry>;

fn check_signatures(entry: &Entry, required: &[(Signer, VerifyingKey)]) -> Result<(), RejectedEntry> {
    if entry.signatures().len() != required.len() {
        return Err(RejectedEntry::WrongSigners);
    }
    for (signer, key) in required {
        let signed = entry.signatures().iter().find(|s| s.by == *signer).ok_or(RejectedEntry::WrongSigners)?;
        let is_right = match signer {
            Signer::NewDevice => key.verifies(&new_device_to_sign(entry.signed_bytes()), &signed.signature),
            _ => key.verifies(entry.signed_bytes(), &signed.signature),
        };
        if !is_right {
            return Err(RejectedEntry::BadSignature);
        }
    }
    Ok(())
}
