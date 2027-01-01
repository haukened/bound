//! The owner's key on a phone, which the system can lose. Then the phone still receives files, but can't confirm changes.
use bound_ffi::{DeviceInfo, Identity};

use crate::{
    log::Detail,
    platform::OwnersKeyState,
    shown::{Act, CannotConfirm, Problem, Question, RelayState, ShownButton, Stage},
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
        let state = if matches!(state, OwnersKeyState::Lost { .. }) && self.stage == Stage::New { OwnersKeyState::There } else { state };
        if state != self.owners_key {
            self.log.add("keys", "Owner's key", &[Detail::State(&state)]);
            self.owners_key = state;
        }
    }

    /// Why the owner can't confirm anything that needs their key.
    pub fn why_not_confirmed(&self) -> Option<Problem> {
        let CannotConfirm { title, detail, way_on, .. } = self.cannot_confirm()?;
        Some(Problem::with(title, [Some(detail), way_on].into_iter().flatten().collect::<Vec<_>>().join(" ")))
    }

    /// The same, as the phone shows it all the time.
    pub fn cannot_confirm(&self) -> Option<CannotConfirm> {
        let device = self.platform.wording.device;
        match self.owners_key {
            OwnersKeyState::There | OwnersKeyState::Unknown => None,
            OwnersKeyState::NoScreenLock => Some(CannotConfirm {
                title: "No screen lock".into(),
                detail: format!("Without one, this {device} can't confirm changes."),
                way_on: None,
                button: None,
            }),
            OwnersKeyState::Lost { why } => {
                let (way_on, button) = self.way_on(self.identity.as_ref()?);
                Some(CannotConfirm {
                    title: format!("This {device} can't confirm changes anymore"),
                    detail: why.into(),
                    way_on: Some(way_on),
                    button,
                })
            }
        }
    }

    /// What the owner can do once their key is lost, and the button for it.
    fn way_on(&self, identity: &Identity) -> (String, Option<ShownButton>) {
        let button = |label: &str, asks| Some(ShownButton { label: label.into(), asks, act: Act::StartAgain });
        let device = self.platform.wording.device;
        // A device with any limit can't remove this one.
        let can_change = |other: &DeviceInfo| !other.is_this_device && other.rules.sends && other.rules.receives && other.rules.uses_relay;
        if identity.devices().iter().any(can_change) {
            return (format!("Remove this {device} on another of your devices, then add it again."), None);
        }
        // One that doesn't know the owner has nothing to recover from, and nothing of theirs to keep.
        let relay = identity.relay().filter(|_| self.relay.state != RelayState::Unknown);
        if let Some(address) = relay.as_ref().filter(|_| self.is_recovery_key_saved) {
            let way_on = format!("Set up this {device} again with your recovery key and your relay's address, {address}.");
            // This deletes what's here before anybody checks the words.
            let asks = Question {
                title: "Do you have your recovery key?".into(),
                text: format!("You need all 24 words and your relay's address, {address}. Without them, nothing can bring your identity back."),
            };
            return (way_on, button("Set up again", Some(asks)));
        }
        let mut way_on = "Nothing can bring your identity back without your recovery key and a relay. Bound has to start over, and people \
                          have to add you again. Files already saved stay."
            .to_owned();
        if relay.is_some() {
            way_on += " Your relay may keep your IDs and waiting files until the operator removes you.";
        }
        (way_on, button("Start over", None))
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
