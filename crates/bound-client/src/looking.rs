//! Finding the device whose code was typed among others nearby that answer.
//!
//! The first two digits can be the same on two devices, so whoever answers may be the wrong one. They
//! take turns: one that says nothing useful for a while is passed over, and can come back later. Each
//! device always gets the same share, so coming back isn't a second try there.
//!
//! An answer that's checked is a guess at the code. [`Looking::check`] is the only place that does it,
//! and it works once.
use alloc::vec::Vec;
use core::time::Duration;

use bound_domain::{SessionId, TypedCode};
use rand_core::CryptoRng;

use crate::{
    channel::{Channel, Refused},
    pairing::Purpose,
    session::{Carrier, ConnectionId},
    typed_code::TypedAttempt,
};

/// Connections come and go, and anybody can make up sessions. More than there are connections, so there's
/// always one to forget.
const MAX_DEVICES: usize = 16;
/// How long the others wait for a device that was there before, when the code is typed again.
const HEAD_START: Duration = Duration::from_secs(10);

pub(crate) struct Looking {
    purpose: Purpose,
    code: TypedCode,
    started: Duration,
    devices: Vec<Device>,
    links: Vec<Link>,
    /// The connection whose turn it is, and when that ends.
    turn: Option<(ConnectionId, Duration)>,
    state: State,
}

/// A device that shows a code with the same first digits. It says so itself, and that proves nothing.
struct Device {
    session: SessionId,
    /// The one run with it. Gone once its answer was chosen to be checked.
    attempt: Option<TypedAttempt>,
    heard: bool,
    turns: u32,
    /// It was there when the same code was typed before, and wasn't the one that answered wrongly.
    is_first: bool,
    was_checked: bool,
}

struct Link {
    id: ConnectionId,
    carrier: Carrier,
    opened: Duration,
    session: Option<SessionId>,
    asked: bool,
    turns: u32,
    /// Came when it wasn't its turn any more. Looked at only when it is again.
    answer: Option<Vec<u8>>,
}

enum State {
    Looking,
    /// This answer is the one to check.
    Chosen {
        id: ConnectionId,
        session: SessionId,
        attempt: TypedAttempt,
        answer: Vec<u8>,
    },
    /// It was right. Kept to reconnect.
    Proved {
        session: SessionId,
        share: Vec<u8>,
        answer: Vec<u8>,
        proof: Vec<u8>,
    },
    Over,
}

/// What to do next.
pub(crate) enum Move {
    /// Send this share.
    Ask(ConnectionId, Vec<u8>),
    /// Call [`Looking::check`].
    Check,
    /// Close this connection. It's forgotten already.
    Close(ConnectionId),
}

/// What the one answer showed.
pub(crate) enum Checked {
    Right { id: ConnectionId, channel: Channel, proof: Vec<u8> },
    Wrong { id: ConnectionId, others_near: bool },
}

impl Looking {
    pub(crate) fn new(purpose: Purpose, code: TypedCode, now: Duration) -> Self {
        Self { purpose, code, started: now, devices: Vec::new(), links: Vec::new(), turn: None, state: State::Looking }
    }

    /// Takes over what's known from when the same code was typed before. Devices whose answer wasn't
    /// checked get the same share again.
    pub(crate) fn go_on_from(&mut self, before: &mut Self) {
        if before.purpose != self.purpose || before.code != self.code {
            return;
        }
        before.state = State::Over;
        self.devices = core::mem::take(&mut before.devices);
        for device in &mut self.devices {
            device.is_first = !device.was_checked;
            (device.heard, device.turns) = (false, 0);
        }
    }

    /// The digits that anyone may see.
    pub(crate) fn public(&self) -> &[u8] {
        self.code.public()
    }

    /// Whether any device said that it shows such a code.
    pub(crate) fn heard_any(&self) -> bool {
        self.devices.iter().any(|device| device.heard)
    }

    pub(crate) fn opened(&mut self, id: ConnectionId, carrier: Carrier, now: Duration) {
        self.links.push(Link { id, carrier, opened: now, session: None, asked: false, turns: 0, answer: None });
    }

    pub(crate) fn closed(&mut self, id: ConnectionId) {
        self.links.retain(|link| link.id != id);
        self.turn = self.turn.filter(|(other, _)| *other != id);
    }

    /// The device at the other end named its session. Returns the share, if it's the right device again.
    pub(crate) fn named(&mut self, id: ConnectionId, session: SessionId, rng: &mut impl CryptoRng) -> Result<Option<Vec<u8>>, Refused> {
        let link = self.links.iter_mut().find(|link| link.id == id && link.session.is_none()).ok_or(Refused)?;
        let again = match &self.state {
            State::Looking | State::Chosen { .. } => None,
            State::Proved { session: right, share, .. } if *right == session => Some(share.clone()),
            State::Proved { .. } | State::Over => return Err(Refused),
        };
        link.session = Some(session);
        link.asked = again.is_some();
        if again.is_none() {
            self.know(session, rng)?;
        }
        Ok(again)
    }

    fn know(&mut self, session: SessionId, rng: &mut impl CryptoRng) -> Result<(), Refused> {
        let known = match self.devices.iter().position(|device| device.session == session) {
            Some(known) => known,
            None => {
                if self.devices.len() >= MAX_DEVICES {
                    let gone = |device: &Device| self.links.iter().all(|link| link.session != Some(device.session));
                    let forget = self.devices.iter().position(|device| gone(device) && !device.is_first).or(self.devices.iter().position(gone));
                    self.devices.remove(forget.ok_or(Refused)?);
                }
                self.devices.push(Device { session, attempt: None, heard: false, turns: 0, is_first: false, was_checked: false });
                self.devices.len() - 1
            }
        };
        let device = self.devices.get_mut(known).ok_or(Refused)?;
        device.heard = true;
        if device.attempt.is_none() {
            device.attempt = Some(TypedAttempt::start(self.purpose, &self.code, session, rng)?);
        }
        Ok(())
    }

    /// Whoever's turn it is answers, or somebody whose turn it was. Returns the proof to send again if it's
    /// the right device after a dropped connection.
    pub(crate) fn answered(&mut self, id: ConnectionId, body: &[u8]) -> Result<Option<Vec<u8>>, Refused> {
        let link = self.links.iter_mut().find(|link| link.id == id && link.asked && link.answer.is_none()).ok_or(Refused)?;
        match &self.state {
            State::Looking | State::Chosen { .. } => {
                link.answer = Some(body.into());
                Ok(None)
            }
            State::Proved { answer, proof, .. } if answer == body => Ok(Some(proof.clone())),
            State::Proved { .. } | State::Over => Err(Refused),
        }
    }

    /// Call after everything that happens, and every second or so.
    pub(crate) fn next(&mut self, now: Duration) -> Vec<Move> {
        let mut moves = Vec::new();
        // There's room for a few only, so nobody may keep a place by doing nothing.
        let proved = matches!(self.state, State::Proved { .. });
        let is_idle = |link: &&Link| (proved || link.session.is_none()) && now >= link.opened.saturating_add(link.carrier.patience());
        let mut close: Vec<_> = self.links.iter().filter(is_idle).map(|link| link.id).collect();
        if !matches!(self.state, State::Looking) {
            return self.close(close);
        }
        if let Some((id, _)) = self.turn.filter(|(_, ends)| now >= *ends) {
            self.turn = None;
            // A connection that was silent twice may be dead. The device can come back on a new one.
            close.extend(self.links.iter().filter(|link| link.id == id && link.turns >= 2).map(|link| link.id));
        }
        moves.extend(self.close(close));
        if self.turn.is_none()
            && let Some(id) = self.whose_turn(now)
        {
            moves.extend(self.start_turn(id, now));
        }
        if let Some((id, _)) = self.turn
            && self.choose(id)
        {
            moves.push(Move::Check);
        }
        moves
    }

    fn close(&mut self, ids: Vec<ConnectionId>) -> Vec<Move> {
        ids.into_iter().map(|id| (self.closed(id), Move::Close(id)).1).collect()
    }

    fn device(&self, link: &Link) -> Option<&Device> {
        self.devices.iter().find(|device| Some(device.session) == link.session)
    }

    /// The device that had the fewest turns, on its connection that had the fewest.
    fn whose_turn(&self, now: Duration) -> Option<ConnectionId> {
        let waits = now < self.started.saturating_add(HEAD_START) && self.devices.iter().any(|device| device.is_first && device.turns == 0);
        let ready = self.links.iter().filter_map(|link| self.device(link).map(|device| (link, device)));
        let ready = ready.filter(|(_, device)| device.is_first || !waits);
        ready.min_by_key(|(link, device)| (device.turns, !device.is_first, device.was_checked, link.turns)).map(|(link, _)| link.id)
    }

    fn start_turn(&mut self, id: ConnectionId, now: Duration) -> Option<Move> {
        let link = self.links.iter_mut().find(|link| link.id == id)?;
        let device = self.devices.iter_mut().find(|device| Some(device.session) == link.session)?;
        link.turns += 1;
        device.turns = device.turns.saturating_add(1);
        self.turn = Some((id, now.saturating_add(link.carrier.patience())));
        let share = device.attempt.as_ref()?.share();
        (!core::mem::replace(&mut link.asked, true)).then(|| Move::Ask(id, share.into()))
    }

    /// Settles on this connection's answer, if it has given one.
    fn choose(&mut self, id: ConnectionId) -> bool {
        let Some(link) = self.links.iter_mut().find(|link| link.id == id) else { return false };
        let Some(device) = self.devices.iter_mut().find(|device| Some(device.session) == link.session) else { return false };
        let Some(answer) = link.answer.take() else { return false };
        let Some(attempt) = device.attempt.take() else { return false };
        device.was_checked = true;
        self.state = State::Chosen { id, session: device.session, attempt, answer };
        true
    }

    /// Checks the chosen answer. `None` if there's none, or it was checked already.
    pub(crate) fn check(&mut self) -> Option<Checked> {
        // Over before anything is looked at, and only a right answer changes that.
        let (id, session, attempt, answer) = match core::mem::replace(&mut self.state, State::Over) {
            State::Chosen { id, session, attempt, answer } => (id, session, attempt, answer),
            before => {
                self.state = before;
                return None;
            }
        };
        let share = attempt.share().into();
        let Ok((channel, proof)) = attempt.finish(&answer) else {
            let others_near = self.devices.iter().any(|device| device.heard && !device.was_checked);
            return Some(Checked::Wrong { id, others_near });
        };
        self.state = State::Proved { session, share, answer, proof: proof.clone() };
        Some(Checked::Right { id, channel, proof })
    }
}
