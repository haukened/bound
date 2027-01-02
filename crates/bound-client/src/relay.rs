//! What a device says to its owner's relay.
use alloc::{format, string::String, vec::Vec};

use bound_domain::{DeviceId, Entry, IdentityLog, MergeOutcome, OwnerSecret, Signature, TransferId};
use bound_wire::{
    Caller, Fetch, Invite, LogEntries, LogHead, MAX_LOG_ENTRIES, Offer, Request, UploadPart, decode_log_entries, deletion_to_sign, encode_caller,
    encode_fetch, encode_log, encode_log_entries, encode_recovery, encode_registration, encode_upload_part, fetch_to_sign, is_relay_address,
    part_to_sign, recovery_to_sign, request_to_sign, write_header,
};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{
    channel::Refused,
    pairing::random,
    recovery::RecoveryKey,
    secrets::{open_relay, sealed_secrets},
    sending::may_transfer,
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
        Self::new(&invite.relay, log, me, ("POST", "/v2/identities".into(), body), now, rng)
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

/// Asks a relay to delete the whole identity, before this device's admin key has signed that.
pub struct Deletion {
    /// The relay's address, without a slash at the end.
    pub relay: String,
    /// The path. The method is `DELETE`, without a body.
    pub path: String,
    caller: Caller,
}

impl Deletion {
    /// `now` is in seconds since 1970. The relay takes the request only within minutes of it.
    pub fn new(relay: &str, log: &IdentityLog, me: DeviceId, now: u64, rng: &mut impl CryptoRng) -> Self {
        let caller = Caller { identity: log.id(), device: me, time: now, nonce: random(rng) };
        Self { relay: relay.into(), path: format!("/v2/identities/{}", hex(&log.id().0)), caller }
    }

    /// What this device's admin key must sign, with the owner present.
    pub fn to_sign(&self) -> Vec<u8> {
        deletion_to_sign(&self.relay, &self.caller)
    }

    /// The value of the header `Bound-Request`.
    pub fn header(&self, signature: &Signature) -> String {
        write_header(&encode_caller(&self.caller, signature))
    }
}

/// One part of a transfer to upload, before this device has signed it. It names no relay and no
/// time, so it can be prepared long before.
pub struct PartToUpload(UploadPart);

impl PartToUpload {
    /// Part 0 is the encoded offer. The others are the encrypted file. `None` if there's no such part,
    /// or if it has another length.
    pub fn new(offer: &Offer, number: u64, bytes: u64, hash: [u8; 32]) -> Option<Self> {
        let part = UploadPart { preamble: offer.preamble.clone(), number, bytes, hash };
        part.fits().then_some(Self(part))
    }

    /// The path to put it at.
    pub fn path(&self) -> String {
        part_path(self.0.preamble.transfer, self.0.number)
    }

    /// What this device's signing key must sign.
    pub fn to_sign(&self) -> Vec<u8> {
        part_to_sign(&self.0)
    }

    /// The value of the header `Bound-Part`.
    pub fn header(&self, signature: &Signature) -> String {
        write_header(&encode_upload_part(&self.0, signature))
    }
}

/// The path of one part of a transfer at a relay.
fn part_path(id: TransferId, number: u64) -> String {
    format!("{}/parts/{number}", transfer_path(id))
}

/// One part of a transfer to download, before this device has signed it. It names the time until
/// which it's good, so it can be prepared long before.
pub struct PartToFetch {
    relay: String,
    fetch: Fetch,
}

impl PartToFetch {
    /// Parts of the encrypted file count from 1. `until` is when the claim lapses, in seconds since
    /// 1970.
    pub fn new(relay: &str, log: &IdentityLog, me: DeviceId, transfer: TransferId, part: u64, until: u64) -> Self {
        Self { relay: relay.into(), fetch: Fetch { identity: log.id(), device: me, transfer, part, until } }
    }

    /// The path to get it from.
    pub fn path(&self) -> String {
        part_path(self.fetch.transfer, self.fetch.part)
    }

    /// What this device's signing key must sign.
    pub fn to_sign(&self) -> Vec<u8> {
        fetch_to_sign(&self.relay, &self.fetch)
    }

    /// The value of the header `Bound-Fetch`.
    pub fn header(&self, signature: &Signature) -> String {
        write_header(&encode_fetch(&self.fetch, signature))
    }
}

/// The path of a transfer at a relay.
pub fn transfer_path(id: TransferId) -> String {
    format!("/v2/transfers/{}", hex(&id.0))
}

/// The path of the prekeys that a device made.
pub fn prekeys_path(device: DeviceId) -> String {
    format!("/v2/devices/{}/prekeys", hex(&device.0))
}

/// The path where a device leaves word how Apple can reach it.
pub fn push_path(device: DeviceId) -> String {
    format!("/v2/devices/{}/push", hex(&device.0))
}

/// The same through Google.
pub fn google_push_path(device: DeviceId) -> String {
    push_path(device) + "/google"
}

/// Whether this device may send to that one through the relay.
pub fn may_use_relay(log: &IdentityLog, me: DeviceId, to: DeviceId) -> bool {
    let may = |id| log.active(&id).is_some_and(|device| device.policy.may_use_relay);
    may_transfer(log, me, to).is_some() && may(me) && may(to)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The path of an identity's log at a relay.
pub fn log_path(log: &IdentityLog) -> String {
    format!("/v2/identities/{}/log", hex(&log.id().0))
}

/// How to ask a relay for the log of whoever has this recovery key, from this entry on: the path, and
/// the proof for the header. The hash in the path doesn't reveal the key.
pub fn recovery_request(recovery: &RecoveryKey, relay: &str, from: u64, time: u64) -> Result<(String, String), Refused> {
    let hash: [u8; 32] = Sha256::digest(recovery.public()?.signing_key.as_bytes()).into();
    let signature = recovery.sign(&recovery_to_sign(relay, &hash, from, time))?;
    Ok((format!("/v2/recovery/{}?from={from}", hex(&hash)), write_header(&encode_recovery(time, &signature))))
}

/// Reads an address that the owner typed, such as `relay.example`. Relays have only a host, with
/// a port if it's an unusual one. It never becomes anything but `https`.
pub fn read_relay_address(typed: &str) -> Option<String> {
    let typed = typed.trim().to_ascii_lowercase();
    let host = typed.strip_prefix("https://").unwrap_or(&typed).trim_end_matches('/');
    Some(format!("https://{host}")).filter(|address| is_relay_address(address))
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

/// The most entry bytes in one request. A relay has few places for bodies beyond 64 KiB, and the largest
/// entry, a removal that 32 others read, takes about 43 KB.
const RUN_BYTES: usize = 60 * 1024;

/// The entries that may be missing at a relay with this head, or all of them, in messages.
pub fn whole_log(log: &IdentityLog, theirs: Option<LogHead>) -> Vec<Vec<u8>> {
    let runs = missing_after(log, None, theirs, RUN_BYTES);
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

    /// Checks every entry. For a device that has no log of its own yet.
    pub fn into_log(self) -> Result<IdentityLog, Refused> {
        IdentityLog::from_entries(self.0).map_err(|_| Refused)
    }

    /// Checks every entry, and merges by the log's own rules. The relay can hold entries back, but
    /// can't make any up.
    pub fn merge(self, ours: &IdentityLog, me: DeviceId) -> Result<MergedLog, Refused> {
        let theirs = self.into_log()?;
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

#[cfg(test)]
mod tests {
    use super::read_relay_address;

    #[test]
    fn addresses_are_read_as_people_type_them() {
        for typed in ["relay.example", " Relay.example/\n", "HTTPS://relay.example"] {
            assert_eq!(read_relay_address(typed).as_deref(), Some("https://relay.example"));
        }
        assert_eq!(read_relay_address("[fd00::1]:8443").as_deref(), Some("https://[fd00::1]:8443"));
        for typed in ["", "https://", "http://relay.example", "relay.example/path", "me@relay.example", "relay example", "relay.example?x"] {
            assert_eq!(read_relay_address(typed), None, "{typed}");
        }
        assert_eq!(read_relay_address(&"a".repeat(1000)), None);
    }
}
