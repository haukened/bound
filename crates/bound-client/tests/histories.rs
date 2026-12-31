//! What all of an owner's devices end up with when another person's log has two histories.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_domain::*;
use bound_wire::UnsignedEntry;
use common::*;

/// Sam's devices have keys 1 to 3 and 4 to 6, and his recovery key is made from 20 and 21.
const RECOVERY: u8 = 20;

fn first() -> IdentityLog {
    let recovery = RecoveryKeys { signing_key: public(RECOVERY), agreement_key: sealing(RECOVERY + 1) };
    let change = Change::Create { device: device(1).with_sealed_name(vec![1; 40]), recovery, sealed_secrets: vec![0; 1201] };
    let entry = UnsignedEntry::new(EntryContent { sequence: 0, previous: EntryHash::NONE, claimed_time: 0, change });
    let signatures = vec![signed(&entry, false), signed(&entry, true), proof(&entry, 1)];
    let mut log = IdentityLog::start(entry.with_signatures(signatures)).unwrap();
    add_device(&mut log, 1, 4);
    log
}
fn signed(entry: &UnsignedEntry, by_recovery: bool) -> Signed {
    let (by, key) = if by_recovery { (Signer::Recovery, RECOVERY) } else { (Signer::Device(id(1)), 3) };
    Signed { by, signature: sign(key, entry.signed_bytes()) }
}
/// An entry that differs from others by its time. The recovery key can sign it instead of a device.
fn add(log: &mut IdentityLog, time: u64, by_recovery: bool) {
    let change = Change::SetPolicy { device: id(4), policy: Policy::UNRESTRICTED };
    let content = EntryContent { sequence: log.entries().len() as u64, previous: log.head(), claimed_time: time, change };
    let entry = UnsignedEntry::new(content);
    let signatures = vec![signed(&entry, by_recovery)];
    log.append(entry.with_signatures(signatures)).unwrap();
}
/// A log with these entries after the first two, each with its time and who signed it.
fn with(entries: &[(u64, bool)]) -> IdentityLog {
    let mut log = first();
    entries.iter().for_each(|(time, by_recovery)| add(&mut log, *time, *by_recovery));
    log
}

fn merged<'a>(copies: impl IntoIterator<Item = &'a IdentityLog>) -> Histories {
    copies.into_iter().fold(Histories::NONE, |mut all, copy| {
        all.merge(&Histories::one(copy.clone()));
        all
    })
}

#[test]
fn the_longer_copy_or_the_recovery_key_wins() {
    let (short, long) = (with(&[(1, false)]), with(&[(1, false), (2, false)]));
    assert_eq!(merged([&short, &long]).settled(), Some(&long));

    let (thief, owner) = (with(&[(1, false), (2, false)]), with(&[(9, false)]));
    let conflict = merged([&thief, &owner]);
    assert!(conflict.disagree() && conflict.settled().is_none() && conflict.logs().len() == 2);
    // The recovery key signs what the owner had, and everyone who hears of it goes on.
    let settled = with(&[(9, true)]);
    let mut all = conflict.clone();
    assert!(all.learn(&settled));
    assert_eq!(all.settled(), Some(&settled));
    // Whoever only knows the old ones can't bring the conflict back.
    all.merge(&conflict);
    assert_eq!(all.settled(), Some(&settled));

    // The recovery key on both sides settles nothing.
    assert!(merged([&with(&[(1, true)]), &settled]).disagree());
    // A thief's entry underneath one by the recovery key doesn't win either.
    assert!(merged([&with(&[(1, false), (2, true)]), &owner]).disagree());
}

#[test]
fn only_what_merging_gives_is_read_back() {
    let conflict = merged([&with(&[(1, false)]), &with(&[(9, false)])]);
    let logs = conflict.logs().to_vec();
    assert_eq!(Histories::from_kept(logs.clone()), Some(conflict));
    assert_eq!(Histories::from_kept(vec![]), Some(Histories::NONE));
    assert_eq!(Histories::from_kept(vec![logs[1].clone(), logs[0].clone()]), None, "another order");
    assert_eq!(Histories::from_kept(vec![logs[0].clone(), logs[0].clone()]), None, "twice the same");
    assert_eq!(Histories::from_kept(vec![with(&[]), with(&[(1, false)])]), None, "one continues the other");
    assert_eq!(Histories::from_kept(vec![with(&[]), log_of(&[7], 0)]), None, "another person's");
}

#[test]
fn another_persons_log_is_ignored() {
    let (ours, other) = (Histories::one(with(&[])), log_of(&[7], 0));
    let mut all = ours.clone();
    assert!(!all.learn(&other));
    all.merge(&Histories::one(other));
    assert_eq!(all, ours);
}

/// Every copy of Sam's log there can be with up to 3 more entries, two choices at each place, and
/// the recovery key's signature on any of them.
fn every_copy() -> Vec<IdentityLog> {
    let mut copies = vec![(0, first())];
    let mut from = 0;
    for _ in 0..3 {
        let end = copies.len();
        for at in from..end {
            for (choice, by_recovery) in [(1, false), (1, true), (2, false), (2, true)] {
                let (time, mut log) = copies[at].clone();
                add(&mut log, time * 4 + choice, by_recovery);
                copies.push((time * 4 + choice, log));
            }
        }
        from = end;
    }
    copies.into_iter().map(|(_, log)| log).collect()
}

fn overruled(log: &IdentityLog) -> bool {
    log.entries().iter().any(Entry::overrules)
}

/// Everything that can happen with one entry signed by the recovery key where two histories part,
/// or with none, whoever hears what first.
#[test]
fn the_order_never_matters() {
    let copies = every_copy();
    let mut dice = Dice(7);
    let (mut settled, mut open) = (0, 0);
    while settled + open < 3000 {
        let heard: Vec<_> = (0..2 + dice.roll(3)).map(|_| &copies[dice.roll(copies.len() as u64) as usize]).collect();
        // Of two histories, at most one has the recovery key's word.
        let branches = |choice: u64| heard.iter().filter(move |log| log.entries().get(2).is_some_and(|e| e.content().claimed_time == choice));
        let deeper = |choice| branches(choice).any(|a| branches(choice).any(|b| merged([*a, *b]).disagree()));
        if [1, 2].into_iter().all(|choice| branches(choice).any(|log| overruled(log))) || deeper(1) || deeper(2) {
            continue;
        }
        let expected = merged(heard.iter().copied());
        if expected.disagree() {
            open += 1
        } else {
            settled += 1
        }
        for order in orders(heard.len()) {
            assert_eq!(merged(order.iter().map(|at| heard[*at])), expected, "{order:?}");
        }
    }
    assert!(settled > 300 && open > 300, "{settled} settled, {open} not");
}

/// Only somebody who wants trouble makes a third history, or signs two with the recovery key. Then
/// the order can matter, but devices that meet still end up with the same, and don't go on forever.
#[test]
fn nobody_can_keep_devices_from_agreeing() {
    let copies = every_copy();
    let mut dice = Dice(11);
    for _ in 0..1000 {
        let mut devices: Vec<_> = (0..4).map(|_| merged((0..1 + dice.roll(3)).map(|_| &copies[dice.roll(copies.len() as u64) as usize]))).collect();
        let mut meet = |a: usize, b: usize| {
            let (mut here, mut there) = (devices[a].clone(), devices[b].clone());
            here.merge(&devices[b]);
            there.merge(&devices[a]);
            assert_eq!(here, there);
            // Hearing the old ones again changes nothing.
            here.merge(&devices[a]);
            here.merge(&devices[b]);
            assert_eq!(here, there);
            assert_eq!(Histories::from_kept(here.logs().to_vec()).as_ref(), Some(&here));
            (devices[a], devices[b]) = (here, there);
        };
        // Everything reaches the last one, and then the others. Twice, as something that was dropped
        // can come back once.
        for _ in 0..2 {
            [(0, 1), (1, 2), (2, 3), (3, 2), (2, 1), (1, 0)].into_iter().for_each(|(a, b)| meet(a, b));
        }
        assert!(devices.iter().all(|device| *device == devices[0]));
    }
}
