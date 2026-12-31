//! Deleting the owner's identity at the relays, before the app deletes it on this device.
use std::sync::{Arc, Mutex, PoisonError};

use bound_client::{Deletion, relay_address};
use bound_domain::{Change, DeviceId, IdentityLog};

use crate::{
    BoundError, DeviceSigner, Identity, RelayRequest, hardware::signature as signature_of, nearby::unix_now, relay::is_too_old, relay::shown,
    relay::sign, rng,
};

/// Why the identity is still at a relay, as far as this device knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NotDeleted {
    /// It can't be reached, or has a problem of its own. Try again later.
    Offline,
    /// This device's clock is wrong, or the relay's.
    WrongTime,
    /// The relay has a version before v0.5. Its operator can update it, or remove the identity.
    TooOld,
    /// This device was removed or has limits. Another one can do it.
    NotAllowed,
}

/// What to do next.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DeletionStep {
    /// Send this, then call `answered`.
    Ask {
        /// The request.
        request: RelayRequest,
    },
    /// Sign this with the admin key, and call `confirmed` right away, as it's good for minutes only. One
    /// confirmation by the owner may do for several relays.
    Confirm {
        /// What to sign, using ML-DSA-65 without a context.
        to_sign: Vec<u8>,
    },
    /// Nothing about the identity is at this relay any more.
    Gone,
    /// It may still be there. `start` tries again.
    Failed {
        /// Why.
        why: NotDeleted,
    },
}

/// Deletes the identity at one relay. It's safe to repeat, also after a crash or a lost answer.
///
/// The relay gets the log first. It may not have heard of this device yet, and it says then whether it
/// knows the identity at all.
#[derive(uniffi::Object)]
pub struct RelayDeletion {
    relay: String,
    log: IdentityLog,
    me: DeviceId,
    signer: Arc<dyn DeviceSigner>,
    now: Mutex<Now>,
}

enum Now {
    /// These parts of the log are still to be sent, after one that's on its way.
    Sending {
        rest: Vec<Vec<u8>>,
        is_second: bool,
    },
    Confirming(Deletion),
    /// The relay was asked to delete it.
    Asked,
    Over,
}

#[uniffi::export]
impl Identity {
    /// Every relay that may still have the identity: the one in use, and all that it ever used before.
    pub fn deletions(&self, signer: Arc<dyn DeviceSigner>) -> Vec<Arc<RelayDeletion>> {
        let mut relays: Vec<_> = relay_address(&self.log, &self.secrets).into_iter().collect();
        for (at, entry) in self.log.entries().iter().enumerate().rev() {
            if !matches!(entry.content().change, Change::SetRelay { .. }) {
                continue;
            }
            // This device may have come later, and then can't read which one it was.
            let before = self.log.first(at).and_then(|log| relay_address(&log, &self.secrets));
            relays.extend(before.filter(|relay| !relays.contains(relay)));
        }
        let new = |relay| RelayDeletion { relay, log: self.log.clone(), me: self.me, signer: signer.clone(), now: Mutex::new(Now::Over) };
        relays.into_iter().map(|relay| Arc::new(new(relay))).collect()
    }
}

#[uniffi::export]
impl RelayDeletion {
    /// The relay's address without `https://`, to show to the owner.
    pub fn name(&self) -> String {
        shown(&self.relay)
    }

    /// Begins, or begins again.
    pub fn start(&self) -> DeletionStep {
        self.send_log(bound_client::whole_log(&self.log, None), false)
    }

    /// The relay answered. `status` is missing if there was no answer.
    pub fn answered(&self, status: Option<u16>, body: &[u8]) -> DeletionStep {
        match (self.take(), status) {
            (Now::Sending { .. } | Now::Asked, None) => failed(NotDeleted::Offline),
            // Word for word, as whatever stands before a relay can say 404 too.
            (Now::Sending { .. }, Some(404)) if body == b"not_found" => DeletionStep::Gone,
            // The relay can know more than this device, or have a version of the log that split off.
            (Now::Sending { rest, is_second }, Some(200..300 | 409)) => self.send_log(rest, is_second),
            (Now::Asked, Some(200..300)) => DeletionStep::Gone,
            // Another device may have been faster.
            (Now::Asked, Some(401)) if body == b"unauthorized" => self.send_log(bound_client::whole_log(&self.log, None), true),
            (_, Some(status)) if is_too_old(status, body) => failed(NotDeleted::TooOld),
            (_, Some(401)) if body == b"wrong_time" => failed(NotDeleted::WrongTime),
            (_, Some(401 | 403)) if [b"unauthorized".as_slice(), b"removed", b"forbidden"].contains(&body) => failed(NotDeleted::NotAllowed),
            _ => failed(NotDeleted::Offline),
        }
    }

    /// The signature by the admin key, 3,309 bytes.
    pub fn confirmed(&self, signature: Vec<u8>) -> Result<DeletionStep, BoundError> {
        let signature = signature_of(&signature)?;
        let Now::Confirming(deletion) = self.take() else { return Err(BoundError::Finished) };
        self.set(Now::Asked);
        Ok(DeletionStep::Ask {
            request: RelayRequest {
                number: 0,
                method: "DELETE".into(),
                url: format!("{}{}", deletion.relay, deletion.path),
                proof: deletion.header(&signature),
                body: Vec::new(),
                waits: 0,
                header: "Bound-Request".into(),
            },
        })
    }
}

impl RelayDeletion {
    fn take(&self) -> Now {
        core::mem::replace(&mut *self.now.lock().unwrap_or_else(PoisonError::into_inner), Now::Over)
    }

    fn set(&self, now: Now) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = now;
    }

    /// Sends the first of these, or goes on once all are there.
    fn send_log(&self, mut runs: Vec<Vec<u8>>, is_second: bool) -> DeletionStep {
        if runs.is_empty() {
            // It knows the identity, and still didn't take this device's word.
            if is_second {
                return failed(NotDeleted::NotAllowed);
            }
            let deletion = Deletion::new(&self.relay, &self.log, self.me, unix_now(), &mut rng());
            let to_sign = deletion.to_sign();
            self.set(Now::Confirming(deletion));
            return DeletionStep::Confirm { to_sign };
        }
        let what = ("POST", bound_client::log_path(&self.log), runs.remove(0));
        let request = bound_client::RelayRequest::new(&self.relay, &self.log, self.me, what, unix_now(), &mut rng());
        let Some(request) = sign(request, 0, 0, &*self.signer) else { return failed(NotDeleted::Offline) };
        self.set(Now::Sending { rest: runs, is_second });
        DeletionStep::Ask { request }
    }
}

fn failed(why: NotDeleted) -> DeletionStep {
    DeletionStep::Failed { why }
}
