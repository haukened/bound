//! Identities, their logs and their devices' prekeys.
use alloc::{sync::Arc, vec::Vec};

use bound_domain::{
    DeviceId, Entry, EntryHash, IdentityLog, MAX_LOG_ENTRIES, MergeOutcome, RejectedEntry, RejectedLog, Signature, Signer, is_signed_by,
};
use bound_wire::{
    Caller, LogEntries, LogHead, MAX_LOG_BYTES, PrekeysLeft, Request, decode_caller, decode_log, decode_log_entries, decode_prekeys, decode_recovery,
    decode_registration, decode_signed_prekeys, deletion_to_sign, encode_entry, encode_log_entries, prekeys_to_sign, recovery_to_sign,
    request_to_sign,
};
use sha2::{Digest, Sha256};

use crate::{
    PartStore, PrekeyKind, Prekeys, PrekeysOf, Refusal, Relay, RelayStore, Session, StoreError,
    access::{CLOCK_SECONDS, confirmed_by_owner, is_timely, signed_by_active},
};

/// The most entry bytes in one answer.
const RUN_BYTES: usize = 256 * 1024;
/// How long an invite works.
pub const INVITE_SECONDS: u64 = 24 * 60 * 60;

/// What the relay keeps of an invite's code.
pub fn hash_invite(code: &[u8; 16]) -> [u8; 32] {
    Sha256::digest(code).into()
}

/// What was here of an identity that's gone now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deleted {
    /// Its devices, removed or not.
    pub devices: Vec<DeviceId>,
    /// How many of its transfers weren't over.
    pub open: u64,
}

/// What a registration turned out to be.
pub enum Registration<'a> {
    /// The identity is here already.
    Known(Session),
    /// It's a new one, with an invite.
    New(NewIdentity<'a>),
}

/// A new identity whose log isn't checked yet.
pub struct NewIdentity<'a> {
    invite: [u8; 32],
    caller: Caller,
    signature: Signature,
    body: [u8; 32],
    log: &'a [u8],
}

impl NewIdentity<'_> {
    /// The hash of the invite's code.
    pub fn invite(&self) -> [u8; 32] {
        self.invite
    }

    /// Checks the whole log, which takes long.
    pub fn check(&self) -> Result<IdentityLog, Refusal> {
        if self.log.len() > MAX_LOG_BYTES {
            return Err(Refusal::TooLarge);
        }
        let log = decode_log(self.log).ok().and_then(|entries| IdentityLog::from_entries(entries).ok());
        log.filter(|log| log.id() == self.caller.identity).ok_or(Refusal::Malformed)
    }
}

/// Checks log entries that somebody brings for the identity with this log. Returns the log that they make,
/// or nothing if all of them are known. This can take long, and doesn't need the relay.
pub fn check_entries(ours: &IdentityLog, body: &[u8]) -> Result<Option<IdentityLog>, Refusal> {
    let new = decode_log_entries(body).map_err(|_| Refusal::Malformed)?;
    let first = usize::try_from(new.first).map_err(|_| Refusal::Malformed)?;
    let before = ours.entries().get(..first).ok_or(Refusal::Conflict)?;
    if first + new.entries.len() > MAX_LOG_ENTRIES {
        return Err(Refusal::TooLarge);
    }
    // Entries that don't fit what's here can be from a log that split off earlier.
    if new.entries.first().is_some_and(|entry| entry.content().previous != before.last().map_or(EntryHash::NONE, Entry::hash)) {
        return Err(Refusal::Conflict);
    }
    // Another identity's log. Checking all its signatures first would keep the relay busy.
    if first == 0 && new.entries.first().is_none_or(|entry| entry.hash() != ours.id()) {
        return Err(Refusal::Malformed);
    }
    if ours.entries().get(first..first + new.entries.len()) == Some(new.entries.as_slice()) {
        return Ok(None);
    }
    ours.branch(first, new.entries).map(Some).map_err(|why| match why {
        RejectedLog::Entry(_, RejectedEntry::Full) => Refusal::TooLarge,
        _ => Refusal::Malformed,
    })
}

/// What a log becomes with a checked copy of it, or nothing if it stays as it is. This can take a while for
/// long ones, and doesn't need the relay.
pub fn merge_entries(ours: &IdentityLog, theirs: &IdentityLog) -> Result<Option<IdentityLog>, Refusal> {
    let mut log = ours.clone();
    match log.merge(theirs) {
        MergeOutcome::Unchanged => Ok(None),
        MergeOutcome::Extended | MergeOutcome::Replaced => Ok(Some(log)),
        MergeOutcome::KeptOurs | MergeOutcome::Conflict | MergeOutcome::DifferentIdentity => Err(Refusal::Conflict),
    }
}

/// Whether log entries are welcome from anyone: all of them are here already, or the recovery key signed the
/// first new one. So a device that this key brought back can always say so, although the relay doesn't know
/// it yet. Checks at most one signature.
pub fn are_vouched_for(ours: &IdentityLog, body: &[u8]) -> bool {
    let Ok(LogEntries { first, entries, .. }) = decode_log_entries(body) else { return false };
    let Some(known) = usize::try_from(first).ok().and_then(|first| ours.entries().get(first..)) else { return false };
    let same = entries.iter().zip(known).take_while(|(new, known)| new == known).count();
    let Some(new) = entries.get(same) else { return true };
    let is_right = |by: &Signature| is_signed_by(&ours.recovery().signing_key, new.signed_bytes(), by);
    // One that's here with other signatures isn't new.
    known.get(same).is_none_or(|known| known.hash() != new.hash())
        && new.signatures().iter().find(|signed| signed.by == Signer::Recovery).is_some_and(|signed| is_right(&signed.signature))
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// Lets one more identity in, whoever has this random code first. Only its hash is kept.
    pub fn invite(&mut self, code: &[u8; 16], now: u64) -> Result<(), StoreError> {
        self.store.add_invite(hash_invite(code), now.saturating_add(INVITE_SECONDS))
    }

    /// `POST /v2/identities`. A device of the new identity makes the request. If the identity is
    /// here already, this works without an invite, as the answer to the first try may be lost.
    pub fn register(&mut self, proof: &[u8], path: &str, body: &[u8], now: u64) -> Result<Session, Refusal> {
        match self.start_registration(proof, path, body, Sha256::digest(body).into(), now)? {
            Registration::Known(session) => Ok(session),
            Registration::New(new) => self.finish_registration(&new, &new.check()?, path, now),
        }
    }

    /// The first part of [`Relay::register`], given the body's SHA-256 hash too. What comes next for a new
    /// identity takes long, and doesn't need the relay: [`NewIdentity::check`].
    pub fn start_registration<'a>(
        &mut self,
        proof: &[u8],
        path: &str,
        body: &'a [u8],
        hash: [u8; 32],
        now: u64,
    ) -> Result<Registration<'a>, Refusal> {
        let (caller, signature) = decode_caller(proof).map_err(|_| Refusal::Malformed)?;
        let (code, log) = decode_registration(body).map_err(|_| Refusal::Malformed)?;
        if let Some(known) = self.store.log(caller.identity)? {
            return Ok(Registration::Known(self.check_with(&known, &caller, &signature, "POST", path, hash, now)?));
        }
        // Checking a whole log takes a while, so strangers don't get that far.
        let invite = Sha256::digest(code).into();
        if !self.store.has_invite(invite, now)? {
            return Err(Refusal::BadInvite);
        }
        Ok(Registration::New(NewIdentity { invite, caller, signature, body: hash, log }))
    }

    /// The last part, with the same request and the checked log. The identity can be here by now, if the
    /// device tried again meanwhile.
    pub fn finish_registration(&mut self, new: &NewIdentity, log: &IdentityLog, path: &str, now: u64) -> Result<Session, Refusal> {
        if let Some(known) = self.store.log(new.caller.identity)? {
            return self.check_with(&known, &new.caller, &new.signature, "POST", path, new.body, now);
        }
        let request = Request { relay: &self.address, method: "POST", path, body: new.body };
        signed_by_active(log, new.caller.device, &request_to_sign(&request, &new.caller), &new.signature)?;
        is_timely(&new.caller, now)?;
        // Another request may have used the invite meanwhile.
        if !self.store.register(new.invite, now, log, recovery_hash(log))? {
            return Err(Refusal::BadInvite);
        }
        // Only now, so that "replayed" always tells an app that the relay has the identity.
        self.is_fresh(&new.caller, now)?;
        Ok(Session { identity: new.caller.identity, device: new.caller.device })
    }

    /// `GET /v2/identities/{id}/log?from=`. Entries from this position on, as many as fit.
    pub fn log_from(&self, session: &Session, from: u64) -> Result<Vec<u8>, Refusal> {
        let log = self.log_of(session)?;
        run(&log, from)
    }

    /// `GET /v2/recovery/{hash}?from=`. The same for someone who has only the recovery key. It has to
    /// sign, as every device that was ever removed knows the hash.
    pub fn recover(&self, recovery: [u8; 32], from: u64, proof: &[u8], now: u64) -> Result<Vec<u8>, Refusal> {
        let (time, signature) = decode_recovery(proof).map_err(|_| Refusal::Malformed)?;
        let identity = self.store.identity_with(recovery)?.ok_or(Refusal::NotFound)?;
        let log = self.store.log(identity)?.ok_or(Refusal::NotFound)?;
        if !is_signed_by(&log.recovery().signing_key, &recovery_to_sign(&self.address, &recovery, from, time), &signature) {
            return Err(Refusal::Unauthorized);
        }
        if time.abs_diff(now) > CLOCK_SECONDS {
            return Err(Refusal::WrongTime);
        }
        run(&log, from)
    }

    /// Whether log entries for this identity are worth reading.
    pub fn has_identity(&self, identity: EntryHash) -> Result<(), Refusal> {
        self.known_log(identity).map(drop)
    }

    /// The log that's here.
    pub fn known_log(&self, identity: EntryHash) -> Result<Arc<IdentityLog>, Refusal> {
        self.store.log(identity)?.ok_or(Refusal::NotFound)
    }

    /// `POST /v2/identities/{id}/log`. Anyone may bring entries, as their signatures speak for
    /// themselves. Returns whether there was anything new. `Conflict` means that the relay has
    /// something that the sender lacks.
    pub fn add_entries(&mut self, identity: EntryHash, body: &[u8]) -> Result<bool, Refusal> {
        let ours = self.known_log(identity)?;
        let Some(theirs) = check_entries(&ours, body)? else { return Ok(false) };
        merge_entries(&ours, &theirs)?.map_or(Ok(false), |merged| self.replace_log(&ours, &merged))
    }

    /// The last part of [`Relay::add_entries`], after [`check_entries`] and [`merge_entries`]. Returns whether
    /// the log here was still this one. Otherwise nothing happens, and both have to be done again.
    pub fn replace_log(&mut self, ours: &Arc<IdentityLog>, merged: &IdentityLog) -> Result<bool, Refusal> {
        let identity = merged.id();
        let now = self.known_log(identity)?;
        // It's usually the same one in memory, which takes no time to see.
        if !Arc::ptr_eq(&now, ours) && now.entries() != ours.entries() {
            return Ok(false);
        }
        self.store.save_log(merged, recovery_hash(merged))?;
        for (id, _) in merged.devices().filter(|(_, record)| !record.active) {
            self.store.remove_prekeys(identity, *id)?;
            self.store.remove_push_token(identity, *id)?;
        }
        Ok(true)
    }

    /// `DELETE /v2/identities/{id}`. Deletes the caller's identity with everything about it. No word of it
    /// stays, so whoever asks afterwards, its devices and people too, hears what a stranger hears. Only the
    /// requests of the last minutes are remembered, so that nobody can repeat this one if the identity
    /// comes back.
    ///
    /// The admin key signs it, as whoever holds an unlocked device can use the other keys. Like changes to
    /// the identity, it needs a device without restrictions.
    pub fn delete_identity(&mut self, identity: EntryHash, proof: &[u8], now: u64) -> Result<Deleted, Refusal> {
        let (caller, signature) = decode_caller(proof).map_err(|_| Refusal::Malformed)?;
        if caller.identity != identity {
            return Err(Refusal::Malformed);
        }
        let log = self.store.log(identity)?.ok_or(Refusal::Unauthorized)?;
        let device = confirmed_by_owner(&log, caller.device, &deletion_to_sign(&self.address, &caller), &signature)?;
        self.is_fresh(&caller, now)?;
        if device.policy.is_restricted() {
            return Err(Refusal::Forbidden);
        }
        let open = self.store.open_transfers()?.iter().filter(|transfer| transfer.preamble.recipient == identity).count() as u64;
        for transfer in self.store.remove_identity(identity)? {
            self.uploads.remove(&transfer);
            // It's gone whatever happens now. The adapters tell the operator, and the next start deletes
            // parts that nothing is known about.
            let _ = self.parts.remove(transfer);
        }
        let _ = self.store.overwrite_removed();
        Ok(Deleted { devices: log.devices().map(|(id, _)| *id).collect(), open })
    }

    /// `PUT /v2/devices/{id}/prekeys`. Keeps a batch that the caller made for another of its
    /// owner's devices.
    pub fn publish_prekeys(&mut self, session: &Session, body: &[u8]) -> Result<(), Refusal> {
        let log = self.log_of(session)?;
        let (bytes, signature) = decode_signed_prekeys(body).map_err(|_| Refusal::Malformed)?;
        let batch = decode_prekeys(bytes).map_err(|_| Refusal::Malformed)?;
        signed_by_active(&log, batch.device, &prekeys_to_sign(bytes), &signature)?;
        if batch.device != session.device || batch.sender == batch.device || log.active(&batch.sender).is_none() {
            return Err(Refusal::Forbidden);
        }
        let kind = if batch.is_fallback { PrekeyKind::Fallback } else { PrekeyKind::OneTime };
        let prekeys = Prekeys { signed: body.into(), time: batch.time, keys: batch.keys.len() as u64, fetched: false };
        let whose = PrekeysOf { identity: session.identity, from: batch.device, sender: batch.sender, kind };
        Ok(self.store.save_prekeys(&whose, &prekeys)?)
    }

    /// `GET /v2/devices/{id}/prekeys`. The signed batches that the device made for the caller. They
    /// stay until newer ones come, in case this answer is lost, so the caller must tell by their
    /// time which it had before.
    pub fn fetch_prekeys(&mut self, session: &Session, from: DeviceId) -> Result<Vec<Vec<u8>>, Refusal> {
        if self.log_of(session)?.active(&from).is_none() {
            return Err(Refusal::NotFound);
        }
        let mut batches = Vec::new();
        for kind in [PrekeyKind::OneTime, PrekeyKind::Fallback] {
            let whose = PrekeysOf { identity: session.identity, from, sender: session.device, kind };
            let Some(mut prekeys) = self.store.prekeys(&whose)? else {
                continue;
            };
            if !prekeys.fetched {
                prekeys.fetched = true;
                self.store.save_prekeys(&whose, &prekeys)?;
            }
            batches.push(prekeys.signed);
        }
        Ok(batches)
    }

    /// What each other device could still pick up of the caller's prekeys.
    pub(crate) fn published(&self, session: &Session, log: &IdentityLog) -> Result<Vec<(DeviceId, PrekeysLeft)>, Refusal> {
        let others = log.devices().filter(|(id, record)| record.active && **id != session.device);
        others
            .map(|(id, _)| {
                let of = |kind| PrekeysOf { identity: session.identity, from: session.device, sender: *id, kind };
                let one_time = self.store.prekeys(&of(PrekeyKind::OneTime))?.filter(|p| !p.fetched).map_or(0, |p| p.keys);
                let fallback = self.store.prekeys(&of(PrekeyKind::Fallback))?.map(|p| p.time);
                Ok((*id, PrekeysLeft { one_time, fallback }))
            })
            .collect()
    }
}

/// The newest entry.
pub(crate) fn head(log: &IdentityLog) -> LogHead {
    LogHead { sequence: log.entries().len().saturating_sub(1) as u64, hash: log.head() }
}

/// What a log is found by when every device is lost. Someone who knows the hash can't make the
/// recovery key from it.
fn recovery_hash(log: &IdentityLog) -> [u8; 32] {
    Sha256::digest(log.recovery().signing_key.as_bytes()).into()
}

fn run(log: &IdentityLog, from: u64) -> Result<Vec<u8>, Refusal> {
    let rest = usize::try_from(from).ok().and_then(|from| log.entries().get(from..)).ok_or(Refusal::NotFound)?;
    let mut size = 0;
    let fits = rest.iter().take_while(|entry| {
        size += encode_entry(entry).len();
        size <= RUN_BYTES
    });
    let entries: Vec<_> = fits.cloned().collect();
    Ok(encode_log_entries(&LogEntries { first: from, is_last: entries.len() == rest.len(), entries }))
}
