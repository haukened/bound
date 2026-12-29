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
    sign_bytes(first, &change.to_sign())
}
fn sign_bytes(first: u8, bytes: &[u8]) -> Vec<u8> {
    let signature: p256::ecdsa::Signature = key(first + 2).sign(bytes);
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
    assert_eq!(new.words.len(), 24);
    let secret = new.change.new_secret().unwrap();
    let identity = new.change.finish(&store, sign(1, &new.change)).unwrap();
    assert_eq!(new.change.finish(&store, sign(1, &new.change)).unwrap_err(), BoundError::Finished);

    let again = BoundStore::open(path).unwrap().identity(keys(1), vec![secret.bytes]).unwrap().unwrap();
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

/// One device, doing what an app does.
struct App {
    first_key: u8,
    store: Arc<BoundStore>,
    secrets: Vec<Vec<u8>>,
    pairing: Arc<Pairing>,
    finished: bool,
}
impl App {
    /// Carries out the steps, and returns the bytes to send. The user agrees to everything.
    fn carry_out(&mut self, steps: Vec<PairingStep>) -> Vec<u8> {
        let mut out = vec![];
        for step in steps {
            let more = match step {
                PairingStep::Send { bytes, .. } => {
                    out.extend(bytes);
                    continue;
                }
                PairingStep::AskToAdd { .. } | PairingStep::AskToJoin { .. } => self.pairing.accept(200),
                PairingStep::Sign { bytes } => self.pairing.signed(sign_bytes(self.first_key, &bytes)),
                PairingStep::Save { secrets } => {
                    for secret in secrets {
                        assert_eq!(secret.number as usize, self.secrets.len());
                        self.secrets.push(secret.bytes);
                    }
                    self.pairing.save(&self.store).unwrap()
                }
                PairingStep::Finished => {
                    self.finished = true;
                    continue;
                }
                PairingStep::Ended { ending } => panic!("{ending:?}"),
                _ => continue,
            };
            out.extend(self.carry_out(more));
        }
        out
    }
}

#[test]
fn a_scanned_code_adds_a_device_that_can_then_be_removed() {
    let (phones, _) = store("pair-phone");
    let (macs, _) = store("pair-mac");
    let new = new_identity(keys(1), "My iPhone".into(), 100).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    let identity = new.change.finish(&phones, sign(1, &new.change)).unwrap();

    let mac = Pairing::show_code(&PairingParty::new_device(keys(4), "My Mac".into()).unwrap()).unwrap();
    let address = |ip: &str| PairingAddress { ip: ip.into(), port: 4000 };
    let text = mac.code_text(vec![address("127.0.0.1"), address("192.168.1.5"), address("not one")]).unwrap();
    let party = PairingParty::existing(identity).unwrap();
    assert_eq!(Pairing::scanned(&party, "https://example.com").err(), Some(CodeError::NotBound));
    let phone = Pairing::scanned(&party, &text).unwrap();
    assert!(phone.may_be_other(&mac.service_name().unwrap()));
    let at = |ip: &str| vec![AttachedNetwork { ip: ip.into(), prefix: 24 }];
    assert_eq!(phone.nearby_addresses(at("192.168.1.9")), [address("192.168.1.5")]);
    assert_eq!(phone.nearby_addresses(at("192.168.2.9")), []);

    let mut phone = App { first_key: 1, store: phones, secrets: vec![secret], pairing: phone, finished: false };
    let mut mac = App { first_key: 4, store: macs, secrets: vec![], pairing: mac, finished: false };
    assert_eq!(mac.pairing.opened(1), []);
    let mut to_mac = phone.carry_out(phone.pairing.opened(1));
    while !to_mac.is_empty() {
        let to_phone = mac.carry_out(mac.pairing.received(1, &to_mac));
        to_mac = phone.carry_out(phone.pairing.received(1, &to_phone));
    }
    assert!(phone.finished && mac.finished);

    let names = |app: &App| -> Vec<_> {
        let identity = app.store.identity(keys(app.first_key), app.secrets.clone()).unwrap().unwrap();
        identity.devices().into_iter().map(|device| device.name.unwrap()).collect()
    };
    assert_eq!(names(&phone), ["My iPhone", "My Mac"]);
    assert_eq!(names(&mac), ["My Mac", "My iPhone"]);

    // Removing it needs a new secret. A leftover from an attempt that failed is ignored.
    let identity = phone.store.identity(keys(1), [phone.secrets.clone(), vec![vec![9; 32]]].concat()).unwrap().unwrap();
    let id = identity.devices().last().unwrap().id.clone();
    let change = identity.remove_device(id, 300).unwrap();
    assert_eq!(change.new_secret().unwrap().number, 1);
    phone.secrets.push(change.new_secret().unwrap().bytes);
    change.finish(&phone.store, sign(1, &change)).unwrap();
    assert_eq!(names(&phone), ["My iPhone"]);
}

#[test]
fn the_recovery_key_can_be_replaced_with_its_words() {
    let (store, _) = store("replace");
    let new = new_identity(keys(1), "My iPhone".into(), 100).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    let identity = new.change.finish(&store, sign(1, &new.change)).unwrap();
    assert_eq!(identity.recovery_key_id(), new.key_id);
    let other = new_identity(keys(2), "Other".into(), 100).unwrap();
    for wrong in [other.words.join(" "), "not my words".into(), String::new()] {
        assert_eq!(identity.replace_recovery_key(&wrong, 200).err(), Some(BoundError::WrongWords));
    }

    let replacement = identity.replace_recovery_key(&new.words.join(" "), 200).unwrap();
    assert_ne!(replacement.key_id, new.key_id);
    // Until it's finished, the old key is the one in use.
    let load = || store.identity(keys(1), vec![secret.clone()]).unwrap().unwrap();
    assert_eq!(load().recovery_key_id(), new.key_id);
    replacement.change.finish(&store, sign(1, &replacement.change)).unwrap();
    assert_eq!(load().recovery_key_id(), replacement.key_id);
    assert_eq!(load().replace_recovery_key(&new.words.join(" "), 300).err(), Some(BoundError::WrongWords));
    assert!(load().replace_recovery_key(&replacement.words.join(" "), 300).is_ok());
}
