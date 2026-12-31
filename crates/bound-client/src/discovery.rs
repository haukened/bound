//! How an owner's devices recognize each other on a network, and nobody else recognizes them.
use alloc::{format, string::String, vec::Vec};

use bound_domain::{EntryHash, NearbyKey, OwnerSecret};
use hmac::{Hmac, KeyInit, Mac};
use rand_core::CryptoRng;
use sha2::Sha256;

use crate::{channel::Refused, envelope::Envelope, notes::shuffle, pairing::random, secrets::discovery_key};

/// How long one name is used on the network.
pub const PERIOD_SECONDS: u64 = 15 * 60;

const NONCE: usize = 8;
const TAG: usize = 16;

/// The most entries of the TXT record that hold tags for people.
pub const MAX_TAG_ENTRIES: usize = 4;
const PERSON_TAG: usize = 8;
const TAGS_IN_ENTRY: usize = 30;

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

impl Advertisement {
    /// The entries of the TXT record, which let other people recognize this device. `me` is the
    /// owner's identity, and `keys` are those made for the people, the most important first: there's
    /// room for 120. Everything else is random, so the record says roughly how many there are and
    /// nothing more.
    pub fn tags(&self, me: EntryHash, keys: &[NearbyKey], now: u64, rng: &mut impl CryptoRng) -> Result<Vec<Vec<u8>>, Refused> {
        let nonce = nonce_in(&self.0).ok_or(Refused)?;
        let keys = keys.iter().take(MAX_TAG_ENTRIES * TAGS_IN_ENTRY);
        let mut tags = keys.map(|key| person_tag(key, me, now / PERIOD_SECONDS, &nonce)).collect::<Result<Vec<_>, _>>()?;
        while tags.is_empty() || !tags.len().is_multiple_of(TAGS_IN_ENTRY) {
            tags.push(random(rng));
        }
        shuffle(&mut tags, rng);
        Ok(tags.chunks(TAGS_IN_ENTRY).map(<[_]>::concat).collect())
    }
}

/// Which of these people a device with this name and these entries of its TXT record belongs to, if
/// any. Each comes with a nearby key that they made for this owner. The periods before and after are
/// accepted too. Anything else in the record is ignored.
pub fn recognize_person(name: &str, entries: &[Vec<u8>], people: &[(EntryHash, NearbyKey)], now: u64) -> Option<usize> {
    let nonce = nonce_in(name)?;
    let entries = entries.iter().take(MAX_TAG_ENTRIES).filter(|entry| entry.len() == TAGS_IN_ENTRY * PERSON_TAG);
    let tags: Vec<&[u8; PERSON_TAG]> = entries.flat_map(|entry| entry.as_chunks().0).collect();
    let period = now / PERIOD_SECONDS;
    people.iter().position(|(person, key)| {
        (period.saturating_sub(1)..=period.saturating_add(1))
            .any(|period| person_tag(key, *person, period, &nonce).is_ok_and(|tag| tags.contains(&&tag)))
    })
}

fn person_tag(key: &NearbyKey, advertiser: EntryHash, period: u64, nonce: &[u8; NONCE]) -> Result<[u8; PERSON_TAG], Refused> {
    let mac = mac(&key.0, &[b"bound/v1/person/name", &advertiser.0, &period.to_be_bytes(), nonce])?;
    mac.finalize().into_bytes().first_chunk().copied().ok_or(Refused)
}

fn nonce_in(name: &str) -> Option<[u8; NONCE]> {
    let bytes = unhex(name)?;
    (bytes.len() == NONCE + TAG).then(|| bytes.first_chunk().copied())?
}

/// Which of the owner's secrets made this name, if any. Accepts the periods before and after, as
/// clocks differ and names linger. Pass only the secrets from [`oldest_secret`](crate::oldest_secret) on:
/// older ones let a device that missed a removal be found and told, but a removed device has them too.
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
    mac(&discovery_key(secret)?, &[b"bound/v1/discovery/name", &period.to_be_bytes(), nonce])
}

const OWN: [&[u8]; 2] = [b"bound/v1/lan/connecting", b"bound/v1/lan/listening"];
const PERSON: [&[u8]; 2] = [b"bound/v1/person/connecting", b"bound/v1/person/listening"];
const OWN_KEYS: [&[u8]; 2] = [b"bound/v1/lan/connecting/key", b"bound/v1/lan/listening/key"];
const PERSON_KEYS: [&[u8]; 2] = [b"bound/v1/person/connecting/key", b"bound/v1/person/listening/key"];

/// The end of a nonce from a device that puts TLS in an [`Envelope`]. Versions before 0.3 see only a
/// random nonce. The proofs cover it, so nobody in between can take it away.
const MARK: [u8; 8] = *b"envelope";

/// One side's part in proving, before TLS shows anyone a permanent key, that both devices know one
/// of the owner's secrets, or a nearby key that one person made for the other.
pub struct Greeting {
    connecting: bool,
    ours: [u8; 32],
    theirs: Option<[u8; 32]>,
}

impl Greeting {
    /// Starts a greeting, on the side that connects or the one that was connected to.
    pub fn new(connecting: bool, rng: &mut impl CryptoRng) -> Self {
        let mut ours: [u8; 32] = random(rng);
        if let Some(end) = ours.last_chunk_mut() {
            *end = MARK;
        }
        Self { connecting, ours, theirs: None }
    }

    /// The first message, which is random apart from its end.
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
        Ok(self.mac(&discovery_key(secret)?, OWN, self.connecting)?.finalize().into_bytes().to_vec())
    }

    /// Which secret the other side proved that it knows. The same secrets count as for [`recognize`].
    pub fn check(&self, proof: &[u8], secrets: &[OwnerSecret]) -> Option<usize> {
        secrets.iter().rposition(|secret| discovery_key(secret).is_ok_and(|key| self.is_proof(proof, &key, OWN)))
    }

    /// Proves to another person's device that this side knows the nearby key.
    pub fn person_proof(&self, key: &NearbyKey) -> Result<Vec<u8>, Refused> {
        Ok(self.mac(&key.0, PERSON, self.connecting)?.finalize().into_bytes().to_vec())
    }

    /// Which nearby key another person's device proved that it knows.
    pub fn check_person(&self, proof: &[u8], keys: &[NearbyKey]) -> Option<usize> {
        keys.iter().position(|key| self.is_proof(proof, &key.0, PERSON))
    }

    /// What encrypts everything after the proofs. `None` if the other device has a version before 0.3,
    /// which expects bare TLS. Only ask once its proof was right.
    pub fn envelope(&self, secret: &OwnerSecret) -> Result<Option<Envelope>, Refused> {
        if self.has_mark()? { self.keyed(&discovery_key(secret)?, OWN_KEYS).map(Some) } else { Ok(None) }
    }

    /// The same between two people, where every version has it.
    pub fn person_envelope(&self, key: &NearbyKey) -> Result<Envelope, Refused> {
        if self.has_mark()? { self.keyed(&key.0, PERSON_KEYS) } else { Err(Refused) }
    }

    fn has_mark(&self) -> Result<bool, Refused> {
        Ok(self.theirs.ok_or(Refused)?.ends_with(&MARK))
    }

    fn keyed(&self, key: &[u8; 32], labels: [&[u8]; 2]) -> Result<Envelope, Refused> {
        Envelope::new(key, &self.nonces()?.concat(), labels, self.connecting)
    }

    /// The connecting side's, then the listening side's.
    fn nonces(&self) -> Result<[[u8; 32]; 2], Refused> {
        let theirs = self.theirs.ok_or(Refused)?;
        Ok(if self.connecting { [self.ours, theirs] } else { [theirs, self.ours] })
    }

    fn is_proof(&self, proof: &[u8], key: &[u8; 32], labels: [&[u8]; 2]) -> bool {
        self.mac(key, labels, !self.connecting).is_ok_and(|mac| mac.verify_slice(proof).is_ok())
    }

    fn mac(&self, key: &[u8; 32], [by_connecting_side, by_listening_side]: [&[u8]; 2], by_connecting: bool) -> Result<Hmac<Sha256>, Refused> {
        let [connecting, listening] = self.nonces()?;
        let label = if by_connecting { by_connecting_side } else { by_listening_side };
        mac(key, &[label, &connecting, &listening])
    }
}

/// Every part has a fixed length for its label, so the parts can't run into each other.
fn mac(key: &[u8; 32], parts: &[&[u8]]) -> Result<Hmac<Sha256>, Refused> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| Refused)?;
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
