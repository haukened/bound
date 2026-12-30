//! What the owner's other devices did with files from people.
use std::{collections::BTreeMap, sync::atomic::Ordering};

use bound_client::{Direction, Fate, MAX_SETTLED, Settled, Transfer, TransferStore};
use bound_domain::{DeviceId, TransferId, TransferState};

use crate::{BoundError, Transfers};

/// Who said that a device is getting a file: a connection between own devices by its number, or the
/// relay. That counts only until they say something else.
pub(crate) const RELAY: u64 = 0;

/// What another of the owner's devices did with a person's file.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Elsewhere {
    /// The device. Show its name: "Being saved on My Mac".
    pub device: Vec<u8>,
    /// What it did.
    pub state: ElsewhereState,
}

/// What a device did with a person's file.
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

fn is_from_person(transfer: &Transfer) -> bool {
    transfer.direction == Direction::Receiving && transfer.other.person().is_some()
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
            let Some(transfer) = known.iter().find(|transfer| transfer.id == one.transfer && is_from_person(transfer)) else { continue };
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

    /// What this device did with files from people, and what it knows of others, the newest first.
    pub(crate) fn settled(&self, me: DeviceId) -> Result<Vec<Settled>, BoundError> {
        let all = self.store.lock().transfers()?;
        let others = self.store.lock().settled()?;
        let settled = all.iter().filter(|transfer| is_from_person(transfer)).filter_map(|transfer| {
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
