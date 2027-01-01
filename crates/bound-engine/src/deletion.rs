//! Deleting the owner's identity: first at the relays that may have it, as that takes the keys, and then everything
//! on this device. `AppModel.swift` has the same rules.
use std::sync::Arc;

use bound_ffi::*;

use crate::{
    failure::{Done, Failure},
    log::{Detail, Log},
    shown::{Deletion, RelayLeft},
    web::Cancel,
    work::Work,
};

/// Set from the owner's yes until nothing is left here, or they keep the identity after all.
const ASKED: &str = "deleting";

/// What a relay said, or nothing if there was no answer.
type Answer = Option<(u16, Vec<u8>)>;

impl Work {
    /// Deletes the owner's identity at every relay that may have it, and then everything here.
    pub fn delete_identity(&mut self) {
        if self.deletion == Some(Deletion::Running) {
            return;
        }
        self.confirm("delete your identity", "Not deleted", |work, asking| {
            work.vault.settings.turn(ASKED, true)?;
            work.deletion = Some(Deletion::Running);
            work.stop_everything();
            let ready =
                work.vault.identity().and_then(|identity| Ok((identity.deletions(work.vault.signer()?), work.vault.admin_signer(asking.clone())?)));
            let (relays, sign) = match ready {
                Ok(ready) => ready,
                Err(error) => {
                    work.deletion = Some(Deletion::Stopped { left: vec![] });
                    return Err(error);
                }
            };
            // What nobody else has can go at once.
            if relays.is_empty() {
                return work.erase();
            }
            // Without this, each counts as offline, and the owner hears that it may still have them.
            let web = work.links.web().map_err(|error| work.log.add("storage", "No relay asked", &[Detail::Error(&error)])).ok();
            let log = work.log.clone();
            let ask = move |request| {
                let answer = web.as_ref()?.send(request, &Cancel::default()).ok()?;
                Some((answer.status, answer.body))
            };
            work.job(
                move || delete_at_relays(&relays, sign, ask, &log),
                |work, left| {
                    match left {
                        Ok(left) if left.is_empty() => work.attempt("Not deleted", Self::erase),
                        Ok(left) => work.deletion = Some(Deletion::Stopped { left }),
                        Err(error) => {
                            work.deletion = Some(Deletion::Stopped { left: vec![] });
                            work.look_at_owners_key();
                            if work.can_confirm() && !matches!(error, Failure::NotConfirmed) {
                                work.fail("Not deleted", &error);
                            }
                        }
                    }
                    Ok(())
                },
            );
            Ok(())
        });
    }

    /// Doesn't wait for relays that can't be asked. This signs nothing.
    pub fn delete_only_here(&mut self) {
        if matches!(self.deletion, Some(Deletion::Stopped { .. })) {
            self.confirm_presence("delete your identity", "Not deleted", |work, _| work.erase());
        }
    }

    /// Keeps the identity, or what's left of it.
    pub fn stop_deleting(&mut self) -> Done {
        if matches!(self.deletion, Some(Deletion::Stopped { .. })) {
            self.vault.settings.turn(ASKED, false)?;
            (self.deletion, self.is_outdated) = (None, true);
        }
        Ok(())
    }

    /// If Bound was closed meanwhile, the owner decides again. Until then, nothing is sent or received.
    pub fn resume_deleting(&mut self) {
        if self.deletion.is_none() && self.vault.settings.is_on(ASKED) {
            self.deletion = Some(Deletion::Stopped { left: vec![] });
        }
    }

    fn stop_everything(&mut self) {
        self.stop_adding();
        self.stop_near();
        self.forget_relay();
        self.stop_their_relays();
        self.stop_recovering();
    }

    /// Leaves nothing of the owner on this device but the files that were saved. Bound is as if new then.
    fn erase(&mut self) -> Done {
        self.stop_everything();
        // Whatever comes of it, what's shown is what's still there.
        (self.deletion, self.is_outdated) = (None, true);
        self.words = None;
        self.files.forget();
        self.forget_people()?;
        self.vault.erase()?;
        self.files.folder_changed(true);
        self.log.forget();
        Ok(())
    }
}

/// Returns the relays where the identity may still be.
fn delete_at_relays(
    relays: &[Arc<RelayDeletion>],
    sign: impl Fn(&[u8]) -> Done<Vec<u8>>,
    ask: impl Fn(RelayRequest) -> Answer,
    log: &Log,
) -> Done<Vec<RelayLeft>> {
    let mut left = vec![];
    for relay in relays {
        let mut step = relay.start();
        loop {
            step = match step {
                DeletionStep::Ask { request } => match ask(request) {
                    Some((status, body)) => relay.answered(Some(status), &body),
                    None => relay.answered(None, &[]),
                },
                DeletionStep::Confirm { to_sign } => relay.confirmed(sign(&to_sign)?)?,
                DeletionStep::Gone => break,
                DeletionStep::Failed { why } => {
                    log.add("storage", "Not deleted at a relay", &[Detail::State(&why)]);
                    left.push(RelayLeft { name: relay.name(), why: text(why).into() });
                    break;
                }
            };
        }
    }
    Ok(left)
}

fn text(why: NotDeleted) -> &'static str {
    match why {
        NotDeleted::Offline => "Offline",
        NotDeleted::WrongTime => "Clock is wrong",
        NotDeleted::TooOld => "Relay too old",
        NotDeleted::NotAllowed => "Not allowed, use another device",
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs};

    use super::*;
    use crate::vault::{Vault, now, random_name};

    #[test]
    fn asks_each_relay_until_nothing_is_left() {
        let folder = std::env::temp_dir().join(format!("bound-deletion-{}", random_name().expect("a name")));
        let mut vault = Vault::new(&folder, &crate::tests::platform()).expect("a folder");
        let asking = vault.asking(1);
        vault.create(&asking, "Test PC").expect("an identity");
        let relays = |vault: &Vault| vault.identity().expect("an identity").deletions(vault.signer().expect("a key"));
        assert!(relays(&vault).is_empty());

        let code = RelayCode::read("BOUND2R:DPG-$EMWEW9E0G7-:5: CNEC.%5$9FQ$DTVDB5ACY0CY0CY0CY0CY0CY0CY060").expect("a code");
        let change = code.use_relay(&vault.identity().expect("an identity"), now()).expect("a change");
        vault.change(&asking, &change).expect("a relay");
        let delete = |answer: &dyn Fn(RelayRequest) -> Answer| {
            let left = delete_at_relays(&relays(&vault), vault.admin_signer(asking.clone()).expect("a key"), answer, &vault.log).expect("an end");
            left.into_iter().map(|relay| relay.why).collect::<Vec<_>>()
        };
        assert_eq!(delete(&|_| None), ["Offline"]);
        assert!(delete(&|_| Some((404, b"not_found".to_vec()))).is_empty(), "It never knew the identity");
        assert_eq!(delete(&|_| Some((401, b"wrong_time".to_vec()))), ["Clock is wrong"]);
        let asked = Cell::new(0);
        let deletes = |request: RelayRequest| {
            asked.set(asked.get() + 1);
            Some((if request.method == "DELETE" { 204 } else { 200 }, vec![]))
        };
        assert!(delete(&deletes).is_empty());
        assert_eq!(asked.get(), 2, "The log comes first, then the owner's confirmation");

        vault.erase().expect("nothing left");
        assert!(vault.open().expect("an answer").is_none());
        fs::remove_dir_all(folder).expect("a folder");
    }
}
