//! Setting up, the recovery key, and changes to the owner's devices.
use bound_ffi::{BoundError, DeviceRules};

use crate::{
    failure::{Done, Failure},
    platform::OwnersKeyState,
    shown::{AddingStep, Problem, Stage},
    work::{Work, shown_name},
};

impl Work {
    pub fn set_up(&mut self, name: String) {
        self.confirm(format!("set up this {}", self.platform.wording.device), "Not set up", move |work, asking| {
            work.words = Some(work.vault.create(asking, &name)?);
            work.is_outdated = true;
            Ok(())
        });
    }

    /// This signs nothing, but needs the owner's key all the same. Without a screen lock, whoever holds the phone could set
    /// one and say yes, and the words are the whole identity.
    pub fn show_words(&mut self) {
        self.confirm("show your recovery key", "Not shown", |work, _| {
            work.words = work.vault.recovery_words()?;
            Ok(())
        });
    }

    pub fn words_saved(&mut self) -> Done {
        self.vault.forget_recovery_words()?;
        (self.is_recovery_key_saved, self.words) = (true, None);
        Ok(())
    }

    pub fn replace_recovery_key(&mut self, words: String) {
        self.confirm("replace your recovery key", "Not replaced", move |work, asking| {
            match work.vault.replace_recovery_key(asking, &words) {
                Err(Failure::Bound(BoundError::WrongWords)) => work.problem = Some(Problem::new("Wrong words")),
                new => {
                    work.words = Some(new?);
                    work.is_outdated = true;
                }
            }
            Ok(())
        });
    }

    fn name_of(&self, device: &[u8]) -> Option<String> {
        self.identity.as_ref()?.devices().iter().find(|one| one.id == device).map(shown_name)
    }

    pub fn remove_device(&mut self, device: Vec<u8>) {
        let Some(name) = self.name_of(&device) else { return };
        self.confirm(format!("remove {name}"), "Not removed", |work, asking| {
            work.vault.remove(asking, device)?;
            work.is_outdated = true;
            // It was the one that a new device replaced.
            if matches!(work.adding.as_ref().map(|visit| visit.shown().step), Some(AddingStep::Added { .. })) {
                work.stop_adding();
            }
            Ok(())
        });
    }

    /// Changes what a device may do. The others follow once they hear of it.
    pub fn limit_device(&mut self, device: Vec<u8>, rules: DeviceRules) {
        let Some(name) = self.name_of(&device) else { return };
        self.confirm(format!("change {name}"), "Not changed", move |work, asking| {
            work.vault.limit(asking, device, rules)?;
            work.is_outdated = true;
            Ok(())
        });
    }

    /// Leaves the identity that another device removed this one from, that the owner can't settle, or that this device can't
    /// change because it lost the owner's key. This signs nothing.
    pub fn start_again(&mut self) {
        let has_lost_key = matches!(self.owners_key, OwnersKeyState::Lost { .. }) && self.deletion.is_none();
        if self.stage != Stage::Removed && !self.is_in_conflict_for_good() && !has_lost_key {
            return;
        }
        self.confirm_presence(format!("set up this {} again", self.platform.wording.device), "Not changed", |work, _| {
            work.stop_near();
            work.forget_relay();
            work.stop_their_relays();
            work.forget_people()?;
            work.vault.clear()?;
            work.forget_saved_places()?;
            work.forget_exceptions()?;
            work.is_outdated = true;
            Ok(())
        });
    }
}
