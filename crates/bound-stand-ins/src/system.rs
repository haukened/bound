//! What Windows does, for trying out the rest on another computer: the keys are in a plain file, and nothing is
//! sealed. Nobody gets this as an app.
#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::{
    fs, io,
    net::{Shutdown, TcpStream},
    os::unix::fs::DirBuilderExt,
    path::Path,
};

use hpke::{Deserializable, Kem, Serializable, kem::MlKem768};
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair, Signer},
};
use p256::{PublicKey, SecretKey, ecdh::diffie_hellman, elliptic_curve::sec1::ToSec1Point};

use crate::failure::{Done, Failure};

const DAMAGED: Failure = Failure::Other("keys", None);

pub struct Keys {
    signing: SigningKey<MlDsa65>,
    admin: SigningKey<MlDsa65>,
    ml_kem: <MlKem768 as Kem>::PrivateKey,
    p256: SecretKey,
}

impl Keys {
    /// Makes new keys, which belong to this name.
    pub fn make(folder: &Path, name: &str) -> Done<Self> {
        let mut new = vec![0; 160];
        getrandom::fill(&mut new)?;
        fs::create_dir_all(folder).and_then(|()| fs::write(folder.join(name), &new))?;
        Self::open(folder, name)
    }

    pub fn open(folder: &Path, name: &str) -> Done<Self> {
        let bytes = fs::read(folder.join(name))?;
        let part = |from: usize| <[u8; 32]>::try_from(&bytes[from..from + 32]).expect("32 bytes");
        Ok(Self {
            signing: SigningKey::from_seed(&part(0).into()),
            admin: SigningKey::from_seed(&part(32).into()),
            ml_kem: <MlKem768 as Kem>::PrivateKey::from_bytes(&bytes[64..128]).map_err(|_| DAMAGED)?,
            p256: SecretKey::from_slice(&bytes[128..]).map_err(|_| DAMAGED)?,
        })
    }

    pub fn destroy(folder: &Path, name: &str) -> Done {
        let file = folder.join(name);
        if file.exists() { Ok(fs::remove_file(file)?) } else { Ok(()) }
    }

    pub fn place(&self) -> &'static str {
        "in a plain file"
    }
    pub fn signing_public(&self) -> Done<Vec<u8>> {
        Ok(self.signing.verifying_key().encode().to_vec())
    }
    pub fn admin_public(&self) -> Done<Vec<u8>> {
        Ok(self.admin.verifying_key().encode().to_vec())
    }
    pub fn ml_kem_public(&self) -> Done<Vec<u8>> {
        Ok(MlKem768::sk_to_pk(&self.ml_kem).to_bytes().to_vec())
    }
    pub fn point(&self) -> Done<Vec<u8>> {
        Ok(self.p256.public_key().to_sec1_point(false).as_bytes().to_vec())
    }
    pub fn sign(&self, message: &[u8]) -> Done<Vec<u8>> {
        Ok(self.signing.sign(message).encode().to_vec())
    }
    pub fn sign_as_admin(&self, message: &[u8]) -> Done<Vec<u8>> {
        Ok(self.admin.sign(message).encode().to_vec())
    }
    pub fn decapsulate(&self, share: &[u8]) -> Done<Vec<u8>> {
        let share = <MlKem768 as Kem>::EncappedKey::from_bytes(share).map_err(|_| DAMAGED)?;
        Ok(MlKem768::decap(&self.ml_kem, None, &share).map_err(|_| DAMAGED)?.0.to_vec())
    }
    /// Returns nothing if that isn't a point.
    pub fn agree(&self, point: &[u8]) -> Done<Option<Vec<u8>>> {
        let other = PublicKey::from_sec1_bytes(point).ok();
        Ok(other.map(|other| diffie_hellman(self.p256.to_nonzero_scalar(), other.as_affine()).raw_secret_bytes().to_vec()))
    }
}

pub fn seal(secret: &[u8]) -> Done<Vec<u8>> {
    Ok(secret.to_vec())
}

pub fn open(sealed: &[u8]) -> Done<Vec<u8>> {
    Ok(sealed.to_vec())
}

pub fn free_space(_: &Path) -> Option<u64> {
    None
}

pub fn mark_as_downloaded(_: &Path) -> io::Result<()> {
    Ok(())
}

pub fn hide(_: &Path) {}

/// Makes a folder that only the owner can open.
pub fn private_folder(folder: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(folder)
}

pub fn inherit_rights(_: &Path) {}

/// Ends a connection at once, also for threads that wait for it.
pub fn cut_off(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Both);
}
