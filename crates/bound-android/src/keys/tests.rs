//! With a Keystore that's only in memory.
#![allow(unsafe_code, clippy::unwrap_used, clippy::indexing_slicing)]
use std::{
    collections::HashMap,
    ptr::with_exposed_provenance_mut,
    slice,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit, Payload},
};
use ml_dsa::{Signature, VerifyingKey, signature::Verifier};

use super::*;

/// The memory that the address stands for, as the app uses it.
fn memory<'a>(address: u64, length: usize) -> &'a mut [u8] {
    // SAFETY: the engine gives the address of that much memory, which is there until the call returns.
    unsafe { slice::from_raw_parts_mut(with_exposed_provenance_mut(address as usize), length) }
}

fn seal(key: [u8; 32], purpose: &str, secret: &[u8]) -> Vec<u8> {
    let mut nonce = [0; 12];
    getrandom::fill(&mut nonce).unwrap();
    let sealed = Aes256Gcm::new(&key.into()).encrypt(&nonce.into(), Payload { msg: secret, aad: purpose.as_bytes() }).unwrap();
    [&nonce[..], &sealed].concat()
}

fn open(key: [u8; 32], purpose: &str, sealed: &[u8], secret: u64) -> bool {
    let nonce: [u8; 12] = sealed[..12].try_into().unwrap();
    let opened = Aes256Gcm::new(&key.into()).decrypt(&nonce.into(), Payload { msg: &sealed[12..], aad: purpose.as_bytes() });
    opened.map(|opened| memory(secret, opened.len()).copy_from_slice(&opened)).is_ok()
}

/// The keys, which of the owner's were to be kept each time, whether it refuses to seal, and whether the phone has no
/// screen lock.
#[derive(Default)]
struct InMemory(Mutex<HashMap<String, [u8; 32]>>, Mutex<Vec<Vec<Vec<u8>>>>, AtomicBool, AtomicBool);

impl Keystore for InMemory {
    fn make(&self, name: String) -> Option<Made> {
        self.0.lock().unwrap().insert(name, *new_seed().unwrap());
        Some(Made { point: [vec![4], vec![1; 64]].concat(), place: KeyPlace::TrustedEnvironment })
    }
    fn delete(&self, name: String) -> bool {
        self.0.lock().unwrap().remove(&name);
        true
    }
    fn agree(&self, _: String, point: Vec<u8>, secret: u64) -> Agreed {
        if point.len() != 65 {
            return Agreed::NotAPoint;
        }
        memory(secret, 32).fill(7);
        Agreed::Done
    }
    fn seal(&self, name: String, purpose: String, secret: u64, length: u32) -> Option<Vec<u8>> {
        if self.2.load(Relaxed) {
            return None;
        }
        let key = *self.0.lock().unwrap().entry(name).or_insert_with(|| *new_seed().unwrap());
        Some(seal(key, &purpose, memory(secret, length as usize)))
    }
    fn open(&self, name: String, purpose: String, sealed: Vec<u8>, secret: u64) -> bool {
        self.0.lock().unwrap().get(&name).is_some_and(|key| open(*key, &purpose, &sealed, secret))
    }
    fn keep_owners(&self, sealed: Vec<Vec<u8>>) -> bool {
        self.1.lock().unwrap().push(sealed);
        true
    }
    /// As on Android, where removing the lock deletes the key.
    fn owners(&self, sealed: Option<Vec<u8>>) -> OwnersLockState {
        match (sealed, self.3.load(Relaxed)) {
            (Some(sealed), _) if sealed.len() < 60 => OwnersLockState::Nameless,
            (_, false) => OwnersLockState::There,
            (Some(_), true) => OwnersLockState::Deleted,
            (None, true) => OwnersLockState::NoScreenLock,
        }
    }
}

/// Works once, as after a fingerprint.
struct Once(Mutex<Option<[u8; 32]>>);

fn once(key: [u8; 32]) -> Arc<Once> {
    Arc::new(Once(Mutex::new(Some(key))))
}

impl OwnersKey for Once {
    fn seal(&self, purpose: String, secret: u64, length: u32) -> Option<Vec<u8>> {
        Some(seal(self.0.lock().unwrap().take()?, &purpose, memory(secret, length as usize)))
    }
    fn open(&self, purpose: String, sealed: Vec<u8>, secret: u64) -> bool {
        self.0.lock().unwrap().take().is_some_and(|key| open(key, &purpose, &sealed, secret))
    }
}

fn is_signed(public: &[u8], signature: &[u8]) -> bool {
    let public = VerifyingKey::<MlDsa65>::decode(public.try_into().unwrap());
    public.verify(b"hello", &Signature::decode(signature.try_into().unwrap()).unwrap()).is_ok()
}

struct Here(PathBuf);

impl Here {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-android-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Self(folder)
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const KEY: [u8; 32] = [9; 32];

/// The engine asks, and the owner confirms.
fn yes(safe: &AndroidSafe, key: Arc<dyn OwnersKey>) -> bool {
    safe.admin_asked(1);
    safe.confirmed(1, key)
}

fn refuses(keys: &Arc<dyn Keys>) -> bool {
    matches!(keys.sign_as_admin(b"hello"), Err(Failure::NotConfirmed))
}

#[test]
fn setting_up_seals_the_owners_key_with_one_confirmation() {
    let (here, safe) = (Here::new("set-up"), AndroidSafe::new(Arc::new(InMemory::default())));
    assert!(safe.owners_file() == OwnersFile::New);
    assert!(yes(&safe, once(KEY)));
    let keys = safe.make_keys(&here.0, "a").unwrap();
    // As often as what was confirmed takes.
    for _ in 0..2 {
        assert!(is_signed(&keys.admin_public().unwrap(), &keys.sign_as_admin(b"hello").unwrap()));
    }
    safe.admin_done();
    assert!(refuses(&keys) && matches!(safe.owners_file(), OwnersFile::Sealed { .. }));

    // Each confirmation opens it again, also after a restart.
    let again = AndroidSafe::new(safe.keystore.clone());
    let keys = again.open_keys(&here.0, "a").unwrap();
    assert!(refuses(&keys));
    assert!(yes(&again, once(KEY)));
    assert!(is_signed(&keys.admin_public().unwrap(), &keys.sign_as_admin(b"hello").unwrap()));
    again.admin_done();
    assert!(refuses(&keys));
    // Another key, as after the owner removed their screen lock.
    assert!(!yes(&again, once([8; 32])) && refuses(&keys));
}

#[test]
fn joining_seals_the_owners_key_once_they_confirm() {
    let (here, safe) = (Here::new("join"), AndroidSafe::new(Arc::new(InMemory::default())));
    let keys = safe.make_keys(&here.0, "a").unwrap();
    assert!(refuses(&keys) && safe.owners_file() == OwnersFile::New);
    // They said no, and then tried again.
    safe.admin_done();
    let used = once(KEY);
    used.0.lock().unwrap().take();
    assert!(!yes(&safe, used) && refuses(&keys));
    assert!(yes(&safe, once(KEY)) && matches!(safe.owners_file(), OwnersFile::Sealed { .. }));
    assert!(is_signed(&keys.admin_public().unwrap(), &keys.sign_as_admin(b"hello").unwrap()));
    safe.admin_done();
    assert!(refuses(&keys));
}

#[test]
fn a_confirmation_that_made_nothing_is_over_with_it() {
    let (here, safe) = (Here::new("nothing"), AndroidSafe::new(Arc::new(InMemory::default())));
    assert!(yes(&safe, once(KEY)));
    safe.admin_done();
    let keys = safe.make_keys(&here.0, "a").unwrap();
    assert!(refuses(&keys) && safe.owners_file() == OwnersFile::New);
}

#[test]
fn the_devices_keys_work_without_the_owner_and_cant_be_swapped() {
    let (here, safe) = (Here::new("device"), AndroidSafe::new(Arc::new(InMemory::default())));
    let keys = safe.make_keys(&here.0, "a").unwrap();
    assert!(is_signed(&keys.signing_public().unwrap(), &keys.sign(b"hello").unwrap()));
    let public = <MlKem768 as Kem>::PublicKey::from_bytes(&keys.ml_kem_public().unwrap()).unwrap();
    let (secret, share) = MlKem768::encap(&public, None).unwrap();
    assert_eq!(keys.decapsulate(&share.to_bytes()).unwrap(), secret.0.to_vec());
    assert_eq!(keys.agree(&[4; 65]).unwrap(), Some(vec![7; 32]));
    assert_eq!(keys.agree(&[4; 3]).unwrap(), None);

    // Sealed as 32 bytes by the same AES key, but for something else.
    let place = here.0.join("a");
    yes(&safe, Arc::new(Lent(safe.keystore.clone())));
    fs::copy(place.join(OWNERS), place.join(SIGNING)).unwrap();
    assert!(keys.sign(b"hello").is_err());

    safe.destroy_keys(&here.0, "a").unwrap();
    assert!(!place.exists() && keys.decapsulate(&share.to_bytes()).is_err());
    safe.destroy_keys(&here.0, "a").unwrap();
}

/// Seals the owner's key with the one for the device's.
struct Lent(Arc<dyn Keystore>);

impl OwnersKey for Lent {
    fn seal(&self, purpose: String, secret: u64, length: u32) -> Option<Vec<u8>> {
        self.0.seal("a".into(), purpose, secret, length)
    }
    fn open(&self, purpose: String, sealed: Vec<u8>, secret: u64) -> bool {
        self.0.open("a".into(), purpose, sealed, secret)
    }
}

#[test]
fn nothing_secret_is_on_the_disk() {
    let (here, safe) = (Here::new("disk"), AndroidSafe::new(Arc::new(InMemory::default())));
    let keys = safe.make_keys(&here.0, "a").unwrap();
    let seed = safe.owner().unsealed.as_ref().unwrap().seed.clone();
    yes(&safe, once(KEY));
    let signing = safe.keys(&here.0, "a", Public::read(&fs::read(here.0.join("a/public")).unwrap()).unwrap()).open::<32>(SIGNING).unwrap();
    let mut files = 0;
    for file in fs::read_dir(here.0.join("a")).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        assert!(![&seed, &signing].iter().any(|seed| bytes.windows(32).any(|part| part == &seed[..])));
        files += 1;
    }
    assert_eq!(files, 4);
    drop(keys);
    let sealed = safe.seal("one", b"a secret").unwrap();
    assert_eq!(safe.open("one", &sealed).unwrap(), b"a secret");
    assert!(safe.open("other", &sealed).is_err() && safe.open("one", b"short").is_err());
}

#[test]
fn a_late_yes_opens_nothing() {
    let (here, safe) = (Here::new("late"), AndroidSafe::new(Arc::new(InMemory::default())));
    assert!(!safe.confirmed(1, once(KEY)), "nobody asked");
    assert!(yes(&safe, once(KEY)));
    let keys = safe.make_keys(&here.0, "a").unwrap();
    safe.admin_done();
    assert!(!safe.confirmed(1, once(KEY)) && refuses(&keys), "it's over");
    safe.admin_asked(2);
    assert!(!safe.confirmed(1, once(KEY)) && refuses(&keys), "something else is asked");
    assert!(safe.confirmed(2, once(KEY)) && !refuses(&keys));
}

#[test]
fn a_damaged_owners_key_is_lost_but_can_be_deleted() {
    let store = Arc::new(InMemory::default());
    let (here, safe) = (Here::new("damaged"), AndroidSafe::new(store.clone()));
    assert!(yes(&safe, once(KEY)));
    let keys = safe.make_keys(&here.0, "a").unwrap();
    safe.admin_done();
    let file = here.0.join("a").join(OWNERS);
    let whole = fs::read(&file).unwrap();
    safe.open_keys(&here.0, "a").unwrap();
    assert_eq!(*store.1.lock().unwrap().last().unwrap(), [whole], "only this one is needed");
    let keys = {
        drop(keys);
        safe.open_keys(&here.0, "a").unwrap()
    };

    let state = || safe.owners_key();
    let gone = OwnersKeyState::Lost { why: "The key for that is gone." };
    assert_eq!(state(), OwnersKeyState::There);
    store.3.store(true, Relaxed);
    assert!(matches!(state(), OwnersKeyState::Lost { why } if why.starts_with("Its screen lock was removed")));
    store.3.store(false, Relaxed);
    fs::write(&file, "damaged").unwrap();
    assert_eq!(state(), gone);
    fs::remove_file(&file).unwrap();
    assert_eq!(state(), gone);
    assert!(safe.owners_file() == OwnersFile::Lost && !yes(&safe, once(KEY)) && refuses(&keys));
    fs::create_dir(&file).unwrap();
    assert!(safe.owners_file() == OwnersFile::Unreadable && state() == OwnersKeyState::Unknown);
    safe.destroy_keys(&here.0, "a").unwrap();
    assert!(!here.0.join("a").exists() && store.1.lock().unwrap().last().unwrap().is_empty());
    assert!(safe.owners_file() == OwnersFile::New && state() == OwnersKeyState::There);
    // Without a screen lock, none can be made.
    store.3.store(true, Relaxed);
    assert_eq!(state(), OwnersKeyState::NoScreenLock);
}

#[test]
fn nothing_is_left_of_keys_that_dont_work() {
    let store = Arc::new(InMemory::default());
    let (here, safe) = (Here::new("fails"), AndroidSafe::new(store.clone()));
    store.2.store(true, Relaxed);
    assert!(safe.make_keys(&here.0, "a").is_err());
    assert!(!here.0.join("a").exists() && store.0.lock().unwrap().is_empty());
    assert!(safe.owners_file() == OwnersFile::New);
}
