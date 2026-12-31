//! What's known of another person's log, which may turn out to have two histories.
use alloc::{vec, vec::Vec};
use core::cmp::{Ordering, Reverse};

use crate::{Entry, EntryHash, IdentityLog, MergeOutcome};

/// Two are enough to know that something is wrong. More would let one person fill the list.
const MAX_HISTORIES: usize = 2;

/// Another person's log, or two copies that contradict each other. While there are two, nothing is
/// sent to that person or accepted from them.
///
/// Unlike with the owner's own log, both copies are kept, so that all of the owner's devices come to
/// know about the conflict and end up with the same, in whatever order they hear of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Histories(Vec<IdentityLog>);

impl Histories {
    /// Nothing is known, as when a log is too large to be passed on.
    pub const NONE: Self = Self(Vec::new());

    /// The only one that's known.
    pub fn one(log: IdentityLog) -> Self {
        Self(vec![log])
    }

    /// What another device kept. `None` if that isn't what merging these would give.
    pub fn from_kept(logs: Vec<IdentityLog>) -> Option<Self> {
        let is_one_identity = logs.windows(2).all(|pair| matches!(pair, [a, b] if a.id() == b.id()));
        (logs.len() <= MAX_HISTORIES && is_one_identity && joined(logs.clone()) == logs).then_some(Self(logs))
    }

    /// Every copy, in a fixed order.
    pub fn logs(&self) -> &[IdentityLog] {
        &self.0
    }

    /// The person's log, unless there's none or two that disagree.
    pub fn settled(&self) -> Option<&IdentityLog> {
        match self.0.as_slice() {
            [log] => Some(log),
            _ => None,
        }
    }

    /// Whether there are two that disagree.
    pub fn disagree(&self) -> bool {
        self.0.len() > 1
    }

    /// Whose log it is.
    pub fn identity(&self) -> Option<EntryHash> {
        self.0.first().map(IdentityLog::id)
    }

    /// Takes in a copy from the person, following the rules for logs. Returns whether it's the same
    /// person's.
    pub fn learn(&mut self, log: &IdentityLog) -> bool {
        if let [known] = self.0.as_mut_slice() {
            match known.merge(log) {
                MergeOutcome::DifferentIdentity => return false,
                MergeOutcome::Conflict => {}
                // This also covers a replaced recovery key, which is final here once it's known.
                _ => return true,
            }
        }
        if self.identity().is_some_and(|id| id != log.id()) {
            return false;
        }
        self.0.push(log.clone());
        self.0 = joined(core::mem::take(&mut self.0));
        true
    }

    /// Takes in what another of the owner's devices has. The order never matters. Ignores another
    /// person's.
    pub fn merge(&mut self, other: &Self) {
        if self.identity().is_none_or(|id| other.identity().is_none_or(|other| id == other)) {
            self.0.extend_from_slice(&other.0);
            self.0 = joined(core::mem::take(&mut self.0));
        }
    }

    /// The same for what's from before the owner removed and added this person. That settled which history is
    /// theirs, so only what continues or overrules it still counts.
    pub(crate) fn merge_earlier(&mut self, other: &Self) {
        let counts = |log: &&IdentityLog| self.0.is_empty() || self.0.iter().any(|ours| outranks(log, ours));
        let counting = Self(other.0.iter().filter(counts).cloned().collect());
        self.merge(&counting);
    }
}

/// Drops every copy that another one continues or overrules.
fn joined(mut logs: Vec<IdentityLog>) -> Vec<IdentityLog> {
    for at in 0..logs.len() {
        let mut log = logs.remove(at);
        logs.iter().for_each(|other| log.agree_on_signatures(other));
        logs.insert(at, log);
    }
    let mut kept: Vec<IdentityLog> = Vec::new();
    for log in &logs {
        if !kept.contains(log) && !logs.iter().any(|other| outranks(other, log)) {
            kept.push(log.clone());
        }
    }
    // By where they part, so that a log doesn't change places when it grows.
    kept.sort_by_key(|log| Reverse(log.entries().iter().map(Entry::hash).collect::<Vec<_>>()));
    kept.truncate(MAX_HISTORIES);
    kept
}

/// Whether one copy continues the other, or the recovery key signed what it has instead of the
/// other's entries. Then the other says nothing that still counts.
fn outranks(one: &IdentityLog, other: &IdentityLog) -> bool {
    let shared = one.shared_with(other);
    let [ours, theirs] = [one, other].map(|log| log.entries().get(shared..).unwrap_or_default());
    match (ours.first(), theirs.len().cmp(&0)) {
        (None, _) => false,
        (Some(_), Ordering::Equal) => true,
        (Some(first), _) => first.is_recovery_signed() && !theirs.iter().any(Entry::is_recovery_signed),
    }
}
