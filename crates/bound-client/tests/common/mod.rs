//! Shared by the tests.
// Each test file uses only some of these.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, dead_code)]

pub mod owners;

use core::time::Duration;

use bound_client::{ML_KEM_SHARE_BYTES, NewIdentity, P256_SHARE_BYTES, PendingChange, PrekeySecret, remove_device};
use bound_domain::*;
use bound_wire::UnsignedEntry;
use hpke::{
    Deserializable, Kem as _, OpModeR, Serializable as _,
    aead::AesGcm256,
    kdf::HkdfSha256,
    kem::{DhP256HkdfSha256, MlKem768, MlKem768P256},
    setup_receiver,
};
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair as _, Signer as _},
};
use rand_core::UnwrapErr;
use shake::{
    Shake256,
    digest::{ExtendableOutput as _, Update as _, XofReader as _},
};
use std::sync::OnceLock;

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
    let json = format!("{{\n  \"format\": \"{format}\",\n  \"version\": 2,\n  \"cases\": [\n{}\n  ]\n}}\n", cases.join(",\n"));
    let path = format!("{}/../../test-vectors/{format}.json", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("BOUND_WRITE_VECTORS").is_some() {
        std::fs::write(&path, &json).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), json);
}

/// The seed of the key with this number is that byte, 32 times, for keys of both kinds.
pub fn key(n: u8) -> &'static SigningKey<MlDsa65> {
    static KEYS: [OnceLock<SigningKey<MlDsa65>>; 256] = [const { OnceLock::new() }; 256];
    KEYS[usize::from(n)].get_or_init(|| SigningKey::from_seed(&[n; 32].into()))
}
pub fn public(n: u8) -> VerifyingKey {
    VerifyingKey::new(&key(n).verifying_key().encode()).unwrap()
}
pub fn sign(n: u8, bytes: &[u8]) -> Signature {
    Signature::new(&key(n).sign(bytes).encode()).unwrap()
}
/// The public half of a key that opens.
pub fn sealing(n: u8) -> SealingKey {
    static KEYS: [OnceLock<SealingKey>; 256] = [const { OnceLock::new() }; 256];
    KEYS[usize::from(n)].get_or_init(|| PrekeySecret([n; 32]).public().unwrap().0).clone()
}
/// The private half as fields of a test vector: the seed, and the two keys that it becomes. Not every
/// implementation has the hash for that.
pub fn agreement_key_fields(n: u8) -> String {
    let mut stream = Shake256::default().chain([n; 32]).finalize_xof();
    let (mut ml_kem, mut p256) = ([0; 64], [0; 32]);
    stream.read(&mut ml_kem);
    // The next 32 bytes would count if these were no valid key, which practically never happens.
    stream.read(&mut p256);
    let first = <MlKem768 as hpke::Kem>::PrivateKey::from_bytes(&ml_kem).unwrap();
    let second = <DhP256HkdfSha256 as hpke::Kem>::PrivateKey::from_bytes(&p256).unwrap();
    let public = [MlKem768::sk_to_pk(&first).to_bytes().as_slice(), &DhP256HkdfSha256::sk_to_pk(&second).to_bytes()].concat();
    assert_eq!(public, sealing(n).as_bytes());
    format!(
        "\"agreement_private_key\": \"{}\",\n     \"agreement_ml_kem_seed\": \"{}\",\n     \"agreement_p256_private_key\": \"{}\"",
        hex(&[n; 32]),
        hex(&ml_kem),
        hex(&p256)
    )
}
/// What a device's secure hardware and [`bound_client::open_with_halves`] do together.
pub fn open_sealed(n: u8, info: &[u8], context: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let key = <MlKem768P256 as hpke::Kem>::PrivateKey::from_bytes(&[n; 32]).unwrap();
    let (share, sealed) = sealed.split_at(ML_KEM_SHARE_BYTES + P256_SHARE_BYTES);
    let share = <MlKem768P256 as hpke::Kem>::EncappedKey::from_bytes(share).expect("every share looks real");
    setup_receiver::<AesGcm256, HkdfSha256, MlKem768P256>(&OpModeR::Base, &key, &share, info).unwrap().open(sealed, context).ok()
}
pub fn name(text: &str) -> DeviceName {
    DeviceName::new(text).unwrap()
}

/// A device whose keys are made from this number and the next two. The last is its admin key.
pub fn device(first: u8) -> NewDevice {
    NewDevice { signing_key: public(first), agreement_key: sealing(first + 1), admin_key: public(first + 2), protection: KeyProtection::Hardware }
}

/// An identity whose first device added the others. Each has the keys that [`device`] makes. Its
/// random numbers count up from `start`.
pub fn log_of(devices: &[u8], start: u8) -> IdentityLog {
    let new = NewIdentity::new(&device(devices[0]), &name("First"), 100, &mut Counting(start)).unwrap();
    let mut log = finished(new.pending, devices[0]);
    for other in &devices[1..] {
        add_device(&mut log, devices[0], *other);
    }
    log
}
/// Signs a change as the device with these keys, which also proves its signing key if the change adds it.
pub fn finished(mut pending: PendingChange, by: u8) -> IdentityLog {
    if let Some(bytes) = pending.to_prove() {
        pending.prove(sign(by, &bytes));
    }
    let signature = sign(by + 2, pending.to_sign());
    pending.finish(signature).unwrap()
}
/// How a new device proves its signing key.
pub fn proof(entry: &UnsignedEntry, new: u8) -> Signed {
    Signed { by: Signer::NewDevice, signature: sign(new, &entry.device_to_sign()) }
}
pub fn add_device(log: &mut IdentityLog, by: u8, new: u8) {
    let change = Change::Enroll { device: device(new).with_sealed_name(vec![new; 40]), policy: Policy::UNRESTRICTED };
    append(log, change, &[by, new]);
}
/// If the change adds a device, that's the last of those who sign.
pub fn append(log: &mut IdentityLog, change: Change, by: &[u8]) {
    let adds = matches!(change, Change::Enroll { .. });
    let content = EntryContent { sequence: log.entries().len() as u64, previous: log.head(), claimed_time: 200, change };
    let entry = UnsignedEntry::new(content);
    let signed = |n: &u8| Signed { by: Signer::Device(DeviceId::of(&public(*n))), signature: sign(n + 2, entry.signed_bytes()) };
    let proof = by.last().filter(|_| adds).map(|new| proof(&entry, *new));
    let signatures = by.iter().map(signed).chain(proof).collect();
    log.append(entry.with_signatures(signatures)).unwrap();
}
pub fn remove(log: &mut IdentityLog, by: u8, device: u8) {
    let (pending, _) = remove_device(log, id(by), id(device), 300, &mut Counting(by)).unwrap();
    *log = finished(pending, by);
}
pub fn id(first: u8) -> DeviceId {
    DeviceId::of(&public(first))
}

/// One case of a file of vectors. The values are JSON already. It's invalid if there's a reason.
pub fn case(name: &str, reason: Option<String>, fields: &[(&str, String)]) -> String {
    let verdict = reason.map_or("true".into(), |reason| format!("false, \"reason\": \"{reason}\""));
    let fields: String = fields.iter().map(|(field, value)| format!(",\n     \"{field}\": {value}")).collect();
    format!("    {{\"name\": \"{name}\", \"valid\": {verdict}{fields}}}")
}
/// Bytes as JSON.
pub fn quoted(bytes: &[u8]) -> String {
    format!("\"{}\"", hex(bytes))
}
pub fn list(items: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", items.into_iter().collect::<Vec<_>>().join(", "))
}
/// Changes one byte, which must be there.
pub fn changed(bytes: &[u8], at: usize, from: u8, to: u8) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    assert_eq!(bytes[at], from);
    bytes[at] = to;
    bytes
}

/// A small generator, so that every run tests the same.
pub struct Dice(pub u64);
impl Dice {
    pub fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) % sides
    }
}
/// Every order of this many things.
pub fn orders(count: usize) -> Vec<Vec<usize>> {
    let Some(last) = count.checked_sub(1) else { return vec![vec![]] };
    let insert = |order: Vec<usize>, at: usize| [&order[..at], &[last], &order[at..]].concat();
    orders(last).into_iter().flat_map(|order| (0..count).map(move |at| insert(order.clone(), at))).collect()
}
