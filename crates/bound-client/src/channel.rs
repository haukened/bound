//! The encrypted connection between two devices that saw the same code.
//!
//! What the code opens is a [`First`] channel. It only carries an ML-KEM-768 key and the answer to it, and
//! a [`Channel`] takes its keys from both.
use alloc::{boxed::Box, vec::Vec};

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use hpke::{
    Deserializable, Kem as _, OpModeR, OpModeS, PskBundle, Serializable, aead::AesGcm256, kdf::HkdfSha256, kem::MlKem768, setup_receiver,
    setup_sender_with_rng,
};
use rand_core::CryptoRng;

/// The bytes from the other side don't belong here. Close the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

/// The label of what the first channel adds to the second.
const FIRST: &[u8] = b"bound/v2/pairing/first";
/// Both the HPKE `info` and the name of the kind of secret.
const INSIDE: &[u8] = b"bound/v2/pairing/inside";

type PrivateKey = <MlKem768 as hpke::Kem>::PrivateKey;

/// The joining device's ML-KEM-768 key, for one session.
pub(crate) struct InsideKey(Box<PrivateKey>);

impl InsideKey {
    pub(crate) fn new(rng: &mut impl CryptoRng) -> Self {
        Self(Box::new(MlKem768::gen_keypair_with_rng(rng).0))
    }

    /// What the showing device needs, 1,184 bytes.
    pub(crate) fn public(&self) -> Vec<u8> {
        MlKem768::sk_to_pk(&self.0).to_bytes().to_vec()
    }
}

/// What the code itself opened.
pub(crate) struct First {
    keys: Keys,
    secret: [u8; 32],
}

impl First {
    /// `export` derives secret bytes for a label from what both devices agreed on.
    pub(crate) fn new(export: impl Fn(&[u8], &mut [u8]) -> Result<(), Refused>) -> Result<Self, Refused> {
        let mut secret = [0; 32];
        export(FIRST, &mut secret)?;
        Ok(Self { keys: Keys::new(export)?, secret })
    }

    /// Encrypts the joining device's key as its message 0.
    pub(crate) fn seal_key(&self, key: &InsideKey) -> Result<Vec<u8>, Refused> {
        self.keys.joining.seal(0, &key.public())
    }

    /// Decrypts what [`Self::seal_key`] made.
    pub(crate) fn open_key(&self, frame: &[u8]) -> Result<Vec<u8>, Refused> {
        self.keys.joining.open(0, frame.strip_prefix(&[0; 4]).ok_or(Refused)?)
    }

    /// The showing device's channel. The answer to `key` is the first thing it sends.
    pub(crate) fn answer(self, key: &[u8], rng: &mut impl CryptoRng) -> Result<Channel, Refused> {
        let key = <MlKem768 as hpke::Kem>::PublicKey::from_bytes(key).map_err(|_| Refused)?;
        let mode = OpModeS::Psk(PskBundle::new(&self.secret, INSIDE).map_err(|_| Refused)?);
        let (answer, context) = setup_sender_with_rng::<AesGcm256, HkdfSha256, MlKem768>(&mode, &key, INSIDE, rng).map_err(|_| Refused)?;
        let answer = self.keys.showing.seal(0, &answer.to_bytes())?;
        let keys = Keys::new(|label, out| context.export(label, out).map_err(|_| Refused))?;
        Ok(Channel {
            outgoing: keys.showing,
            incoming: keys.joining,
            next: (1, 0),
            sent: [answer].into(),
            binding: keys.binding,
            waiting: None,
            answer: Vec::new(),
        })
    }

    /// The joining device's channel. It says nothing until it has the answer to `key`.
    pub(crate) fn wait(self, key: InsideKey) -> Channel {
        let Keys { showing, joining, binding } = self.keys;
        Channel {
            outgoing: joining,
            incoming: showing,
            next: (0, 0),
            sent: Vec::new(),
            binding,
            waiting: Some((key, self.secret)),
            answer: Vec::new(),
        }
    }
}

/// An encrypted connection between two devices that saw the same code.
///
/// It outlasts dropped connections: after reconnecting, each side sends everything in
/// [`Self::sent`] again, unchanged, and the other ignores what it already has.
pub struct Channel {
    outgoing: Direction,
    incoming: Direction,
    /// The numbers of the next message out and in.
    next: (u32, u32),
    sent: Vec<Vec<u8>>,
    binding: [u8; 32],
    /// What the joining device needs to open the answer to its key. Until then, all else is the first channel's.
    waiting: Option<(InsideKey, [u8; 32])>,
    /// That answer. It may come again, and the keys that opened it are gone.
    answer: Vec<u8>,
}

/// Everything that's derived from what both devices agreed on.
struct Keys {
    showing: Direction,
    joining: Direction,
    binding: [u8; 32],
}

impl Keys {
    fn new(export: impl Fn(&[u8], &mut [u8]) -> Result<(), Refused>) -> Result<Self, Refused> {
        let direction = |key_label: &[u8], nonce_label: &[u8]| {
            let mut key = [0; 32];
            let mut base_nonce = [0; 12];
            export(key_label, &mut key)?;
            export(nonce_label, &mut base_nonce)?;
            Ok(Direction { cipher: Box::new(Aes256Gcm::new(&key.into())), base_nonce })
        };
        let showing = direction(b"bound/v2/pairing/showing/key", b"bound/v2/pairing/showing/nonce")?;
        let joining = direction(b"bound/v2/pairing/joining/key", b"bound/v2/pairing/joining/nonce")?;
        let mut binding = [0; 32];
        export(b"bound/v2/person/binding", &mut binding)?;
        Ok(Self { showing, joining, binding })
    }
}

struct Direction {
    cipher: Box<Aes256Gcm>,
    base_nonce: [u8; 12],
}

impl Channel {
    /// Whether messages can be sent. Only the joining device has to wait, for the first message of the other.
    pub fn is_ready(&self) -> bool {
        self.waiting.is_none()
    }

    /// Encrypts the next message. Keeps a copy in case it must be sent again.
    pub fn seal(&mut self, message: &[u8]) -> Result<Vec<u8>, Refused> {
        if !self.is_ready() {
            return Err(Refused);
        }
        let frame = self.outgoing.seal(self.next.0, message)?;
        self.next.0 = self.next.0.checked_add(1).ok_or(Refused)?;
        self.sent.push(frame.clone());
        Ok(frame)
    }

    /// Decrypts a message, or returns `None` if it was already received or was the answer to this
    /// device's key, after which the channel [is ready](Self::is_ready).
    ///
    /// A refused message changes nothing, so a stranger's junk can't disturb the channel.
    pub fn open(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, Refused> {
        if !self.answer.is_empty() && frame == self.answer {
            return Ok(None);
        }
        let (number, sealed) = frame.split_first_chunk::<4>().ok_or(Refused)?;
        let number = u32::from_be_bytes(*number);
        if number > self.next.1 {
            return Err(Refused);
        }
        let message = self.incoming.open(number, sealed)?;
        if number < self.next.1 {
            return Ok(None);
        }
        if let Some((key, secret)) = &self.waiting {
            let keys = inside(key, secret, &message)?;
            (self.outgoing, self.incoming, self.binding) = (keys.joining, keys.showing, keys.binding);
            (self.waiting, self.answer, self.next.1) = (None, frame.into(), 1);
            return Ok(None);
        }
        self.next.1 = number.checked_add(1).ok_or(Refused)?;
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

/// The keys that count, given the answer to this device's key.
fn inside(key: &InsideKey, secret: &[u8; 32], answer: &[u8]) -> Result<Keys, Refused> {
    let answer = <MlKem768 as hpke::Kem>::EncappedKey::from_bytes(answer).map_err(|_| Refused)?;
    let mode = OpModeR::Psk(PskBundle::new(secret, INSIDE).map_err(|_| Refused)?);
    let context = setup_receiver::<AesGcm256, HkdfSha256, MlKem768>(&mode, &key.0, &answer, INSIDE).map_err(|_| Refused)?;
    Keys::new(|label, out| context.export(label, out).map_err(|_| Refused))
}

impl Direction {
    /// The number, then the ciphertext.
    fn seal(&self, number: u32, message: &[u8]) -> Result<Vec<u8>, Refused> {
        let sealed = self.cipher.encrypt(&self.nonce(number), message).map_err(|_| Refused)?;
        Ok([&number.to_be_bytes(), sealed.as_slice()].concat())
    }

    /// Decrypts what follows the number.
    fn open(&self, number: u32, sealed: &[u8]) -> Result<Vec<u8>, Refused> {
        self.cipher.decrypt(&self.nonce(number), sealed).map_err(|_| Refused)
    }

    /// Never repeats, because each number is used for one message.
    fn nonce(&self, number: u32) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = self.base_nonce;
        for (byte, n) in nonce.iter_mut().rev().zip(number.to_le_bytes()) {
            *byte ^= n;
        }
        nonce.into()
    }
}
