//! What two devices on a network send after their greeting, encrypted with what they both know.
use alloc::{boxed::Box, vec::Vec};

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use hkdf::Hkdf;
use sha2::Sha256;

use crate::channel::Refused;

/// The most bytes in one record, before encryption adds its tag.
const MOST: usize = u16::MAX as usize - TAG;
const TAG: usize = 16;

/// Encrypts a connection from the first byte of TLS on. Without it, somebody in between could pass
/// on the greeting's proofs, which they can't make, and then speak TLS with each side themselves.
///
/// TLS inside is still what shows who the other device is, and what keeps old connections secret
/// if the shared key leaks.
pub struct Envelope {
    outgoing: Direction,
    incoming: Direction,
    arriving: Vec<u8>,
}

struct Direction {
    cipher: Box<Aes256Gcm>,
    next: u64,
}

impl Envelope {
    /// `salt` is both nonces of the greeting, and the labels are for what the connecting side sends and
    /// what the listening side does.
    pub(crate) fn new(key: &[u8; 32], salt: &[u8], [by_connecting, by_listening]: [&[u8]; 2], is_connecting: bool) -> Result<Self, Refused> {
        let hkdf = Hkdf::<Sha256>::new(Some(salt), key);
        let direction = |label| {
            let mut key = [0; 32];
            hkdf.expand(label, &mut key).map_err(|_| Refused)?;
            Ok(Direction { cipher: Box::new(Aes256Gcm::new(&key.into())), next: 0 })
        };
        let (connecting, listening) = (direction(by_connecting)?, direction(by_listening)?);
        let (outgoing, incoming) = if is_connecting { (connecting, listening) } else { (listening, connecting) };
        Ok(Self { outgoing, incoming, arriving: Vec::new() })
    }

    /// Encrypts bytes for the other side, which has to get everything in this order.
    pub fn seal(&mut self, plain: &[u8]) -> Result<Vec<u8>, Refused> {
        let mut sealed = Vec::with_capacity(plain.len() + (plain.len() / MOST + 1) * (2 + TAG));
        for part in plain.chunks(MOST) {
            let nonce = self.outgoing.nonce()?;
            let record = self.outgoing.cipher.encrypt(&nonce, part).map_err(|_| Refused)?;
            sealed.extend(u16::try_from(record.len()).map_err(|_| Refused)?.to_be_bytes());
            sealed.extend(record);
        }
        Ok(sealed)
    }

    /// Takes in bytes from the other side, and returns what's complete and authentic. After an error,
    /// close the connection.
    pub fn open(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Refused> {
        self.arriving.extend_from_slice(bytes);
        let (mut rest, mut plain) = (self.arriving.as_slice(), Vec::new());
        while let Some((length, after)) = rest.split_first_chunk() {
            let length = usize::from(u16::from_be_bytes(*length));
            // An empty record says nothing, so nobody sends one.
            if length <= TAG {
                return Err(Refused);
            }
            let Some((record, after)) = after.split_at_checked(length) else { break };
            let nonce = self.incoming.nonce()?;
            plain.extend(self.incoming.cipher.decrypt(&nonce, record).map_err(|_| Refused)?);
            rest = after;
        }
        self.arriving = rest.to_vec();
        Ok(plain)
    }
}

impl Direction {
    /// Each is used once, as the key is only for this direction of this connection.
    fn nonce(&mut self) -> Result<Nonce<aes_gcm::aead::consts::U12>, Refused> {
        let mut nonce = [0; 12];
        let (_, count) = nonce.split_last_chunk_mut::<8>().ok_or(Refused)?;
        *count = self.next.to_be_bytes();
        self.next = self.next.checked_add(1).ok_or(Refused)?;
        Ok(nonce.into())
    }
}
