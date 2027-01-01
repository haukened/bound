//! Adding a device or a person, from showing or scanning a code until both sides are done.
//!
//! The platform opens connections, moves bytes, shows screens and signs. A [`PairingSession`]
//! decides everything else, and answers each event with the [`Step`]s to carry out, in order.
use alloc::{boxed::Box, string::String, vec, vec::Vec};
use core::time::Duration;

use bound_domain::{
    Address, DeviceCode, DeviceId, DeviceName, IdentityLog, KeyProtection, NewDevice, OwnerSecret, PersonCode, Policy, Role, SessionId, Signature,
    TypedCode,
};
use bound_wire::{
    EnrollmentMessage, Frame, FrameReader, MAX_ENROLLMENT_BYTES, PersonMessage, decode_enrollment, decode_person_message, encode_enrollment,
    encode_person_message, write_frame,
};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{
    Adding, AddingStep, AfterProof, AfterShare, Approval, ApprovalStep, CannotAdd, Channel, Connected, Failed, Joining, JoiningStep, NewPerson,
    Purpose, Refused, ShownCode, ShownDigits, join_device, join_person,
    looking::{Checked, Looking, Move},
    pairing::SESSION_LASTS,
};

/// The platform's number for a connection. Never use one twice in a session.
pub type ConnectionId = u64;

/// What a connection goes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carrier {
    /// Wi-Fi or a cable.
    Network,
    /// Bluetooth.
    Bluetooth,
}

impl Carrier {
    /// How long a device can say nothing before others get their turn.
    pub(crate) fn patience(self) -> Duration {
        Duration::from_secs(match self {
            Self::Network => 5,
            Self::Bluetooth => 10,
        })
    }
}

/// Until a connection has proved that it saw the code, it can't make this device hold much.
const MAX_FIRST_BYTES: usize = 4096;
const MAX_SEALED_BYTES: usize = MAX_ENROLLMENT_BYTES + 20;
const MAX_CONNECTIONS: usize = 8;

/// The types of message on a pairing connection.
mod kind {
    /// The first message after scanning.
    pub const FIRST: u8 = 16;
    /// The session ID of a typed code.
    pub const SESSION: u8 = 17;
    /// The typing device's CPace share.
    pub const SHARE: u8 = 18;
    /// The showing device's CPace share and proof.
    pub const ANSWER: u8 = 19;
    /// The typing device's proof, or nothing if the code was wrong.
    pub const PROOF: u8 = 20;
    /// A message in the encrypted channel.
    pub const SEALED: u8 = 21;
    /// The session is over. Not encrypted, so it only means what a lost connection would.
    pub const OVER: u8 = 22;
}

/// What this device brings to the session.
pub enum Party {
    /// It's already in the identity.
    Existing {
        /// Its ID.
        me: DeviceId,
        /// Its name.
        name: DeviceName,
        /// The newest log it has.
        log: IdentityLog,
        /// All the owner's secrets, oldest first.
        secrets: Vec<OwnerSecret>,
    },
    /// It isn't in any identity.
    New {
        /// Its public keys.
        me: NewDevice,
        /// Its name.
        name: DeviceName,
    },
    /// It adds a person, whose device does the same.
    Person(Box<Adding>),
}

impl Party {
    /// What the code is for if this device shows it, or otherwise if the other does.
    fn purpose(&self, showing: bool) -> Purpose {
        match (self, showing) {
            (Self::Person(_), _) => Purpose::AddPerson,
            (Self::Existing { .. }, true) | (Self::New { .. }, false) => Purpose::AddDevice(Role::Existing),
            (Self::Existing { .. }, false) | (Self::New { .. }, true) => Purpose::AddDevice(Role::New),
        }
    }
}

/// What the platform does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Send these bytes.
    Send(ConnectionId, Vec<u8>),
    /// Close this connection, once everything before is sent.
    Close(ConnectionId),
    /// An answer to the typed code is there. Call [`PairingSession::check_answer`]. This comes at most once
    /// in a session, because each answer that's checked is a guess at the code.
    CheckAnswer,
    /// Stop showing the code, because a device has used it.
    HideCode,
    /// Ask whether to add this device. Then call [`PairingSession::accept`] or [`PairingSession::cancel`].
    AskToAdd {
        /// What it calls itself.
        name: DeviceName,
        /// Where it says its keys are.
        protection: KeyProtection,
    },
    /// Ask whether to join this device. Then call [`PairingSession::accept`] or [`PairingSession::cancel`].
    AskToJoin(DeviceName),
    /// Ask whether to add this person. Then call [`PairingSession::accept`] or [`PairingSession::cancel`].
    AskToAddPerson {
        /// What they call themselves.
        name: DeviceName,
        /// Whether they're one of the owner's people already. Then both get new keys.
        is_known: bool,
    },
    /// Show that this device, or the person with this name, must approve.
    WaitFor(DeviceName),
    /// Sign these bytes with the admin key. Then call [`PairingSession::signed`].
    Sign(Vec<u8>),
    /// Save the log with the new device in it. Then call [`PairingSession::saved`].
    SaveLog(IdentityLog),
    /// Save the identity this device has joined, secrets first. Then call [`PairingSession::saved`].
    SaveIdentity {
        /// Its log.
        log: IdentityLog,
        /// The owner's secrets, oldest first.
        secrets: Vec<OwnerSecret>,
    },
    /// Add this person to the list and save it. Then call [`PairingSession::saved`].
    SavePerson(Box<NewPerson>),
    /// Both devices have saved. On the new device, and on the one that scanned or typed a person's
    /// code, keep the session until the other closes the connection, so that it hears this too.
    Finished,
    /// The session is over without success. Connections are already being closed.
    Ended(Ending),
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// This device's user stopped it.
    Cancelled,
    /// The other device's user said no.
    Declined,
    /// The typed code was wrong, or two devices tried it.
    WrongCode,
    /// The answer to the typed code was wrong, but another device nearby showed a code that begins the
    /// same. [`PairingSession::typed_again`] with the same code tries that one first.
    WrongCodeOthersNear,
    /// A second device knew the code. Warn the user, because someone may be interfering.
    CodeUsedTwice,
    /// Five minutes passed.
    Expired,
    /// Five minutes passed. Some device showed a code that begins like the typed one, but none gave an
    /// answer that could be checked.
    AnotherAnswered,
    /// The other device stopped, or broke the rules.
    Failed,
    /// The new device is in the log, but never said that it finished. Or the person is saved here,
    /// but maybe not the reverse, and adding them again repairs it.
    Unfinished,
    /// The person at the other end is this owner.
    Yourself,
    /// There are as many people as there can be.
    TooManyPeople,
    /// The person's log has two histories, which only they can settle.
    TwoHistories,
}

/// The code can't work between these two devices, because both are in an identity or neither is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SameRole(pub Role);

/// One attempt to add a device or a person.
pub struct PairingSession {
    code: Code,
    enrollment: Enrollment,
    /// The other device's name.
    other: Option<DeviceName>,
    channel: Option<Channel>,
    /// The connection to the other device, once it has proved itself there.
    live: Option<ConnectionId>,
    connections: Vec<Connection>,
    ends: Duration,
    over: bool,
}

struct Connection {
    id: ConnectionId,
    reader: FrameReader,
    /// When it has to have proved itself, after scanning a code.
    until: Duration,
    /// Whether anything came that only the other device can send.
    is_proved: bool,
}

/// How the two devices find out that they saw the same code.
enum Code {
    Shown(ShownCode),
    ShownDigits {
        shown: ShownDigits,
        /// The connection that may still prove its guess.
        guesser: Option<ConnectionId>,
    },
    Scanned {
        session: SessionId,
        /// The first message, which is repeated on every connection.
        first: Vec<u8>,
    },
    Typed(Looking),
}

enum Enrollment {
    Existing { approval: Approval, log: IdentityLog, secrets: Vec<OwnerSecret>, added: bool, name: DeviceName },
    New { joining: Joining, joined: bool, name: DeviceName },
    Person(Box<Adding>),
}

impl PairingSession {
    /// Shows a QR code.
    pub fn show_code(party: Party, rng: &mut impl CryptoRng, now: Duration) -> Result<Self, Refused> {
        let shown = ShownCode::new(party.purpose(true), rng, now)?;
        Ok(Self::new(Code::Shown(shown), party, true, now))
    }

    /// Shows eight digits. They begin unlike those of the devices nearby that show some too, as far as
    /// their [`Self::service_name`] or [`Self::bluetooth_service`] is among these.
    pub fn show_digits(party: Party, names: &[String], services: &[[u8; 16]], rng: &mut impl CryptoRng, now: Duration) -> Result<Self, Refused> {
        let is_used = |number: &u32| {
            let public = alloc::format!("{number:02}");
            names.iter().any(|name| name.starts_with(&digits_prefix(public.as_bytes()))) || services.contains(&service_for_digits(public.as_bytes()))
        };
        let in_use: Vec<_> = (0..100).filter(is_used).collect();
        let shown = ShownDigits::new(party.purpose(true), &in_use, rng, now)?;
        Ok(Self::new(Code::ShownDigits { shown, guesser: None }, party, true, now))
    }

    /// Uses a scanned QR code that adds a device.
    pub fn scanned(party: Party, code: &DeviceCode, rng: &mut impl CryptoRng, now: Duration) -> Result<Self, SameRole> {
        if party.purpose(false) != Purpose::AddDevice(code.role) {
            return Err(SameRole(code.role));
        }
        // The key in the code was checked when it was read, so this can't fail for its sake.
        let (channel, first) = join_device(code, rng).map_err(|_| SameRole(code.role))?;
        let mut session = Self::new(Code::Scanned { session: code.invitation.session, first }, party, false, now);
        session.channel = Some(channel);
        Ok(session)
    }

    /// Uses a scanned QR code that adds a person.
    pub fn scanned_person(adding: Adding, code: &PersonCode, rng: &mut impl CryptoRng, now: Duration) -> Result<Self, Refused> {
        let (channel, first) = join_person(code, rng)?;
        let mut session = Self::new(Code::Scanned { session: code.invitation.session, first }, Party::Person(Box::new(adding)), false, now);
        session.channel = Some(channel);
        Ok(session)
    }

    /// Uses typed digits.
    pub fn typed(party: Party, code: TypedCode, now: Duration) -> Self {
        // Digits don't say who showed them, or what for. If it's anything else, they won't match.
        let looking = Looking::new(party.purpose(false), code, now);
        Self::new(Code::Typed(looking), party, false, now)
    }

    /// Uses typed digits after a session that ended without success. If they're the same as then, devices
    /// that it hasn't checked an answer of come first.
    pub fn typed_again(party: Party, code: TypedCode, before: &mut Self, now: Duration) -> Self {
        let mut session = Self::typed(party, code, now);
        if let (Code::Typed(looking), Code::Typed(before)) = (&mut session.code, &mut before.code) {
            looking.go_on_from(before);
        }
        session
    }

    fn new(code: Code, party: Party, showed_code: bool, now: Duration) -> Self {
        let enrollment = match party {
            Party::Existing { me, name, log, secrets } => Enrollment::Existing { approval: Approval::new(me), log, secrets, added: false, name },
            Party::New { me, name } => Enrollment::New { joining: Joining::new(me, showed_code), joined: false, name },
            Party::Person(adding) => Enrollment::Person(adding),
        };
        Self {
            code,
            enrollment,
            other: None,
            channel: None,
            live: None,
            connections: Vec::new(),
            ends: now.saturating_add(SESSION_LASTS),
            over: false,
        }
    }

    /// The text for the QR code now, or `None` if there's nothing to show. Changes the secret when
    /// it's due. Uses the first addresses, up to as many as fit.
    pub fn code_text(&mut self, addresses: &[Address], rng: &mut impl CryptoRng, now: Duration) -> Option<String> {
        let Code::Shown(shown) = &mut self.code else { return None };
        if now >= shown.next_change() {
            shown.change_secret(rng, now);
        }
        let addresses = addresses.iter().take(bound_domain::Invitation::MAX_ADDRESSES).copied().collect();
        shown.text(addresses, now).ok().flatten()
    }

    /// The digits to show now, or `None` if there's nothing to show.
    pub fn digits(&self, now: Duration) -> Option<&TypedCode> {
        match &self.code {
            Code::ShownDigits { shown, .. } => shown.code(now),
            _ => None,
        }
    }

    /// The name to advertise on the network while showing a code, so the other device finds this one.
    /// It means nothing to anyone else, and is new in every session.
    pub fn service_name(&self) -> Option<String> {
        match &self.code {
            Code::Shown(shown) => Some(hex(&shown.session().0)),
            Code::ShownDigits { shown, .. } => Some(alloc::format!("{}{}", digits_prefix(shown.public()), hex(shown.session().0.split_at(4).0))),
            _ => None,
        }
    }

    /// Whether a device advertising this name may be the one whose code was scanned or typed. It
    /// still has to prove it.
    pub fn may_be_other(&self, service_name: &str) -> bool {
        match &self.code {
            Code::Scanned { session, .. } => service_name == hex(&session.0),
            Code::Typed(looking) => service_name.starts_with(&digits_prefix(looking.public())),
            _ => false,
        }
    }

    /// The Bluetooth service of this session. The showing device advertises it, and so does the other until it's
    /// connected, if its system can without naming it. Both may look for it. Like [`Self::service_name`], it proves
    /// nothing.
    pub fn bluetooth_service(&self) -> [u8; 16] {
        match &self.code {
            Code::Shown(shown) => shown.session().0,
            Code::Scanned { session, .. } => session.0,
            Code::ShownDigits { shown, .. } => service_for_digits(shown.public()),
            Code::Typed(looking) => service_for_digits(looking.public()),
        }
    }

    /// Call every second or so, so that the session ends on time and nobody holds up the others.
    pub fn tick(&mut self, now: Duration) -> Vec<Step> {
        if self.over {
            return Vec::new();
        }
        if self.is_final() {
            return self.settle(now);
        }
        if now < self.ends {
            return self.look(now);
        }
        let only_others = matches!(&self.code, Code::Typed(looking) if self.channel.is_none() && looking.heard_any());
        self.end(if only_others { Ending::AnotherAnswered } else { Ending::Expired })
    }

    /// A connection opened, in either direction. After scanning or typing a code, open one to every device that may
    /// be the other, and tell of those that others opened. After typing, they take turns.
    pub fn opened(&mut self, id: ConnectionId, carrier: Carrier, now: Duration) -> Vec<Step> {
        if self.over || self.connections.len() >= MAX_CONNECTIONS || (self.live.is_some() && !self.showing()) {
            return vec![Step::Close(id)];
        }
        let until = now.saturating_add(carrier.patience());
        self.connections.push(Connection { id, reader: FrameReader::default(), until, is_proved: false });
        match &mut self.code {
            Code::Shown(_) => Vec::new(),
            Code::ShownDigits { shown, .. } => vec![send(id, kind::SESSION, &shown.session().0)],
            // Anybody can connect or be connected to, so this says it to all, and waits for the one that understands.
            Code::Scanned { first, .. } => vec![send(id, kind::FIRST, first)],
            Code::Typed(looking) => {
                looking.opened(id, carrier, now);
                Vec::new()
            }
        }
    }

    /// A connection closed, or couldn't be used. Open another if the session isn't over.
    pub fn closed(&mut self, id: ConnectionId) {
        self.connections.retain(|other| other.id != id);
        if self.live == Some(id) {
            self.live = None;
        }
        if let Code::Typed(looking) = &mut self.code {
            looking.closed(id);
        }
    }

    /// Bytes arrived.
    pub fn received(&mut self, id: ConnectionId, bytes: &[u8], rng: &mut impl CryptoRng, now: Duration) -> Vec<Step> {
        let mut steps = self.tick(now);
        if let Some(connection) = self.connections.iter_mut().find(|other| other.id == id) {
            connection.reader.push(bytes);
        }
        while let Some(Connection { reader, is_proved, .. }) = self.connections.iter_mut().find(|other| other.id == id) {
            let trusted = self.channel.is_some() && (self.live == Some(id) || *is_proved);
            let result = match reader.next(if trusted { MAX_SEALED_BYTES } else { MAX_FIRST_BYTES }) {
                Ok(None) => break,
                Ok(Some(frame)) => self.handle(id, &frame, rng, now),
                Err(_) => Err(Refused),
            };
            match result {
                Ok(more) => steps.extend(more),
                // Junk costs a stranger its connection, and the session nothing.
                Err(Refused) => {
                    self.closed(id);
                    steps.push(Step::Close(id));
                }
            }
            steps.extend(self.look(now));
        }
        steps
    }

    /// Checks the answer that [`Step::CheckAnswer`] was about. Does nothing if there's none, or it was
    /// checked before.
    pub fn check_answer(&mut self) -> Vec<Step> {
        let Code::Typed(looking) = &mut self.code else { return Vec::new() };
        if self.over {
            return Vec::new();
        }
        let Some(checked) = looking.check() else { return Vec::new() };
        let (Checked::Right { id, .. } | Checked::Wrong { id, .. }) = checked;
        let is_open = self.connections.iter().any(|other| other.id == id);
        let tell = |proof: &[u8]| is_open.then(|| send(id, kind::PROOF, proof)).into_iter().collect::<Vec<_>>();
        match checked {
            Checked::Right { channel, proof, .. } => {
                let mut steps = tell(&proof);
                self.channel = Some(channel);
                // If it's gone, it hears the rest once it's back.
                self.live = is_open.then_some(id);
                steps.extend(self.close_others(id));
                steps
            }
            Checked::Wrong { others_near, .. } => {
                let mut steps = tell(&[]);
                steps.extend(self.end(if others_near { Ending::WrongCodeOthersNear } else { Ending::WrongCode }));
                steps
            }
        }
    }

    /// Whether there's a connection now on which the other device has proved that it saw the same code.
    pub fn is_connected(&self) -> bool {
        self.live.is_some()
    }

    /// The user agreed to what [`Step::AskToAdd`], [`Step::AskToJoin`] or [`Step::AskToAddPerson`] asked.
    pub fn accept(&mut self, claimed_time: u64, rng: &mut impl CryptoRng) -> Vec<Step> {
        let steps = match &mut self.enrollment {
            Enrollment::Existing { approval, log, secrets, .. } => secrets
                .last()
                .ok_or(Failed)
                .and_then(|newest| approval.approve(log, Policy::UNRESTRICTED, newest, claimed_time, rng))
                .map(|to_sign| vec![Step::Sign(to_sign)]),
            Enrollment::New { joining, .. } => match joining.confirm() {
                Ok(Some(JoiningStep::Sign(to_sign))) => Ok(vec![Step::Sign(to_sign)]),
                Ok(_) => Ok(self.other.clone().map(Step::WaitFor).into_iter().collect()),
                Err(failed) => Err(failed),
            },
            Enrollment::Person(adding) => adding.approve(claimed_time).map(|to_sign| vec![Step::Sign(to_sign)]).map_err(|_| Failed),
        };
        self.or_fail(steps)
    }

    /// What to sign with the signing key too when [`Step::Sign`] was the last step, if this is a new device.
    pub fn to_prove(&self) -> Option<Vec<u8>> {
        if let Enrollment::New { joining, .. } = &self.enrollment { joining.to_prove() } else { None }
    }

    /// The bytes from [`Step::Sign`] are signed, and those from [`PairingSession::to_prove`] if there are any.
    pub fn signed(&mut self, signature: Signature, proof: Option<Signature>, rng: &mut impl CryptoRng) -> Vec<Step> {
        let message = match &mut self.enrollment {
            Enrollment::Person(adding) => {
                let steps = adding.signed(signature, rng);
                return self.add_person(steps);
            }
            Enrollment::Existing { approval, log, .. } => approval.signed(log, signature),
            Enrollment::New { joining, .. } => proof.ok_or(Failed).and_then(|proof| joining.signed(signature, proof)),
        };
        let steps = message.and_then(|message| self.seal(&message));
        self.or_fail(steps)
    }

    /// What [`Step::SaveLog`], [`Step::SaveIdentity`] or [`Step::SavePerson`] asked for is saved.
    pub fn saved(&mut self) -> Vec<Step> {
        let showing = self.showing();
        let message = match &mut self.enrollment {
            Enrollment::Person(adding) => {
                let steps = adding.saved(showing);
                return self.add_person(steps);
            }
            Enrollment::Existing { approval, secrets, added, .. } => {
                *added = true;
                approval.welcome(secrets.clone())
            }
            Enrollment::New { joining, joined, .. } => {
                *joined = true;
                joining.done()
            }
        };
        let mut steps = message.and_then(|message| self.seal(&message));
        if let (true, Ok(steps)) = (self.is_final(), &mut steps) {
            steps.push(Step::Finished);
        }
        self.or_fail(steps)
    }

    /// The user said no, left, or didn't confirm that it's them, or saving failed.
    pub fn cancel(&mut self) -> Vec<Step> {
        if self.over || self.is_final() {
            return Vec::new();
        }
        let declined = match &mut self.enrollment {
            Enrollment::Existing { approval, .. } => approval.decline(),
            Enrollment::New { joining, .. } => joining.decline(),
            Enrollment::Person(adding) => adding.decline().ok_or(Failed),
        };
        // If it's too late to decline, just closing is all that's left.
        let mut steps = declined.and_then(|message| self.seal(&message)).unwrap_or_default();
        steps.extend(self.end(Ending::Cancelled));
        steps
    }

    fn handle(&mut self, id: ConnectionId, frame: &Frame, rng: &mut impl CryptoRng, now: Duration) -> Result<Vec<Step>, Refused> {
        let is_live = self.live == Some(id);
        match (&mut self.code, frame.kind) {
            (code, kind::SEALED) if is_live || matches!(code, Code::Scanned { .. }) => {
                let channel = self.channel.as_mut().ok_or(Refused)?;
                let was_ready = channel.is_ready();
                let message = channel.open(&frame.body)?;
                // The showing device chooses among several. Something new comes only where it is now.
                let is_repeated = message.is_none() && was_ready;
                // It may be there before this device notices, so one more can say as much as the one in use. Somebody could
                // play back what was said on any number.
                if is_repeated && self.connections.iter().any(|other| other.is_proved && other.id != id && self.live != Some(other.id)) {
                    return Err(Refused);
                }
                self.connections.iter_mut().filter(|other| other.id == id).for_each(|other| other.is_proved = true);
                let mut steps = if is_live || (is_repeated && self.live.is_some()) { Vec::new() } else { self.take(id, Vec::new()) };
                match message {
                    Some(message) => steps.extend(self.enroll(&message, rng)),
                    // Nothing that names this device goes out any sooner.
                    None if !was_ready => steps.extend(self.say_hello()),
                    None => {}
                }
                Ok(steps)
            }
            // Whoever has finished doesn't need the other any more.
            (_, kind::OVER) if is_live => Ok(if self.is_final() { Vec::new() } else { self.end(Ending::Failed) }),
            (Code::Shown(shown), kind::FIRST) => match shown.receive_first(&frame.body, rng, now)? {
                Connected::Joined(channel) => Ok(self.start(id, channel)),
                Connected::Again => Ok(self.take(id, Vec::new())),
                Connected::CodeUsedTwice(mut second) => {
                    // Either could be the owner's, so both hear it. It's encrypted, so nobody else can cause the warning.
                    let warning = match self.enrollment {
                        Enrollment::Person(_) => encode_person_message(&PersonMessage::CodeUsedTwice),
                        _ => encode_enrollment(&EnrollmentMessage::CodeUsedTwice),
                    };
                    let mut steps = self.seal(&warning).unwrap_or_default();
                    if second.seal(&warning).is_ok() {
                        steps.extend(second.sent().iter().map(|frame| send(id, kind::SEALED, frame)));
                    }
                    steps.extend(self.end(Ending::CodeUsedTwice));
                    Ok(steps)
                }
            },
            (Code::ShownDigits { shown, guesser }, kind::SHARE) => match shown.receive_share(&frame.body, rng, now)? {
                AfterShare::Answer(answer) => {
                    *guesser = Some(id);
                    Ok(vec![send(id, kind::ANSWER, &answer)])
                }
                AfterShare::Ended => Ok(self.end(Ending::WrongCode)),
            },
            // Only whoever made the guess can spend it.
            (Code::ShownDigits { shown, guesser }, kind::PROOF) if *guesser == Some(id) => match shown.receive_proof(&frame.body, rng, now)? {
                AfterProof::Joined(channel) => Ok(self.start(id, channel)),
                AfterProof::Again => Ok(self.take(id, Vec::new())),
                AfterProof::WrongCode => Ok(self.end(Ending::WrongCode)),
            },
            (Code::Typed(looking), kind::SESSION) => {
                let session = SessionId(frame.body.as_slice().try_into().map_err(|_| Refused)?);
                Ok(looking.named(id, session, rng)?.map(|share| send(id, kind::SHARE, &share)).into_iter().collect())
            }
            (Code::Typed(looking), kind::ANSWER) => match looking.answered(id, &frame.body)? {
                Some(proof) => {
                    let mut steps = self.take(id, vec![send(id, kind::PROOF, &proof)]);
                    steps.extend(self.close_others(id));
                    Ok(steps)
                }
                None => Ok(Vec::new()),
            },
            _ => Err(Refused),
        }
    }

    /// Lets the devices that may show the typed code take their turns, until one has proved that it does.
    fn look(&mut self, now: Duration) -> Vec<Step> {
        let Code::Typed(looking) = &mut self.code else { return self.settle(now) };
        if self.over || self.live.is_some() {
            return Vec::new();
        }
        let moves = looking.next(now);
        let step = |next| match next {
            Move::Ask(id, share) => send(id, kind::SHARE, &share),
            Move::Check => Step::CheckAnswer,
            Move::Close(id) => {
                self.connections.retain(|other| other.id != id);
                Step::Close(id)
            }
        };
        moves.into_iter().map(step).collect()
    }

    /// After scanning, goes on over another connection if the one in use closed, and closes those that proved nothing
    /// in time or aren't needed.
    fn settle(&mut self, now: Duration) -> Vec<Step> {
        if self.over || !matches!(self.code, Code::Scanned { .. }) {
            return Vec::new();
        }
        let next = self.connections.iter().find(|other| self.live.is_none() && other.is_proved).map(|other| other.id);
        let mut steps = next.map(|id| self.take(id, Vec::new())).unwrap_or_default();
        let late: Vec<_> = self.connections.iter().filter(|other| now >= other.until && self.live != Some(other.id)).map(|other| other.id).collect();
        steps.extend(late.into_iter().map(|id| (self.closed(id), Step::Close(id)).1));
        steps
    }

    fn close_others(&mut self, id: ConnectionId) -> Vec<Step> {
        let others: Vec<_> = self.connections.iter().map(|other| other.id).filter(|other| *other != id).collect();
        others.into_iter().map(|other| (self.closed(other), Step::Close(other)).1).collect()
    }

    /// A device proved that it saw the code on this screen.
    fn start(&mut self, id: ConnectionId, channel: Channel) -> Vec<Step> {
        self.channel = Some(channel);
        let mut steps = self.take(id, vec![Step::HideCode]);
        steps.extend(self.say_hello());
        steps
    }

    fn say_hello(&mut self) -> Vec<Step> {
        let hello = self.hello();
        let sent = self.seal(&hello);
        self.or_fail(sent)
    }

    /// Uses this connection from now on, and repeats everything already said.
    fn take(&mut self, id: ConnectionId, mut steps: Vec<Step>) -> Vec<Step> {
        if let Some(old) = self.live.replace(id).filter(|old| *old != id) {
            self.connections.retain(|other| other.id != old);
            steps.push(Step::Close(old));
        }
        steps.extend(self.channel.iter().flat_map(Channel::sent).map(|frame| send(id, kind::SEALED, frame)));
        steps
    }

    /// Encrypts a message and sends it now, or after reconnecting.
    fn seal(&mut self, message: &[u8]) -> Result<Vec<Step>, Failed> {
        let frame = self.channel.as_mut().ok_or(Failed)?.seal(message).map_err(|_| Failed)?;
        Ok(self.live.map(|id| send(id, kind::SEALED, &frame)).into_iter().collect())
    }

    /// Handles a message from inside the channel.
    fn enroll(&mut self, message: &[u8], rng: &mut impl CryptoRng) -> Vec<Step> {
        let showing = self.showing();
        let is_warning = match self.enrollment {
            Enrollment::Person(_) => decode_person_message(message) == Ok(PersonMessage::CodeUsedTwice),
            _ => decode_enrollment(message) == Ok(EnrollmentMessage::CodeUsedTwice),
        };
        if !showing && is_warning {
            return self.end(Ending::CodeUsedTwice);
        }
        let (step, other) = match &mut self.enrollment {
            Enrollment::Existing { approval, log, .. } => match approval.receive(message, log) {
                Ok(ApprovalStep::Ask { name, protection }) => (Step::AskToAdd { name: name.clone(), protection }, Some(name)),
                Ok(ApprovalStep::Save(new)) => {
                    log.clone_from(&new);
                    (Step::SaveLog(new), None)
                }
                Ok(ApprovalStep::Finished) => return self.close(vec![Step::Finished]),
                Ok(ApprovalStep::Declined) => return self.end(Ending::Declined),
                Err(failed) => return self.or_fail(Err(failed)),
            },
            Enrollment::New { joining, .. } => match joining.receive(message) {
                Ok(JoiningStep::Ask(name)) => (Step::AskToJoin(name.clone()), Some(name)),
                Ok(JoiningStep::Wait(name)) => (Step::WaitFor(name.clone()), Some(name)),
                Ok(JoiningStep::AwaitingUser) => return Vec::new(),
                Ok(JoiningStep::Sign(to_sign)) => (Step::Sign(to_sign), None),
                Ok(JoiningStep::Save { log, secrets }) => (Step::SaveIdentity { log, secrets }, None),
                Ok(JoiningStep::Declined) => return self.end(Ending::Declined),
                Err(failed) => return self.or_fail(Err(failed)),
            },
            Enrollment::Person(adding) => {
                let Some(channel) = &self.channel else { return Vec::new() };
                let steps = adding.receive(message, channel, showing, rng);
                return self.add_person(steps);
            }
        };
        if other.is_some() {
            self.other = other;
        }
        vec![step]
    }

    /// Carries out what adding a person needs.
    fn add_person(&mut self, steps: Result<Vec<AddingStep>, CannotAdd>) -> Vec<Step> {
        let steps = match steps {
            Ok(steps) => steps,
            Err(_) if self.over || self.is_final() => return Vec::new(),
            Err(reason) => {
                return self.end(match reason {
                    CannotAdd::Yourself => Ending::Yourself,
                    CannotAdd::TooMany => Ending::TooManyPeople,
                    CannotAdd::TwoHistories => Ending::TwoHistories,
                    CannotAdd::Failed => Ending::Failed,
                });
            }
        };
        let mut done = Vec::new();
        for step in steps {
            match step {
                AddingStep::Say(message) => {
                    let sent = self.seal(&message);
                    done.extend(self.or_fail(sent));
                }
                AddingStep::Ask { name, is_known } => done.push(Step::AskToAddPerson { name, is_known }),
                AddingStep::Wait(name) => done.push(Step::WaitFor(name)),
                AddingStep::Save(new) => done.push(Step::SavePerson(new)),
                // The other side only says that it's done once it has heard the same from this one.
                AddingStep::Finished if self.showing() => done.extend(self.close(vec![Step::Finished])),
                AddingStep::Finished => done.push(Step::Finished),
                AddingStep::Declined => done.extend(self.end(Ending::Declined)),
            }
        }
        done
    }

    fn hello(&self) -> Vec<u8> {
        match &self.enrollment {
            Enrollment::Existing { name, .. } => Approval::hello(name.clone()),
            Enrollment::New { joining, name, .. } => joining.hello(name.clone()),
            Enrollment::Person(adding) => adding.hello(),
        }
    }

    fn showing(&self) -> bool {
        matches!(self.code, Code::Shown(_) | Code::ShownDigits { .. })
    }

    /// Whether this device is new and has saved its identity, or both people have saved each other.
    /// Nothing can undo that.
    fn is_final(&self) -> bool {
        match &self.enrollment {
            Enrollment::Existing { .. } => false,
            Enrollment::New { joined, .. } => *joined,
            Enrollment::Person(adding) => adding.is_finished(),
        }
    }

    fn or_fail(&mut self, steps: Result<Vec<Step>, Failed>) -> Vec<Step> {
        steps.unwrap_or_else(|Failed| if self.over || self.is_final() { Vec::new() } else { self.end(Ending::Failed) })
    }

    fn end(&mut self, ending: Ending) -> Vec<Step> {
        let added = match &self.enrollment {
            Enrollment::Existing { added, .. } => *added,
            Enrollment::New { .. } => false,
            Enrollment::Person(adding) => adding.is_saved(),
        };
        let told = self.live.map(|id| send(id, kind::OVER, &[])).into_iter().collect();
        self.close(told).into_iter().chain([Step::Ended(if added { Ending::Unfinished } else { ending })]).collect()
    }

    fn close(&mut self, mut steps: Vec<Step>) -> Vec<Step> {
        self.over = true;
        self.live = None;
        steps.extend(self.connections.drain(..).map(|other| Step::Close(other.id)));
        steps
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| alloc::format!("{byte:02x}")).collect()
}

fn digits_prefix(public: &[u8]) -> String {
    public.iter().map(|digit| char::from(*digit)).chain(['-']).collect()
}

fn service_for_digits(public: &[u8]) -> [u8; 16] {
    let hash = Sha256::new().chain_update(b"bound/v2/pairing/bluetooth").chain_update(public).finalize();
    core::array::from_fn(|n| hash.get(n).copied().unwrap_or_default())
}

fn send(id: ConnectionId, kind: u8, body: &[u8]) -> Step {
    Step::Send(id, write_frame(kind, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computed with another program, because both devices must agree on it.
    #[test]
    fn digits_always_give_the_same_bluetooth_service() {
        assert_eq!(hex(&service_for_digits(b"42")), "87352ea844005c1f0c46b0c22622903d");
        assert_ne!(service_for_digits(b"42"), service_for_digits(b"24"));
    }
}
