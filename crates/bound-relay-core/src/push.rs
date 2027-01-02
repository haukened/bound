//! Telling a phone through Apple or Google that a file waits. Only a transfer that's completely here causes a
//! push, and no request asks for one.
use alloc::{collections::BTreeMap, vec::Vec};

use bound_domain::{DeviceId, EntryHash, TransferId};
use bound_wire::decode_push_token;

use crate::{
    PartStore, Push, PushToken, Refusal, Relay, RelayStore, Service, Session, StoreError, Transfer,
    transfers::{is_over, may_receive},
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
    /// The services that the operator has a key for.
    services: BTreeMap<Service, Trouble>,
    /// The devices that wait for news now, and with how many requests.
    listening: BTreeMap<(EntryHash, DeviceId), u32>,
}

/// Failures in a row that aren't about one device, and how long to leave the service alone.
#[derive(Clone, Copy, Default)]
struct Trouble {
    failures: u64,
    not_before: u64,
}

/// What to send now.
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
    /// The service took it.
    Sent,
    /// The token no longer works, since this time if that's known.
    BadToken(Option<u64>),
    /// The service won't take this push, now or later.
    Refused,
    /// This device got too many. Others can go on. Try again, but not before this many seconds.
    TooMany(u64),
    /// Nothing can be sent now. Try again, but not before this many seconds.
    NotNow(u64),
}

fn pause(tries: u64) -> u64 {
    (FIRST_PAUSE << tries.min(7)).min(HOUR)
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// From now on, devices can ask to be told about files through this service. Without it, nothing is
    /// ever sent.
    pub fn turn_on_push(&mut self, service: Service) {
        self.pushes.services.insert(service, Trouble::default());
    }

    fn sends_through(&self, service: Service) -> bool {
        self.pushes.services.contains_key(&service)
    }

    /// `PUT /v2/devices/{id}/push`, and the same with `/google`. Keeps the caller's own token.
    pub fn save_push_token(&mut self, session: &Session, device: DeviceId, service: Service, body: &[u8], now: u64) -> Result<(), Refusal> {
        self.log_of(session)?;
        if session.device != device {
            return Err(Refusal::Forbidden);
        }
        if !self.sends_through(service) {
            return Err(Refusal::NotFound);
        }
        let token = decode_push_token(body).map_err(|_| Refusal::Malformed)?;
        // Google's are text.
        if service == Service::Google && !token.iter().all(u8::is_ascii_graphic) {
            return Err(Refusal::Malformed);
        }
        Ok(self.store.save_push_token(session.identity, device, &PushToken { service, token, saved_at: now })?)
    }

    /// `DELETE /v2/devices/{id}/push`, and the same with `/google`. A device has only one token.
    pub fn remove_push_token(&mut self, session: &Session, device: DeviceId, service: Service) -> Result<(), Refusal> {
        self.log_of(session)?;
        if session.device != device {
            return Err(Refusal::Forbidden);
        }
        // There can be one from before the operator turned push off.
        self.store.remove_push_token(session.identity, device)?;
        if self.sends_through(service) { Ok(()) } else { Err(Refusal::NotFound) }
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
        let (identity, id) = (transfer.preamble.recipient, transfer.preamble.transfer);
        for device in &transfer.recipients {
            let service = match self.store.push_token(identity, *device)? {
                Some(token) if self.sends_through(token.service) => token.service,
                _ => continue,
            };
            let is_listening = self.pushes.listening.contains_key(&(identity, *device));
            let due = if is_listening { now + HEAD_START } else { now };
            self.store.save_push(&Push { transfer: id, identity, device: *device, service, due, tries: 0, sent_at: None })?;
        }
        Ok(())
    }

    /// What to send through this service now. Send one at a time.
    pub fn next_push(&mut self, service: Service, now: u64) -> Result<NextPush, StoreError> {
        let Some(Trouble { not_before, .. }) = self.pushes.services.get(&service).copied() else { return Ok(NextPush::Nothing) };
        while let Some(push) = self.store.next_push(service)? {
            let from = push.due.max(not_before);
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
        let Push { transfer: id, identity, device, service, .. } = push;
        let transfer = self.store.transfer(id)?.filter(|t| t.stored.is_some() && !is_over(t, now));
        let log = self.store.log(identity)?.filter(|log| may_receive(log, &device));
        let token = self.store.push_token(identity, device)?.filter(|token| token.service == service && token.saved_at + TOKEN_SECONDS > now);
        let (Some(transfer), Some(_), Some(token)) = (transfer, log, token) else { return Ok(None) };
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
        let Push { transfer, identity, device, service, .. } = sent.push;
        if let Some(trouble) = self.pushes.services.get_mut(&service) {
            if let PushAnswer::NotNow(at_least) = answer {
                trouble.not_before = now + pause(trouble.failures).max(at_least);
                trouble.failures += 1;
            } else {
                trouble.failures = 0;
            }
        }
        // The device can have read about it meanwhile, or the operator removed its owner.
        let queued = self.store.push(transfer, device)?;
        match answer {
            PushAnswer::Sent if self.store.transfer(transfer)?.is_some() => {
                self.store.save_push(&Push { sent_at: Some(now), ..sent.push })?;
            }
            PushAnswer::Sent => {}
            PushAnswer::TooMany(at_least) | PushAnswer::NotNow(at_least) => {
                if let Some(push) = queued {
                    // Others go first next time.
                    self.store.save_push(&Push { due: now + pause(push.tries).max(at_least), tries: push.tries + 1, ..push })?;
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
