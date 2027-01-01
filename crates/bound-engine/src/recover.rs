//! Gets the owner's identity back after losing every device, with the 24 words and the relay that has the list of
//! devices. `RecoverView.swift` and `AppModel.swift` have the same rules.
use std::sync::Arc;

use bound_ffi::*;

use crate::{
    platform::Wording,
    shown::*,
    vault::now,
    web::{Cancel, Web},
    work::Work,
};

#[derive(Default)]
pub struct Recovering {
    pub shown: Option<RecoveryStep>,
    found: Option<Arc<FoundIdentity>>,
    /// The search that's going on.
    finding: Option<(u32, Cancel)>,
    searches: u32,
}

impl Recovering {
    pub fn is_busy(&self) -> bool {
        self.finding.is_some()
    }
}

/// Asks the relay until it has told everything.
fn find(recovery: &Recovery, web: &Web, cancel: &Cancel) -> Result<Arc<FoundIdentity>, RecoveryError> {
    loop {
        let answer = web.send(recovery.request(now())?, cancel).map_err(|_| RecoveryError::Offline)?;
        if let Some(found) = recovery.answered(answer.status, &answer.body)? {
            return Ok(found);
        }
    }
}

impl Work {
    /// Finds the owner's identity at their relay. A typo is found before the relay hears anything.
    pub fn find_devices(&mut self, words: &str, address: &str) {
        if self.stage != Stage::New || self.recovering.is_busy() || !self.can_confirm() {
            return;
        }
        self.stop_recovering();
        self.recovering.shown = Some(RecoveryStep::Asking { address_problem: None });
        let recovery = match Recovery::start(words, address) {
            Ok(recovery) => recovery,
            Err(error) => return self.not_found(error),
        };
        self.attempt("Not recovered", |work| {
            let web = work.links.web()?;
            work.recovering.searches += 1;
            let (search, cancel) = (work.recovering.searches, Cancel::default());
            work.recovering.finding = Some((search, cancel.clone()));
            work.job(
                move || find(&recovery, &web, &cancel),
                move |work, found| {
                    // The owner may have left meanwhile.
                    if work.recovering.finding.take_if(|(number, _)| *number == search).is_none() {
                        return Ok(());
                    }
                    match found {
                        Ok(found) => {
                            let name =
                                |device: OldDevice| FoundDevice { id: device.id, name: device.name.unwrap_or_else(|| "Unnamed device".into()) };
                            work.recovering.shown = Some(RecoveryStep::Found { devices: found.devices().into_iter().map(name).collect() });
                            work.recovering.found = Some(found);
                        }
                        Err(error) => work.not_found(error),
                    }
                    Ok(())
                },
            );
            Ok(())
        });
    }

    fn not_found(&mut self, error: RecoveryError) {
        if error == RecoveryError::WrongAddress {
            self.recovering.shown = Some(RecoveryStep::Asking { address_problem: Some("Not an address".into()) });
        } else {
            self.problem = Some(why_not_found(error, self.platform.wording));
        }
    }

    /// Joins the identity again, and removes the devices that are lost. The owner confirms once.
    pub fn recover(&mut self, name: String, lost: Vec<Vec<u8>>) {
        let Some(found) = self.recovering.found.clone() else { return };
        self.confirm("get your devices back", "Not recovered", move |work, asking| {
            let has_removed_all = work.vault.rejoin(asking, &found, &name, lost)?;
            (work.recovering.found, work.recovering.shown) = (None, Some(RecoveryStep::Recovered));
            work.is_outdated = true;
            if !has_removed_all {
                work.problem = Some(Problem::with("Not all removed", "Open each lost device in your list, then remove it."));
            }
            Ok(())
        });
    }

    pub fn stop_recovering(&mut self) {
        if let Some((_, cancel)) = self.recovering.finding.take() {
            cancel.cancel();
        }
        (self.recovering.found, self.recovering.shown) = (None, None);
    }
}

fn why_not_found(error: RecoveryError, wording: Wording) -> Problem {
    match error {
        RecoveryError::WrongWords => Problem::new("Wrong words"),
        RecoveryError::NotFound => Problem::with("No devices found", "Check the address and your 24 words. If both are right, set up Bound again."),
        RecoveryError::Offline => Problem::with("Relay offline", "Check the address, or try again later."),
        RecoveryError::TooOld => Problem::with("Relay too old", "Update your relay. A recovery key from before version 0.5.0 no longer works."),
        RecoveryError::WrongTime => Problem::with("Clock is wrong", wording.check_clock()),
        RecoveryError::WrongAddress | RecoveryError::Damaged => Problem::with("Not a Bound relay", "Check the address."),
    }
}
