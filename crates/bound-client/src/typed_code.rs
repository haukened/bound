//! Opening a channel with a code someone types.
//!
//! The showing device sends its session ID. The typing device answers with its share, the showing
//! device with its own share and a proof that it knows the code, and the typing device with its proof.
//!
//! The proofs are HMACs, not just a message that decrypts: one AES-GCM ciphertext can be made to
//! decrypt under many keys, which would let someone try many codes at once.
use alloc::vec::Vec;
use core::time::Duration;

use bound_domain::{SessionId, TypedCode};
use hkdf::Hkdf;
use rand_core::CryptoRng;
use sha2::Sha256;

use crate::{
    channel::{Channel, End, Refused},
    cpace::{Agreed, Run, Share},
    pairing::{Purpose, SESSION_LASTS, random},
};

/// The codes on the two devices differ, or someone is in between. Start again with a new code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongCode;

/// A typed code on this device's screen. It allows a single guess.
pub struct ShownDigits {
    purpose: Purpose,
    code: TypedCode,
    session: SessionId,
    ends: Duration,
    state: State,
}

enum State {
    Waiting,
    /// Someone made the one guess, and hasn't shown yet that it's right.
    Guessed {
        share: Share,
        answer: Vec<u8>,
        agreed: Agreed,
    },
    /// The guess was right. Kept so the same device can reconnect.
    Taken {
        share: Share,
        answer: Vec<u8>,
        proof: [u8; 32],
    },
    Over,
}

/// What to do after receiving a share.
#[derive(Debug, PartialEq, Eq)]
pub enum AfterShare {
    /// Send this back.
    Answer(Vec<u8>),
    /// Two devices tried at once, so neither can be trusted. The session is over.
    Ended,
}

/// What a proof showed.
pub enum AfterProof {
    /// The other device knows the code. The session is now its own.
    Joined(Channel),
    /// The same device again, after a dropped connection.
    Again,
    /// The guess was wrong. The session is over.
    WrongCode,
}

impl ShownDigits {
    /// Makes a new code and session.
    pub fn new(purpose: Purpose, rng: &mut impl CryptoRng, now: Duration) -> Result<Self, Refused> {
        // Numbers past the last whole multiple would make some codes likelier.
        let number = (0..64).map(|_| u32::from_le_bytes(random(rng))).find(|n| *n < 4_200_000_000).ok_or(Refused)?;
        Ok(Self {
            purpose,
            code: TypedCode::from_number(number % 100_000_000).ok_or(Refused)?,
            session: SessionId(random(rng)),
            ends: now.saturating_add(SESSION_LASTS),
            state: State::Waiting,
        })
    }

    /// The code to show, or `None` once someone has used it or time is up.
    pub fn code(&self, now: Duration) -> Option<&TypedCode> {
        (matches!(self.state, State::Waiting) && now < self.ends).then_some(&self.code)
    }

    /// The two digits that anyone nearby may see.
    pub fn public(&self) -> &[u8] {
        self.code.public()
    }

    /// The first thing to send on every new connection.
    pub fn session(&self) -> SessionId {
        self.session
    }

    /// Handles the other device's share. One that isn't valid changes nothing.
    pub fn receive_share(&mut self, share: &[u8], rng: &mut impl CryptoRng, now: Duration) -> Result<AfterShare, Refused> {
        self.end_if_late(now);
        let share: Share = share.try_into().map_err(|_| Refused)?;
        match &self.state {
            State::Waiting => {
                let run = Run::start(self.code.secret(), &context(self.purpose, &self.code), &self.session.0, rng)?;
                let ours = *run.share();
                let agreed = run.finish(&share, false)?;
                let answer = [ours.as_slice(), &agreed.proof(&ours)?].concat();
                self.state = State::Guessed { share, answer: answer.clone(), agreed };
                Ok(AfterShare::Answer(answer))
            }
            State::Guessed { share: first, answer, .. } | State::Taken { share: first, answer, .. } if *first == share => {
                Ok(AfterShare::Answer(answer.clone()))
            }
            State::Guessed { .. } => {
                self.state = State::Over;
                Ok(AfterShare::Ended)
            }
            State::Taken { .. } | State::Over => Err(Refused),
        }
    }

    /// Handles the other device's proof. A wrong one ends the session.
    pub fn receive_proof(&mut self, proof: &[u8], now: Duration) -> Result<AfterProof, Refused> {
        self.end_if_late(now);
        match core::mem::replace(&mut self.state, State::Over) {
            State::Guessed { share, answer, agreed } => {
                let Ok(proof) = <[u8; 32]>::try_from(proof) else { return Ok(AfterProof::WrongCode) };
                if agreed.check(&share, &proof).is_err() {
                    return Ok(AfterProof::WrongCode);
                }
                let channel = open(End::Showing, &agreed)?;
                self.state = State::Taken { share, answer, proof };
                Ok(AfterProof::Joined(channel))
            }
            before => {
                let again = matches!(&before, State::Taken { proof: first, .. } if first == proof);
                self.state = before;
                if again { Ok(AfterProof::Again) } else { Err(Refused) }
            }
        }
    }

    fn end_if_late(&mut self, now: Duration) {
        if now >= self.ends {
            self.state = State::Over;
        }
    }
}

/// The typing device's side. To reconnect, send the same share and proof again.
pub struct TypedAttempt {
    run: Run,
    share: Share,
}

impl TypedAttempt {
    /// Starts with the session ID the showing device sent. `purpose` names the role of the device
    /// that shows the code, not this one.
    pub fn start(purpose: Purpose, code: &TypedCode, session: SessionId, rng: &mut impl CryptoRng) -> Result<Self, Refused> {
        let run = Run::start(code.secret(), &context(purpose, code), &session.0, rng)?;
        Ok(Self { share: *run.share(), run })
    }

    /// What to send first.
    pub fn share(&self) -> &[u8] {
        &self.share
    }

    /// Checks the answer. Returns the channel, and the proof to send before using it.
    pub fn finish(self, answer: &[u8]) -> Result<(Channel, [u8; 32]), WrongCode> {
        let (theirs, proof) = answer.split_first_chunk().ok_or(WrongCode)?;
        let agreed = self.run.finish(theirs, true).map_err(|_| WrongCode)?;
        agreed.check(theirs, proof).map_err(|_| WrongCode)?;
        let channel = open(End::Joining, &agreed).map_err(|_| WrongCode)?;
        Ok((channel, agreed.proof(&self.share).map_err(|_| WrongCode)?))
    }
}

/// What both devices must agree on besides the secret digits.
fn context(purpose: Purpose, code: &TypedCode) -> Vec<u8> {
    [purpose.label(), code.public()].concat()
}

fn open(end: End, agreed: &Agreed) -> Result<Channel, Refused> {
    let keys = Hkdf::<Sha256>::new(None, &agreed.key);
    Channel::new(end, |label, out| keys.expand(label, out).map_err(|_| Refused))
}
