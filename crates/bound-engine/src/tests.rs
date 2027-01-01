//! What tests have for a system: on Windows the real one, and elsewhere what stands in for it. Bluetooth never is real.
#[cfg(windows)]
#[path = "../../bound-windows/src/windows/mod.rs"]
mod real;
#[path = "../../bound-stand-ins/src/lib.rs"]
pub mod stand_ins;

use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

use bound_ffi::BoundError;

use crate::platform::{Done, Failure, Kept, Keys, OwnersKeyState, Phone, Photos, Platform, Safe};

pub fn platform() -> Platform {
    let platform = stand_ins::platform();
    #[cfg(windows)]
    let platform = Platform { radio: platform.radio, ..real::platform() };
    platform
}

/// What a phone has, and its photo library.
pub fn phone(scans: bool) -> (Phone, Arc<Library>) {
    let library = Arc::new(Library::default());
    (Phone { scans, is_metered: false, cellular: Arc::new(Vec::new), photos: library.clone() }, library)
}

/// The owner's key is gone for good.
pub const KEY_LOST: OwnersKeyState = OwnersKeyState::Lost { why: "Its lock is gone." };

/// A photo library that only remembers.
#[derive(Default)]
pub struct Library(Mutex<Shelf>);

#[derive(Default)]
pub struct Shelf {
    /// What's in each entry that was made, and whether it's finished. `None` once it's gone.
    pub entries: Vec<Option<(Vec<u8>, bool)>>,
    /// What goes wrong.
    pub trouble: Trouble,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Trouble {
    #[default]
    None,
    TakesNoSuchFile,
    CannotShowIt,
    IsLocked,
    IsFull,
    /// It has all of it, but says that it failed.
    LosesAnswer,
}

impl Library {
    pub fn shelf(&self) -> MutexGuard<'_, Shelf> {
        self.0.lock().unwrap()
    }

    fn open(&self) -> Done<MutexGuard<'_, Shelf>> {
        let shelf = self.shelf();
        if shelf.trouble == Trouble::IsLocked { Err(Failure::Other("locked", None)) } else { Ok(shelf) }
    }
}

fn number(place: &str) -> usize {
    place.strip_prefix("content://").unwrap().parse().unwrap()
}

impl Photos for Library {
    fn begin(&self, name: &str, media_type: &str) -> Done<Option<String>> {
        assert_eq!((name, media_type), ("a.jpg", "image/jpeg"));
        let mut shelf = self.open()?;
        if shelf.trouble == Trouble::TakesNoSuchFile {
            return Ok(None);
        }
        shelf.entries.push(Some((vec![], false)));
        Ok(Some(format!("content://{}", shelf.entries.len() - 1)))
    }
    fn finish(&self, place: &str, file: &str) -> Done<bool> {
        let (mut shelf, mut content) = (self.open()?, std::fs::read(file)?);
        let trouble = shelf.trouble;
        let entry = shelf.entries.get_mut(number(place)).unwrap().as_mut().unwrap();
        if trouble == Trouble::IsFull {
            content.truncate(1);
        }
        *entry = (content, matches!(trouble, Trouble::None | Trouble::LosesAnswer));
        match trouble {
            Trouble::LosesAnswer => Err(Failure::Other("no answer", None)),
            Trouble::IsFull => Err(BoundError::DiskFull.into()),
            _ => Ok(entry.1),
        }
    }
    fn state(&self, place: &str) -> Done<Kept> {
        Ok(match self.open()?.entries.get(number(place)).unwrap() {
            None => Kept::Gone,
            Some((_, false)) => Kept::Unfinished,
            Some((_, true)) => Kept::There,
        })
    }
    fn discard(&self, place: &str) -> Done {
        let mut shelf = self.open()?;
        let entry = shelf.entries.get_mut(number(place)).unwrap().take();
        assert!(!entry.is_some_and(|entry| entry.1), "what's finished stays");
        Ok(())
    }
}

/// A safe as on a phone, where the owner's yes opens their key for one thing, and that key can get lost. It counts what happens with it.
#[derive(Clone)]
pub struct Opening(Arc<dyn Safe>, Arc<Mutex<Counts>>);

#[derive(Default)]
pub struct Counts {
    is_open: bool,
    /// What the owner was asked, and `None` whenever that was over.
    pub order: Vec<Option<u32>>,
    /// How often something was over.
    pub ends: u32,
    /// How often the key signed, and how often it should have while it wasn't open.
    pub signed: u32,
    pub refused: u32,
    /// How the owner's key is.
    pub key: OwnersKeyState,
}

impl Opening {
    pub fn new(platform: &mut Platform) -> Self {
        let new = Self(platform.safe.clone(), Arc::default());
        platform.safe = Arc::new(new.clone());
        new
    }

    /// The owner says yes, and the key opens before the engine hears of it.
    pub fn open_key(&self) {
        self.counts().is_open = true;
    }

    pub fn counts(&self) -> MutexGuard<'_, Counts> {
        self.1.lock().unwrap()
    }
}

impl Safe for Opening {
    fn make_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        Ok(Arc::new(Opened(self.0.make_keys(folder, name)?, self.clone())))
    }
    fn open_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        Ok(Arc::new(Opened(self.0.open_keys(folder, name)?, self.clone())))
    }
    fn destroy_keys(&self, folder: &Path, name: &str) -> Done {
        self.0.destroy_keys(folder, name)
    }
    fn seal(&self, name: &str, secret: &[u8]) -> Done<Vec<u8>> {
        self.0.seal(name, secret)
    }
    fn open(&self, name: &str, sealed: &[u8]) -> Done<Vec<u8>> {
        self.0.open(name, sealed)
    }
    fn admin_asked(&self, number: u32) {
        self.counts().order.push(Some(number));
    }
    fn admin_done(&self) {
        let mut counts = self.counts();
        counts.order.push(None);
        (counts.is_open, counts.ends) = (false, counts.ends + 1);
    }
    fn owners_key(&self) -> OwnersKeyState {
        self.counts().key
    }
}

struct Opened(Arc<dyn Keys>, Opening);

impl Keys for Opened {
    fn place(&self) -> String {
        self.0.place()
    }
    fn in_hardware(&self) -> bool {
        self.0.in_hardware()
    }
    fn signing_public(&self) -> Done<Vec<u8>> {
        self.0.signing_public()
    }
    fn admin_public(&self) -> Done<Vec<u8>> {
        self.0.admin_public()
    }
    fn ml_kem_public(&self) -> Done<Vec<u8>> {
        self.0.ml_kem_public()
    }
    fn point(&self) -> Done<Vec<u8>> {
        self.0.point()
    }
    fn sign(&self, message: &[u8]) -> Done<Vec<u8>> {
        self.0.sign(message)
    }
    fn sign_as_admin(&self, message: &[u8]) -> Done<Vec<u8>> {
        let mut counts = self.1.counts();
        if !counts.is_open {
            counts.refused += 1;
            return Err(Failure::NotConfirmed);
        }
        counts.signed += 1;
        self.0.sign_as_admin(message)
    }
    fn decapsulate(&self, share: &[u8]) -> Done<Vec<u8>> {
        self.0.decapsulate(share)
    }
    fn agree(&self, point: &[u8]) -> Done<Option<Vec<u8>>> {
        self.0.agree(point)
    }
}
