//! Who makes a request.
use alloc::collections::{BTreeMap, BTreeSet};

use bound_domain::{DeviceId, DeviceRecord, EntryHash, IdentityLog, Signature, is_signed_by};
use bound_wire::{Caller, Request, decode_caller, request_to_sign};
use sha2::{Digest, Sha256};

use crate::{PartStore, Refusal, Relay, RelayStore};

/// How far a device's clock may differ from the relay's.
const CLOCK_SECONDS: u64 = 5 * 60;
/// The most requests to remember. Only real devices can add to them.
const MAX_NONCES: usize = 100_000;

/// A device that proved who it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    /// Its identity.
    pub identity: EntryHash,
    /// The device.
    pub device: DeviceId,
}

/// The requests that could still be repeated, by when they were made.
#[derive(Default)]
pub(crate) struct Nonces(BTreeMap<u64, BTreeSet<(DeviceId, [u8; 16])>>, usize);

impl Nonces {
    fn add(&mut self, caller: &Caller, now: u64) -> Result<(), Refusal> {
        let kept = self.0.split_off(&now.saturating_sub(CLOCK_SECONDS));
        let dropped = core::mem::replace(&mut self.0, kept);
        self.1 -= dropped.values().map(BTreeSet::len).sum::<usize>();
        if self.1 >= MAX_NONCES {
            return Err(Refusal::TooMany);
        }
        if !self.0.entry(caller.time).or_default().insert((caller.device, caller.nonce)) {
            return Err(Refusal::Replayed);
        }
        self.1 += 1;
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
        self.nonces.add(caller, now)?;
        Ok(Session { identity: caller.identity, device: caller.device })
    }

    /// The caller's log, if the caller is still in it. It can be a while since the check.
    pub(crate) fn log_of(&self, session: &Session) -> Result<IdentityLog, Refusal> {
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
