//! Two devices finding each other and comparing their logs.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::VecDeque;

use bound_client::*;
use bound_domain::*;
use bound_wire::UnsignedEntry;
use common::{device, name, open_sealed, rng, sign};

const PHONE: u8 = 1;
const MAC: u8 = 4;
const TABLET: u8 = 7;
const NEW_PHONE: u8 = 10;

fn id(first: u8) -> DeviceId {
    DeviceId::of(&common::public(first))
}
fn finish(pending: PendingChange, by: u8) -> IdentityLog {
    common::finished(pending, by)
}
fn enroll(log: &mut IdentityLog, by: u8, new: u8, secret: &OwnerSecret) {
    let device = device(new).with_sealed_name(seal_name(secret, &id(new), &name("New"), &mut rng()).unwrap());
    let change = Change::Enroll { device, policy: Policy::UNRESTRICTED };
    let content = EntryContent { sequence: log.entries().len() as u64, previous: log.head(), claimed_time: 200, change };
    let entry = UnsignedEntry::new(content);
    let signed = |n: u8| Signed { by: Signer::Device(id(n)), signature: sign(n + 2, entry.signed_bytes()) };
    let signatures = vec![signed(by), signed(new), common::proof(&entry, new)];
    log.append(entry.with_signatures(signatures)).unwrap();
}
fn remove(log: &IdentityLog, by: u8, removed: u8) -> (IdentityLog, OwnerSecret) {
    let (pending, secret) = remove_device(log, id(by), id(removed), 300, &mut rng()).unwrap();
    (finish(pending, by), secret)
}
/// A phone, a Mac and a tablet that all know the same.
fn start() -> (IdentityLog, OwnerSecret, RecoveryKey) {
    let new = NewIdentity::new(&device(PHONE), &name("Phone"), 100, &mut rng()).unwrap();
    let mut log = finish(new.pending, PHONE);
    enroll(&mut log, PHONE, MAC, &new.secret);
    enroll(&mut log, PHONE, TABLET, &new.secret);
    (log, new.secret, new.recovery)
}
/// What a device's secure hardware would do with a sealed secret.
fn open_as(first: u8, sealed: &[u8]) -> OwnerSecret {
    OwnerSecret(open_sealed(first + 1, SECRETS_INFO, &[], sealed).unwrap().try_into().unwrap())
}

#[derive(Default)]
struct Seen {
    results: Vec<Synced>,
    secrets: Vec<(usize, OwnerSecret)>,
    other_is_current: usize,
}
/// Runs both sides until neither has more to say.
fn sync(a: (u8, &IdentityLog), b: (u8, &IdentityLog)) -> [(LogSync, Seen); 2] {
    let (first, a_steps) = LogSync::new(a.1.clone(), id(a.0), id(b.0));
    let (second, b_steps) = LogSync::new(b.1.clone(), id(b.0), id(a.0));
    let mut sides = [(first, Seen::default()), (second, Seen::default())];
    let mut todo: VecDeque<_> = a_steps.into_iter().map(|s| (0, s)).chain(b_steps.into_iter().map(|s| (1, s))).collect();
    while let Some((side, step)) = todo.pop_front() {
        let (own, other) = ([a.0, b.0][side], 1 - side);
        let (at, more) = match step {
            SyncStep::SendHead(bytes) => (other, sides[other].0.receive_head(&bytes).unwrap()),
            SyncStep::SendEntries(bytes) => (other, sides[other].0.receive_entries(&bytes).unwrap()),
            SyncStep::Save { sealed_secrets } => {
                let opened = sealed_secrets.iter().map(|(number, sealed)| (*number, open_as(own, sealed)));
                sides[side].1.secrets.extend(opened);
                (side, sides[side].0.saved())
            }
            SyncStep::Synced(result) => {
                sides[side].1.results.push(result);
                continue;
            }
            SyncStep::OtherIsCurrent => {
                sides[side].1.other_is_current += 1;
                continue;
            }
        };
        todo.extend(more.into_iter().map(|s| (at, s)));
    }
    sides
}

#[test]
fn equal_logs_are_ready_at_once() {
    let (log, ..) = start();
    for (_, seen) in sync((PHONE, &log), (MAC, &log)) {
        assert_eq!((seen.results, seen.secrets.len(), seen.other_is_current), (vec![Synced::Ready], 0, 1));
    }
}

#[test]
fn a_device_that_missed_a_removal_learns_of_it_with_the_new_secret() {
    let (old, ..) = start();
    let (new, secret) = remove(&old, PHONE, TABLET);
    let [(phone, phone_seen), (mac, mac_seen)] = sync((PHONE, &new), (MAC, &old));
    assert_eq!(mac.log(), &new);
    assert_eq!(phone.log(), &new);
    assert_eq!(mac_seen.secrets, [(1, secret)]);
    assert_eq!((phone_seen.results, mac_seen.results), (vec![Synced::Ready], vec![Synced::Ready]));
    assert_eq!((phone_seen.other_is_current, mac_seen.other_is_current), (1, 1));
}

#[test]
fn a_removed_device_is_told_that_and_nothing_later() {
    let (old, secret, _) = start();
    let (removed, _) = remove(&old, PHONE, MAC);
    let mut later = removed.clone();
    enroll(&mut later, PHONE, NEW_PHONE, &secret);
    let [(_, phone), (mac, mac_seen)] = sync((PHONE, &later), (MAC, &old));
    assert_eq!((phone.results, mac_seen.results), (vec![Synced::OtherRemoved], vec![Synced::ThisRemoved]));
    assert!(mac_seen.secrets.is_empty());
    assert_eq!(mac.log(), &removed);
}

#[test]
fn a_stranger_gets_nothing() {
    let (log, ..) = start();
    let (removed, _) = remove(&log, PHONE, MAC);
    // It may be the removed device under a new name.
    let [(_, phone), (stranger, seen)] = sync((PHONE, &removed), (NEW_PHONE, &log));
    assert_eq!(phone.results, vec![Synced::OtherRemoved]);
    assert_eq!((stranger.log(), seen.secrets.len()), (&log, 0));
}

#[test]
fn a_device_added_elsewhere_becomes_known() {
    let (old, secret, _) = start();
    let mut new = old.clone();
    enroll(&mut new, PHONE, NEW_PHONE, &secret);
    let [(new_phone, seen), (mac, mac_seen)] = sync((NEW_PHONE, &new), (MAC, &old));
    assert_eq!((seen.results, mac_seen.results), (vec![Synced::Ready], vec![Synced::Ready]));
    assert_eq!(new_phone.log(), mac.log());
}

#[test]
fn changes_made_apart_are_a_conflict_on_both_sides_and_change_nothing() {
    let (base, secret, _) = start();
    let (mut one, mut two) = (base.clone(), base);
    enroll(&mut one, PHONE, NEW_PHONE, &secret);
    enroll(&mut two, MAC, NEW_PHONE + 3, &secret);
    let [(phone, phone_seen), (mac, mac_seen)] = sync((PHONE, &one), (MAC, &two));
    assert_eq!((phone_seen.results, mac_seen.results), (vec![Synced::Conflict], vec![Synced::Conflict]));
    assert_eq!((phone.log(), mac.log()), (&one, &two));
    assert_eq!((phone.conflicting(), mac.conflicting()), (Some(&two), Some(&one)));
}

#[test]
fn the_recovery_key_overrules_what_a_thief_did() {
    let (base, _, recovery) = start();
    // The thief has the tablet, and removes the phone.
    let (thiefs, _) = remove(&base, TABLET, PHONE);
    let (pending, secrets) = recover(&base, &recovery, &device(NEW_PHONE), &name("New phone"), 400, &mut rng()).unwrap();
    let recovered = finish(pending, NEW_PHONE);
    let (settled, newest) = remove(&recovered, NEW_PHONE, TABLET);
    assert_eq!(secrets.len(), 1);
    let [(new_phone, _), (mac, seen)] = sync((NEW_PHONE, &settled), (MAC, &thiefs));
    assert_eq!(seen.results, [Synced::Ready]);
    assert_eq!((new_phone.log(), mac.log()), (&settled, &settled));
    // The thief's removal also made a secret with this number. The right one replaces it.
    assert_eq!(seen.secrets, [(1, newest)]);
}

#[test]
fn another_identity_or_nonsense_is_refused() {
    let ((ours, ..), (theirs, ..)) = (start(), start());
    let (mut sync, _) = LogSync::new(ours.clone(), id(PHONE), id(MAC));
    let (mut stranger, hello) = LogSync::new(theirs, id(MAC), id(PHONE));
    let [SyncStep::SendHead(head)] = hello.as_slice() else { panic!() };
    let answer = sync.receive_head(head).unwrap();
    let SyncStep::SendEntries(entries) = &answer[0] else { panic!() };
    assert!(stranger.receive_entries(entries).is_err(), "before a head");
    let (_, ours_first) = LogSync::new(ours, id(PHONE), id(MAC));
    let SyncStep::SendHead(head) = &ours_first[0] else { panic!() };
    stranger.receive_head(head).unwrap();
    assert!(stranger.receive_entries(entries).is_err());
    assert!(sync.receive_head(b"\x82").is_err());
}

#[test]
fn a_long_log_takes_several_messages() {
    let (mut log, secret, _) = start();
    let old = log.clone();
    for new in (20..170).step_by(3) {
        enroll(&mut log, PHONE, new, &secret);
        log = remove(&log, PHONE, new).0;
    }
    let (mut phone, _) = LogSync::new(log.clone(), id(PHONE), id(MAC));
    let (_, hello) = LogSync::new(old.clone(), id(MAC), id(PHONE));
    let SyncStep::SendHead(head) = &hello[0] else { panic!() };
    let runs = phone.receive_head(head).unwrap();
    assert!(runs.len() > 1);
    assert!(runs.iter().all(|run| matches!(run, SyncStep::SendEntries(bytes) if bytes.len() < 1 << 20)));
    let [_, (mac, _)] = sync((PHONE, &log), (MAC, &old));
    assert_eq!(mac.log(), &log);
}

#[test]
fn only_the_owners_devices_recognize_a_name() {
    let (old, new, stranger) = (OwnerSecret([1; 32]), OwnerSecret([2; 32]), OwnerSecret([3; 32]));
    let now = 1_000 * PERIOD_SECONDS + 5;
    let name = Advertisement::new(&old, now, &mut rng()).unwrap().0;
    assert!(name.len() <= 63, "fits in a Bonjour name");
    assert_ne!(name, Advertisement::new(&old, now, &mut rng()).unwrap().0);
    let secrets = [old, new];
    for time in [now - PERIOD_SECONDS, now, now + PERIOD_SECONDS] {
        assert_eq!(recognize(&name, &secrets, time), Some(0));
    }
    assert_eq!(recognize(&name, &secrets, now + 2 * PERIOD_SECONDS), None, "a recording is soon useless");
    assert_eq!(recognize(&name, &[stranger], now), None);
    for wrong in ["", "zz", "My Mac", &name[1..], &name[2..], &name.to_uppercase()] {
        assert_eq!(recognize(wrong, &secrets, now), None);
    }
}

#[test]
fn a_greeting_needs_a_shared_secret_and_cannot_be_reflected() {
    let secrets = [OwnerSecret([1; 32]), OwnerSecret([2; 32])];
    let (mut phone, mut mac) = (Greeting::new(true, &mut rng()), Greeting::new(false, &mut rng()));
    assert!(phone.proof(&secrets[0]).is_err(), "before the other's nonce");
    phone.receive_nonce(mac.nonce()).unwrap();
    mac.receive_nonce(phone.nonce()).unwrap();
    let proof = phone.proof(&secrets[0]).unwrap();
    assert_eq!(mac.check(&proof, &secrets), Some(0));
    assert_eq!(mac.check(&proof, &secrets[1..]), None);
    assert_eq!(phone.check(&proof, &secrets), None, "its own proof");
    let nonce = *phone.nonce();
    assert!(Greeting::new(true, &mut rng()).receive_nonce(&nonce).is_ok());
    assert!(phone.receive_nonce(&nonce).is_err());
}

#[test]
fn a_device_that_may_have_missed_a_removal_is_noticed() {
    let (old, secret, _) = start();
    assert!(!may_miss_a_removal(&old, None), "nothing to miss");
    let (mut new, _) = remove(&old, PHONE, TABLET);
    let removal = new.head();
    enroll(&mut new, PHONE, NEW_PHONE, &secret);
    assert!(may_miss_a_removal(&new, None));
    assert!(may_miss_a_removal(&new, Some(old.head())));
    assert!(!may_miss_a_removal(&new, Some(removal)));
    assert!(!may_miss_a_removal(&new, Some(new.head())));
}

#[test]
fn a_relay_gets_a_long_log_in_small_requests() {
    let devices: Vec<u8> = (0..14).map(|n| 1 + 3 * n).collect();
    let mut log = common::log_of(&devices, 0);
    devices[8..].iter().for_each(|device| common::remove(&mut log, 1, *device));
    let runs = whole_log(&log, None);
    assert!(runs.len() > 3 && runs.iter().all(|run| run.len() <= 64 * 1024), "{}", runs.len());
    let read = runs.iter().map(|run| bound_wire::decode_log_entries(run).unwrap());
    let mut entries = Vec::new();
    for run in read {
        assert_eq!(run.first, entries.len() as u64);
        assert!(!run.entries.is_empty());
        entries.extend(run.entries);
    }
    assert_eq!(entries, log.entries());
}
