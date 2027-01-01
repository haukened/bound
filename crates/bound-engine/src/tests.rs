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

use crate::platform::{Done, Failure, Keys, Platform, Safe};

pub fn platform() -> Platform {
    let platform = stand_ins::platform();
    #[cfg(windows)]
    let platform = Platform { radio: platform.radio, ..real::platform() };
    platform
}

/// A safe as on a phone, where the owner's yes opens their key for one thing. It counts what happens with it.
#[derive(Clone)]
pub struct Opening(Arc<dyn Safe>, Arc<Mutex<Counts>>);

#[derive(Default)]
pub struct Counts {
    is_open: bool,
    /// How often something was over.
    pub ends: u32,
    /// How often the key signed, and how often it should have while it wasn't open.
    pub signed: u32,
    pub refused: u32,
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
    fn seal(&self, secret: &[u8]) -> Done<Vec<u8>> {
        self.0.seal(secret)
    }
    fn open(&self, sealed: &[u8]) -> Done<Vec<u8>> {
        self.0.open(sealed)
    }
    fn admin_done(&self) {
        let mut counts = self.counts();
        (counts.is_open, counts.ends) = (false, counts.ends + 1);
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
