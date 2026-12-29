//! Shared by the tests.
// Each test file uses only some of these.
#![allow(clippy::unwrap_used, dead_code)]

use core::time::Duration;

use bound_domain::{DeviceName, KeyProtection, NewDevice, PublicKey, Signature};
use p256::ecdsa::{SigningKey, signature::Signer as _};
use rand_core::UnwrapErr;

pub fn rng() -> UnwrapErr<getrandom::SysRng> {
    UnwrapErr(getrandom::SysRng)
}
pub fn at(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Counts up instead of being random, so the same test always produces the same bytes.
pub struct Counting(pub u8);
impl rand_core::TryRng for Counting {
    type Error = core::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        rand_core::utils::next_word_via_fill(self)
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        rand_core::utils::next_word_via_fill(self)
    }
    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Self::Error> {
        for byte in bytes {
            *byte = self.0;
            self.0 = self.0.wrapping_add(1);
        }
        Ok(())
    }
}
impl rand_core::TryCryptoRng for Counting {}

/// Compares with the file other implementations test against, or writes it if BOUND_WRITE_VECTORS is set.
pub fn check_vectors(format: &str, cases: &[String]) {
    let json = format!("{{\n  \"format\": \"{format}\",\n  \"version\": 1,\n  \"cases\": [\n{}\n  ]\n}}\n", cases.join(",\n"));
    let path = format!("{}/../../test-vectors/{format}.json", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("BOUND_WRITE_VECTORS").is_some() {
        std::fs::write(&path, &json).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), json);
}

pub fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
pub fn public(n: u8) -> PublicKey {
    PublicKey::from_compressed(key(n).verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
}
pub fn sign(n: u8, bytes: &[u8]) -> Signature {
    let signature: p256::ecdsa::Signature = key(n).sign(bytes);
    Signature(signature.to_bytes().into())
}
pub fn name(text: &str) -> DeviceName {
    DeviceName::new(text).unwrap()
}

/// A device whose keys are made from this number and the next two. The last is its admin key.
pub fn device(first: u8) -> NewDevice {
    NewDevice {
        signing_key: public(first),
        agreement_key: public(first + 1),
        admin_key: public(first + 2),
        protection: KeyProtection::Hardware,
    }
}
