//! Settling a conflict with the recovery key.
#![allow(clippy::unwrap_used)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{UnsignedEntry, decode_log, encode_log};
use common::{device, name, rng, sign};

const PHONE: u8 = 1;
const MAC: u8 = 4;
const TABLET: u8 = 7;
const ONE_MORE: u8 = 10;
const ANOTHER: u8 = 13;

fn id(first: u8) -> DeviceId {
    DeviceId::of(&common::public(first))
}
fn finish(pending: PendingChange, by: u8) -> IdentityLog {
    let signature = sign(by + 2, pending.to_sign());
    pending.finish(signature).unwrap()
}
fn enroll(log: &IdentityLog, by: u8, new: u8) -> IdentityLog {
    let change = Change::Enroll { device: device(new).with_sealed_name(vec![1; 40]), policy: Policy::UNRESTRICTED };
    let content = EntryContent { sequence: log.entries().len() as u64, previous: log.head(), claimed_time: 200, change };
    let entry = UnsignedEntry::new(content);
    let signed = |n: u8| Signed { by: Signer::Device(id(n)), signature: sign(n + 2, entry.signed_bytes()) };
    let signatures = vec![signed(by), signed(new)];
    let mut log = log.clone();
    log.append(entry.with_signatures(signatures)).unwrap();
    log
}
fn remove(log: &IdentityLog, by: u8, removed: u8) -> IdentityLog {
    finish(remove_device(log, id(by), id(removed), 300, &mut rng()).unwrap().0, by)
}
fn start() -> (IdentityLog, OwnerSecret, RecoveryKey) {
    let new = NewIdentity::new(&device(PHONE), &name("Phone"), 100, &mut rng()).unwrap();
    let log = finish(new.pending, PHONE);
    (enroll(&enroll(&log, PHONE, MAC), PHONE, TABLET), new.secret, new.recovery)
}
fn merged(into: &IdentityLog, from: &IdentityLog) -> (MergeOutcome, IdentityLog) {
    let mut log = into.clone();
    (log.merge(from), log)
}

#[test]
fn every_kind_of_change_can_be_kept_with_all_that_follows() {
    let (base, _, recovery) = start();
    let policy = Policy { may_use_relay: false, ..Policy::UNRESTRICTED };
    let firsts = [
        enroll(&base, PHONE, ONE_MORE),
        remove(&base, PHONE, TABLET),
        finish(set_policy(&base, id(PHONE), id(MAC), policy, 300), PHONE),
        finish(set_relay(&base, id(PHONE), Some(vec![1]), 300), PHONE),
    ];
    let theirs = enroll(&base, MAC, ANOTHER);
    for first in firsts {
        let ours = finish(set_relay(&first, id(PHONE), Some(vec![2]), 400), PHONE);
        assert_eq!(merged(&ours, &theirs).0, MergeOutcome::Conflict);
        // Either version can win, wherever the owner chooses.
        for (keep, other) in [(&ours, &theirs), (&theirs, &ours)] {
            assert!(can_keep(keep, other));
            let settled = settle(keep, other, &recovery).unwrap();
            assert_eq!(settled.head(), keep.head());
            assert_eq!(merged(other, &settled), (MergeOutcome::Replaced, settled.clone()));
            assert_eq!(merged(&settled, other).0, MergeOutcome::KeptOurs);
            // It survives being saved and sent.
            let again = IdentityLog::from_entries(decode_log(&encode_log(settled.entries())).unwrap()).unwrap();
            assert_eq!(again, settled);
            // It can't be overturned by asking again.
            assert!(!can_keep(other, &settled));
            assert_eq!(settle(other, &settled, &recovery), Err(Refused));
        }
    }
}

#[test]
fn a_wrong_recovery_key_settles_nothing() {
    let (base, ..) = start();
    let (ours, theirs) = (enroll(&base, PHONE, ONE_MORE), enroll(&base, MAC, ANOTHER));
    assert_eq!(settle(&ours, &theirs, &RecoveryKey::new(&mut rng())), Err(Refused));
}

#[test]
fn a_third_device_with_the_same_version_learns_that_it_was_kept() {
    let (base, _, recovery) = start();
    let (ours, theirs) = (enroll(&base, PHONE, ONE_MORE), enroll(&base, MAC, ANOTHER));
    let settled = settle(&ours, &theirs, &recovery).unwrap();
    assert_eq!(merged(&ours, &settled), (MergeOutcome::Extended, settled.clone()));
    assert_eq!(merged(&settled, &ours), (MergeOutcome::Unchanged, settled.clone()));
    // Also when either has gone on since, without losing it.
    let more = finish(set_relay(&ours, id(PHONE), None, 400), PHONE);
    for (into, from) in [(&more, &settled), (&settled, &more)] {
        let (outcome, log) = merged(into, from);
        assert_eq!((outcome, log.head()), (MergeOutcome::Extended, more.head()));
        assert_eq!(merged(&log, &theirs).0, MergeOutcome::KeptOurs);
    }

    // The heads are equal, so only sending it anyway lets the tablet know.
    let (mut phone, _) = LogSync::new(settled.clone(), id(PHONE), id(TABLET));
    let (mut tablet, hello) = LogSync::new(ours, id(TABLET), id(PHONE));
    let [SyncStep::SendHead(head)] = hello.as_slice() else { panic!() };
    let answer = phone.receive_head(head).unwrap();
    let [SyncStep::SendEntries(entries)] = answer.as_slice() else { panic!() };
    tablet.receive_head(head).unwrap();
    assert_eq!(tablet.receive_entries(entries).unwrap(), [SyncStep::Save { sealed_secrets: vec![] }]);
    assert_eq!(tablet.log(), &settled);
}

#[test]
fn a_replaced_recovery_key_decides_which_can_be_kept() {
    let (base, secret, old) = start();
    let ours = enroll(&base, PHONE, ONE_MORE);
    let (pending, new) = replace_recovery_key(&ours, id(PHONE), &old, &[secret], 400, &mut rng()).unwrap();
    let ours = finish(pending, PHONE);
    let theirs = enroll(&base, MAC, ANOTHER);
    assert_eq!(merged(&theirs, &ours).0, MergeOutcome::Conflict);
    assert!(can_keep(&ours, &theirs) && !can_keep(&theirs, &ours));
    assert_eq!(settle(&ours, &theirs, &old), Err(Refused), "the old key no longer counts");
    assert_eq!(settle(&ours, &theirs, &new), Ok(ours));
}

#[test]
fn versions_that_were_both_approved_cannot_be_settled() {
    let (base, _, recovery) = start();
    let (ours, theirs) = (enroll(&base, PHONE, ONE_MORE), enroll(&base, MAC, ANOTHER));
    let (one, two) = (settle(&ours, &theirs, &recovery).unwrap(), settle(&theirs, &ours, &recovery).unwrap());
    assert_eq!(merged(&one, &two).0, MergeOutcome::Conflict);
    assert!(!can_keep(&one, &two) && !can_keep(&two, &one));
}

#[test]
fn a_noted_conflict_is_gone_once_settled() {
    let (base, _, recovery) = start();
    let (ours, theirs) = (enroll(&base, PHONE, ONE_MORE), enroll(&base, MAC, ANOTHER));
    let mut store = store_tests::MemoryStore::default();
    assert_eq!(load_conflicting(&store, &ours), Ok(None));
    save_conflicting(&mut store, &theirs).unwrap();
    assert_eq!(load_conflicting(&store, &ours), Ok(Some(theirs.clone())));
    for keep in [settle(&ours, &theirs, &recovery), settle(&theirs, &ours, &recovery)] {
        assert_eq!(load_conflicting(&store, &keep.unwrap()), Ok(None));
    }
}
