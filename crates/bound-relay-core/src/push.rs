//! Telling a phone through Apple that a file waits. Only a transfer that's completely here causes a
//! push, and no request asks for one.
use alloc::{collections::BTreeMap, vec::Vec};

use bound_domain::{DeviceId, EntryHash, TransferId};
use bound_wire::decode_push_token;

use crate::{
    PartStore, Push, PushToken, Refusal, Relay, RelayStore, Session, StoreError, Transfer,
    transfers::{is_for_any, is_over, may_receive},
};

/// How long a device that has Bound open gets to read about a file by itself.
const HEAD_START: u64 = 10;
/// The most pushes for one device in an hour.
const MAX_EACH_HOUR: u64 = 60;
/// How many files from one other person cause pushes in an hour. Each can go to several phones.
const MAX_FILES_EACH_HOUR: u64 = 10;
const HOUR: u64 = 60 * 60;
/// How long a token counts that the app doesn't send again.
const TOKEN_SECONDS: u64 = 90 * 24 * HOUR;
/// How long to wait after the first failure. It doubles with each one, up to an hour.
const FIRST_PAUSE: u64 = 30;

/// What isn't worth keeping over a restart.
#[derive(Default)]
pub(crate) struct Pushes {
    is_on: bool,
    /// The devices that wait for news now, and with how many requests.
    listening: BTreeMap<(EntryHash, DeviceId), u32>,
    /// Failures in a row that aren't about one device, and how long to leave Apple alone.
    failures: u64,
    not_before: u64,
}

/// What to send to Apple now.
#[derive(Clone)]
pub struct PushToSend {
    /// The transfer.
    pub transfer: TransferId,
    /// The device's token.
    pub token: Vec<u8>,
    /// When the transfer ends, and the push has no more use.
    pub expires_at: u64,
    push: Push,
}

/// What there is to do about pushes.
pub enum NextPush {
    /// Send this, and pass the answer to [`Relay::pushed`].
    Send(PushToSend),
    /// Ask again at this time, or when a transfer is stored.
    Wait(u64),
    /// Ask again when a transfer is stored.
    Nothing,
}

/// What became of a push.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushAnswer {
    /// Apple took it.
    Sent,
    /// The token no longer works, since this time if Apple said so.
    BadToken(Option<u64>),
    /// Apple won't take this push, now or later.
    Refused,
    /// This device got too many. Others can go on.
    TooMany,
    /// Nothing can be sent now. Try again, but not before this many seconds.
    NotNow(u64),
}

/// Whether the app that saved this token would find the transfer when it asks.
fn would_find(token: &PushToken, transfer: &Transfer) -> bool {
    token.knows_any || !is_for_any(transfer)
}

fn pause(tries: u64) -> u64 {
    (FIRST_PAUSE << tries.min(7)).min(HOUR)
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// From now on, devices can ask to be told about files. Without it, nothing is ever sent.
    pub fn turn_on_push(&mut self) {
        self.pushes.is_on = true;
    }

    /// `PUT /v1/devices/{id}/push`, with `?any=1` from an app that knows files for any device. Keeps the
    /// caller's own token.
    pub fn save_push_token(&mut self, session: &Session, device: DeviceId, body: &[u8], knows_any: bool, now: u64) -> Result<(), Refusal> {
        self.log_of(session)?;
        if session.device != device {
            return Err(Refusal::Forbidden);
        }
        if !self.pushes.is_on {
            return Err(Refusal::NotFound);
        }
        let token = decode_push_token(body).map_err(|_| Refusal::Malformed)?;
        Ok(self.store.save_push_token(session.identity, device, &PushToken { token, saved_at: now, knows_any })?)
    }

    /// `DELETE /v1/devices/{id}/push`.
    pub fn remove_push_token(&mut self, session: &Session, device: DeviceId) -> Result<(), Refusal> {
        self.log_of(session)?;
        if session.device != device {
            return Err(Refusal::Forbidden);
        }
        // There can be one from before the operator turned push off.
        self.store.remove_push_token(session.identity, device)?;
        if self.pushes.is_on { Ok(()) } else { Err(Refusal::NotFound) }
    }

    /// A device waits for news. Call [`Relay::stops_listening`] when it no longer does.
    pub fn listens(&mut self, session: &Session) {
        *self.pushes.listening.entry((session.identity, session.device)).or_default() += 1;
    }

    /// One of its requests is over.
    pub fn stops_listening(&mut self, session: &Session) {
        let whose = (session.identity, session.device);
        if let Some(count) = self.pushes.listening.get_mut(&whose) {
            *count -= 1;
            if *count == 0 {
                self.pushes.listening.remove(&whose);
            }
        }
    }

    pub(crate) fn queue_pushes(&mut self, transfer: &Transfer, now: u64) -> Result<(), StoreError> {
        if !self.pushes.is_on {
            return Ok(());
        }
        let (identity, id) = (transfer.preamble.recipient, transfer.preamble.transfer);
        for device in &transfer.recipients {
            if self.store.push_token(identity, *device)?.is_none_or(|token| !would_find(&token, transfer)) {
                continue;
            }
            let is_listening = self.pushes.listening.contains_key(&(identity, *device));
            let due = if is_listening { now + HEAD_START } else { now };
            self.store.save_push(&Push { transfer: id, identity, device: *device, due, tries: 0, sent_at: None })?;
        }
        Ok(())
    }

    /// What to send now. Send one at a time.
    pub fn next_push(&mut self, now: u64) -> Result<NextPush, StoreError> {
        if !self.pushes.is_on {
            return Ok(NextPush::Nothing);
        }
        while let Some(push) = self.store.next_push()? {
            let from = push.due.max(self.pushes.not_before);
            if from > now {
                return Ok(NextPush::Wait(from));
            }
            if let Some(to_send) = self.still_needed(push, now)? {
                return Ok(NextPush::Send(to_send));
            }
            self.store.remove_push(push.transfer, push.device)?;
        }
        Ok(NextPush::Nothing)
    }

    /// Everything can have changed since it was queued.
    fn still_needed(&self, push: Push, now: u64) -> Result<Option<PushToSend>, StoreError> {
        let Push { transfer: id, identity, device, .. } = push;
        let transfer = self.store.transfer(id)?.filter(|t| t.stored.is_some() && !is_over(t, now));
        let log = self.store.log(identity)?.filter(|log| may_receive(log, &device));
        let token = self.store.push_token(identity, device)?.filter(|token| token.saved_at + TOKEN_SECONDS > now);
        let (Some(transfer), Some(_), Some(token)) = (transfer, log, token) else { return Ok(None) };
        if !would_find(&token, &transfer) {
            return Ok(None);
        }
        if self.store.pushes_sent(identity, device, now.saturating_sub(HOUR))? >= MAX_EACH_HOUR {
            return Ok(None);
        }
        let sender = transfer.preamble.sender;
        if sender.device().is_none() && self.store.transfers_pushed(sender, id, now.saturating_sub(HOUR))? >= MAX_FILES_EACH_HOUR {
            return Ok(None);
        }
        Ok(Some(PushToSend { transfer: id, token: token.token, expires_at: transfer.expires_at, push }))
    }

    /// Takes what became of a push.
    pub fn pushed(&mut self, sent: &PushToSend, answer: PushAnswer, now: u64) -> Result<(), StoreError> {
        if let PushAnswer::NotNow(at_least) = answer {
            self.pushes.not_before = now + pause(self.pushes.failures).max(at_least);
            self.pushes.failures += 1;
        } else {
            self.pushes.failures = 0;
        }
        let Push { transfer, identity, device, .. } = sent.push;
        // The device can have read about it meanwhile, or the operator removed its owner.
        let queued = self.store.push(transfer, device)?;
        match answer {
            PushAnswer::Sent if self.store.transfer(transfer)?.is_some() => {
                self.store.save_push(&Push { sent_at: Some(now), ..sent.push })?;
            }
            PushAnswer::Sent => {}
            PushAnswer::TooMany | PushAnswer::NotNow(_) => {
                if let Some(push) = queued {
                    // Others go first next time.
                    self.store.save_push(&Push { due: now + pause(push.tries), tries: push.tries + 1, ..push })?;
                }
            }
            PushAnswer::BadToken(since) => {
                self.store.remove_push(transfer, device)?;
                let token = self.store.push_token(identity, device)?;
                // The app may have sent a new one, or the same one again.
                if token.is_some_and(|now| now.token == sent.token && since.is_none_or(|since| now.saved_at <= since)) {
                    self.store.remove_push_token(identity, device)?;
                }
            }
            PushAnswer::Refused => self.store.remove_push(transfer, device)?,
        }
        Ok(())
    }

    pub(crate) fn forget_pushes(&mut self, now: u64) -> Result<(), StoreError> {
        self.store.forget_pushes(now.saturating_sub(TOKEN_SECONDS), now.saturating_sub(HOUR))
    }
}
