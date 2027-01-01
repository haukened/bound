//! Keys in a plain file, and secrets that aren't sealed.
#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::{
    fs, io,
    net::{Shutdown, TcpStream},
    path::Path,
    sync::Arc,
};

use hpke::{Deserializable, Kem, Serializable, kem::MlKem768};
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair, Signer},
};
use p256::{PublicKey, SecretKey, ecdh::diffie_hellman, elliptic_curve::sec1::ToSec1Point};

use bound_engine::platform::{Done, Failure, Keys, Safe, System};

const DAMAGED: Failure = Failure::Other("keys", None);

struct PlainKeys {
    signing: SigningKey<MlDsa65>,
    admin: SigningKey<MlDsa65>,
    ml_kem: <MlKem768 as Kem>::PrivateKey,
    p256: SecretKey,
}

impl PlainKeys {
    fn open(folder: &Path, name: &str) -> Done<Self> {
        let bytes = fs::read(folder.join(name))?;
        let part = |from: usize| <[u8; 32]>::try_from(&bytes[from..from + 32]).expect("32 bytes");
        Ok(Self {
            signing: SigningKey::from_seed(&part(0).into()),
            admin: SigningKey::from_seed(&part(32).into()),
            ml_kem: <MlKem768 as Kem>::PrivateKey::from_bytes(&bytes[64..128]).map_err(|_| DAMAGED)?,
            p256: SecretKey::from_slice(&bytes[128..]).map_err(|_| DAMAGED)?,
        })
    }
}

impl Keys for PlainKeys {
    fn place(&self) -> String {
        "in a plain file".into()
    }
    fn in_hardware(&self) -> bool {
        false
    }
    fn signing_public(&self) -> Done<Vec<u8>> {
        Ok(self.signing.verifying_key().encode().to_vec())
    }
    fn admin_public(&self) -> Done<Vec<u8>> {
        Ok(self.admin.verifying_key().encode().to_vec())
    }
    fn ml_kem_public(&self) -> Done<Vec<u8>> {
        Ok(MlKem768::sk_to_pk(&self.ml_kem).to_bytes().to_vec())
    }
    fn point(&self) -> Done<Vec<u8>> {
        Ok(self.p256.public_key().to_sec1_point(false).as_bytes().to_vec())
    }
    fn sign(&self, message: &[u8]) -> Done<Vec<u8>> {
        Ok(self.signing.sign(message).encode().to_vec())
    }
    fn sign_as_admin(&self, message: &[u8]) -> Done<Vec<u8>> {
        Ok(self.admin.sign(message).encode().to_vec())
    }
    fn decapsulate(&self, share: &[u8]) -> Done<Vec<u8>> {
        let share = <MlKem768 as Kem>::EncappedKey::from_bytes(share).map_err(|_| DAMAGED)?;
        Ok(MlKem768::decap(&self.ml_kem, None, &share).map_err(|_| DAMAGED)?.0.to_vec())
    }
    fn agree(&self, point: &[u8]) -> Done<Option<Vec<u8>>> {
        let other = PublicKey::from_sec1_bytes(point).ok();
        Ok(other.map(|other| diffie_hellman(self.p256.to_nonzero_scalar(), other.as_affine()).raw_secret_bytes().to_vec()))
    }
}

pub struct PlainSafe;

impl Safe for PlainSafe {
    fn make_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        let mut new = vec![0; 160];
        getrandom::fill(&mut new)?;
        fs::create_dir_all(folder).and_then(|()| fs::write(folder.join(name), &new))?;
        self.open_keys(folder, name)
    }

    fn open_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        Ok(Arc::new(PlainKeys::open(folder, name)?))
    }

    fn destroy_keys(&self, folder: &Path, name: &str) -> Done {
        let file = folder.join(name);
        if file.exists() { Ok(fs::remove_file(file)?) } else { Ok(()) }
    }

    /// Only says whose it is, to find out if something opens it with another name.
    fn seal(&self, name: &str, secret: &[u8]) -> Done<Vec<u8>> {
        Ok([name.as_bytes(), b"\0", secret].concat())
    }

    fn open(&self, name: &str, sealed: &[u8]) -> Done<Vec<u8>> {
        let secret = sealed.strip_prefix(name.as_bytes()).and_then(|rest| rest.strip_prefix(b"\0"));
        secret.map(Into::into).ok_or(Failure::Other("name of a secret", None))
    }
}

pub struct PlainSystem;

impl System for PlainSystem {
    fn free_space(&self, _: &Path) -> Option<u64> {
        None
    }

    fn mark_as_downloaded(&self, _: &Path) -> io::Result<()> {
        Ok(())
    }

    fn hide(&self, _: &Path) {}

    #[cfg(unix)]
    fn private_folder(&self, folder: &Path) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(folder)
    }

    #[cfg(not(unix))]
    fn private_folder(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir(folder)
    }

    fn inherit_rights(&self, _: &Path) {}

    fn cut_off(&self, stream: &TcpStream) {
        let _ = stream.shutdown(Shutdown::Both);
    }
}
