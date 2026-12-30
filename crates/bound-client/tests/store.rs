//! Saving and loading an identity.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::{store_tests::*, *};
use bound_domain::DeviceId;
use common::{device, name, rng, sign};

fn identity() -> bound_domain::IdentityLog {
    let new = NewIdentity::new(&device(1), &name("My iPhone"), 100, &mut rng()).unwrap();
    let signature = sign(3, new.pending.to_sign());
    new.pending.finish(signature).unwrap()
}

#[test]
fn the_memory_store_keeps_the_rules() {
    check(&mut MemoryStore::default());
    check_contacts(&mut MemoryStore::default());
    check_conflicts(&mut MemoryStore::default());
    check_transfers(&mut MemoryStore::default());
    let secrets = NewPrekeys::one_time(DeviceId([1; 32]), DeviceId([2; 32]), 1, &mut rand_core::UnwrapErr(getrandom::SysRng)).unwrap().secrets;
    let prekeys: Vec<_> = secrets.iter().take(5).map(|secret| secret.public().unwrap()).collect();
    check_people(&mut MemoryStore::default(), prekeys[0]);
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
