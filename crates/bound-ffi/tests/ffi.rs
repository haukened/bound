//! What an app does, called the way an app calls it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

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
    pairing: Option<Arc<Pairing>>,
    finished: bool,
}
impl App {
    fn new(first_key: u8, store: Arc<BoundStore>, secrets: Vec<Vec<u8>>) -> Self {
        Self { first_key, store, secrets, pairing: None, finished: false }
    }
    fn pairing(&self) -> Arc<Pairing> {
        self.pairing.clone().unwrap()
    }
    fn identity(&self) -> Arc<Identity> {
        self.store.identity(keys(self.first_key), self.secrets.clone()).unwrap().unwrap()
    }
    /// Carries out the steps, and returns the bytes to send. The user agrees to everything.
    fn carry_out(&mut self, steps: Vec<PairingStep>) -> Vec<u8> {
        let mut out = vec![];
        for step in steps {
            let more = match step {
                PairingStep::Send { bytes, .. } => {
                    out.extend(bytes);
                    continue;
                }
                PairingStep::AskToAdd { .. } | PairingStep::AskToJoin { .. } => self.pairing().accept(200),
                PairingStep::Sign { bytes } => self.pairing().signed(sign_bytes(self.first_key, &bytes)),
                PairingStep::Save { secrets } => {
                    for secret in secrets {
                        assert_eq!(secret.number as usize, self.secrets.len());
                        self.secrets.push(secret.bytes);
                    }
                    self.pairing().save(&self.store).unwrap()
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

/// Carries messages between the two until both have finished. The first one connects.
fn talk(phone: &mut App, mac: &mut App) {
    assert_eq!(mac.pairing().opened(1), []);
    let mut to_mac = phone.carry_out(phone.pairing().opened(1));
    while !to_mac.is_empty() {
        let to_phone = mac.carry_out(mac.pairing().received(1, &to_mac));
        to_mac = phone.carry_out(phone.pairing().received(1, &to_phone));
    }
    assert!(phone.finished && mac.finished);
}

/// Adds a new device by scanning its code.
fn pair(phone: &mut App, new: &mut App, name: &str) {
    let shown = Pairing::show_code(&PairingParty::new_device(keys(new.first_key), name.into()).unwrap()).unwrap();
    let address = PairingAddress { ip: "192.168.1.5".into(), port: 4000 };
    let text = shown.code_text(vec![address]).unwrap();
    let scanned = Pairing::scanned(&PairingParty::existing(phone.identity()).unwrap(), &text).unwrap();
    (phone.pairing, new.pairing) = (Some(scanned), Some(shown));
    talk(phone, new);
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

    let mut phone = App { pairing: Some(phone), ..App::new(1, phones, vec![secret]) };
    let mut mac = App { pairing: Some(mac), ..App::new(4, macs, vec![]) };
    talk(&mut phone, &mut mac);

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
    let before = phone.store.identity(keys(1), phone.secrets.clone()).unwrap().unwrap();
    let macs = mac.store.identity(keys(4), mac.secrets.clone()).unwrap().unwrap();

    // They meet on a network first.
    let done = meet((&before, 1, &phone.store), (&macs, 4, &mac.store));
    assert_eq!(done, [[NearbyStep::Ready { device: macs.devices().remove(0).id }, NearbyStep::OtherIsCurrent],
        [NearbyStep::Ready { device: before.devices().remove(0).id }, NearbyStep::OtherIsCurrent]]);
    let seen = phone.store.identity(keys(1), phone.secrets.clone()).unwrap().unwrap().devices().remove(1);
    assert_eq!((seen.last_contact, seen.may_miss_a_removal), (Some(500), false));

    change.finish(&phone.store, sign(1, &change)).unwrap();
    assert_eq!(names(&phone), ["My iPhone"]);
    let after = phone.store.identity(keys(1), phone.secrets.clone()).unwrap().unwrap();
    assert!(!macs.is_removed());
    // The phone is alone now, but still has to tell the Mac.
    assert!(after.had_others());
    let done = meet((&after, 1, &phone.store), (&macs, 4, &mac.store));
    assert_eq!(done, [[NearbyStep::OtherRemoved, NearbyStep::Close], [NearbyStep::ThisRemoved, NearbyStep::Close]]);
    assert!(mac.store.identity(keys(4), mac.secrets.clone()).unwrap().unwrap().is_removed());
}

struct TestSigner(u8);
impl DeviceSigner for TestSigner {
    fn sign(&self, message: Vec<u8>) -> Option<Vec<u8>> {
        let signature: p256::ecdsa::Signature = key(self.0).sign(&message);
        Some(signature.to_bytes().to_vec())
    }
}

/// The first device connects to the second. Returns what each app was told.
fn meet(one: (&Identity, u8, &BoundStore), two: (&Identity, u8, &BoundStore)) -> [Vec<NearbyStep>; 2] {
    let name = two.0.advertised_name(1_000).unwrap();
    let secret = one.0.recognize(&name, 1_100).unwrap();
    let sides = [
        NearbyConnection::connecting(one.0, Arc::new(TestSigner(one.1)), secret).unwrap(),
        NearbyConnection::accepting(two.0, Arc::new(TestSigner(two.1))).unwrap(),
    ];
    let stores = [one.2, two.2];
    let mut waiting = sides.each_ref().map(|side| side.opened());
    let mut told = [vec![], vec![]];
    while let Some(from) = waiting.iter().position(|steps| !steps.is_empty()) {
        match waiting[from].remove(0) {
            NearbyStep::Send { bytes } => waiting[1 - from].extend(sides[1 - from].received(&bytes)),
            NearbyStep::Save { secrets } => {
                assert_eq!(secrets, []);
                waiting[from].extend(sides[from].save(stores[from]).unwrap());
            }
            NearbyStep::Ready { device } => {
                sides[from].note_contact(stores[from], 500).unwrap();
                waiting[from].extend(sides[from].say_prekeys_left(stores[from]).unwrap());
                told[from].push(NearbyStep::Ready { device });
            }
            NearbyStep::SavePrekeys { secrets } => {
                assert_eq!(secrets.iter().map(|s| (s.is_fallback, s.keys.len())).collect::<Vec<_>>(), [(false, 3200), (true, 32)]);
                waiting[from].extend(sides[from].send_prekeys());
            }
            NearbyStep::KeepPrekeys => sides[from].keep_prekeys(stores[from]).unwrap(),
            NearbyStep::Conflict => {
                sides[from].note_conflict(stores[from]).unwrap();
                told[from].push(NearbyStep::Conflict);
            }
            other => {
                sides[from].note_contact(stores[from], 500).unwrap();
                told[from].push(other);
            }
        }
    }
    told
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

#[test]
fn changes_made_apart_are_settled_with_the_words() {
    let (phones, _) = store("conflict-phone");
    let (macs, _) = store("conflict-mac");
    let new = new_identity(keys(1), "My iPhone".into(), 100).unwrap();
    let secrets = vec![new.change.new_secret().unwrap().bytes];
    new.change.finish(&phones, sign(1, &new.change)).unwrap();
    let words = new.words.join(" ");
    let mut phone = App::new(1, phones, secrets.clone());
    let mut mac = App::new(4, macs, vec![]);
    pair(&mut phone, &mut mac, "My Mac");
    let (tablets, _) = store("conflict-tablet");
    pair(&mut phone, &mut App::new(7, tablets, vec![]), "Tablet");
    meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
    assert_eq!(mac.identity().devices().len(), 3);

    // The phone removes the tablet while the Mac adds another device.
    let id = phone.identity().devices().into_iter().find(|d| d.name.as_deref() == Some("Tablet")).unwrap().id;
    let removal = phone.identity().remove_device(id, 300).unwrap();
    phone.secrets.push(removal.new_secret().unwrap().bytes);
    removal.finish(&phone.store, sign(1, &removal)).unwrap();
    let (others, _) = store("conflict-other");
    pair(&mut mac, &mut App::new(10, others, vec![]), "Studio");

    let told = meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
    assert_eq!(told, [[NearbyStep::Conflict, NearbyStep::Close], [NearbyStep::Conflict, NearbyStep::Close]]);
    let conflict = phone.identity().conflict().unwrap();
    let [removed] = conflict.this_device.changes.as_slice() else { panic!() };
    let [added] = conflict.other.changes.as_slice() else { panic!() };
    assert_eq!((removed.kind, removed.device.as_deref()), (ListChangeKind::Removed, Some("Tablet")));
    assert_eq!((&removed.by, removed.time), (&ListChangeAuthor::ThisDevice, 300));
    assert_eq!((added.kind, added.device.as_deref()), (ListChangeKind::Added, Some("Studio")));
    assert_eq!(added.by, ListChangeAuthor::Other { name: Some("My Mac".into()) });
    assert!(conflict.this_device.can_keep && conflict.other.can_keep);

    let before = phone.identity();
    assert_eq!(before.settle(true, "not my words").err(), Some(BoundError::WrongWords));
    let settlement = before.settle(true, &words).unwrap();
    assert_eq!(settlement.sealed_secrets(), []);
    settlement.finish(&phone.store).unwrap();
    assert_ne!(phone.identity().version(), before.version(), "so that the other devices are told");
    assert_eq!(phone.identity().conflict(), None);

    // The Mac would get the secret from the removal, if it chose the same.
    let settlement = mac.identity().settle(false, &words).unwrap();
    assert_eq!(settlement.sealed_secrets().iter().map(|s| s.number).collect::<Vec<_>>(), [1]);
}
