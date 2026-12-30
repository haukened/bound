//! Who makes a request.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bound_domain::{DeviceId, DeviceRecord, DropId, EntryHash, IdentityLog, Signature, is_signed_by};
use bound_wire::{Caller, Request, decode_caller, decode_drop_caller, drop_request_to_sign, request_to_sign};
use sha2::{Digest, Sha256};

use crate::{DropBox, PartStore, Refusal, Relay, RelayStore};

/// How far a device's clock may differ from the relay's.
pub(crate) const CLOCK_SECONDS: u64 = 5 * 60;
/// The most requests to remember for one identity or drop, and for all of either sort. They stay for at most twice
/// `CLOCK_SECONDS`, so this is about 8 each second.
const MAX_NONCES_EACH: usize = 5_000;
const MAX_NONCES: usize = 200_000;

/// A device that proved who it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    /// Its identity.
    pub identity: EntryHash,
    /// The device.
    pub device: DeviceId,
}

/// Somebody who proved that they have a drop's key: the other person, on any of their devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visitor {
    /// The only drop that they can reach.
    pub drop: DropId,
}

/// Either side of a drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// One of the devices of the identity that made it.
    Owner(Session),
    /// The person it was given to.
    Visitor(Visitor),
}

impl From<&Session> for Side {
    fn from(session: &Session) -> Self {
        Self::Owner(*session)
    }
}
impl From<&Visitor> for Side {
    fn from(visitor: &Visitor) -> Self {
        Self::Visitor(*visitor)
    }
}
impl From<&Side> for Side {
    fn from(side: &Side) -> Self {
        *side
    }
}

/// Whose request it was, the device if that's known, and the nonce.
type Known = ([u8; 32], Option<DeviceId>, [u8; 16]);

/// The requests that could still be repeated, by when they were made, and how many each identity
/// or drop has. A restart forgets them.
#[derive(Default)]
pub(crate) struct Nonces(BTreeMap<u64, BTreeSet<Known>>, BTreeMap<[u8; 32], usize>);

impl Nonces {
    fn add(&mut self, request: Known, time: u64, now: u64) -> Result<(), Refusal> {
        let kept = self.0.split_off(&now.saturating_sub(CLOCK_SECONDS));
        for (whose, ..) in core::mem::replace(&mut self.0, kept).into_values().flatten() {
            if let Some(count) = self.1.get_mut(&whose) {
                *count -= 1;
            }
        }
        self.1.retain(|_, count| *count > 0);
        let (whose, ..) = request;
        if self.1.get(&whose).is_some_and(|count| *count >= MAX_NONCES_EACH) || self.1.values().sum::<usize>() >= MAX_NONCES {
            return Err(Refusal::TooMany);
        }
        if !self.0.entry(time).or_default().insert(request) {
            return Err(Refusal::Replayed);
        }
        *self.1.entry(whose).or_default() += 1;
        Ok(())
    }
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// Checks who makes a request, given its decoded `Bound-Request` header. `path` includes the
    /// query.
    pub fn check(&mut self, proof: &[u8], method: &str, path: &str, body: &[u8], now: u64) -> Result<Session, Refusal> {
        let (caller, signature) = decode_caller(proof).map_err(|_| Refusal::Malformed)?;
        let log = self.store.log(caller.identity)?.ok_or(Refusal::Unauthorized)?;
        self.check_with(&log, &caller, &signature, method, path, body, now)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_with(
        &mut self,
        log: &IdentityLog,
        caller: &Caller,
        signature: &Signature,
        method: &str,
        path: &str,
        body: &[u8],
        now: u64,
    ) -> Result<Session, Refusal> {
        let request = Request { relay: &self.address, method, path, body: Sha256::digest(body).into() };
        signed_by_active(log, caller.device, &request_to_sign(&request, caller), signature)?;
        if caller.time.abs_diff(now) > CLOCK_SECONDS {
            return Err(Refusal::WrongTime);
        }
        self.nonces.add((caller.identity.0, Some(caller.device), caller.nonce), caller.time, now)?;
        Ok(Session { identity: caller.identity, device: caller.device })
    }

    /// Checks who makes a request, given its decoded `Bound-Drop` header.
    pub fn check_visitor(&mut self, proof: &[u8], method: &str, path: &str, body: &[u8], now: u64) -> Result<Visitor, Refusal> {
        let (caller, signature) = decode_drop_caller(proof).map_err(|_| Refusal::Malformed)?;
        let request = Request { relay: &self.address, method, path, body: Sha256::digest(body).into() };
        self.signed_by_drop(caller.drop, &drop_request_to_sign(&request, &caller), &signature)?;
        if caller.time.abs_diff(now) > CLOCK_SECONDS {
            return Err(Refusal::WrongTime);
        }
        // Apart from the owners' ones, so that visitors can't keep those out.
        self.visits.add((caller.drop.0, None, caller.nonce), caller.time, now)?;
        Ok(Visitor { drop: caller.drop })
    }

    /// Whether a request with this `Bound-Drop` header is worth reading. Its signature covers the
    /// body, so it's checked only after that.
    pub fn may_visit(&self, proof: &[u8]) -> Result<(), Refusal> {
        let (caller, _) = decode_drop_caller(proof).map_err(|_| Refusal::Malformed)?;
        self.open_drop(caller.drop).map(drop)
    }

    /// Finds a drop by its ID and checks that its key signed this.
    pub(crate) fn signed_by_drop(&self, id: DropId, message: &[u8], signature: &Signature) -> Result<DropBox, Refusal> {
        let found = self.store.drop_box(id)?.ok_or(Refusal::Unauthorized)?;
        if !is_signed_by(&found.key, message, signature) {
            return Err(Refusal::Unauthorized);
        }
        if found.deleted_at.is_none() { Ok(found) } else { Err(Refusal::Removed) }
    }

    /// A drop that wasn't deleted.
    pub(crate) fn open_drop(&self, id: DropId) -> Result<DropBox, Refusal> {
        let found = self.store.drop_box(id)?.ok_or(Refusal::Unauthorized)?;
        if found.deleted_at.is_none() { Ok(found) } else { Err(Refusal::Removed) }
    }

    /// The caller's log, if the caller is still in it. It can be a while since the check.
    pub(crate) fn log_of(&self, session: &Session) -> Result<Arc<IdentityLog>, Refusal> {
        let log = self.store.log(session.identity)?.ok_or(Refusal::Unauthorized)?;
        if log.active(&session.device).is_some() { Ok(log) } else { Err(Refusal::Removed) }
    }
}

/// Finds a device by its ID and checks its signature. Whether it was removed is only told to the
/// device itself.
pub(crate) fn signed_by_active<'a>(log: &'a IdentityLog, id: DeviceId, message: &[u8], signature: &Signature) -> Result<&'a DeviceRecord, Refusal> {
    let (_, record) = log.devices().find(|(other, _)| **other == id).ok_or(Refusal::Unauthorized)?;
    if !is_signed_by(&record.device.signing_key, message, signature) {
        return Err(Refusal::Unauthorized);
    }
    if record.active { Ok(record) } else { Err(Refusal::Removed) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_device_only_stops_its_own_identity() {
        let mut nonces = Nonces::default();
        let caller = |identity: u8, time, n: u32| {
            let mut nonce = [0; 16];
            nonce[..4].copy_from_slice(&n.to_be_bytes());
            (([identity; 32], Some(DeviceId([1; 32])), nonce), time)
        };
        let add = |nonces: &mut Nonces, (request, time): (Known, u64), now| nonces.add(request, time, now);
        (0..MAX_NONCES_EACH as u32).for_each(|n| add(&mut nonces, caller(1, 1000, n), 1000).unwrap());
        assert_eq!(add(&mut nonces, caller(1, 1000, 99_999), 1000), Err(Refusal::TooMany));
        assert_eq!(add(&mut nonces, caller(2, 1000, 1), 1000), Ok(()));
        assert_eq!(add(&mut nonces, caller(2, 1000, 1), 1000), Err(Refusal::Replayed));
        // Once they're too old to be repeated, there's room again.
        assert_eq!(add(&mut nonces, caller(1, 1301, 1), 1301), Ok(()));
        assert_eq!(nonces.1.values().sum::<usize>(), 1);
    }
}
