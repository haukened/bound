//! Who makes a request.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bound_domain::{DeviceId, DeviceRecord, EntryHash, IdentityLog, Signature, is_signed_by};
use bound_wire::{Caller, Request, decode_caller, request_to_sign};
use sha2::{Digest, Sha256};

use crate::{PartStore, Refusal, Relay, RelayStore};

/// How far a device's clock may differ from the relay's.
pub(crate) const CLOCK_SECONDS: u64 = 5 * 60;
/// The most requests to remember for one identity, and for all. They stay for at most twice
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

type Known = (EntryHash, DeviceId, [u8; 16]);

/// The requests that could still be repeated, by when they were made, and how many each identity
/// has. A restart forgets them.
#[derive(Default)]
pub(crate) struct Nonces(BTreeMap<u64, BTreeSet<Known>>, BTreeMap<EntryHash, usize>);

impl Nonces {
    fn add(&mut self, caller: &Caller, now: u64) -> Result<(), Refusal> {
        let kept = self.0.split_off(&now.saturating_sub(CLOCK_SECONDS));
        for (identity, ..) in core::mem::replace(&mut self.0, kept).into_values().flatten() {
            if let Some(count) = self.1.get_mut(&identity) {
                *count -= 1;
            }
        }
        self.1.retain(|_, count| *count > 0);
        if self.1.get(&caller.identity).is_some_and(|count| *count >= MAX_NONCES_EACH) || self.1.values().sum::<usize>() >= MAX_NONCES {
            return Err(Refusal::TooMany);
        }
        if !self.0.entry(caller.time).or_default().insert((caller.identity, caller.device, caller.nonce)) {
            return Err(Refusal::Replayed);
        }
        *self.1.entry(caller.identity).or_default() += 1;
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
            Caller { identity: EntryHash([identity; 32]), device: DeviceId([1; 32]), time, nonce }
        };
        (0..MAX_NONCES_EACH as u32).for_each(|n| nonces.add(&caller(1, 1000, n), 1000).unwrap());
        assert_eq!(nonces.add(&caller(1, 1000, 99_999), 1000), Err(Refusal::TooMany));
        assert_eq!(nonces.add(&caller(2, 1000, 1), 1000), Ok(()));
        assert_eq!(nonces.add(&caller(2, 1000, 1), 1000), Err(Refusal::Replayed));
        // Once they're too old to be repeated, there's room again.
        assert_eq!(nonces.add(&caller(1, 1301, 1), 1301), Ok(()));
        assert_eq!(nonces.1.values().sum::<usize>(), 1);
    }
}
