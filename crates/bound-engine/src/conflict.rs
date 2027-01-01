//! Two of the owner's devices made changes while apart, and the owner chooses which to keep. `ConflictView.swift`
//! has the same words.
use bound_ffi::*;

use crate::{
    failure::Failure,
    shown::{Dated, Problem, ShownConflict, ShownListChange, ShownVersion},
    work::Work,
};

impl Work {
    /// Chooses a version of the device list, given the recovery words.
    pub fn settle(&mut self, keep_this: bool, words: &str) {
        self.attempt("Not settled", |work| {
            match work.vault.settle(keep_this, words) {
                Err(Failure::Bound(BoundError::WrongWords)) => work.problem = Some(Problem::new("Wrong words")),
                settled => {
                    work.is_outdated = true;
                    settled?;
                }
            }
            Ok(())
        });
    }

    /// Whether only setting up this device again helps. That's so if the recovery key confirmed both versions.
    pub fn is_in_conflict_for_good(&self) -> bool {
        let conflict = self.identity.as_ref().and_then(|identity| identity.conflict());
        conflict.is_some_and(|conflict| !conflict.this_device.can_keep && !conflict.other.can_keep)
    }
}

/// `device` is what the owner calls this one, such as "PC".
pub fn shown(conflict: Conflict, device: &str) -> ShownConflict {
    let note = match (conflict.this_device.can_keep, conflict.other.can_keep) {
        (false, false) => Some("Both were confirmed with your recovery key. Set up one of these devices again."),
        (true, true) => None,
        _ => Some("Only the version with the newest recovery key can be kept."),
    };
    ShownConflict { this_device: version(conflict.this_device, device), other: version(conflict.other, device), note: note.map(Into::into) }
}

fn version(version: ListVersion, device: &str) -> ShownVersion {
    ShownVersion { changes: version.changes.into_iter().map(|one| change(one, device)).collect(), can_keep: version.can_keep }
}

fn change(change: ListChange, this: &str) -> ShownListChange {
    let device = change.device.as_deref().unwrap_or("a device");
    let title = match change.kind {
        ListChangeKind::Added => format!("Added {device}"),
        ListChangeKind::Removed => format!("Removed {device}"),
        ListChangeKind::PolicyChanged => format!("Limited {device}"),
        ListChangeKind::RecoveryKeyReplaced => "Replaced recovery key".into(),
        ListChangeKind::RelayChanged => "Changed relay".into(),
    };
    let by = match change.by {
        ListChangeAuthor::ThisDevice => format!("On this {this}"),
        ListChangeAuthor::Other { name } => format!("On {}", name.as_deref().unwrap_or("another device")),
        ListChangeAuthor::RecoveryKey => "With recovery key".into(),
    };
    ShownListChange { title, origin: Dated { text: by, time: change.time } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_can_be_kept() {
        let version = |can_keep| ListVersion { changes: vec![], can_keep };
        let note = |this, other| shown(Conflict { this_device: version(this), other: version(other) }, "PC").note;
        assert_eq!(note(true, true), None);
        assert_eq!(note(true, false), note(false, true));
        assert!(note(false, false).is_some_and(|note| note.starts_with("Both were confirmed")));
    }

    #[test]
    fn says_who_changed_what() {
        let by = ListChangeAuthor::Other { name: None };
        let shown = change(ListChange { kind: ListChangeKind::PolicyChanged, device: Some("My Mac".into()), by, time: 7 }, "PC");
        assert_eq!((shown.title.as_str(), shown.origin), ("Limited My Mac", Dated { text: "On another device".into(), time: 7 }));
        let here = change(ListChange { kind: ListChangeKind::RelayChanged, device: None, by: ListChangeAuthor::ThisDevice, time: 7 }, "phone");
        assert_eq!(here.origin.text, "On this phone");
    }
}
