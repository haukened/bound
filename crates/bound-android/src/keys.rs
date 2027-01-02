//! This phone's keys. Android's secure hardware makes the P-256 key and never gives it away. It can't make post-quantum
//! keys yet, so those are made here, and only lie on the disk sealed by AES keys that stay in the hardware:
//!
//! - The device's two keys can be opened while the phone is locked, as it receives then too.
//! - The owner's key has an AES key of its own, which the hardware uses once for each fingerprint or PIN.
//!
//! An opened key is in memory only while it's used. The owner's is there from their confirmation until what they
//! confirmed is over.
//!
//! Nothing here calls Android. That's up to the app, through [`Keystore`] and [`OwnersKey`].
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use hpke::{Deserializable, Kem, Serializable, kem::MlKem768};
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair, Signer},
};
use zeroize::Zeroizing;

use bound_engine::platform::{Done, Failure, Keys, OwnersKeyState, Safe};

const DAMAGED: Failure = Failure::Other("keys", None);
const REFUSED: Failure = Failure::Other("keystore", None);
/// What seals everything else that Bound keeps.
const SECRETS: &str = "secrets";
/// The longest key that's sealed, which is the one for ML-KEM.
const LONGEST: usize = 64;
/// AES-GCM's nonce and tag, which come on top of what's sealed.
const ADDED: usize = 12 + 16;

/// Where Android keeps keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum KeyPlace {
    /// A chip of its own.
    StrongBox,
    /// A part of the processor that Android can't look into.
    TrustedEnvironment,
    /// Only Android itself guards them, as on an emulator.
    Software,
}

/// What came of making keys.
#[derive(Clone, uniffi::Record)]
pub struct Made {
    /// The public P-256 key, as an uncompressed point.
    pub point: Vec<u8>,
    /// The worst place of any of them.
    pub place: KeyPlace,
}

/// What came of agreeing on a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Agreed {
    /// It's there.
    Done,
    /// That wasn't a point on the curve.
    NotAPoint,
    /// Android refused.
    Refused,
}

/// Android's Keystore. Nothing here asks the owner.
///
/// A secret never passes as bytes, as what carries those isn't wiped. Instead there's the address of memory that's wiped
/// here, valid until the call returns. The app wipes its own copy.
#[uniffi::export(with_foreign)]
pub trait Keystore: Send + Sync {
    /// Makes a P-256 key for agreement and an AES-256 key, which both belong to this name, and tries them. If either doesn't
    /// work, neither is left.
    fn make(&self, name: String) -> Option<Made>;
    /// Deletes them, if they're there. Returns whether they're gone.
    fn delete(&self, name: String) -> bool;
    /// Writes the 32 bytes that the P-256 key shares with this point.
    fn agree(&self, name: String, point: Vec<u8>, secret: u64) -> Agreed;
    /// Encrypts a secret of this length with AES-GCM, and returns the nonce, that and the tag. Opening it takes the same
    /// purpose. Makes the AES key if there's none.
    fn seal(&self, name: String, purpose: String, secret: u64, length: u32) -> Option<Vec<u8>>;
    /// Writes what was sealed.
    fn open(&self, name: String, purpose: String, sealed: Vec<u8>, secret: u64) -> bool;
    /// Deletes every AES key for an owner's key, except for those that sealed one of these, and one that the owner is being
    /// asked to unlock. What's damaged names no key. Returns whether they're gone.
    fn keep_owners(&self, sealed: Vec<Vec<u8>>) -> bool;
    /// How the AES key is that sealed this, or whether one could be made if that's nothing. Never asks the owner.
    fn owners(&self, sealed: Option<Vec<u8>>) -> OwnersLockState;
}

/// What Android knows of the AES key for the owner's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum OwnersLockState {
    /// The owner can unlock it, or there's none yet and one can be made.
    There,
    /// The phone has no screen lock, and the key isn't known to be gone.
    NoScreenLock,
    /// Android has deleted it, or will never let anyone use it again.
    Deleted,
    /// The file is damaged, and names none.
    Nameless,
    /// Android can't say now.
    Unknown,
}

/// The AES key for the owner's key, unlocked for one use by their fingerprint or PIN. So only one of these works, and once.
#[uniffi::export(with_foreign)]
pub trait OwnersKey: Send + Sync {
    /// As in [`Keystore`]. What it returns has to say which AES key it was, too.
    fn seal(&self, purpose: String, secret: u64, length: u32) -> Option<Vec<u8>>;
    /// Writes the 32 bytes that were sealed.
    fn open(&self, purpose: String, sealed: Vec<u8>, secret: u64) -> bool;
}

/// The owner's key as it lies on the disk.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum OwnersFile {
    /// There's none yet. Have Android make an AES key, and let the owner unlock that, to seal the one that's made now.
    New,
    /// For their fingerprint or PIN to open.
    Sealed {
        /// All of the file.
        sealed: Vec<u8>,
    },
    /// It should be there and isn't.
    Lost,
    /// It can't be read now. Trying again may help.
    Unreadable,
}

/// Gives the engine its keys.
#[derive(uniffi::Object)]
pub struct AndroidSafe {
    keystore: Arc<dyn Keystore>,
    owner: Arc<Mutex<Owner>>,
}

/// The owner's key, as far as it's in use.
#[derive(Default)]
struct Owner {
    /// Which question they're being asked.
    asked: Option<u32>,
    /// The keys that the engine uses now.
    keys: Weak<AndroidKeys>,
    /// Made before the owner was asked, so nothing could seal it yet. It's on no disk.
    unsealed: Option<Seed>,
    /// Confirmed before there's a key to seal.
    unlocked: Option<Arc<dyn OwnersKey>>,
    /// What they confirmed can be signed with this.
    opened: Option<Seed>,
}

/// The owner's key itself.
struct Seed {
    /// Which keys it belongs to.
    name: String,
    seed: Zeroizing<[u8; 32]>,
}

#[uniffi::export]
impl AndroidSafe {
    /// There's only one while the app runs.
    #[uniffi::constructor]
    pub fn new(keystore: Arc<dyn Keystore>) -> Arc<Self> {
        Arc::new(Self { keystore, owner: Arc::default() })
    }

    /// What the owner's fingerprint or PIN is needed for now.
    pub fn owners_file(&self) -> OwnersFile {
        let owner = self.owner();
        let Some(keys) = owner.keys.upgrade().filter(|_| owner.unsealed.is_none()) else { return OwnersFile::New };
        match fs::read(keys.file(OWNERS)) {
            Ok(sealed) => OwnersFile::Sealed { sealed },
            Err(error) if error.kind() == ErrorKind::NotFound => OwnersFile::Lost,
            Err(_) => OwnersFile::Unreadable,
        }
    }

    /// The owner has confirmed what the engine asked with this number. Call this before telling the engine. Returns false if
    /// the key doesn't work or that question is over, and then nothing was confirmed.
    pub fn confirmed(&self, number: u32, key: Arc<dyn OwnersKey>) -> bool {
        let mut owner = self.owner();
        if owner.asked != Some(number) {
            return false;
        }
        (owner.opened, owner.unlocked) = (None, None);
        let keys = owner.keys.upgrade();
        if let Some(seed) = owner.unsealed.take() {
            let is_sealed = keys.is_some_and(|keys| keys.name == seed.name && keys.keep_owners(&*key, &seed).is_ok());
            *if is_sealed { &mut owner.opened } else { &mut owner.unsealed } = Some(seed);
            return is_sealed;
        }
        let Some(keys) = keys else {
            owner.unlocked = Some(key);
            return true;
        };
        let Ok(sealed) = fs::read(keys.file(OWNERS)) else { return false };
        let mut seed = Zeroizing::new([0; 32]);
        if !key.open(keys.owners_purpose(), sealed, address(&mut *seed)) {
            return false;
        }
        owner.opened = Some(Seed { name: keys.name.clone(), seed });
        true
    }
}

impl AndroidSafe {
    fn owner(&self) -> MutexGuard<'_, Owner> {
        self.owner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keys(&self, folder: &Path, name: &str, public: Public) -> Arc<AndroidKeys> {
        let (folder, name) = (folder.join(name), name.to_owned());
        let keys = Arc::new(AndroidKeys { folder, name, public, keystore: self.keystore.clone(), owner: self.owner.clone() });
        self.owner().keys = Arc::downgrade(&keys);
        keys
    }

    /// Deletes the AES keys that sealed no owner's key which is still there, such as when Bound was stopped between making
    /// one and using it.
    fn delete_unused(&self, folder: &Path, except: Option<&str>) -> Done {
        let mut sealed = vec![];
        if folder.exists() {
            for place in fs::read_dir(folder)? {
                let place = place?;
                if except.is_some_and(|name| place.file_name() == name) {
                    continue;
                }
                match fs::read(place.path().join(OWNERS)) {
                    Err(error) if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Err(error.into()),
                    Err(_) => {}
                    Ok(one) => sealed.push(one),
                }
            }
        }
        if self.keystore.keep_owners(sealed) { Ok(()) } else { Err(REFUSED) }
    }

    fn make(&self, folder: &Path, name: &str) -> Done<Arc<AndroidKeys>> {
        let made = self.keystore.make(name.into()).ok_or(REFUSED)?;
        let (mut signing, owners, mut ml_kem) = (new_seed::<32>()?, new_seed::<32>()?, new_seed::<64>()?);
        let public = Public {
            signing: signer(&signing).verifying_key().encode().to_vec(),
            owners: signer(&owners).verifying_key().encode().to_vec(),
            ml_kem: MlKem768::sk_to_pk(&opener(&ml_kem)?).to_bytes().to_vec(),
            point: made.point,
            place: made.place,
        };
        fs::create_dir_all(folder.join(name))?;
        let keys = self.keys(folder, name, public);
        keys.seal(SIGNING, &mut *signing)?;
        keys.seal(ML_KEM, &mut *ml_kem)?;
        keep(&keys.file(PUBLIC), &keys.public.written())?;
        let (seed, mut owner) = (Seed { name: name.into(), seed: owners }, self.owner());
        (owner.opened, owner.unsealed) = (None, None);
        match owner.unlocked.take() {
            Some(key) => {
                keys.keep_owners(&*key, &seed)?;
                owner.opened = Some(seed);
            }
            None => owner.unsealed = Some(seed),
        }
        drop(owner);
        Ok(keys)
    }
}

impl Safe for AndroidSafe {
    fn make_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        // It's only tidying, and comes again.
        let _ = self.delete_unused(folder, None);
        match self.make(folder, name) {
            Ok(keys) => Ok(keys),
            Err(error) => {
                let _ = self.destroy_keys(folder, name);
                Err(error)
            }
        }
    }

    fn open_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        let _ = self.delete_unused(folder, None);
        let public = Public::read(&fs::read(folder.join(name).join(PUBLIC))?).ok_or(DAMAGED)?;
        Ok(self.keys(folder, name, public))
    }

    fn destroy_keys(&self, folder: &Path, name: &str) -> Done {
        let (place, mut owner) = (folder.join(name), self.owner());
        owner.unsealed.take_if(|seed| seed.name == name);
        owner.opened.take_if(|seed| seed.name == name);
        if owner.keys.upgrade().is_some_and(|keys| keys.name == name) {
            owner.keys = Weak::new();
        }
        drop(owner);
        // Once the keys in the hardware are gone, nobody can open the files any more. The owner's goes as one that's not
        // needed, so nothing reads its file, which may be damaged.
        let is_gone = self.keystore.delete(name.into());
        self.delete_unused(folder, Some(name))?;
        if !is_gone {
            return Err(REFUSED);
        }
        if place.exists() { Ok(fs::remove_dir_all(place)?) } else { Ok(()) }
    }

    fn seal(&self, name: &str, secret: &[u8]) -> Done<Vec<u8>> {
        let mut secret = Zeroizing::new(secret.to_vec());
        self.keystore.seal(SECRETS.into(), secret_purpose(name), address(&mut secret), secret.len() as u32).ok_or(REFUSED)
    }

    fn open(&self, name: &str, sealed: &[u8]) -> Done<Vec<u8>> {
        let mut secret = vec![0; sealed.len().checked_sub(ADDED).ok_or(DAMAGED)?];
        if self.keystore.open(SECRETS.into(), secret_purpose(name), sealed.into(), address(&mut secret)) { Ok(secret) } else { Err(REFUSED) }
    }

    fn admin_asked(&self, number: u32) {
        let mut owner = self.owner();
        (owner.asked, owner.opened, owner.unlocked) = (Some(number), None, None);
    }

    fn admin_done(&self) {
        let mut owner = self.owner();
        (owner.asked, owner.opened, owner.unlocked) = (None, None, None);
    }

    fn owners_key(&self) -> OwnersKeyState {
        const GONE: OwnersKeyState = OwnersKeyState::Lost { why: "The key for that is gone." };
        let sealed = match self.owners_file() {
            OwnersFile::New => None,
            OwnersFile::Sealed { sealed } => Some(sealed),
            OwnersFile::Lost => return GONE,
            OwnersFile::Unreadable => return OwnersKeyState::Unknown,
        };
        match self.keystore.owners(sealed) {
            OwnersLockState::There => OwnersKeyState::There,
            OwnersLockState::NoScreenLock => OwnersKeyState::NoScreenLock,
            OwnersLockState::Deleted => OwnersKeyState::Lost { why: "Its screen lock was removed, and Android then deleted the key for that." },
            OwnersLockState::Nameless => GONE,
            OwnersLockState::Unknown => OwnersKeyState::Unknown,
        }
    }
}

const PUBLIC: &str = "public";
const SIGNING: &str = "signing";
const ML_KEM: &str = "ml-kem";
const OWNERS: &str = "owner";

/// What everybody may know, and where the keys are. It's in a file, as the owner's can't be found out without them.
struct Public {
    signing: Vec<u8>,
    owners: Vec<u8>,
    ml_kem: Vec<u8>,
    point: Vec<u8>,
    place: KeyPlace,
}

impl Public {
    fn written(&self) -> Vec<u8> {
        let place = match self.place {
            KeyPlace::StrongBox => 2,
            KeyPlace::TrustedEnvironment => 1,
            KeyPlace::Software => 0,
        };
        [&self.signing[..], &self.owners, &self.ml_kem, &self.point, &[place]].concat()
    }

    fn read(all: &[u8]) -> Option<Self> {
        let (signing, rest) = all.split_at_checked(1952)?;
        let (owners, rest) = rest.split_at_checked(1952)?;
        let (ml_kem, rest) = rest.split_at_checked(1184)?;
        let (point, place) = rest.split_at_checked(65)?;
        let place = match place {
            [2] => KeyPlace::StrongBox,
            [1] => KeyPlace::TrustedEnvironment,
            [0] => KeyPlace::Software,
            _ => return None,
        };
        Some(Self { signing: signing.into(), owners: owners.into(), ml_kem: ml_kem.into(), point: point.into(), place })
    }
}

struct AndroidKeys {
    folder: PathBuf,
    name: String,
    public: Public,
    keystore: Arc<dyn Keystore>,
    owner: Arc<Mutex<Owner>>,
}

impl AndroidKeys {
    fn file(&self, what: &str) -> PathBuf {
        self.folder.join(what)
    }

    /// Goes into the seal, so that no file opens in place of another.
    fn purpose(&self, what: &str) -> String {
        format!("Bound key 1, {what}, {}", self.name)
    }

    /// Also has the beginning of the public key, so that nobody can put another one next to it.
    fn owners_purpose(&self) -> String {
        let start: String = self.public.owners.iter().take(32).map(|byte| format!("{byte:02x}")).collect();
        format!("{}, {start}", self.purpose(OWNERS))
    }

    fn seal(&self, what: &str, secret: &mut [u8]) -> Done {
        let length = secret.len() as u32;
        let sealed = self.keystore.seal(self.name.clone(), self.purpose(what), address(secret), length);
        keep(&self.file(what), &sealed.ok_or(REFUSED)?)
    }

    fn open<const N: usize>(&self, what: &str) -> Done<Zeroizing<[u8; N]>> {
        const { assert!(N <= LONGEST) };
        let (sealed, mut secret) = (fs::read(self.file(what))?, Zeroizing::new([0; N]));
        // The app writes as much as was sealed.
        if sealed.len() != N + ADDED {
            return Err(DAMAGED);
        }
        if self.keystore.open(self.name.clone(), self.purpose(what), sealed, address(&mut *secret)) { Ok(secret) } else { Err(REFUSED) }
    }

    fn keep_owners(&self, key: &dyn OwnersKey, seed: &Seed) -> Done {
        let sealed = key.seal(self.owners_purpose(), address(&mut *seed.seed.clone()), 32);
        keep(&self.file(OWNERS), &sealed.ok_or(REFUSED)?)
    }
}

impl Keys for AndroidKeys {
    fn place(&self) -> String {
        match self.public.place {
            KeyPlace::StrongBox => "locked by this phone's security chip",
            KeyPlace::TrustedEnvironment => "locked by this phone's secure hardware",
            KeyPlace::Software => "in Android, in software",
        }
        .into()
    }
    /// The post-quantum keys are used outside of the hardware, so this can't say yes.
    fn in_hardware(&self) -> bool {
        false
    }
    fn signing_public(&self) -> Done<Vec<u8>> {
        Ok(self.public.signing.clone())
    }
    fn admin_public(&self) -> Done<Vec<u8>> {
        Ok(self.public.owners.clone())
    }
    fn ml_kem_public(&self) -> Done<Vec<u8>> {
        Ok(self.public.ml_kem.clone())
    }
    fn point(&self) -> Done<Vec<u8>> {
        Ok(self.public.point.clone())
    }
    fn sign(&self, message: &[u8]) -> Done<Vec<u8>> {
        Ok(signer(&*self.open(SIGNING)?).sign(message).encode().to_vec())
    }
    fn sign_as_admin(&self, message: &[u8]) -> Done<Vec<u8>> {
        let owner = self.owner.lock().unwrap_or_else(PoisonError::into_inner);
        let opened = owner.opened.as_ref().filter(|seed| seed.name == self.name).ok_or(Failure::NotConfirmed)?;
        Ok(signer(&opened.seed).sign(message).encode().to_vec())
    }
    fn decapsulate(&self, share: &[u8]) -> Done<Vec<u8>> {
        let share = <MlKem768 as Kem>::EncappedKey::from_bytes(share).map_err(|_| DAMAGED)?;
        let key = opener(&*self.open(ML_KEM)?)?;
        Ok(MlKem768::decap(&key, None, &share).map_err(|_| DAMAGED)?.0.to_vec())
    }
    fn agree(&self, point: &[u8]) -> Done<Option<Vec<u8>>> {
        let mut secret = vec![0; 32];
        match self.keystore.agree(self.name.clone(), point.into(), address(&mut secret)) {
            Agreed::Done => Ok(Some(secret)),
            Agreed::NotAPoint => Ok(None),
            Agreed::Refused => Err(REFUSED),
        }
    }
}

/// Goes into the seal of a secret, so that none opens in place of another.
fn secret_purpose(name: &str) -> String {
    format!("Bound secret 1, {name}")
}

/// Where the app finds or puts a secret.
fn address(secret: &mut [u8]) -> u64 {
    secret.as_mut_ptr().expose_provenance() as u64
}

fn new_seed<const N: usize>() -> Done<Zeroizing<[u8; N]>> {
    let mut seed = Zeroizing::new([0; N]);
    getrandom::fill(&mut *seed)?;
    Ok(seed)
}

fn signer(seed: &[u8; 32]) -> SigningKey<MlDsa65> {
    SigningKey::from_seed(seed.into())
}

fn opener(seed: &[u8; 64]) -> Done<<MlKem768 as Kem>::PrivateKey> {
    <MlKem768 as Kem>::PrivateKey::from_bytes(seed).map_err(|_| DAMAGED)
}

/// Writes a file that's whole or not there.
fn keep(file: &Path, bytes: &[u8]) -> Done {
    let unfinished = file.with_extension("new");
    let mut new = fs::File::create(&unfinished)?;
    new.write_all(bytes)?;
    new.sync_all()?;
    Ok(fs::rename(unfinished, file)?)
}

#[cfg(test)]
mod tests;
