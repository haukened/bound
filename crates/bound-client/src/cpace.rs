//! CPace, which turns a short shared code into a strong key. Someone who doesn't know the code
//! gets one guess per run, and someone listening learns nothing.
//!
//! draft-irtf-cfrg-cpace-21, suite `CPACE-P256_XMD:SHA-256_SSWU_NU_-SHA256`, with roles and key
//! confirmation. The curve work is the `p256` crate's.
use alloc::vec::Vec;

use hmac::{Hmac, KeyInit, Mac};
use p256::{
    AffinePoint, NistP256, NonZeroScalar, ProjectivePoint, Sec1Point,
    elliptic_curve::{
        ff::PrimeField,
        point::AffineCoordinates,
        sec1::{FromSec1Point, ToSec1Point},
    },
    hash2curve::GroupDigest,
};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{channel::Refused, pairing::random};

const DSI: &[u8] = b"CPaceP256_XMD:SHA-256_SSWU_NU_";
const DST: &[u8] = b"CPaceP256_XMD:SHA-256_SSWU_NU__DST";
const DSI_ISK: &[u8] = b"CPaceP256_XMD:SHA-256_SSWU_NU__ISK";
const HASH_BLOCK: usize = 64;

/// A one-time public key, uncompressed.
pub(crate) type Share = [u8; 65];

/// One side's half of a run. Dropped after use, so its scalar is never used twice.
pub(crate) struct Run {
    scalar: NonZeroScalar,
    session: Vec<u8>,
    share: Share,
}

/// What both sides have if they used the same code. Not proof of it: check a [`Self::proof`].
pub(crate) struct Agreed {
    /// The strong key.
    pub(crate) key: [u8; 32],
    proof_key: [u8; 32],
}

impl Run {
    pub(crate) fn start(code: &[u8], context: &[u8], session: &[u8], rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        // One try fails about once in 2^32, and an unusable random source must not loop forever.
        let scalar = (0..64).find_map(|_| scalar(random(rng))).ok_or(Refused)?;
        Self::with_scalar(code, context, session, scalar)
    }

    fn with_scalar(code: &[u8], context: &[u8], session: &[u8], scalar: NonZeroScalar) -> Result<Self, Refused> {
        let generator = NistP256::encode_from_bytes(&[&generator_string(code, context, session)], &[DST]).map_err(|_| Refused)?;
        let share = encode(&(generator * *scalar))?;
        Ok(Self { scalar, session: session.into(), share })
    }

    pub(crate) fn share(&self) -> &Share {
        &self.share
    }

    /// Finishes with the other side's share.
    pub(crate) fn finish(self, theirs: &Share, ours_was_first: bool) -> Result<Agreed, Refused> {
        // Only a point on the curve decodes, and with this encoding never the point at infinity.
        let point = Sec1Point::from_bytes(theirs).map_err(|_| Refused)?;
        let point = Option::<AffinePoint>::from(AffinePoint::from_sec1_point(&point)).ok_or(Refused)?;
        let shared = (ProjectivePoint::from(point) * *self.scalar).to_affine().x();
        let (first, second) = if ours_was_first { (&self.share, theirs) } else { (theirs, &self.share) };
        // Neither side adds associated data.
        let key: [u8; 32] = Sha256::digest(joined(&[DSI_ISK, &self.session, &shared, first, b"", second, b""])).into();
        let proof_key = Sha256::digest([b"CPaceMac", self.session.as_slice(), &key].concat()).into();
        Ok(Agreed { key, proof_key })
    }
}

impl Agreed {
    /// Shows that whoever sent this share has the key.
    pub(crate) fn proof(&self, share: &Share) -> Result<[u8; 32], Refused> {
        Ok(self.mac(share)?.finalize().into_bytes().into())
    }

    /// Checks the other side's proof, in constant time.
    pub(crate) fn check(&self, share: &Share, proof: &[u8]) -> Result<(), Refused> {
        self.mac(share)?.verify_slice(proof).map_err(|_| Refused)
    }

    fn mac(&self, share: &Share) -> Result<Hmac<Sha256>, Refused> {
        let mac = Hmac::<Sha256>::new_from_slice(&self.proof_key).map_err(|_| Refused)?;
        Ok(mac.chain_update(joined(&[share, b""])))
    }
}

fn scalar(bytes: [u8; 32]) -> Option<NonZeroScalar> {
    let scalar = Option::<p256::Scalar>::from(p256::Scalar::from_repr(bytes.into()))?;
    NonZeroScalar::new(scalar).into()
}

fn encode(point: &ProjectivePoint) -> Result<Share, Refused> {
    point.to_affine().to_sec1_point(false).as_bytes().try_into().map_err(|_| Refused)
}

/// Pads the code to fill the first hash block, so hashing time doesn't depend on it.
fn generator_string(code: &[u8], context: &[u8], session: &[u8]) -> Vec<u8> {
    let used = joined(&[code]).len() + joined(&[DSI]).len();
    let padding = [0; HASH_BLOCK];
    let padding = padding.get(..(HASH_BLOCK - 1).saturating_sub(used)).unwrap_or_default();
    joined(&[DSI, code, padding, context, session])
}

/// Each part with its length in front, so different parts never give the same bytes.
fn joined(parts: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for part in parts {
        let mut length = part.len();
        while length >= 0x80 {
            // The low seven bits, marked as not the last.
            bytes.push((length & 0x7f) as u8 | 0x80);
            length >>= 7;
        }
        bytes.push(length as u8);
        bytes.extend(*part);
    }
    bytes
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }
    fn fixed<const N: usize>(text: &str) -> [u8; N] {
        hex(text).try_into().unwrap()
    }

    /// Appendix B.5 of the draft, up to where it adds associated data that Bound doesn't use.
    #[test]
    fn matches_the_drafts_generator_and_shares() {
        let session = hex("34b36454cab2e7842c389f7d88ecb7df");
        let context = b"\x0bA_initiator\x0bB_responder";
        assert_eq!(
            generator_string(b"Password", context, &session),
            hex(
                "1e4350616365503235365f584d443a5348412d3235365f535357555f4e555f0850617373776f7264170000000000000000000000000000000000000000000000180b415f696e69746961746f720b425f726573706f6e6465721034b36454cab2e7842c389f7d88ecb7df"
            )
        );
        let run = |s| Run::with_scalar(b"Password", context, &session, scalar(fixed(s)).unwrap()).unwrap();
        let a = run("37574cfbf1b95ff6a8e2d7be462d4d01e6dde2618f34f4de9df869b24f532c5d");
        let b = run("e5672fc9eb4e721f41d80181ec4c9fd9886668acc48024d33c82bb102aecba52");
        assert_eq!(
            a.share,
            fixed(
                "04cf55f0a53a1b4c43002e1be8171f42737cf20b7cd6177b901ef962c2e2d486b2f738263c6da5aa902fe185ae2cda587df8d27a16fc19c32a7b31aab097919736"
            )
        );
        assert_eq!(
            b.share,
            fixed(
                "046f538f9b8eb4e628bcace0fbba7d36fea44e98334d233c22101a2f28eb3afc1a61b2bd14c0f11b222b5ea34df7756d104e2b5da09c9e8ffa330c150f47e84cef"
            )
        );

        // The draft's shared secret and final key, with its associated data put in by hand.
        let theirs = AffinePoint::from_sec1_point(&Sec1Point::from_bytes(b.share).unwrap()).unwrap();
        let shared = (ProjectivePoint::from(theirs) * *a.scalar).to_affine().x();
        assert_eq!(shared.as_slice(), hex("9dd152b687ded1e071cc0625bd1ffff4c4ccd7d77cb4987c7d1e4ecb3a0db812"));
        let key = Sha256::digest(joined(&[DSI_ISK, &session, &shared, &a.share, b"ADa", &b.share, b"ADb"]));
        assert_eq!(key.as_slice(), hex("d67704f1c69b85736f273e73198a79fe5e4f60cb405e32f708e0aff5fdb5f9db"));

        let (share_a, share_b) = (a.share, b.share);
        assert_eq!(a.finish(&share_b, true).unwrap().key, b.finish(&share_a, false).unwrap().key);
    }

    #[test]
    fn long_parts_have_long_lengths() {
        assert_eq!(joined(&[&[7; 127]])[..2], [127, 7]);
        assert_eq!(joined(&[&[7; 128]])[..3], [0x80, 1, 7]);
        assert_eq!(joined(&[&[7; 300]])[..3], [0xac, 2, 7]);
    }
}
