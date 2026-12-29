//! What a device says to its owner's relay.
use alloc::{format, string::String, vec::Vec};

use bound_domain::{Entry, IdentityLog, MergeOutcome, OwnerSecret, DeviceId, Signature};
use bound_wire::{
    Caller, Invite, LogEntries, LogHead, MAX_LOG_ENTRIES, Request, decode_log_entries, encode_caller, encode_log, encode_log_entries,
    encode_registration, request_to_sign, write_header,
};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{
    channel::Refused,
    pairing::random,
    secrets::{open_relay, sealed_secrets},
    sync::missing_after,
};

/// A request before this device has signed it.
pub struct RelayRequest {
    /// The relay's address, without a slash at the end.
    pub relay: String,
    /// The HTTP method.
    pub method: &'static str,
    /// The path and query. Send exactly these, as they're signed.
    pub path: String,
    /// The body, which can be empty.
    pub body: Vec<u8>,
    caller: Caller,
}

impl RelayRequest {
    /// A request by this device. `now` is in seconds since 1970.
    pub fn new(
        relay: &str,
        log: &IdentityLog,
        me: DeviceId,
        (method, path, body): (&'static str, String, Vec<u8>),
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Self {
        Self { relay: relay.into(), method, path, body, caller: Caller { identity: log.id(), device: me, time: now, nonce: random(rng) } }
    }

    /// Asks a relay to let this identity in, given the invite.
    pub fn registration(invite: &Invite, log: &IdentityLog, me: DeviceId, now: u64, rng: &mut impl CryptoRng) -> Self {
        let body = encode_registration(&invite.code, &encode_log(log.entries()));
        Self::new(&invite.relay, log, me, ("POST", "/v1/identities".into(), body), now, rng)
    }

    /// What this device's signing key must sign.
    pub fn to_sign(&self) -> Vec<u8> {
        let request = Request { relay: &self.relay, method: self.method, path: &self.path, body: Sha256::digest(&self.body).into() };
        request_to_sign(&request, &self.caller)
    }

    /// The value of the header `Bound-Request`.
    pub fn header(&self, signature: &Signature) -> String {
        write_header(&encode_caller(&self.caller, signature))
    }
}

/// The path of an identity's log at a relay.
pub fn log_path(log: &IdentityLog) -> String {
    let id: String = log.id().0.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("/v1/identities/{id}/log")
}

/// The address of the relay in use, or `None` if there's none or this device can't read it.
pub fn relay_address(log: &IdentityLog, secrets: &[OwnerSecret]) -> Option<String> {
    let sealed = log.sealed_relay()?;
    // Only the right secret opens it, so trying them all needs no order.
    let details = secrets.iter().rev().find_map(|secret| open_relay(secret, sealed).ok())?;
    String::from_utf8(details).ok()
}

/// How this device's log compares to the relay's, going by the relay's newest entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogAtRelay {
    /// It's the same.
    Same,
    /// The relay lacks entries. Send it these, one after the other.
    Behind(Vec<Vec<u8>>),
    /// The relay has something that's unknown here. Fetch its log.
    Different,
}

/// Compares the logs. The newest entry doesn't tell whether the relay knows what the recovery key
/// settled, so with `resend` that's sent again.
pub fn compare_with_relay(log: &IdentityLog, theirs: LogHead, resend: bool) -> LogAtRelay {
    let at = usize::try_from(theirs.sequence).ok();
    if at.and_then(|at| log.entries().get(at)).is_none_or(|entry| entry.hash() != theirs.hash) {
        return LogAtRelay::Different;
    }
    if theirs.hash == log.head() && !(resend && log.entries().iter().any(Entry::overrules)) {
        return LogAtRelay::Same;
    }
    LogAtRelay::Behind(whole_log(log, Some(theirs)))
}

/// The entries that may be missing at a relay with this head, or all of them, in messages.
pub fn whole_log(log: &IdentityLog, theirs: Option<LogHead>) -> Vec<Vec<u8>> {
    let runs = missing_after(log, None, theirs);
    runs.iter().filter(|run| !run.entries.is_empty()).map(encode_log_entries).collect()
}

/// A log that's arriving from a relay, in one or more answers.
#[derive(Default)]
pub struct LogFromRelay(Vec<Entry>);

/// What came of merging a relay's log with this device's.
pub struct MergedLog {
    /// How they compared.
    pub outcome: MergeOutcome,
    /// This device's log, with whatever was new.
    pub log: IdentityLog,
    /// The relay's.
    pub theirs: IdentityLog,
    /// New owner secrets for this device: open these and save them before the log.
    pub sealed_secrets: Vec<(usize, Vec<u8>)>,
}

impl LogFromRelay {
    /// The position to ask for next.
    pub fn next(&self) -> usize {
        self.0.len()
    }

    /// Takes an answer. Returns whether it was the last.
    pub fn add(&mut self, answer: &[u8]) -> Result<bool, Refused> {
        let LogEntries { first, is_last, entries } = decode_log_entries(answer).map_err(|_| Refused)?;
        let fits = first == self.0.len() as u64 && self.0.len() + entries.len() <= MAX_LOG_ENTRIES;
        // An empty one that isn't the last would go on forever.
        if !fits || entries.is_empty() && !is_last {
            return Err(Refused);
        }
        self.0.extend(entries);
        Ok(is_last)
    }

    /// Checks every entry, and merges by the log's own rules. The relay can hold entries back, but
    /// can't make any up.
    pub fn merge(self, ours: &IdentityLog, me: DeviceId) -> Result<MergedLog, Refused> {
        let theirs = IdentityLog::from_entries(self.0).map_err(|_| Refused)?;
        let (shared, mut log) = (ours.shared_with(&theirs), ours.clone());
        let outcome = log.merge(&theirs);
        let sealed_secrets = match outcome {
            MergeOutcome::DifferentIdentity => return Err(Refused),
            // After a replacement, secrets from the entries that were overruled don't count.
            MergeOutcome::Extended | MergeOutcome::Replaced => sealed_secrets(&log, me, log.secret_number(shared))?,
            MergeOutcome::Unchanged | MergeOutcome::KeptOurs | MergeOutcome::Conflict => Vec::new(),
        };
        Ok(MergedLog { outcome, log, theirs, sealed_secrets })
    }
}
