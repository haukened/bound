//! Keys in a plain file. Only for trying out the rest on a computer without Windows.
use std::{fs, path::Path};

use hpke::{Deserializable, Kem, Serializable, kem::MlKem768};
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair, Signer},
};
use p256::{PublicKey, SecretKey, ecdh::diffie_hellman, elliptic_curve::sec1::ToSec1Point};

pub struct Keys {
    signing: SigningKey<MlDsa65>,
    admin: SigningKey<MlDsa65>,
    ml_kem: <MlKem768 as Kem>::PrivateKey,
    p256: SecretKey,
}

impl Keys {
    pub fn open(folder: &Path) -> Result<Self, String> {
        let path = folder.join("keys");
        let bytes = fs::read(&path).or_else(|_| {
            let mut new = vec![0; 160];
            getrandom::fill(&mut new).map_err(|error| error.to_string())?;
            fs::write(&path, &new).map_err(|error| error.to_string())?;
            Ok::<_, String>(new)
        })?;
        let part = |from: usize| <[u8; 32]>::try_from(&bytes[from..from + 32]).expect("32 bytes");
        Ok(Self {
            signing: SigningKey::from_seed(&part(0).into()),
            admin: SigningKey::from_seed(&part(32).into()),
            ml_kem: <MlKem768 as Kem>::PrivateKey::from_bytes(&bytes[64..128]).map_err(|error| error.to_string())?,
            p256: SecretKey::from_slice(&bytes[128..]).map_err(|error| error.to_string())?,
        })
    }

    pub fn place(&self) -> &'static str {
        "in a plain file"
    }
    pub fn signing_public(&self) -> Result<Vec<u8>, String> {
        Ok(self.signing.verifying_key().encode().to_vec())
    }
    pub fn admin_public(&self) -> Result<Vec<u8>, String> {
        Ok(self.admin.verifying_key().encode().to_vec())
    }
    pub fn ml_kem_public(&self) -> Result<Vec<u8>, String> {
        Ok(MlKem768::sk_to_pk(&self.ml_kem).to_bytes().to_vec())
    }
    pub fn point(&self) -> Result<Vec<u8>, String> {
        Ok(self.p256.public_key().to_sec1_point(false).as_bytes().to_vec())
    }
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        Ok(self.signing.sign(message).encode().to_vec())
    }
    pub fn sign_as_admin(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        Ok(self.admin.sign(message).encode().to_vec())
    }
    pub fn decapsulate(&self, share: &[u8]) -> Result<Vec<u8>, String> {
        let share = <MlKem768 as Kem>::EncappedKey::from_bytes(share).map_err(|error| error.to_string())?;
        Ok(MlKem768::decap(&self.ml_kem, None, &share).map_err(|error| error.to_string())?.0.to_vec())
    }
    pub fn agree(&self, point: &[u8]) -> Result<Vec<u8>, String> {
        let other = PublicKey::from_sec1_bytes(point).map_err(|error| error.to_string())?;
        Ok(diffie_hellman(self.p256.to_nonzero_scalar(), other.as_affine()).raw_secret_bytes().to_vec())
    }
}
