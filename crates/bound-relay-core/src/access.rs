//! Who makes a request.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bound_domain::{Device, DeviceId, DeviceRecord, DropId, EntryHash, IdentityLog, Sender, Signature, VerifyingKey, is_signed_by};
use bound_wire::{Caller, Request, decode_caller, decode_drop_caller, decode_fetch, drop_request_to_sign, request_to_sign};
use sha2::{Digest, Sha256};

use crate::{DropBox, PartStore, Refusal, Relay, RelayStore, transfers::read_part_header};

/// How far a device's clock may differ from the relay's.
pub(crate) const CLOCK_SECONDS: u64 = 5 * 60;
/// The most requests to remember for one device or drop, and for all drops of one identity. They stay
/// for at most twice `CLOCK_SECONDS`, so the first is about 8 each second. Nothing is shared between
/// devices or identities, so that none can use up what others need.
const MAX_NONCES_EACH: usize = 5_000;
const MAX_NONCES_OF_OWNER: usize = 100_000;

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

/// A request that came.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Known {
    /// The identity that it's for.
    owner: EntryHash,
    /// The device that made it, or else the drop.
    by: Result<DeviceId, DropId>,
    nonce: [u8; 16],
}

/// The requests that could still be repeated, by when they were made, and how many each device and drop
/// has, and all drops of each identity. A restart forgets them.
#[derive(Default)]
pub(crate) struct Nonces {
    known: BTreeMap<u64, BTreeSet<Known>>,
    of_each: BTreeMap<(EntryHash, Result<DeviceId, DropId>), usize>,
    of_drops: BTreeMap<EntryHash, usize>,
}

fn one_less<K: Ord>(counts: &mut BTreeMap<K, usize>, key: &K) {
    if let Some(count) = counts.get_mut(key) {
        *count -= 1;
        if *count == 0 {
            counts.remove(key);
        }
    }
}

impl Nonces {
    fn add(&mut self, request: Known, time: u64, now: u64) -> Result<(), Refusal> {
        let kept = self.known.split_off(&now.saturating_sub(CLOCK_SECONDS));
        for old in core::mem::replace(&mut self.known, kept).into_values().flatten() {
            one_less(&mut self.of_each, &(old.owner, old.by));
            if old.by.is_err() {
                one_less(&mut self.of_drops, &old.owner);
            }
        }
        let who = (request.owner, request.by);
        let is_full = self.of_each.get(&who).is_some_and(|count| *count >= MAX_NONCES_EACH);
        // An identity has only a few devices, but can have many drops.
        if is_full || request.by.is_err() && self.of_drops.get(&request.owner).is_some_and(|count| *count >= MAX_NONCES_OF_OWNER) {
            return Err(Refusal::TooMany);
        }
        if !self.known.entry(time).or_default().insert(request) {
            return Err(Refusal::Replayed);
        }
        *self.of_each.entry(who).or_default() += 1;
        if who.1.is_err() {
            *self.of_drops.entry(who.0).or_default() += 1;
        }
        Ok(())
    }
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// Checks who makes a request, given its decoded `Bound-Request` header. `path` includes the
    /// query.
    pub fn check(&mut self, proof: &[u8], method: &str, path: &str, body: &[u8], now: u64) -> Result<Session, Refusal> {
        self.check_hashed(proof, method, path, Sha256::digest(body).into(), now)
    }

    /// The same, given the SHA-256 hash of the body. Hashing a long one doesn't need the relay.
    pub fn check_hashed(&mut self, proof: &[u8], method: &str, path: &str, body: [u8; 32], now: u64) -> Result<Session, Refusal> {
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
        body: [u8; 32],
        now: u64,
    ) -> Result<Session, Refusal> {
        let request = Request { relay: &self.address, method, path, body };
        signed_by_active(log, caller.device, &request_to_sign(&request, caller), signature)?;
        self.is_fresh(caller, now)?;
        Ok(Session { identity: caller.identity, device: caller.device })
    }

    /// Whether a request, whose signature is good, was made just now and never came before.
    pub(crate) fn is_fresh(&mut self, caller: &Caller, now: u64) -> Result<(), Refusal> {
        is_timely(caller, now)?;
        self.nonces.add(Known { owner: caller.identity, by: Ok(caller.device), nonce: caller.nonce }, caller.time, now)
    }

    /// Checks who makes a request, given its decoded `Bound-Drop` header.
    pub fn check_visitor(&mut self, proof: &[u8], method: &str, path: &str, body: &[u8], now: u64) -> Result<Visitor, Refusal> {
        let (caller, signature) = decode_drop_caller(proof).map_err(|_| Refusal::Malformed)?;
        let request = Request { relay: &self.address, method, path, body: Sha256::digest(body).into() };
        let drop = self.signed_by_drop(caller.drop, &drop_request_to_sign(&request, &caller), &signature)?;
        if caller.time.abs_diff(now) > CLOCK_SECONDS {
            return Err(Refusal::WrongTime);
        }
        // Apart from the owners' ones, so that visitors can't keep those out.
        self.visits.add(Known { owner: drop.owner, by: Err(caller.drop), nonce: caller.nonce }, caller.time, now)?;
        Ok(Visitor { drop: caller.drop })
    }

    /// Whether a request with this `Bound-Request` header is worth reading. Its signature covers the
    /// body, so it's checked only after that. Returns the identity, or nothing if the device was removed
    /// or the time is wrong, which only the device itself is told.
    pub fn may_call(&self, proof: &[u8], now: u64) -> Result<Option<EntryHash>, Refusal> {
        let (caller, _) = decode_caller(proof).map_err(|_| Refusal::Malformed)?;
        let log = self.store.log(caller.identity)?.ok_or(Refusal::Unauthorized)?;
        let (_, record) = log.devices().find(|(id, _)| **id == caller.device).ok_or(Refusal::Unauthorized)?;
        Ok((record.active && caller.time.abs_diff(now) <= CLOCK_SECONDS).then_some(caller.identity))
    }

    /// The same for a `Bound-Drop` header. That a drop was deleted is no secret.
    pub fn may_visit(&self, proof: &[u8], now: u64) -> Result<Option<DropId>, Refusal> {
        let (caller, _) = decode_drop_caller(proof).map_err(|_| Refusal::Malformed)?;
        self.open_drop(caller.drop)?;
        Ok((caller.time.abs_diff(now) <= CLOCK_SECONDS).then_some(caller.drop))
    }

    /// Whether a `Bound-Part` or `Bound-Fetch` header names a sender or device that's known here. Its
    /// signature is checked next, before anything else happens.
    pub fn may_move_parts(&self, header: &[u8]) -> Result<bool, Refusal> {
        let is_active = |identity, device| Ok(self.store.log(identity)?.is_some_and(|log| log.active(&device).is_some()));
        if let Ok((part, _)) = read_part_header(header) {
            return match part.preamble.sender {
                Sender::Device(device) | Sender::ForAny(device) => is_active(part.preamble.recipient, device),
                Sender::Drop(drop) => Ok(self.open_drop(drop).is_ok()),
            };
        }
        decode_fetch(header).map_or(Ok(false), |(fetch, _)| is_active(fetch.identity, fetch.device))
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

pub(crate) fn is_timely(caller: &Caller, now: u64) -> Result<(), Refusal> {
    if caller.time.abs_diff(now) > CLOCK_SECONDS { Err(Refusal::WrongTime) } else { Ok(()) }
}

/// Finds a device by its ID and checks its signature. Whether it was removed is only told to the
/// device itself.
pub(crate) fn signed_by_active<'a>(log: &'a IdentityLog, id: DeviceId, message: &[u8], signature: &Signature) -> Result<&'a DeviceRecord, Refusal> {
    signed_with(|device| &device.signing_key, log, id, message, signature)
}

/// The same with the device's admin key, which it uses only once its owner has confirmed that.
pub(crate) fn confirmed_by_owner<'a>(log: &'a IdentityLog, id: DeviceId, message: &[u8], signature: &Signature) -> Result<&'a DeviceRecord, Refusal> {
    signed_with(|device| &device.admin_key, log, id, message, signature)
}

fn signed_with<'a>(
    key: fn(&Device) -> &VerifyingKey,
    log: &'a IdentityLog,
    id: DeviceId,
    message: &[u8],
    signature: &Signature,
) -> Result<&'a DeviceRecord, Refusal> {
    let (_, record) = log.devices().find(|(other, _)| **other == id).ok_or(Refusal::Unauthorized)?;
    if !is_signed_by(key(&record.device), message, signature) {
        return Err(Refusal::Unauthorized);
    }
    if record.active { Ok(record) } else { Err(Refusal::Removed) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn request(owner: u8, by: Result<DeviceId, DropId>, n: u32) -> Known {
        let mut nonce = [0; 16];
        nonce[..4].copy_from_slice(&n.to_be_bytes());
        Known { owner: EntryHash([owner; 32]), by, nonce }
    }

    #[test]
    fn a_busy_device_only_stops_itself() {
        let mut nonces = Nonces::default();
        let of_device = |identity, device, n| request(identity, Ok(DeviceId([device; 32])), n);
        let caller = |identity, n| of_device(identity, 1, n);
        (0..MAX_NONCES_EACH as u32).for_each(|n| nonces.add(caller(1, n), 1000, 1000).unwrap());
        assert_eq!(nonces.add(caller(1, 99_999), 1000, 1000), Err(Refusal::TooMany));
        assert_eq!(nonces.add(of_device(1, 2, 1), 1000, 1000), Ok(()));
        assert_eq!(nonces.add(caller(2, 1), 1000, 1000), Ok(()));
        assert_eq!(nonces.add(caller(2, 1), 1000, 1000), Err(Refusal::Replayed));
        // Once they're too old to be repeated, there's room again.
        assert_eq!(nonces.add(caller(1, 1), 1301, 1301), Ok(()));
        assert_eq!((nonces.of_each.len(), nonces.of_drops.len(), nonces.known.len()), (1, 0, 1));
    }

    #[test]
    fn busy_drops_only_stop_those_of_the_same_owner() {
        let mut nonces = Nonces::default();
        let visit = |owner, drop, n| request(owner, Err(DropId([drop; 32])), n);
        let drops = (MAX_NONCES_OF_OWNER / MAX_NONCES_EACH) as u8;
        for drop in 1..=drops {
            (0..MAX_NONCES_EACH as u32).for_each(|n| nonces.add(visit(1, drop, n), 1000, 1000).unwrap());
            assert_eq!(nonces.add(visit(1, drop, 99_999), 1000, 1000), Err(Refusal::TooMany));
        }
        assert_eq!(nonces.add(visit(1, drops + 1, 1), 1000, 1000), Err(Refusal::TooMany));
        assert_eq!(nonces.add(visit(2, drops + 2, 1), 1000, 1000), Ok(()));
        assert_eq!(nonces.add(visit(1, 1, 1), 1301, 1301), Ok(()));
        assert_eq!((nonces.of_each.len(), nonces.of_drops.len()), (1, 1));
    }
}
