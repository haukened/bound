//! Bringing two of an owner's devices to the same log.
//!
//! Both sides send their head. Each then answers the other's with the entries that may be missing
//! there: what follows that head, or everything if it's unknown here. What the recovery key settled is
//! always sent, as the head doesn't cover signatures. So both end up with
//! everything either knew, and settle it by the log's own rules.
use alloc::{vec, vec::Vec};

use bound_domain::{Change, DeviceId, Entry, IdentityLog, MergeOutcome};
use bound_wire::{LogEntries, LogHead, MAX_LOG_ENTRIES, decode_log_entries, decode_log_head, encode_entry, encode_log_entries, encode_log_head};

use crate::{Failed, secrets::sealed_secrets};

/// The most entry bytes in one message, which leaves plenty of room below the 1 MiB limit.
const RUN_BYTES: usize = 256 * 1024;

/// What to do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStep {
    /// Send this as a `log_head` message.
    SendHead(Vec<u8>),
    /// Send this as a `log_entries` message.
    SendEntries(Vec<u8>),
    /// Open these new owner secrets with this device's agreement key, save them and then the log
    /// from [`LogSync::log`], and call [`LogSync::saved`]. There may be no new secrets.
    Save {
        /// Each secret's number, and the HPKE message that holds it.
        sealed_secrets: Vec<(usize, Vec<u8>)>,
    },
    /// Both devices have said everything.
    Synced(Synced),
    /// The other device has saved the same log as this one.
    OtherIsCurrent,
}

/// How syncing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Synced {
    /// Both devices are in the identity. Transfers can start.
    Ready,
    /// The other device isn't in the identity. Close the connection.
    OtherRemoved,
    /// This device was removed from the identity. Close the connection.
    ThisRemoved,
    /// The logs disagree, and only the recovery key can settle it. Neither changed. Pause sending.
    Conflict,
}

/// One comparison with another device, whose key TLS has already checked.
pub struct LogSync {
    log: IdentityLog,
    me: DeviceId,
    other: DeviceId,
    other_head: Option<LogHead>,
    /// The entries that arrived so far, and the sequence number of the first.
    arrived: Option<(usize, Vec<Entry>)>,
    /// The other side's log and what merging it did, once all of it has arrived.
    merged: Option<MergeOutcome>,
    theirs: Option<IdentityLog>,
    done: bool,
}

impl LogSync {
    /// Starts comparing, given this device's log.
    pub fn new(log: IdentityLog, me: DeviceId, other: DeviceId) -> (Self, Vec<SyncStep>) {
        let sync = Self { log, me, other, other_head: None, arrived: None, merged: None, theirs: None, done: false };
        let first = sync.head();
        (sync, vec![first])
    }

    /// This device's log, including what was merged.
    pub fn log(&self) -> &IdentityLog {
        &self.log
    }

    /// The other side of a [`Synced::Conflict`].
    pub fn conflicting(&self) -> Option<&IdentityLog> {
        self.theirs.as_ref().filter(|_| self.merged == Some(MergeOutcome::Conflict))
    }

    /// A `log_head` message arrived.
    pub fn receive_head(&mut self, bytes: &[u8]) -> Result<Vec<SyncStep>, Failed> {
        let head = decode_log_head(bytes).map_err(|_| Failed)?;
        if self.other_head.replace(head).is_none() {
            return Ok(missing_after(&self.log, Some(self.other), Some(head), RUN_BYTES)
                .into_iter()
                .map(|run| SyncStep::SendEntries(encode_log_entries(&run)))
                .collect());
        }
        // Later ones say that the other device has saved something.
        if self.done && self.is_current(head) { Ok(vec![SyncStep::OtherIsCurrent]) } else { Ok(Vec::new()) }
    }

    /// A `log_entries` message arrived.
    pub fn receive_entries(&mut self, bytes: &[u8]) -> Result<Vec<SyncStep>, Failed> {
        let run = decode_log_entries(bytes).map_err(|_| Failed)?;
        let run_first = usize::try_from(run.first).map_err(|_| Failed)?;
        if self.merged.is_some() || self.other_head.is_none() {
            return Err(Failed);
        }
        let (first, entries) = self.arrived.get_or_insert((run_first, Vec::new()));
        if run_first != *first + entries.len() || run_first + run.entries.len() > MAX_LOG_ENTRIES {
            return Err(Failed);
        }
        entries.extend(run.entries);
        if !run.is_last {
            return Ok(Vec::new());
        }
        let (first, entries) = self.arrived.take().ok_or(Failed)?;
        let before = self.log.entries().get(..first).ok_or(Failed)?;
        let theirs = IdentityLog::from_entries(before.iter().cloned().chain(entries)).map_err(|_| Failed)?;

        let shared = self.log.entries().iter().zip(theirs.entries()).take_while(|(a, b)| a.hash() == b.hash()).count();
        let outcome = self.log.merge(&theirs);
        self.merged = Some(outcome);
        self.theirs = Some(theirs);
        match outcome {
            MergeOutcome::DifferentIdentity => Err(Failed),
            MergeOutcome::Unchanged | MergeOutcome::KeptOurs | MergeOutcome::Conflict => Ok(self.finish()),
            MergeOutcome::Extended | MergeOutcome::Replaced => {
                // After a replacement, secrets from the entries that were overruled don't count.
                Ok(vec![SyncStep::Save { sealed_secrets: sealed_secrets(&self.log, self.me, self.log.secret_number(shared)).map_err(|_| Failed)? }])
            }
        }
    }

    /// The step [`SyncStep::Save`] is done.
    pub fn saved(&mut self) -> Vec<SyncStep> {
        let mut steps = vec![self.head()];
        steps.extend(self.finish());
        steps
    }

    fn finish(&mut self) -> Vec<SyncStep> {
        self.done = true;
        let result = if self.log.active(&self.me).is_none() {
            Synced::ThisRemoved
        } else if self.log.active(&self.other).is_none() {
            Synced::OtherRemoved
        } else if self.merged == Some(MergeOutcome::Conflict) {
            Synced::Conflict
        } else {
            Synced::Ready
        };
        let current = result == Synced::Ready && self.other_head.is_some_and(|head| self.is_current(head));
        [Some(SyncStep::Synced(result)), current.then_some(SyncStep::OtherIsCurrent)].into_iter().flatten().collect()
    }

    fn head(&self) -> SyncStep {
        let sequence = self.log.entries().len().saturating_sub(1) as u64;
        SyncStep::SendHead(encode_log_head(&LogHead { sequence, hash: self.log.head() }))
    }

    fn is_current(&self, head: LogHead) -> bool {
        head.hash == self.log.head()
    }
}

/// What `other` may lack, given its newest entry, in runs of at most this many entry bytes, or of one
/// entry. Always ends with a run marked last, even if it's empty. A relay is no device, so it gets
/// everything.
pub(crate) fn missing_after(log: &IdentityLog, other: Option<DeviceId>, head: Option<LogHead>, most: usize) -> Vec<LogEntries> {
    // A removed device learns that it was, and nothing that came later.
    let removal = |entry: &Entry| matches!(&entry.content().change, Change::Revoke { device, .. } if Some(*device) == other);
    let entries = log.entries();
    // A device that was removed can come back under a new name. A stranger gets nothing. If it's one
    // that was only just added elsewhere, its own log says so.
    if other.is_some_and(|other| log.devices().all(|(id, _)| *id != other)) {
        return vec![LogEntries { first: 1, is_last: true, entries: Vec::new() }];
    }
    let end = entries.iter().position(removal).map_or(entries.len(), |at| at + 1);
    let known = head.and_then(|head| {
        let at = usize::try_from(head.sequence).ok()?;
        entries.get(at).is_some_and(|e| e.hash() == head.hash).then_some(at)
    });
    // A head doesn't tell whether the other device knows what the recovery key settled.
    let settled = entries.iter().rposition(Entry::overrules).unwrap_or(end);
    let start = known.map_or(0, |at| (at + 1).min(settled).min(end));

    let mut runs = vec![LogEntries { first: start as u64, is_last: false, entries: Vec::new() }];
    let mut size = 0;
    for (at, entry) in entries.iter().enumerate().take(end).skip(start) {
        let length = encode_entry(entry).len();
        if size > 0 && size + length > most {
            runs.push(LogEntries { first: at as u64, is_last: false, entries: Vec::new() });
            size = 0;
        }
        size += length;
        if let Some(run) = runs.last_mut() {
            run.entries.push(entry.clone());
        }
    }
    if let Some(run) = runs.last_mut() {
        run.is_last = true;
    }
    runs
}
