//! The owner's key on a phone, which the system can lose. Then the phone still receives files, but can't confirm changes.
use crate::{
    log::Detail,
    platform::OwnersKeyState,
    shown::{Problem, Stage},
    work::Work,
};

impl Work {
    /// Asks the safe how the owner's key is.
    pub fn look_at_owners_key(&mut self) {
        if self.platform.phone.is_none() {
            return;
        }
        let state = match self.platform.safe.owners_key() {
            OwnersKeyState::Unknown => self.owners_key,
            state => state,
        };
        // Before it's set up, there's nothing to lose.
        let state = if state == OwnersKeyState::Lost && self.stage == Stage::New { OwnersKeyState::There } else { state };
        if state != self.owners_key {
            self.log.add("keys", "Owner's key", &[Detail::State(&state)]);
            self.owners_key = state;
        }
    }

    /// Why the owner can't confirm anything that needs their key.
    pub fn why_not_confirmed(&self) -> Option<Problem> {
        let (phone, device) = (self.platform.phone.as_ref()?, self.platform.wording.device);
        match self.owners_key {
            OwnersKeyState::There | OwnersKeyState::Unknown => None,
            OwnersKeyState::NoScreenLock => Some(Problem::with("No screen lock", format!("Without one, this {device} can't confirm changes."))),
            OwnersKeyState::Lost => Some(Problem::with(format!("This {device} can't confirm changes anymore"), phone.how_key_was_lost)),
        }
    }

    /// Returns whether the owner can confirm something, and tells them if not. Call this before anything that they
    /// confirm at the end.
    pub fn can_confirm(&mut self) -> bool {
        let problem = self.why_not_confirmed();
        let can = problem.is_none();
        if !can {
            self.problem = problem;
        }
        can
    }
}
