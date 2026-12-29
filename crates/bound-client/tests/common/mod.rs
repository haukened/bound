//! Shared by the tests.
// Each test file uses only some of these.
#![allow(clippy::unwrap_used, dead_code)]

use core::time::Duration;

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
