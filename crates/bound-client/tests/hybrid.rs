//! Encryption for keys that stay in secure hardware, which gives only the results of its two halves.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::SealingKey;
use common::{open_sealed, rng, sealing};
use serde_json::Value;

fn bytes(case: &Value, name: &str) -> Vec<u8> {
    let hex = case[name].as_str().unwrap();
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}
fn halves(case: &Value) -> Halves {
    Halves { ml_kem: bytes(case, "ml_kem_result").try_into().unwrap(), p256: bytes(case, "p256_result").try_into().unwrap() }
}

/// The results in the file came from CryptoKit: one pair of keys in software, one in the Secure Enclave.
#[test]
fn what_apples_keys_give_opens_it() {
    let file = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-vectors/hybrid-key.json")).unwrap();
    let file: Value = serde_json::from_slice(&file).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    for case in cases {
        let key = SealingKey::new(&bytes(case, "public_key")).unwrap();
        let [info, context, sealed] = ["info", "context", "sealed"].map(|name| bytes(case, name));
        let open = |halves: &Halves, key: &SealingKey, info: &[u8], context: &[u8], sealed: &[u8]| {
            open_with_halves(halves, key.as_bytes().last_chunk().unwrap(), info, context, sealed).map_err(|_| "refused")
        };
        let right = halves(case);
        assert_eq!(open(&right, &key, &info, &context, &sealed), Ok(bytes(case, "plain")));

        // Each half matters, and so does everything else that went in.
        let mut other = right.clone();
        other.ml_kem[0] ^= 1;
        assert!(open(&other, &key, &info, &context, &sealed).is_err());
        let mut other = right.clone();
        other.p256[31] ^= 1;
        assert!(open(&other, &key, &info, &context, &sealed).is_err());
        assert!(open(&right, &sealing(1), &info, &context, &sealed).is_err());
        assert!(open(&right, &key, b"other", &context, &sealed).is_err());
        assert!(open(&right, &key, &info, b"other", &sealed).is_err());
        // The P-256 part of the share, the secret, and its tag. A changed ML-KEM part gives another result in
        // the hardware.
        for at in [ML_KEM_SHARE_BYTES + 5, ML_KEM_SHARE_BYTES + P256_SHARE_BYTES, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(open(&right, &key, &info, &context, &changed).is_err(), "byte {at}");
        }
        for length in [0, ML_KEM_SHARE_BYTES, ML_KEM_SHARE_BYTES + P256_SHARE_BYTES, sealed.len() - 1] {
            assert!(open(&right, &key, &info, &context, &sealed[..length]).is_err(), "{length} bytes");
        }
    }
}

#[test]
fn the_shares_are_the_first_two_parts() {
    let sealed = seal_to(&sealing(1), b"info", b"context", &[7; 32], &mut rng()).unwrap();
    assert_eq!(sealed.len(), 1_201);
    let parts = shares(&sealed).unwrap();
    assert_eq!((parts.ml_kem.len(), parts.p256.len()), (1_088, 65));
    assert_eq!([parts.ml_kem, parts.p256, &sealed[1_153..]].concat(), sealed);
    assert_eq!(parts.p256[0], 4, "an uncompressed point");
    assert!(shares(&sealed[..1_152]).is_err());
    assert_eq!(open_sealed(1, b"info", b"context", &sealed).unwrap(), [7; 32]);
}
