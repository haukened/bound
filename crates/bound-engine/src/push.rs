//! Has the owner's relay tell a phone about files while Bound is closed, through Google. Only the app talks to Google,
//! and only once `Shown::push` says so. `PushRecord.swift` and `RelayLink.swift` have the same rules for Apple.
use bound_ffi::*;

use crate::{
    failure::Done,
    shown::{PushState, Reach, RelayState, Stage},
    vault::now,
    work::Work,
};

/// A relay forgets an ID after 90 days, and after it was restored from a backup. The protocol asks for a new one every
/// 30 days, and Bound may not run each day.
const LONGEST: u64 = 7 * 24 * 60 * 60;

/// Which relay may have which ID of this phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub relay: String,
    pub id: String,
    /// When the relay last said that it has it, in seconds since 1970. 0 if it never did.
    pub since: u64,
}

#[derive(Default)]
pub struct Pushing {
    /// What the app said last. It never does on a PC.
    reach: Option<Reach>,
    record: Option<Record>,
    /// Whether the relay can do it, once it has said so on this connection.
    is_possible: Option<bool>,
    /// The relay was asked something about this, and hasn't answered.
    is_asking: bool,
}

impl Pushing {
    /// The connection to the relay ended. The next one may be to another, or to a newer version.
    pub fn forget_relay(&mut self) {
        (self.is_possible, self.is_asking) = (None, false);
    }

    /// The ID that Google has for this phone now, if that's known.
    fn id(&self) -> Option<&String> {
        if let Some(Reach::At { id }) = &self.reach { Some(id) } else { None }
    }
}

impl Work {
    /// The app says whether and how the relay can reach this phone.
    pub fn set_reach(&mut self, reach: Reach) {
        if self.push.reach.replace(reach).is_none() {
            self.push.record = self.vault.push_record();
        }
        self.note(Self::update_push);
    }

    /// Whether the relay should have an ID for this phone. `None` if that isn't known yet.
    fn wants_push(&self) -> Option<bool> {
        let reach = self.push.reach.as_ref()?;
        match self.stage {
            Stage::New | Stage::Removed => Some(false),
            Stage::Ready => {
                let has_relay = self.relay.address.is_some() && self.relay.state != RelayState::TurnedOff;
                Some(has_relay && *reach != Reach::Never && self.notifies())
            }
            Stage::Loading | Stage::Failed => None,
        }
    }

    /// What this relay may have.
    fn push_record(&self) -> Option<&Record> {
        self.push.record.as_ref().filter(|record| self.relay.address.as_ref() == Some(&record.relay))
    }

    /// What the app has to do about it.
    pub fn shown_push(&self) -> PushState {
        let is_told = || self.push_record().is_some_and(|record| record.since > 0 && self.push.id().is_none_or(|id| *id == record.id));
        match (self.wants_push(), self.push.is_possible) {
            (None, _) => PushState::Unknown,
            (Some(false), _) | (_, Some(false)) => PushState::Off,
            _ if is_told() => PushState::On,
            (_, Some(true)) => PushState::Wanted,
            (_, None) => PushState::Unknown,
        }
    }

    /// The relay can be asked now, or something else changed. Tells it how to reach this phone, or to forget that.
    pub fn update_push(&mut self) -> Done {
        let (Some(link), Some(relay)) = (self.online_relay().filter(|_| !self.push.is_asking), self.relay.address.clone()) else { return Ok(()) };
        let record = self.push_record().cloned();
        match (self.wants_push(), self.push.id().cloned()) {
            (Some(true), Some(id)) => {
                let is_fresh = |record: &Record| record.id == id && now().abs_diff(record.since) < LONGEST;
                if record.as_ref().is_some_and(is_fresh) || self.push.is_possible == Some(false) {
                    return Ok(());
                }
                // The relay may get it, and the answer get lost.
                if record.is_none_or(|record| record.id != id) {
                    self.keep_push_record(Some(Record { relay, id: id.clone(), since: 0 }))?;
                }
                self.push.is_asking = true;
                self.ask_link(link, move |connection| connection.save_push_id(&id).unwrap_or_default());
            }
            // Google is only asked for an ID if the relay can use one. Deleting tells that too. An ID that the relay never
            // confirmed counts for nothing, as Bound may have ended before the answer came.
            (Some(true), None) if record.as_ref().is_none_or(|record| record.since == 0) && self.push.is_possible.is_none() => {
                self.delete_push_id(link)
            }
            (Some(false), _) if record.is_some() => self.delete_push_id(link),
            _ => {}
        }
        Ok(())
    }

    fn delete_push_id(&mut self, link: u64) {
        self.push.is_asking = true;
        self.ask_link(link, RelayConnection::delete_push_id);
    }

    /// The relay has answered.
    pub fn push_answered(&mut self, step: &RelayStep) -> Done {
        let (said, is_saved) = match step {
            RelayStep::PushTokenSaved => ("Push is on", true),
            RelayStep::NoPush => ("Relay has no push", false),
            _ => ("Push is off", false),
        };
        self.log.add("relay", said, &[]);
        (self.push.is_asking, self.push.is_possible) = (false, Some(*step != RelayStep::NoPush));
        let record = self.push_record().cloned().filter(|_| is_saved);
        self.keep_push_record(record.map(|record| Record { since: now(), ..record }))?;
        // The owner may have decided otherwise meanwhile, or Google has another ID.
        self.update_push()
    }

    /// Reads it again, as the connection is a new one.
    pub fn begin_push(&mut self) -> Done {
        if self.push.reach.is_some() {
            self.push.record = self.vault.push_record();
        }
        self.update_push()
    }

    /// The relay doesn't know the owner any more, so it has no ID either.
    pub fn forget_push_at(&mut self, relay: &str) -> Done {
        if self.vault.push_record().is_some_and(|record| record.relay == relay) {
            self.keep_push_record(None)?;
        }
        Ok(())
    }

    fn keep_push_record(&mut self, record: Option<Record>) -> Done {
        self.vault.keep_push_record(record.as_ref())?;
        self.push.record = record;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
