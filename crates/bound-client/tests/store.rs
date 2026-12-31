//! Saving and loading an identity.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::{store_tests::*, *};
use bound_domain::{DeviceId, IdentityLog};
use common::{add_device, device, id, log_of, name, rng, sign};

fn identity() -> IdentityLog {
    let new = NewIdentity::new(&device(1), &name("My iPhone"), 100, &mut rng()).unwrap();
    let signature = sign(3, new.pending.to_sign());
    new.pending.finish(signature).unwrap()
}

#[test]
fn the_memory_store_keeps_the_rules() {
    check(&mut MemoryStore::default());
    check_contacts(&mut MemoryStore::default());
    check_removals(&mut MemoryStore::default());
    check_conflicts(&mut MemoryStore::default());
    check_transfers(&mut MemoryStore::default());
    let secrets = NewPrekeys::one_time(DeviceId([1; 32]), DeviceId([2; 32]), 1, &mut rand_core::UnwrapErr(getrandom::SysRng)).unwrap().secrets;
    let prekeys: Vec<_> = secrets.iter().take(5).map(|secret| secret.public().unwrap()).collect();
    check_people(&mut MemoryStore::default(), prekeys[0].clone());
    check_prekeys(&mut MemoryStore::default(), prekeys.as_slice().try_into().unwrap());
}

#[test]
fn an_identity_survives_saving() {
    let mut store = MemoryStore::default();
    assert_eq!(load_identity(&store), Ok(None));
    let log = identity();
    save_identity(&mut store, None, &log).unwrap();
    assert_eq!(load_identity(&store), Ok(Some(log)));
}

/// Removes the device whose first key this is. The first device signs.
fn without(log: &IdentityLog, gone: u8, claimed_time: u64) -> IdentityLog {
    let (pending, _) = remove_device(log, id(1), id(gone), claimed_time, &mut rng()).unwrap();
    let signature = sign(3, pending.to_sign());
    pending.finish(signature).unwrap()
}

#[test]
fn an_old_secret_counts_for_90_days_from_when_this_device_learned_of_the_removal() {
    const DAY: u64 = 24 * 60 * 60;
    let (now, me) = (1_900_000_000, id(1));
    let log = log_of(&[1, 4, 7, 10], 0);
    let mut store = MemoryStore::default();
    assert_eq!(secrets_replaced(&mut store, &log, me, now), Ok(vec![]));
    assert_eq!(oldest_secret(&[], u64::MAX), 0, "the newest always counts");

    // Whatever the entry claims.
    let once = without(&log, 4, now + 1000 * DAY);
    let first = secrets_replaced(&mut store, &once, me, now).unwrap();
    let twice = without(&once, 7, 0);
    let both = secrets_replaced(&mut store, &twice, me, now + 30 * DAY).unwrap();
    assert_eq!((first, &both), (vec![now], &vec![now, now + 30 * DAY]));
    assert_eq!(secrets_replaced(&mut store, &twice, me, now + 50 * DAY).as_ref(), Ok(&both), "loading again changes nothing");
    for (days, oldest) in [(0, 0), (89, 0), (90, 1), (119, 1), (120, 2), (10_000, 2)] {
        assert_eq!(oldest_secret(&both, now + days * DAY), oldest, "after {days} days");
    }

    // The clock was ahead when it learned of the second one. It counts from when that was put right.
    let mut store = MemoryStore::default();
    secrets_replaced(&mut store, &once, me, now).unwrap();
    secrets_replaced(&mut store, &twice, me, now + 5000 * DAY).unwrap();
    assert_eq!(secrets_replaced(&mut store, &twice, me, now + DAY), Ok(vec![now, now + DAY]));
    assert_eq!(secrets_replaced(&mut store, &twice, me, now + 2 * DAY), Ok(vec![now, now + DAY]));

    // Another history, with other removals, starts counting anew.
    let other = without(&log, 10, now);
    assert_eq!(secrets_replaced(&mut store, &other, me, now + 9 * DAY), Ok(vec![now + 9 * DAY]));
}

#[test]
fn a_new_device_does_not_make_old_secrets_count_again() {
    let mut log = without(&without(&log_of(&[1, 4, 7], 0), 4, 1_000), 7, 2_000_000_000);
    add_device(&mut log, 1, 10);
    let now = 1_900_000_000;
    let times = secrets_replaced(&mut MemoryStore::default(), &log, id(10), now);
    assert_eq!(times, Ok(vec![1_000, now]), "the time in the entry only counts if it's earlier");
}

#[test]
fn a_damaged_log_is_never_used() {
    let mut store = MemoryStore::default();
    save_identity(&mut store, None, &identity()).unwrap();
    let good = store.load().unwrap().unwrap();
    let mut changed = good.clone();
    *changed.bytes.last_mut().unwrap() ^= 1;
    let other_head = SavedLog { head: sample(1).head, ..good };
    for bad in [changed, other_head, sample(1)] {
        let mut store = MemoryStore::default();
        store.save(None, bad).unwrap();
        assert_eq!(load_identity(&store), Err(LoadError::Invalid));
    }
}
