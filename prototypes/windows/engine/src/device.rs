//! This device: its folder, its keys and what Bound saved.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use bound_ffi::*;

use crate::keys::Keys;

struct Signer(Arc<Keys>);
impl DeviceSigner for Signer {
    fn sign(&self, message: Vec<u8>) -> Option<Vec<u8>> {
        self.0.sign(&message).ok()
    }
}

pub struct Device {
    pub folder: PathBuf,
    keys: Arc<Keys>,
    pub public: DeviceKeys,
    pub store: Arc<BoundStore>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl Device {
    pub fn open(folder: &Path) -> Result<Self, String> {
        for part in ["prekeys", "transfers", "Received"] {
            fs::create_dir_all(folder.join(part)).map_err(text)?;
        }
        let keys = Arc::new(Keys::open(folder)?);
        let agreement = [keys.ml_kem_public()?, keys.point()?].concat();
        let public = DeviceKeys { signing: keys.signing_public()?, agreement, admin: keys.admin_public()?, in_hardware: false };
        let store = BoundStore::open(folder.join("bound.sqlite").to_string_lossy().into()).map_err(text)?;
        Ok(Self { folder: folder.into(), keys, public, store })
    }

    pub fn key_place(&self) -> &'static str {
        self.keys.place()
    }

    pub fn part(&self, name: &str) -> String {
        self.folder.join(name).to_string_lossy().into()
    }

    pub fn signer(&self) -> Arc<dyn DeviceSigner> {
        Arc::new(Signer(self.keys.clone()))
    }

    pub fn sign_as_admin(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        self.keys.sign_as_admin(bytes)
    }

    pub fn keep_secret(&self, number: u32, bytes: &[u8]) -> Result<(), String> {
        fs::write(self.folder.join(format!("secret-{number}")), bytes).map_err(text)
    }

    pub fn identity(&self) -> Result<Option<Arc<Identity>>, String> {
        let secrets = (0..).map_while(|number| fs::read(self.folder.join(format!("secret-{number}"))).ok()).collect();
        self.store.identity(self.public.clone(), secrets).map_err(text)
    }

    /// One step with each private key, and the rest is Bound's.
    pub fn unseal(&self, purpose: SealedFor, share: &[u8], ciphertext: &[u8], context: &[u8]) -> Option<Vec<u8>> {
        let (for_ml_kem, for_p256) = share.split_at_checked(1088)?;
        let (first, second) = (self.keys.decapsulate(for_ml_kem).ok()?, self.keys.agree(for_p256).ok()?);
        open_sealed(purpose, share.into(), ciphertext.into(), context.into(), first, second, self.keys.point().ok()?)
    }

    pub fn keep_prekeys(&self, new: &NewPrekeySecrets) -> Result<(), String> {
        // Two devices that connect to each other at once make two batches in the same second.
        let mut different = [0; 8];
        getrandom::fill(&mut different).map_err(text)?;
        let name = format!("{}-{}-{}-{}", hex(&new.sender), new.time, new.is_fallback, hex(&different));
        fs::write(self.folder.join("prekeys").join(name), &new.keys).map_err(text)
    }

    pub fn open_file_key(&self, key: &SealedFileKey) -> Option<OpenedFileKey> {
        let inner = self.unseal(SealedFor::FileKey, &key.encapsulated_key, &key.ciphertext, &key.context)?;
        for file in fs::read_dir(self.folder.join("prekeys")).ok()?.flatten() {
            let keys = fs::read(file.path()).ok()?;
            if let Some(place) = find_prekey(&keys, &key.prekey) {
                return Some(OpenedFileKey { inner, prekey: keys.chunks(32).nth(place as usize)?.to_vec() });
            }
        }
        None
    }
}
