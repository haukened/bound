use alloc::{boxed::Box, vec::Vec};

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};

/// The bytes from the other side don't belong here. Close the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

/// An encrypted connection between two devices that saw the same code.
///
/// It outlasts dropped connections: after reconnecting, each side sends everything in
/// [`Self::sent`] again, unchanged, and the other ignores what it already has.
pub struct Channel {
    outgoing: Direction,
    incoming: Direction,
    sent: Vec<Vec<u8>>,
    binding: [u8; 32],
}

/// Which end of the channel this device has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// Showed the code.
    Showing,
    /// Scanned or typed it.
    Joining,
}

struct Direction {
    cipher: Box<Aes256Gcm>,
    base_nonce: [u8; 12],
    next: u32,
}

impl Channel {
    /// `export` derives secret bytes for a label from what both devices agreed on.
    pub(crate) fn new(end: End, export: impl Fn(&[u8], &mut [u8]) -> Result<(), Refused>) -> Result<Self, Refused> {
        let direction = |key_label: &[u8], nonce_label: &[u8]| {
            let mut key = [0; 32];
            let mut base_nonce = [0; 12];
            export(key_label, &mut key)?;
            export(nonce_label, &mut base_nonce)?;
            Ok(Direction { cipher: Box::new(Aes256Gcm::new(&key.into())), base_nonce, next: 0 })
        };
        let from_showing = direction(b"bound/v1/pairing/showing/key", b"bound/v1/pairing/showing/nonce")?;
        let from_joining = direction(b"bound/v1/pairing/joining/key", b"bound/v1/pairing/joining/nonce")?;
        let mut binding = [0; 32];
        export(b"bound/v1/person/binding", &mut binding)?;
        let (outgoing, incoming) = match end {
            End::Showing => (from_showing, from_joining),
            End::Joining => (from_joining, from_showing),
        };
        Ok(Self { outgoing, incoming, sent: Vec::new(), binding })
    }

    /// Encrypts the next message. Keeps a copy in case it must be sent again.
    pub fn seal(&mut self, message: &[u8]) -> Result<Vec<u8>, Refused> {
        let number = self.outgoing.next;
        let sealed = self.outgoing.cipher.encrypt(&self.outgoing.nonce(number), message).map_err(|_| Refused)?;
        self.outgoing.next = number.checked_add(1).ok_or(Refused)?;
        let frame = [&number.to_be_bytes(), sealed.as_slice()].concat();
        self.sent.push(frame.clone());
        Ok(frame)
    }

    /// Decrypts a message, or returns `None` if it was already received.
    ///
    /// A refused message changes nothing, so a stranger's junk can't disturb the channel.
    pub fn open(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, Refused> {
        let (number, sealed) = frame.split_first_chunk::<4>().ok_or(Refused)?;
        let number = u32::from_be_bytes(*number);
        if number > self.incoming.next {
            return Err(Refused);
        }
        let message = self.incoming.cipher.decrypt(&self.incoming.nonce(number), sealed).map_err(|_| Refused)?;
        if number < self.incoming.next {
            return Ok(None);
        }
        self.incoming.next = number.checked_add(1).ok_or(Refused)?;
        Ok(Some(message))
    }

    /// What only the two ends of this channel know, and no other channel has. A signature over it
    /// can't be used anywhere else.
    pub fn binding(&self) -> &[u8; 32] {
        &self.binding
    }

    /// Everything sent so far, in order.
    pub fn sent(&self) -> &[Vec<u8>] {
        &self.sent
    }
}

impl Direction {
    /// Never repeats, because each number is used for one message.
    fn nonce(&self, number: u32) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = self.base_nonce;
        for (byte, n) in nonce.iter_mut().rev().zip(number.to_le_bytes()) {
            *byte ^= n;
        }
        nonce.into()
    }
}
