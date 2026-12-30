//! Devices that do what an app does.
// Each test file uses only some of these.
#[allow(dead_code)]
#[path = "../../../bound-relay/tests/http/apple.rs"]
pub mod apple;
#[allow(dead_code)]
pub mod people;
#[allow(dead_code)]
pub mod privacy;
#[allow(dead_code)]
pub mod relay;

use std::sync::Arc;

use bound_ffi::*;
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};
use p256::ecdsa::{SigningKey, signature::Signer};

pub fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
pub fn keys(first: u8) -> DeviceKeys {
    let public = |n| key(n).verifying_key().to_sec1_point(false).as_bytes().to_vec();
    DeviceKeys { signing: public(first), agreement: public(first + 1), admin: public(first + 2), in_hardware: true }
}
pub fn sign(first: u8, change: &PendingChange) -> Vec<u8> {
    sign_bytes(first, &change.to_sign())
}
pub fn sign_bytes(first: u8, bytes: &[u8]) -> Vec<u8> {
    let signature: p256::ecdsa::Signature = key(first + 2).sign(bytes);
    signature.to_bytes().to_vec()
}
pub fn store(test: &str) -> (Arc<BoundStore>, String) {
    let path = std::env::temp_dir().join(format!("bound-ffi-{test}-{}.sqlite", std::process::id()));
    for ending in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ending}", path.display()));
    }
    let path = path.to_str().unwrap().to_owned();
    (BoundStore::open(path.clone()).unwrap(), path)
}

/// One device, doing what an app does.
pub struct App {
    pub first_key: u8,
    pub store: Arc<BoundStore>,
    pub secrets: Vec<Vec<u8>>,
    pub pairing: Option<Arc<Pairing>>,
    pub finished: bool,
    /// When people are added, in seconds since 1970.
    pub now: u64,
}
impl App {
    pub fn new(first_key: u8, store: Arc<BoundStore>, secrets: Vec<Vec<u8>>) -> Self {
        Self { first_key, store, secrets, pairing: None, finished: false, now: 200 }
    }
    pub fn pairing(&self) -> Arc<Pairing> {
        self.pairing.clone().unwrap()
    }
    pub fn identity(&self) -> Arc<Identity> {
        self.store.identity(keys(self.first_key), self.secrets.clone()).unwrap().unwrap()
    }
    /// Carries out the steps, and returns the bytes to send. The user agrees to everything.
    pub fn carry_out(&mut self, steps: Vec<PairingStep>) -> Vec<u8> {
        let mut out = vec![];
        for step in steps {
            let more = match step {
                PairingStep::Send { bytes, .. } => {
                    out.extend(bytes);
                    continue;
                }
                PairingStep::AskToAdd { .. } | PairingStep::AskToJoin { .. } | PairingStep::AskToAddPerson { .. } => self.pairing().accept(self.now),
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
pub fn talk(phone: &mut App, mac: &mut App) {
    assert_eq!(mac.pairing().opened(1), []);
    let mut to_mac = phone.carry_out(phone.pairing().opened(1));
    while !to_mac.is_empty() {
        let to_phone = mac.carry_out(mac.pairing().received(1, &to_mac));
        to_mac = phone.carry_out(phone.pairing().received(1, &to_phone));
    }
    assert!(phone.finished && mac.finished);
}

/// Adds a new device by scanning its code.
pub fn pair(phone: &mut App, new: &mut App, name: &str) {
    let shown = Pairing::show_code(&PairingParty::new_device(keys(new.first_key), name.into()).unwrap()).unwrap();
    let address = PairingAddress { ip: "192.168.1.5".into(), port: 4000 };
    let text = shown.code_text(vec![address]).unwrap();
    let scanned = Pairing::scanned(&PairingParty::existing(phone.identity()).unwrap(), &text).unwrap();
    (phone.pairing, new.pairing) = (Some(scanned), Some(shown));
    talk(phone, new);
}

pub struct TestSigner(pub u8);
impl DeviceSigner for TestSigner {
    fn sign(&self, message: Vec<u8>) -> Option<Vec<u8>> {
        let signature: p256::ecdsa::Signature = key(self.0).sign(&message);
        Some(signature.to_bytes().to_vec())
    }
}

pub fn no_transfers(store: &Arc<BoundStore>) -> Arc<Transfers> {
    Transfers::new(store.clone(), std::env::temp_dir().to_str().unwrap()).unwrap()
}

/// The first device connects to the second. Returns what each app was told.
pub fn meet(one: (&Identity, u8, &Arc<BoundStore>), two: (&Identity, u8, &Arc<BoundStore>)) -> [Vec<NearbyStep>; 2] {
    let name = two.0.advertised_name(1_000).unwrap();
    let secret = one.0.recognize(&name, 1_100).unwrap();
    let sides = [
        NearbyConnection::connecting(one.0, Arc::new(TestSigner(one.1)), secret, no_transfers(one.2)).unwrap(),
        NearbyConnection::accepting(two.0, Arc::new(TestSigner(two.1)), no_transfers(two.2), None).unwrap(),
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

/// Opens an offer with this device's agreement key, if it still has the prekey.
pub fn open_file_key(first_key: u8, prekeys: &[NewPrekeySecrets], key: &SealedFileKey) -> Option<OpenedFileKey> {
    let (batch, place) = prekeys.iter().find_map(|batch| Some((batch, find_prekey(&batch.keys, &key.prekey)? as usize)))?;
    Some(OpenedFileKey { inner: open_inner(first_key, key), prekey: batch.keys[place * 32..][..32].to_vec() })
}

/// What only this device's agreement key can open.
pub fn open_inner(first_key: u8, key: &SealedFileKey) -> Vec<u8> {
    open_sealed(first_key, (&key.encapsulated_key, &key.ciphertext), b"bound/v1/transfer/device", &key.context).unwrap()
}

/// A note's key, if one of these is for this device.
#[allow(dead_code)]
pub fn open_note_key(first_key: u8, keys: &[SealedNoteKey], context: &[u8]) -> Option<Vec<u8>> {
    keys.iter().find_map(|key| open_sealed(first_key, (&key.encapsulated_key, &key.ciphertext), b"bound/v1/person/note", context))
}

fn open_sealed(first_key: u8, (share, ciphertext): (&[u8], &[u8]), info: &[u8], context: &[u8]) -> Option<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let own = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[first_key + 1; 32]).unwrap();
    let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(share).unwrap();
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &own, &share, info).unwrap();
    receiver.open(ciphertext, context).ok()
}
