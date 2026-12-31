//! What the owner's devices did with files that several of them could take: those from people, and those
//! for any device.
use std::{collections::BTreeMap, sync::atomic::Ordering, time::Instant};

use bound_client::{Direction, Fate, MAX_SETTLED, Settled, Transfer, TransferStore};
use bound_domain::{DeviceId, TransferId, TransferState};

use crate::{BoundError, Transfers};

/// Who said that a device is getting a file: a connection between own devices by its number, or the
/// relay. That counts only until they say something else.
pub(crate) const RELAY: u64 = 0;

/// What one of the owner's devices did with a file that several could take.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Elsewhere {
    /// The device. Show its name: "Being saved on My Mac".
    pub device: Vec<u8>,
    /// What it did.
    pub state: ElsewhereState,
}

/// What a device did with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ElsewhereState {
    /// It's getting it.
    Saving,
    /// It has saved it.
    Saved,
    /// Its user didn't want it.
    Declined,
}

impl From<Settled> for Elsewhere {
    fn from(settled: Settled) -> Self {
        let state = match settled.fate {
            Fate::Claimed => ElsewhereState::Saving,
            Fate::Delivered => ElsewhereState::Saved,
            Fate::Declined => ElsewhereState::Declined,
        };
        Self { device: settled.device.0.into(), state }
    }
}

/// Whether others of the owner's devices could take a file that this one receives.
fn is_shared(transfer: &Transfer) -> bool {
    transfer.direction == Direction::Receiving && transfer.other.has_several()
}

impl Transfers {
    /// What's known of the owner's other devices.
    pub(crate) fn elsewhere(&self) -> Result<BTreeMap<TransferId, Settled>, BoundError> {
        let mut all = BTreeMap::new();
        for claims in self.claimed_elsewhere().values() {
            all.extend(claims.iter().map(|(id, device)| (*id, Settled { transfer: *id, device: *device, fate: Fate::Claimed })));
        }
        all.extend(self.store.lock().settled()?.into_iter().map(|one| (one.transfer, one)));
        Ok(all)
    }

    /// Takes in what a device or the relay says. Files that another device dealt with are over here too,
    /// unless they're arriving. Returns whether anything changed.
    pub(crate) fn hear_settled(&self, from: u64, me: DeviceId, all: &[Settled]) -> Result<bool, BoundError> {
        let known = self.store.lock().transfers()?;
        let before = self.elsewhere()?;
        let (mut claims, mut has_changed) = (BTreeMap::new(), false);
        for one in all.iter().filter(|one| one.device != me) {
            let Some(transfer) = known.iter().find(|transfer| transfer.id == one.transfer && is_shared(transfer)) else { continue };
            if one.fate == Fate::Claimed {
                claims.insert(one.transfer, one.device);
                continue;
            }
            // Saved counts more than declined, whoever is heard first.
            if before.get(&one.transfer).is_none_or(|before| before != one && before.fate != Fate::Delivered) {
                self.store.lock().note_settled(one)?;
                has_changed = true;
            }
            if transfer.state.needs_file() && !self.is_claimed(one.transfer) {
                match self.end(transfer, TransferState::Cancelled, None) {
                    // Something else happened to it at the same moment.
                    Ok(()) | Err(BoundError::Changed) => has_changed = true,
                    Err(error) => return Err(error),
                }
            }
        }
        let before = if claims.is_empty() {
            self.claimed_elsewhere().remove(&from).unwrap_or_default()
        } else {
            self.claimed_elsewhere().insert(from, claims.clone()).unwrap_or_default()
        };
        has_changed |= before != claims;
        if has_changed {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
        Ok(has_changed)
    }

    /// Nobody is there any more to say when a device has stopped getting a file.
    pub(crate) fn forget_claims(&self, from: u64) {
        if self.claimed_elsewhere().remove(&from).is_some() {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Which device took a file that this one sends to any of them, as far as it knows.
    pub(crate) fn taken_by(&self, transfer: &Transfer) -> Option<Settled> {
        if transfer.direction != Direction::Sending || !transfer.other.is_any() {
            return None;
        }
        let answered = || bound_client::receipt_device(&self.store.lock().receipt(Direction::Sending, transfer.id).ok()??);
        let (device, fate) = match transfer.state {
            TransferState::Waiting => (self.given().holder(transfer.id, Instant::now())?, Fate::Claimed),
            TransferState::Delivered => (answered()?, Fate::Delivered),
            TransferState::Declined => (answered()?, Fate::Declined),
            _ => return None,
        };
        Some(Settled { transfer: transfer.id, device, fate })
    }

    /// What this device did with files that others could take too, and what it knows of others, the newest
    /// first. Those for any device only if `with_any` is set.
    pub(crate) fn settled(&self, me: DeviceId, with_any: bool) -> Result<Vec<Settled>, BoundError> {
        let mut all = self.store.lock().transfers()?;
        all.retain(|transfer| with_any || !transfer.other.is_any());
        let others = self.store.lock().settled()?;
        let settled = all.iter().filter_map(|transfer| {
            if !is_shared(transfer) {
                return self.taken_by(transfer);
            }
            let id = transfer.id;
            let fate = match transfer.state {
                TransferState::Delivered => Fate::Delivered,
                TransferState::Accepted if self.is_claimed(id) || self.has_parts(id) => Fate::Claimed,
                // Another may have saved it all the same.
                TransferState::Declined if !others.iter().any(|other| other.transfer == id && other.fate == Fate::Delivered) => Fate::Declined,
                _ => return others.iter().find(|other| other.transfer == id).copied(),
            };
            Some(Settled { transfer: id, device: me, fate })
        });
        Ok(settled.take(MAX_SETTLED).collect())
    }
}
