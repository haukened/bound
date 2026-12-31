//! One key has one form, so one device has one ID. And the library for signatures does what the standard says.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use bound_domain::*;
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair, Signer},
};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The x coordinate of the P-256 generator.
const X: [u8; 32] =
    *b"\x6b\x17\xd1\xf2\xe1\x2c\x42\x47\xf8\xbc\xe6\xe5\x63\xa4\x40\xf2\x77\x03\x7d\x81\x2d\xeb\x33\xa0\xf4\xa1\x39\x45\xd8\x98\xc2\x96";

#[test]
fn only_the_compressed_form_is_a_key_in_a_code() {
    for tag in 0..=u8::MAX {
        let mut bytes = [tag; 33];
        bytes[1..].copy_from_slice(&X);
        assert_eq!(CodeKey::from_compressed(bytes).is_ok(), tag == 2 || tag == 3, "tag {tag}");
    }
}

#[test]
fn points_off_the_curve_are_not_keys_in_a_code() {
    assert_eq!(CodeKey::from_compressed([0xff; 33]), Err(InvalidKey));
    let mut bytes = [0xff; 33];
    bytes[0] = 2;
    assert_eq!(CodeKey::from_compressed(bytes), Err(InvalidKey));
}

/// The files in `test-vectors`.
fn cases(file: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(format!("{}/../../test-vectors/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["cases"].as_array().unwrap().clone()
}

fn bytes(case: &Value, field: &str) -> Vec<u8> {
    let text = case[field].as_str().unwrap();
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

#[test]
fn sealing_keys_have_reduced_numbers_and_a_point_in_one_form() {
    for case in cases("hybrid-key.json") {
        let key = bytes(&case, "public_key");
        assert_eq!(SealingKey::new(&key).unwrap().as_bytes().as_slice(), key);
        let with = |at: usize, new: &[u8]| {
            let mut other = key.clone();
            other[at..at + new.len()].copy_from_slice(new);
            SealingKey::new(&other)
        };
        // 3,328 is the largest number that ML-KEM knows, at either place of a pair and at both ends.
        for at in [0, 1149] {
            assert!(with(at, &[0x00, 0x0d, 0xd0]).is_ok());
            assert_eq!(with(at, &[0x01, 0x0d, 0x00]), Err(InvalidKey));
            assert_eq!(with(at, &[0x00, 0x10, 0xd0]), Err(InvalidKey));
        }
        assert!(with(1152, &[0xff; 32]).is_ok(), "the seed can be anything");
        assert_eq!(with(1184, &[2]), Err(InvalidKey));
        assert_eq!(with(1184, &[6 | key[1248] & 1]), Err(InvalidKey), "the hybrid form of a point");
        assert_eq!(with(1185, &[0xff; 64]), Err(InvalidKey));
        assert_eq!(SealingKey::new(&key[1..]), Err(InvalidKey));
        assert_eq!(SealingKey::new(&[key, vec![0]].concat()), Err(InvalidKey));
    }
}

/// NIST's own values for FIPS 204, from its validation program (ACVP), and signatures by CryptoKit.
#[test]
fn signatures_are_what_the_standard_says() {
    let (mut made, mut signed, mut judged) = (0, 0, 0);
    for case in cases("ml-dsa-65.json") {
        let name = &case["name"];
        if case["seed"].is_string() {
            let key = SigningKey::<MlDsa65>::from_seed(&bytes(&case, "seed").as_slice().try_into().unwrap());
            assert_eq!(sha256(&key.verifying_key().encode()), bytes(&case, "public_key_sha256"), "{name}");
            made += 1;
        } else if case["private_key"].is_string() {
            #[expect(deprecated, reason = "NIST gives this form, and Bound only uses seeds")]
            let key = ml_dsa::ExpandedSigningKey::<MlDsa65>::from_expanded(&bytes(&case, "private_key").as_slice().try_into().unwrap());
            let signature = key.sign_deterministic(&bytes(&case, "message"), &bytes(&case, "context")).unwrap();
            assert_eq!(sha256(&signature.encode()), bytes(&case, "signature_sha256"), "{name}");
            signed += 1;
        } else {
            let (message, context, is_valid) = (bytes(&case, "message"), bytes(&case, "context"), case["valid"].as_bool().unwrap());
            let (key, signature) = (bytes(&case, "public_key"), bytes(&case, "signature"));
            let library = ml_dsa::VerifyingKey::<MlDsa65>::decode(&key.as_slice().try_into().unwrap());
            let read = ml_dsa::Signature::try_from(signature.as_slice());
            assert_eq!(read.is_ok_and(|read| library.verify_with_context(&message, &context, &read)), is_valid, "{name}");
            // Bound signs without a context.
            let ours = is_signed_by(&VerifyingKey::new(&key).unwrap(), &message, &Signature::new(&signature).unwrap());
            assert_eq!(ours, is_valid && context.is_empty(), "{name}");
            judged += 1;
        }
    }
    assert_eq!((made, signed, judged), (25, 6, 17));
}

#[test]
fn a_right_signature_stays_right_and_no_other_does() {
    let signing = |n: u8| SigningKey::<MlDsa65>::from_seed(&[n; 32].into());
    let public = |n| VerifyingKey::new(&signing(n).verifying_key().encode()).unwrap();
    let sign = |n: u8, message: &[u8]| Signature::new(&signing(n).sign(message).encode()).unwrap();
    let signature = sign(1, b"message");
    // An app remembers the ones it checked before.
    for _ in 0..3 {
        assert!(is_signed_by(&public(1), b"message", &signature));
        assert!(!is_signed_by(&public(1), b"messages", &signature));
        assert!(!is_signed_by(&public(1), b"", &signature));
        assert!(!is_signed_by(&public(2), b"message", &signature));
        assert!(!is_signed_by(&public(1), b"message", &sign(2, b"message")));
        assert!(!is_signed_by(&public(1), b"message", &Signature::new(&[0; Signature::BYTES]).unwrap()));
    }
    assert_eq!(Signature::new(&signature.as_bytes()[1..]), Err(NotASignature));
    assert_eq!(VerifyingKey::new(&public(1).as_bytes()[1..]), Err(InvalidKey));
}

#[test]
fn long_messages_are_signed_by_their_hash() {
    let key = SigningKey::<MlDsa65>::from_seed(&[7; 32].into());
    let public = VerifyingKey::new(&key.verifying_key().encode()).unwrap();
    let sign = |bytes: &[u8]| Signature::new(&key.sign(bytes).encode()).unwrap();

    let short = vec![1; MAX_SIGNED_BYTES];
    assert_eq!(&*signable(&short), short, "it's signed as it is");
    let mut long = vec![1; MAX_SIGNED_BYTES + 1];
    let expected = [b"bound/v2/long-message".as_slice(), &sha2::Sha512::digest(&long)].concat();
    assert_eq!(&*signable(&long), expected);
    assert_eq!(&*signable(&signable(&long)), expected, "twice changes nothing");
    assert_eq!(into_signable(long.clone()), expected);

    let signature = sign(&signable(&long));
    assert!(is_signed_by(&public, &long, &signature));
    assert!(is_signed_by(&public, &long, &sign(&long)), "the first test version of 0.5.0 signed it whole");
    long[MAX_SIGNED_BYTES] = 2;
    assert!(!is_signed_by(&public, &long, &signature), "every byte counts");
    assert!(
        !is_signed_by(&public, &short, &sign(&[b"bound/v2/long-message".as_slice(), &sha2::Sha512::digest(&short)].concat())),
        "a short one isn't hashed"
    );
}
