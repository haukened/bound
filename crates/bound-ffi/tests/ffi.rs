//! What an app does, called the way an app calls it.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use bound_ffi::*;
use p256::ecdsa::{SigningKey, signature::Signer};

fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
fn keys(first: u8) -> DeviceKeys {
    let public = |n| key(n).verifying_key().to_sec1_point(false).as_bytes().to_vec();
    DeviceKeys { signing: public(first), agreement: public(first + 1), admin: public(first + 2), in_hardware: true }
}
fn sign(first: u8, change: &PendingChange) -> Vec<u8> {
    let signature: p256::ecdsa::Signature = key(first + 2).sign(&change.to_sign());
    signature.to_bytes().to_vec()
}
fn store(test: &str) -> (Arc<BoundStore>, String) {
    let path = std::env::temp_dir().join(format!("bound-ffi-{test}-{}.sqlite", std::process::id()));
    for ending in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ending}", path.display()));
    }
    let path = path.to_str().unwrap().to_owned();
    (BoundStore::open(path.clone()).unwrap(), path)
}

#[test]
fn setting_up_is_remembered() {
    let (store, path) = store("setup");
    assert!(store.identity(keys(1), vec![]).unwrap().is_none());

    let new = new_identity(keys(1), " My iPhone\n".into(), 100).unwrap();
    assert_eq!(new.recovery_words.len(), 24);
    let secret = new.change.new_secret().unwrap();
    let identity = new.change.finish(&store, sign(1, &new.change)).unwrap();
    assert_eq!(new.change.finish(&store, sign(1, &new.change)).unwrap_err(), BoundError::Finished);

    let again = BoundStore::open(path).unwrap().identity(keys(1), vec![secret]).unwrap().unwrap();
    assert_eq!(again.id(), identity.id());
    let [phone] = again.devices().try_into().unwrap();
    assert_eq!((phone.name.as_deref(), phone.added, phone.is_this_device, phone.in_hardware), (Some("My iPhone"), 100, true, true));
    // Without the secret the device is still listed.
    assert_eq!(store.identity(keys(1), vec![]).unwrap().unwrap().devices().first().unwrap().name, None);
}

#[test]
fn a_failed_setup_leaves_nothing() {
    let (store, _) = store("failed");
    let new = new_identity(keys(1), "My iPhone".into(), 100).unwrap();
    assert_eq!(new.change.finish(&store, vec![1; 63]).unwrap_err(), BoundError::Invalid);
    assert_eq!(new.change.finish(&store, sign(4, &new.change)).unwrap_err(), BoundError::Invalid);
    assert!(store.identity(keys(1), vec![]).unwrap().is_none());

    assert!(new_identity(keys(1), " \n".into(), 100).is_err());
    assert!(!is_usable_name(" \n".into()) && is_usable_name("a".into()));
    let bad = DeviceKeys { admin: vec![4; 65], ..keys(1) };
    assert!(new_identity(bad, "My iPhone".into(), 100).is_err());
}

#[test]
fn a_second_setup_does_not_replace_the_first() {
    let (store, _) = store("second");
    let (one, two) = (new_identity(keys(1), "One".into(), 1).unwrap(), new_identity(keys(1), "Two".into(), 2).unwrap());
    one.change.finish(&store, sign(1, &one.change)).unwrap();
    assert_eq!(two.change.finish(&store, sign(1, &two.change)).unwrap_err(), BoundError::Changed);
}
