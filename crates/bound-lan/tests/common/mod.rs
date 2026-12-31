//! Shared by the tests.
// Each test file uses only some of these.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

use bound_client::PrekeySecret;
use bound_domain::*;
use bound_lan::SigningKey;
use ml_dsa::{
    MlDsa65, SigningKey as Key,
    signature::{Keypair as _, Signer as _},
};
use rand_core::UnwrapErr;

/// A key in memory. `works` is false for one that's locked away.
pub struct TestKey {
    key: Key<MlDsa65>,
    pub works: bool,
}
impl SigningKey for TestKey {
    fn public(&self) -> VerifyingKey {
        VerifyingKey::new(&self.key.verifying_key().encode()).unwrap()
    }
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        self.works.then(|| Signature::new(&self.key.sign(message).encode()).unwrap())
    }
}

/// The seed of the key with this number is that byte, 32 times, for keys of both kinds.
pub fn key(n: u8) -> TestKey {
    TestKey { key: Key::from_seed(&[n; 32].into()), works: true }
}
pub fn id(n: u8) -> DeviceId {
    DeviceId::of(&key(n).public())
}
/// A device whose keys are made from this number and the next two. The last is its admin key.
pub fn device(first: u8) -> NewDevice {
    NewDevice {
        signing_key: key(first).public(),
        agreement_key: PrekeySecret([first + 1; 32]).public().unwrap().0,
        admin_key: key(first + 2).public(),
        protection: KeyProtection::Hardware,
    }
}
pub fn rng() -> UnwrapErr<getrandom::SysRng> {
    UnwrapErr(getrandom::SysRng)
}
