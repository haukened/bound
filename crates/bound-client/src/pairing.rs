//! Opening a channel with a QR code: HPKE to the key in the code, with the code's secret mixed in.
use alloc::vec::Vec;
use core::time::Duration;

use bound_domain::{Address, DeviceCode, Invitation, PersonCode, PublicKey, Role, Secret, SessionId, ShownSecrets, TooManyAddresses};
use bound_wire::{write_device_code, write_person_code};
use hpke::{
    Deserializable, Kem as _, OpModeR, OpModeS, PskBundle, Serializable, aead::AesGcm256, kdf::HkdfSha256,
    kem::DhP256HkdfSha256, setup_receiver, setup_sender_with_rng,
};
use rand_core::CryptoRng;

use crate::channel::{Channel, End, Refused};

type Kem = DhP256HkdfSha256;
type PrivateKey = <Kem as hpke::Kem>::PrivateKey;

/// The length of the joining device's one-time public key, which starts its first message.
const ENCAPPED: usize = 65;
/// Names the kind of secret, as HPKE requires.
const SECRET_ID: &[u8] = b"bound/v1/pairing/qr";

/// How long a session lasts, whichever kind of code opened it.
pub(crate) const SESSION_LASTS: Duration = Duration::from_secs(5 * 60);

/// What a code is for. Both devices must agree, or the channel doesn't open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Adding a device, shown by the device in this role.
    AddDevice(Role),
    /// Adding a person.
    AddPerson,
}

impl Purpose {
    /// Mixed into every channel, so a code for one purpose can't open another.
    pub(crate) fn label(self) -> &'static [u8] {
        match self {
            Self::AddDevice(Role::Existing) => b"bound/v1/pairing/device/existing",
            Self::AddDevice(Role::New) => b"bound/v1/pairing/device/new",
            Self::AddPerson => b"bound/v1/pairing/person",
        }
    }

    /// Everything in the code that isn't already part of the key agreement.
    fn info(self, session: SessionId) -> Vec<u8> {
        [self.label(), &session.0].concat()
    }
}

/// A code on this device's screen, and whoever used it first.
pub struct ShownCode {
    purpose: Purpose,
    private_key: PrivateKey,
    key: PublicKey,
    session: SessionId,
    secrets: ShownSecrets,
    ends: Duration,
    state: State,
}

enum State {
    Waiting,
    /// The first message of the device this session belongs to.
    Taken(Vec<u8>),
    Over,
}

/// What a first message turned out to be.
pub enum Connected {
    /// The first device to prove it saw the code. The session is now its own.
    Joined {
        /// The channel to it.
        channel: Channel,
        /// What it said in its first message.
        hello: Vec<u8>,
    },
    /// The same device again, after a dropped connection.
    Again,
    /// A different device also saw the code. The session is over: add nothing, and warn both.
    CodeUsedTwice(Channel),
}

impl ShownCode {
    /// How long a session lasts.
    pub const LASTS: Duration = SESSION_LASTS;

    /// Makes a code with a new key, session and secret.
    pub fn new(purpose: Purpose, rng: &mut impl CryptoRng, now: Duration) -> Result<Self, Refused> {
        let (private_key, public_key) = Kem::gen_keypair_with_rng(rng);
        let key = PublicKey::from_uncompressed(&public_key.to_bytes().into()).map_err(|_| Refused)?;
        Ok(Self {
            purpose,
            private_key,
            key,
            session: SessionId(random(rng)),
            secrets: ShownSecrets::start(Secret(random(rng)), now),
            ends: now.saturating_add(Self::LASTS),
            state: State::Waiting,
        })
    }

    /// The text to put in the QR code now, or `None` once a device has connected or time is up.
    pub fn text(&self, addresses: Vec<Address>, now: Duration) -> Result<Option<alloc::string::String>, TooManyAddresses> {
        if !matches!(self.state, State::Waiting) || now >= self.ends {
            return Ok(None);
        }
        let invitation = Invitation::new(self.key, self.secrets.current().clone(), self.session, addresses)?;
        Ok(Some(match self.purpose {
            Purpose::AddDevice(role) => write_device_code(&DeviceCode { role, invitation }),
            Purpose::AddPerson => write_person_code(&PersonCode { invitation }),
        }))
    }

    /// The session this code opens.
    pub fn session(&self) -> SessionId {
        self.session
    }

    /// When the secret must change next.
    pub fn next_change(&self) -> Duration {
        self.secrets.next_change()
    }

    /// Puts a new secret on the screen. Does nothing once a device has connected.
    pub fn change_secret(&mut self, rng: &mut impl CryptoRng, now: Duration) {
        if matches!(self.state, State::Waiting) {
            self.secrets.change(Secret(random(rng)), now);
        }
    }

    /// Handles the first message on a new connection. A refused one changes nothing.
    pub fn receive_first(&mut self, message: &[u8], now: Duration) -> Result<Connected, Refused> {
        if now >= self.ends {
            self.state = State::Over;
        }
        match &self.state {
            State::Waiting => {
                let (channel, hello) = self.secrets.accepted(now).find_map(|s| self.open(message, s)).ok_or(Refused)?;
                self.state = State::Taken(message.into());
                Ok(Connected::Joined { channel, hello })
            }
            State::Taken(first) if first == message => Ok(Connected::Again),
            // Expired secrets count here too: an old photo can't connect, but it means someone else saw the code.
            State::Taken(_) => {
                let (channel, _) = self.secrets.last_two().find_map(|s| self.open(message, s)).ok_or(Refused)?;
                self.state = State::Over;
                Ok(Connected::CodeUsedTwice(channel))
            }
            State::Over => Err(Refused),
        }
    }

    fn open(&self, message: &[u8], secret: &Secret) -> Option<(Channel, Vec<u8>)> {
        let (encapped, sealed) = message.split_at_checked(ENCAPPED)?;
        let encapped = <Kem as hpke::Kem>::EncappedKey::from_bytes(encapped).ok()?;
        let mode = OpModeR::Psk(PskBundle::new(&secret.0, SECRET_ID).ok()?);
        let info = self.purpose.info(self.session);
        let mut context = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&mode, &self.private_key, &encapped, &info).ok()?;
        let hello = context.open(sealed, &[]).ok()?;
        let channel = Channel::new(End::Showing, |label, out| context.export(label, out).map_err(|_| Refused)).ok()?;
        Some((channel, hello))
    }
}

/// Uses a scanned code to add a device. Returns the channel and the first message to send, which
/// carries `hello`. To reconnect, send that message again unchanged.
pub fn join_device(code: &DeviceCode, hello: &[u8], rng: &mut impl CryptoRng) -> Result<(Channel, Vec<u8>), Refused> {
    join(Purpose::AddDevice(code.role), &code.invitation, hello, rng)
}

/// Uses a scanned code to add a person. Works like [`join_device`].
pub fn join_person(code: &PersonCode, hello: &[u8], rng: &mut impl CryptoRng) -> Result<(Channel, Vec<u8>), Refused> {
    join(Purpose::AddPerson, &code.invitation, hello, rng)
}

fn join(purpose: Purpose, to: &Invitation, hello: &[u8], rng: &mut impl CryptoRng) -> Result<(Channel, Vec<u8>), Refused> {
    let key = <Kem as hpke::Kem>::PublicKey::from_bytes(&to.key.to_uncompressed()).map_err(|_| Refused)?;
    let mode = OpModeS::Psk(PskBundle::new(&to.secret.0, SECRET_ID).map_err(|_| Refused)?);
    let (encapped, mut context) =
        setup_sender_with_rng::<AesGcm256, HkdfSha256, Kem>(&mode, &key, &purpose.info(to.session), rng).map_err(|_| Refused)?;
    let sealed = context.seal(hello, &[]).map_err(|_| Refused)?;
    let channel = Channel::new(End::Joining, |label, out| context.export(label, out).map_err(|_| Refused))?;
    Ok((channel, [encapped.to_bytes().as_slice(), &sealed].concat()))
}

pub(crate) fn random<const N: usize>(rng: &mut impl CryptoRng) -> [u8; N] {
    let mut bytes = [0; N];
    rng.fill_bytes(&mut bytes);
    bytes
}
