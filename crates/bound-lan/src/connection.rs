use std::{
    io::{Read, Write},
    sync::Arc,
};

use bound_client::{Envelope, Greeting};
use bound_domain::{DeviceId, NearbyKey, OwnerSecret};
use bound_wire::{Frame, FrameReader, write_frame};
use rand_core::CryptoRng;

use crate::{
    Broken,
    tls::{self, Peer, SigningKey},
};

/// The longest message body, for every type.
pub const MAX_BODY_BYTES: usize = 1024 * 1024 + 24;

/// The two messages before TLS.
const NONCE: u8 = 24;
const PROOF: u8 = 25;
const GREETING_BYTES: usize = 32;

/// Which side this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// This device connected, after recognizing a name made with the secret at this place in [`Secrets::own`].
    Connecting(usize),
    /// This device connected to another person's, after recognizing a tag made with the nearby key of
    /// this number.
    ToPerson(usize),
    /// The other device connected.
    Listening,
}

/// What this side can prove, and accepts as a proof.
#[derive(Clone, Default)]
pub struct Secrets {
    /// The owner's secrets that still count nearby, oldest first.
    pub own: Vec<OwnerSecret>,
    /// Nearby keys. For [`Role::ToPerson`], the ones that people made for this owner. For
    /// [`Role::Listening`], the ones that the owner made for them.
    pub people: Vec<NearbyKey>,
}

impl From<Vec<OwnerSecret>> for Secrets {
    fn from(own: Vec<OwnerSecret>) -> Self {
        Self { own, people: Vec::new() }
    }
}

/// What happened on a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Send these bytes.
    Send(Vec<u8>),
    /// The channel is open, and the other side has proved that it's this device. Whether it
    /// belongs to the owner, or to the person whose key it knows, is still to be checked against the log.
    Open(DeviceId),
    /// A message arrived.
    Message {
        /// Its type.
        kind: u8,
        /// Its body, which isn't checked yet.
        body: Vec<u8>,
    },
}

enum Stage {
    Greeting {
        greeting: Greeting,
        reader: FrameReader,
    },
    Tls {
        tls: Box<rustls::Connection>,
        /// What TLS is in. An own device with a version before 0.3 has none.
        envelope: Option<Envelope>,
        peer: Peer,
        open: bool,
        reader: FrameReader,
    },
    /// Nothing more is accepted.
    Closed,
}

/// One connection, fed with bytes from a socket that the platform holds.
pub struct Connection {
    role: Role,
    secrets: Secrets,
    /// Whose nearby key both sides proved, if the other side is another person's.
    person: Option<usize>,
    key: Arc<dyn SigningKey>,
    /// What this side offers.
    protocols: &'static [&'static [u8]],
    version: u8,
    stage: Stage,
}

impl Connection {
    /// Starts one. Send the bytes that come back.
    pub fn new(role: Role, secrets: impl Into<Secrets>, key: Arc<dyn SigningKey>, rng: &mut impl CryptoRng) -> (Self, Vec<Event>) {
        let greeting = Greeting::new(role != Role::Listening, rng);
        let hello = Event::Send(write_frame(NONCE, greeting.nonce()));
        let stage = Stage::Greeting { greeting, reader: FrameReader::default() };
        (Self { role, secrets: secrets.into(), person: None, key, protocols: tls::PROTOCOLS, version: 1, stage }, vec![hello])
    }

    /// The number of the nearby key that both sides proved, or `None` if it was one of the owner's
    /// secrets. It counts once the channel is open.
    pub fn person(&self) -> Option<usize> {
        self.person
    }

    /// The version of the protocol. It counts once the channel is open.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Makes this side like one that has only this version and those before.
    #[cfg(test)]
    pub(crate) fn be_old(&mut self, version: usize) {
        self.protocols = tls::PROTOCOLS.get(tls::PROTOCOLS.len() - version..).unwrap_or_default();
    }

    /// Bytes arrived. After an error, send nothing more and close.
    pub fn received(&mut self, bytes: &[u8]) -> Result<Vec<Event>, Broken> {
        let result = self.handle(bytes);
        if result.is_err() {
            self.stage = Stage::Closed;
        }
        result
    }

    /// Encrypts a message.
    pub fn send(&mut self, kind: u8, body: &[u8]) -> Result<Vec<u8>, Broken> {
        let Stage::Tls { tls, envelope, open: true, .. } = &mut self.stage else { return Err(Broken) };
        if body.len() > MAX_BODY_BYTES {
            return Err(Broken);
        }
        let frame = write_frame(kind, body);
        let mut rest = frame.as_slice();
        let mut out = Vec::new();
        // TLS holds only so much at a time, so empty it in between.
        while !rest.is_empty() {
            let taken = tls.writer().write(rest).map_err(|_| Broken)?;
            rest = rest.get(taken..).unwrap_or_default();
            drain(tls, &mut out)?;
        }
        enclose(envelope, out)
    }

    /// Ends the channel properly, so that the other side can tell this from an attacker cutting it.
    pub fn close(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Stage::Tls { tls, envelope, .. } = &mut self.stage {
            tls.send_close_notify();
            let _ = drain(tls, &mut out);
            out = enclose(envelope, out).unwrap_or_default();
        }
        self.stage = Stage::Closed;
        out
    }

    fn handle(&mut self, bytes: &[u8]) -> Result<Vec<Event>, Broken> {
        let mut events = Vec::new();
        if let Stage::Greeting { reader, .. } = &mut self.stage {
            reader.push(bytes);
            while self.greet(&mut events)? {}
            return Ok(events);
        }
        let Stage::Tls { tls, envelope, peer, open, reader } = &mut self.stage else { return Err(Broken) };
        let opened = envelope.as_mut().map(|envelope| envelope.open(bytes)).transpose().map_err(|_| Broken)?;
        let (mut input, mut plain, mut out) = (opened.as_deref().unwrap_or(bytes), Vec::new(), Vec::new());
        while !input.is_empty() {
            tls.read_tls(&mut input).map_err(|_| Broken)?;
            let state = tls.process_new_packets().map_err(|_| Broken)?;
            let start = plain.len();
            plain.resize(start + state.plaintext_bytes_to_read(), 0);
            tls.reader().read_exact(plain.get_mut(start..).unwrap_or_default()).map_err(|_| Broken)?;
            drain(tls, &mut out)?;
        }
        if !out.is_empty() {
            events.push(Event::Send(enclose(envelope, out)?));
        }
        if !*open && !tls.is_handshaking() {
            let key = peer.key().filter(|key| *key != self.key.public()).ok_or(Broken)?;
            self.version = tls::version(tls, self.person.is_some()).ok_or(Broken)?;
            *open = true;
            events.push(Event::Open(DeviceId::of(&key)));
        }
        reader.push(&plain);
        while let Some(Frame { kind, body }) = reader.next(MAX_BODY_BYTES).map_err(|_| Broken)? {
            events.push(Event::Message { kind, body });
        }
        Ok(events)
    }

    /// Handles one message of the greeting. Returns whether there may be another.
    fn greet(&mut self, events: &mut Vec<Event>) -> Result<bool, Broken> {
        let Stage::Greeting { greeting, reader } = &mut self.stage else { return Ok(false) };
        let Some(frame) = reader.next(GREETING_BYTES).map_err(|_| Broken)? else { return Ok(false) };
        match (frame.kind, self.role) {
            (NONCE, role) => {
                greeting.receive_nonce(&frame.body).map_err(|_| Broken)?;
                // The side that connected goes first, so that listening alone reveals nothing.
                let proof = match role {
                    Role::Connecting(number) => greeting.proof(self.secrets.own.get(number).ok_or(Broken)?),
                    Role::ToPerson(number) => greeting.person_proof(self.secrets.people.get(number).ok_or(Broken)?),
                    Role::Listening => return Ok(true),
                };
                events.push(Event::Send(write_frame(PROOF, &proof.map_err(|_| Broken)?)));
                Ok(true)
            }
            (PROOF, role) => {
                let own = || greeting.check(&frame.body, &self.secrets.own);
                let (mut tls, peer, mut envelope) = match role {
                    Role::Listening => {
                        let (proof, envelope) = if let Some(secret) = own().and_then(|known| self.secrets.own.get(known)) {
                            (greeting.proof(secret), greeting.envelope(secret))
                        } else {
                            let known = greeting.check_person(&frame.body, &self.secrets.people).ok_or(Broken)?;
                            let key = self.secrets.people.get(known).ok_or(Broken)?;
                            self.person = Some(known);
                            self.protocols = tls::PERSON_PROTOCOLS;
                            (greeting.person_proof(key), greeting.person_envelope(key).map(Some))
                        };
                        let envelope = envelope.map_err(|_| Broken)?;
                        events.push(Event::Send(write_frame(PROOF, &proof.map_err(|_| Broken)?)));
                        let (tls, peer) = tls::listen(self.key.clone(), self.protocols)?;
                        (tls, peer, envelope)
                    }
                    Role::Connecting(number) if own() == Some(number) => {
                        let secret = self.secrets.own.get(number).ok_or(Broken)?;
                        let (tls, peer) = tls::connect(self.key.clone(), self.protocols)?;
                        (tls, peer, greeting.envelope(secret).map_err(|_| Broken)?)
                    }
                    Role::ToPerson(number) => {
                        let key = self.secrets.people.get(number).ok_or(Broken)?;
                        greeting.check_person(&frame.body, core::slice::from_ref(key)).ok_or(Broken)?;
                        self.person = Some(number);
                        let (tls, peer) = tls::connect(self.key.clone(), tls::PERSON_PROTOCOLS)?;
                        (tls, peer, Some(greeting.person_envelope(key).map_err(|_| Broken)?))
                    }
                    Role::Connecting(_) => return Err(Broken),
                };
                let mut out = Vec::new();
                drain(&mut tls, &mut out)?;
                if !out.is_empty() {
                    events.push(Event::Send(enclose(&mut envelope, out)?));
                }
                // Only the connecting side speaks next, so nothing may be left over.
                self.stage = Stage::Tls { tls: Box::new(tls), envelope, peer, open: false, reader: FrameReader::default() };
                Ok(false)
            }
            _ => Err(Broken),
        }
    }
}

/// Puts what TLS wants to send into the envelope, if there's one.
fn enclose(envelope: &mut Option<Envelope>, out: Vec<u8>) -> Result<Vec<u8>, Broken> {
    match envelope {
        Some(envelope) => envelope.seal(&out).map_err(|_| Broken),
        None => Ok(out),
    }
}

fn drain(tls: &mut rustls::Connection, out: &mut Vec<u8>) -> Result<(), Broken> {
    while tls.wants_write() {
        tls.write_tls(out).map_err(|_| Broken)?;
    }
    Ok(())
}
