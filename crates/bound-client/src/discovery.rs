//! How an owner's devices recognize each other on a network, and nobody else recognizes them.
use alloc::{format, string::String, vec::Vec};

use bound_domain::OwnerSecret;
use hmac::{Hmac, KeyInit, Mac};
use rand_core::CryptoRng;
use sha2::Sha256;

use crate::{channel::Refused, pairing::random, secrets::discovery_key};

/// How long one name is used on the network.
pub const PERIOD_SECONDS: u64 = 15 * 60;

const NONCE: usize = 8;
const TAG: usize = 16;

/// The name a device advertises. It says nothing to anyone who lacks the owner's secret, and two
/// names can't be linked to each other, even at the same time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advertisement(pub String);

impl Advertisement {
    /// A name for the period that `now` is in, in seconds since 1970.
    pub fn new(secret: &OwnerSecret, now: u64, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        let nonce: [u8; NONCE] = random(rng);
        let tag = tag(secret, now / PERIOD_SECONDS, &nonce)?.finalize().into_bytes();
        Ok(Self(nonce.iter().chain(tag.iter().take(TAG)).map(|byte| format!("{byte:02x}")).collect()))
    }
}

/// Which of the owner's secrets made this name, if any. Accepts the periods before and after, as
/// clocks differ and names linger. Older secrets count too, so that a device that missed a removal
/// can still be found and told.
pub fn recognize(name: &str, secrets: &[OwnerSecret], now: u64) -> Option<usize> {
    let bytes = unhex(name)?;
    let (nonce, found) = bytes.split_first_chunk::<NONCE>()?;
    if found.len() != TAG {
        return None;
    }
    let period = now / PERIOD_SECONDS;
    let made_it = |secret| {
        (period.saturating_sub(1)..=period + 1).any(|period| tag(secret, period, nonce).is_ok_and(|tag| tag.verify_truncated_left(found).is_ok()))
    };
    // The newest is the likeliest.
    secrets.iter().rposition(made_it)
}

fn tag(secret: &OwnerSecret, period: u64, nonce: &[u8; NONCE]) -> Result<Hmac<Sha256>, Refused> {
    mac(secret, &[b"bound/v1/discovery/name", &period.to_be_bytes(), nonce])
}

/// One side's part in proving, before TLS shows anyone a permanent key, that both devices know one
/// of the owner's secrets.
pub struct Greeting {
    connecting: bool,
    ours: [u8; 32],
    theirs: Option<[u8; 32]>,
}

impl Greeting {
    /// Starts a greeting, on the side that connects or the one that was connected to.
    pub fn new(connecting: bool, rng: &mut impl CryptoRng) -> Self {
        Self { connecting, ours: random(rng), theirs: None }
    }

    /// The first message, which is random.
    pub fn nonce(&self) -> &[u8; 32] {
        &self.ours
    }

    /// The other side's first message. Works once.
    pub fn receive_nonce(&mut self, nonce: &[u8]) -> Result<(), Refused> {
        let nonce: [u8; 32] = nonce.try_into().map_err(|_| Refused)?;
        // Equal ones could be this side's own message sent back.
        if self.theirs.is_some() || nonce == self.ours {
            return Err(Refused);
        }
        self.theirs = Some(nonce);
        Ok(())
    }

    /// Proves that this side knows the secret.
    pub fn proof(&self, secret: &OwnerSecret) -> Result<Vec<u8>, Refused> {
        Ok(self.mac(secret, self.connecting)?.finalize().into_bytes().to_vec())
    }

    /// Which secret the other side proved that it knows.
    pub fn check(&self, proof: &[u8], secrets: &[OwnerSecret]) -> Option<usize> {
        secrets.iter().rposition(|secret| self.mac(secret, !self.connecting).is_ok_and(|mac| mac.verify_slice(proof).is_ok()))
    }

    fn mac(&self, secret: &OwnerSecret, by_connecting: bool) -> Result<Hmac<Sha256>, Refused> {
        let theirs = self.theirs.ok_or(Refused)?;
        let (connecting, listening) = if self.connecting { (self.ours, theirs) } else { (theirs, self.ours) };
        let label: &[u8] = if by_connecting { b"bound/v1/lan/connecting" } else { b"bound/v1/lan/listening" };
        mac(secret, &[label, &connecting, &listening])
    }
}

/// Every part has a fixed length for its label, so the parts can't run into each other.
fn mac(secret: &OwnerSecret, parts: &[&[u8]]) -> Result<Hmac<Sha256>, Refused> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&discovery_key(secret)?).map_err(|_| Refused)?;
    for part in parts {
        mac.update(part);
    }
    Ok(mac)
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs.iter().map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?)).collect()
}
