//! Settling which of two versions of an owner's log is right, after devices made changes apart.
//!
//! The recovery key signs the first entry of the version to keep, in place of the device that
//! did. The entry's hash doesn't cover its signatures, so everything after it stays valid, and
//! every device then prefers this version by the log's own rules.
use alloc::vec;

use bound_domain::{Change, Entry, IdentityLog, MergeOutcome, Signed, Signer};
use bound_wire::UnsignedEntry;

use crate::{channel::Refused, recovery::RecoveryKey};

/// Whether the owner can choose `keep` over `other`. A version that replaced the recovery key
/// always can be, and is the only one that can.
pub fn can_keep(keep: &IdentityLog, other: &IdentityLog) -> bool {
    let shared = keep.shared_with(other);
    let (ours, theirs) = (after(keep, shared), after(other, shared));
    !ours.is_empty() && (replaces_key(ours) || !theirs.iter().any(Entry::is_recovery_signed))
}

/// Makes `keep` the version that counts. Needs its recovery key. Returns the log to save.
pub fn settle(keep: &IdentityLog, other: &IdentityLog, recovery: &RecoveryKey) -> Result<IdentityLog, Refused> {
    if recovery.public()? != *keep.recovery() || !can_keep(keep, other) {
        return Err(Refused);
    }
    let shared = keep.shared_with(other);
    if replaces_key(after(keep, shared)) {
        // Knowing the new key proves that this is the owner's version. It can't sign for a place
        // in the log where the old one was still in use, so each device has to be told like this.
        return Ok(keep.clone());
    }
    let mut entries = keep.entries().to_vec();
    let first = entries.get_mut(shared).ok_or(Refused)?;
    if !first.is_recovery_signed() {
        *first = signed_instead(first, recovery)?;
    }
    let settled = IdentityLog::from_entries(entries).map_err(|_| Refused)?;
    if other.clone().merge(&settled) == MergeOutcome::Replaced { Ok(settled) } else { Err(Refused) }
}

/// The same entry, with the recovery key as the one who approved it.
fn signed_instead(entry: &Entry, recovery: &RecoveryKey) -> Result<Entry, Refused> {
    let mut signatures = vec![Signed { by: Signer::Recovery, signature: recovery.sign(entry.signed_bytes())? }];
    // A new device also signed that it wants to join, and that it has its keys.
    if let Change::Enroll { device, .. } = &entry.content().change {
        signatures.extend(entry.signatures().iter().filter(|signed| [Signer::Device(device.id()), Signer::NewDevice].contains(&signed.by)).cloned());
    }
    Ok(UnsignedEntry::new(entry.content().clone()).with_signatures(signatures))
}

fn after(log: &IdentityLog, shared: usize) -> &[Entry] {
    log.entries().get(shared..).unwrap_or_default()
}

fn replaces_key(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| matches!(entry.content().change, Change::ReplaceRecoveryKey { .. }))
}
