//! Encrypted files on their way.
use alloc::{collections::BTreeSet, vec, vec::Vec};

use bound_domain::{DeviceId, EntryHash, IdentityLog, Outcome, PART_BYTES, Policy, Sender, Signature, TransferId, encrypted_bytes};
use bound_wire::{
    Inbox, MAX_FIRST_PART_BYTES, MAX_NOTE_BYTES, MAX_NOTES_AT_DROP, Malformed, RelayStatus, RelayUse, UploadPart, decode_fetch, decode_offer,
    decode_offer_for_any, decode_part_for_any, decode_person_offer, decode_person_part, decode_receipt, decode_signed_receipt, decode_upload_part,
    fetch_to_sign, part_to_sign, receipt_to_sign,
};

use crate::{
    Claim, DropBox, End, How, Part, PartStore, Refusal, Relay, RelayStore, Session, Side, StoreError, Transfer, Visitor,
    access::{CLOCK_SECONDS, signed_by_active},
    identities::head,
};

/// How long a device may take to get a transfer before it has to ask again.
const LEASE_SECONDS: u64 = 10 * 60;
/// The same for a phone that downloads while its app is closed.
const BACKGROUND_SECONDS: u64 = 24 * 60 * 60;
/// How long the end of a transfer is remembered.
pub(crate) const REMEMBER_SECONDS: u64 = 30 * 24 * 60 * 60;
/// How far ahead a sender may set the end: 30 days, and one for clocks that differ. The end is
/// remembered until then at least, so without a limit that could be forever.
const LONGEST_AHEAD: u64 = 31 * 24 * 60 * 60;
/// How many files one person can have here at once, and how many of those unfinished.
const MAX_FROM_PERSON: usize = 50;
const MAX_UNFINISHED_FROM_PERSON: usize = 5;
/// How long an upload keeps the room for what's still to come, after a part last arrived or began to.
/// One without any part here is forgotten then. No part may take this long.
pub const ROOM_SECONDS: u64 = 2 * 60 * 60;
/// How long the parts of an unfinished upload stay without any more arriving. A phone can be off for days.
const ABANDONED_SECONDS: u64 = 7 * 24 * 60 * 60;
/// The most that the notes at a drop can take, from both sides.
const NOTES_AT_DROP: u64 = 2 * (MAX_NOTES_AT_DROP * MAX_NOTE_BYTES) as u64;

/// Permission to upload one part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartTicket {
    /// The transfer.
    pub transfer: TransferId,
    /// Whose transfer it is.
    pub identity: EntryHash,
    /// Who sends it.
    pub sender: Sender,
    /// What to expect. Refuse anything longer or shorter, or with another hash.
    pub part: Part,
}

/// What to do with a part that's about to arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// Read it, save it where a power loss can't touch it, and call [`Relay::part_saved`].
    Read(PartTicket),
    /// It's here already.
    Known,
}

/// What a saved part means for its transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    /// Others are missing.
    Partly,
    /// That was the last one. The transfer now waits for the recipient.
    Stored,
}

/// How an unfinished upload is going. A restart forgets this, and then the time starts again.
pub(crate) struct Progress {
    /// When a part last arrived, or began to.
    last: u64,
    /// Whether the room for what's still to come is set aside.
    has_room: bool,
}

/// Transfers from one sort of sender.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// Transfers with missing parts, and the bytes that are here.
    pub uploading: (u64, u64),
    /// Complete transfers, and their bytes.
    pub stored: (u64, u64),
    /// Transfers that a device is getting now, and their bytes.
    pub claimed: (u64, u64),
}

/// What's on the relay. Without anything that names a device, a drop or a transfer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// From the owners' own devices.
    pub own: Kept,
    /// From other people.
    pub people: Kept,
    /// The room set aside for all of them, and what notes take.
    pub reserved_bytes: u64,
    /// When the next one ends.
    pub next_expiry: Option<u64>,
}

impl Transfer {
    /// The room it may take while it isn't over.
    fn reserved(&self) -> u64 {
        self.preamble.payload_bytes.saturating_add(MAX_FIRST_PART_BYTES)
    }

    fn arrived(&self) -> u64 {
        self.parts.iter().map(|part| part.bytes).sum()
    }

    pub(crate) fn claimed_at(&self, now: u64) -> Option<DeviceId> {
        self.claim.filter(|claim| claim.until > now).map(|claim| claim.device)
    }

    fn part(&self, number: u64) -> Option<&Part> {
        self.parts.iter().find(|part| part.number == number)
    }

    fn numbers(&self) -> impl Iterator<Item = u64> {
        0..=self.preamble.parts()
    }
}

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// `PUT /v1/transfers/{id}/parts/{n}`, before the body is read. Takes the decoded `Bound-Part`
    /// header.
    pub fn part_arrives(&mut self, id: TransferId, number: u64, header: &[u8], now: u64) -> Result<Arrival, Refusal> {
        let (part, signature) = read_part_header(header).map_err(|_| Refusal::Malformed)?;
        let preamble = &part.preamble;
        if (preamble.transfer, part.number) != (id, number) {
            return Err(Refusal::Malformed);
        }
        let is_allowed = match preamble.sender {
            Sender::Device(device) | Sender::ForAny(device) => {
                let log = self.store.log(preamble.recipient)?.ok_or(Refusal::Unauthorized)?;
                may_send(signed_by_active(&log, device, &part_to_sign(&part), &signature)?.policy)
            }
            Sender::Drop(drop) => {
                let drop = self.signed_by_drop(drop, &part_to_sign(&part), &signature)?;
                self.limits.allows_people && drop.owner == preamble.recipient
            }
        };
        if !is_allowed {
            return Err(Refusal::Forbidden);
        }
        let new = Part { number, bytes: part.bytes, hash: part.hash };
        let read = Arrival::Read(PartTicket { transfer: id, identity: preamble.recipient, sender: preamble.sender, part: new });
        if let Some(transfer) = self.store.transfer(id)? {
            if transfer.preamble != *preamble {
                return Err(Refusal::Conflict);
            }
            if is_over(&transfer, now) {
                return Err(Refusal::Gone);
            }
            return match transfer.part(number) {
                Some(old) if *old == new => Ok(Arrival::Known),
                Some(_) => Err(Refusal::Conflict),
                None => self.keep_room(&transfer, now).map(|()| read),
            };
        }
        let transfer = self.make_room(&part, now)?;
        self.store.save_transfer(&transfer)?;
        self.uploads.insert(id, Progress { last: now, has_room: true });
        Ok(read)
    }

    /// More of an upload arrives. Checks that the rest still fits, unless its room was kept. Own devices
    /// may have used what was only set aside for people, so for those it's checked each time.
    fn keep_room(&mut self, transfer: &Transfer, now: u64) -> Result<(), Refusal> {
        let (id, sender) = (transfer.preamble.transfer, transfer.preamble.sender);
        if is_from_person(transfer) || !self.has_room(id) {
            // If it doesn't fit, others can have the room.
            self.uploads.entry(id).or_insert(Progress { last: now, has_room: false }).has_room = false;
            let taken = self.taken(&self.store.open_transfers()?, transfer.preamble.recipient, sender, is_from_person(transfer))?;
            self.check_fits(&taken, sender, transfer.reserved().saturating_sub(transfer.arrived()))?;
        }
        self.uploads.insert(id, Progress { last: now, has_room: true });
        Ok(())
    }

    fn has_room(&self, id: TransferId) -> bool {
        self.uploads.get(&id).is_none_or(|progress| progress.has_room)
    }

    /// The room that a transfer takes, with what's set aside for the rest of it.
    fn held(&self, transfer: &Transfer) -> u64 {
        let is_whole = transfer.stored.is_some() || self.has_room(transfer.preamble.transfer);
        if is_whole { transfer.reserved() } else { transfer.arrived() }
    }

    /// Checks a new transfer against the limits.
    fn make_room(&self, part: &UploadPart, now: u64) -> Result<Transfer, Refusal> {
        let preamble = part.preamble.clone();
        if preamble.part_bytes != PART_BYTES || preamble.expires_at > now.saturating_add(LONGEST_AHEAD) {
            return Err(Refusal::Malformed);
        }
        if preamble.expires_at <= now {
            return Err(Refusal::Gone);
        }
        if encrypted_bytes(self.limits.file_bytes).is_some_and(|most| preamble.payload_bytes > most) {
            return Err(Refusal::TooLarge);
        }
        let expires_at = preamble.expires_at.min(now.saturating_add(self.limits.lifetime));
        let transfer = Transfer { preamble, expires_at, recipients: vec![], parts: vec![], stored: None, claim: None, end: None };

        let all = self.store.open_transfers()?;
        let (recipient, sender) = (transfer.preamble.recipient, transfer.preamble.sender);
        let alike = |t: &&Transfer| match sender {
            Sender::Device(_) | Sender::ForAny(_) => t.preamble.recipient == recipient && !is_from_person(t),
            Sender::Drop(_) => t.preamble.sender == sender,
        };
        let most = if is_from_person(&transfer) { MAX_UNFINISHED_FROM_PERSON } else { self.limits.unfinished };
        if all.iter().filter(alike).filter(|t| t.stored.is_none()).count() >= most {
            return Err(Refusal::TooMany);
        }
        if is_from_person(&transfer) && all.iter().filter(alike).count() >= MAX_FROM_PERSON {
            return Err(Refusal::Full);
        }
        self.check_fits(&self.taken(&all, recipient, sender, is_from_person(&transfer))?, sender, transfer.reserved())?;
        Ok(transfer)
    }

    /// Adds up what these transfers, which aren't over, and all notes may take: together, for this
    /// identity and for this sender. Room that's set aside for people's files, which may never come,
    /// can be left out.
    fn taken(&self, all: &[Transfer], identity: EntryHash, sender: Sender, with_promised: bool) -> Result<Taken, StoreError> {
        let mut taken = Taken::default();
        let mut add = |owner: EntryHash, from: Sender, bytes: u64| {
            taken.all += bytes;
            if owner == identity {
                taken.identity += bytes;
                taken.people += if from.device().is_none() { bytes } else { 0 };
                taken.sender += if from == sender { bytes } else { 0 };
            }
        };
        let mut to_come = 0;
        for transfer in all {
            let is_here = transfer.stored.is_some();
            let counts = is_here || with_promised || !is_from_person(transfer);
            let held = if counts { self.held(transfer) } else { transfer.arrived() };
            add(transfer.preamble.recipient, transfer.preamble.sender, held);
            if !is_here {
                to_come += held.saturating_sub(transfer.arrived());
            }
        }
        for (owner, drop, bytes) in self.store.note_bytes()? {
            add(owner, Sender::Drop(drop), bytes);
        }
        Ok(Taken { to_come, ..taken })
    }

    /// What an identity still has for this sender. Own devices can use what people don't, but not the
    /// other way round.
    fn left(&self, taken: &Taken, sender: Sender) -> u64 {
        let left = self.limits.identity_bytes.saturating_sub(taken.identity);
        if sender.device().is_some() {
            return left;
        }
        let files = encrypted_bytes(self.limits.person_bytes.max(self.limits.file_bytes)).unwrap_or(u64::MAX);
        let person = files.saturating_add(MAX_FIRST_PART_BYTES + NOTES_AT_DROP);
        left.min(self.limits.people_bytes.saturating_sub(taken.people)).min(person.saturating_sub(taken.sender))
    }

    fn check_fits(&self, taken: &Taken, sender: Sender, new: u64) -> Result<(), Refusal> {
        let fits = |used: u64, most: u64| used.saturating_add(new) <= most;
        let is_good = new <= self.left(taken, sender)
            && self.limits.total_bytes.is_none_or(|most| fits(taken.all, most))
            && fits(taken.to_come.saturating_add(self.limits.free_bytes), self.parts.free_bytes()?);
        if is_good { Ok(()) } else { Err(Refusal::Full) }
    }

    /// Checks a note that takes this much more room at a drop. The owner's can use the room of own
    /// devices. Neither side's has to wait for files that may never come.
    pub(crate) fn check_note_fits(&self, side: &Side, drop: &DropBox, new: u64) -> Result<(), Refusal> {
        let sender = match side {
            Side::Owner(session) => Sender::Device(session.device),
            Side::Visitor(_) => Sender::Drop(drop.id),
        };
        self.check_fits(&self.taken(&self.store.open_transfers()?, drop.owner, sender, false)?, sender, new)
    }

    /// The largest encrypted file that still fits, as far as that's about the drop and its owner.
    pub(crate) fn room_left(&self, drop: &DropBox) -> Result<u64, StoreError> {
        let sender = Sender::Drop(drop.id);
        let taken = self.taken(&self.store.open_transfers()?, drop.owner, sender, true)?;
        Ok(self.left(&taken, sender).saturating_sub(MAX_FIRST_PART_BYTES))
    }

    /// A part is safely saved, and is what the ticket says. Part 0 is also needed here. If this
    /// refuses it, delete the part, except after `Broken`: it may be recorded all the same.
    pub fn part_saved(&mut self, ticket: &PartTicket, first: Option<&[u8]>, now: u64) -> Result<Saved, Refusal> {
        let Some(mut transfer) = self.store.transfer(ticket.transfer)? else {
            // If its owner's identity was deleted meanwhile, that's what everyone hears.
            return Err(if self.store.log(ticket.identity)?.is_some() { Refusal::Gone } else { Refusal::Unauthorized });
        };
        if is_over(&transfer, now) {
            return Err(Refusal::Gone);
        }
        match transfer.part(ticket.part.number) {
            // It arrived twice at once.
            Some(old) if *old == ticket.part => {
                return Ok(if transfer.stored.is_some() { Saved::Stored } else { Saved::Partly });
            }
            Some(_) => return Err(Refusal::Conflict),
            None => {}
        }
        // Things can have changed during a long upload.
        let log = self.store.log(transfer.preamble.recipient)?.ok_or(Refusal::Unauthorized)?;
        let is_allowed = match transfer.preamble.sender {
            Sender::Device(device) | Sender::ForAny(device) => may_send(log.active(&device).ok_or(Refusal::Removed)?.policy),
            Sender::Drop(drop) => self.open_drop(drop).map(|_| self.limits.allows_people)?,
        };
        if !is_allowed {
            return Err(Refusal::Forbidden);
        }
        if ticket.part.number == 0 {
            let first = first.ok_or(Refusal::Malformed)?;
            let offer = match transfer.preamble.sender {
                Sender::Device(_) => decode_offer(first),
                Sender::Drop(_) => decode_person_offer(first),
                Sender::ForAny(_) => decode_offer_for_any(first),
            };
            let offer = offer.ok().filter(|offer| offer.preamble == transfer.preamble).ok_or(Refusal::Malformed)?;
            let mut recipients: Vec<_> = offer.keys.iter().map(|key| key.device).collect();
            let count = recipients.len();
            recipients.retain(|id| may_receive(&log, id));
            // Whoever sends to several may not have heard yet which devices are left.
            if recipients.is_empty() || !is_for_several(&transfer) && recipients.len() < count {
                return Err(Refusal::Forbidden);
            }
            transfer.recipients = recipients;
        }
        transfer.parts.push(ticket.part);
        transfer.parts.sort_unstable_by_key(|part| part.number);
        if transfer.parts.len() as u64 == transfer.preamble.parts() + 1 {
            transfer.stored = Some(self.store.next_number()?);
            // Before it's stored, so that a crash in between can't lose them.
            self.queue_pushes(&transfer, now)?;
        }
        self.store.save_transfer(&transfer)?;
        if let Some(progress) = self.uploads.get_mut(&ticket.transfer) {
            progress.last = now;
        }
        Ok(if transfer.stored.is_some() { Saved::Stored } else { Saved::Partly })
    }

    /// `GET /v1/inbox?after=&wait=`. The caller waits, and asks again, while there's nothing newer
    /// than `after`.
    pub fn inbox(&self, session: &Session, after: u64, now: u64) -> Result<Inbox, Refusal> {
        // Whoever doesn't ask about people or files for any device is too old to read them.
        Ok(self.inbox_of(session, after, Knows::default(), now)?.0)
    }

    /// Also returns the files for any of the owner's devices, apart from the others.
    pub(crate) fn inbox_of(&self, session: &Session, after: u64, knows: Knows, now: u64) -> Result<(Inbox, Vec<TransferId>), Refusal> {
        let log = self.log_of(session)?;
        let mut waiting: Vec<_> = match may_receive(&log, &session.device) {
            true => self.store.open_transfers()?.into_iter().filter(|t| is_for(t, session) && !is_over(t, now)).collect(),
            false => vec![],
        };
        waiting.retain(|t| t.stored.is_some() && knows.sort_of(t));
        waiting.sort_unstable_by_key(|t| t.stored);
        let newest = waiting.last().and_then(|t| t.stored).unwrap_or(0).max(after);
        let (for_any, waiting): (Vec<_>, Vec<_>) = waiting.into_iter().partition(is_for_any);
        let [for_any, waiting] = [for_any, waiting].map(|some| some.iter().map(|t| t.preamble.transfer).collect());
        let over = self.store.ended_of(session.device.into())?;
        Ok((Inbox { newest, waiting, log: head(&log), prekeys: self.published(session, &log)?, over }, for_any))
    }

    /// `GET /v1/usage`. What the caller's identity uses.
    pub fn usage(&self, session: &Session) -> Result<RelayUse, Refusal> {
        self.log_of(session)?;
        let used = self.taken(&self.store.open_transfers()?, session.identity, session.device.into(), true)?.identity;
        Ok(RelayUse { used, allowed: self.limits.identity_bytes, largest_file: self.limits.file_bytes })
    }

    /// Whether a device may ask for this offer or claim it, given whether its request says that it knows
    /// files for any device. One that doesn't hears nothing of them, and couldn't read them.
    pub fn may_ask(&self, id: TransferId, knows_any: bool) -> Result<(), Refusal> {
        let is_unknown = !knows_any && self.store.transfer(id)?.is_some_and(|transfer| is_for_any(&transfer));
        if is_unknown { Err(Refusal::NotFound) } else { Ok(()) }
    }

    /// `GET /v1/transfers/{id}/offer`. Part 0, which a device may read before its owner has decided.
    pub fn offer(&mut self, session: &Session, id: TransferId, now: u64) -> Result<Part, Refusal> {
        let transfer = self.waiting_for(session, id)?;
        if is_over(&transfer, now) {
            return Err(Refusal::Gone);
        }
        // It knows now.
        if self.store.push(id, session.device)?.is_some_and(|push| push.sent_at.is_none()) {
            self.store.remove_push(id, session.device)?;
        }
        transfer.part(0).copied().ok_or(Refusal::Broken)
    }

    /// `POST /v1/transfers/{id}/claim`, with `?for=background` if the device gets the parts while its
    /// app is closed. Returns when the claim lapses. Ask again before that to keep it, unless the
    /// transfer's time is up.
    pub fn claim(&mut self, session: &Session, id: TransferId, in_background: bool, now: u64) -> Result<u64, Refusal> {
        let mut transfer = self.waiting_for(session, id)?;
        if transfer.expires_at <= now {
            return Err(Refusal::Gone);
        }
        if transfer.claimed_at(now).is_some_and(|device| device != session.device) {
            return Err(Refusal::Conflict);
        }
        let mut until = now.saturating_add(LEASE_SECONDS);
        if in_background {
            until = now.saturating_add(BACKGROUND_SECONDS).min(transfer.expires_at.saturating_add(LEASE_SECONDS));
        }
        // Parts may already be on their way for a longer one.
        until = until.max(transfer.claim.map_or(0, |claim| claim.until));
        transfer.claim = Some(Claim { device: session.device, until });
        self.store.save_transfer(&transfer)?;
        Ok(until)
    }

    /// `DELETE /v1/transfers/{id}/claim`.
    pub fn release(&mut self, session: &Session, id: TransferId) -> Result<(), Refusal> {
        let mut transfer = self.waiting_for(session, id)?;
        if transfer.claim.is_some_and(|claim| claim.device == session.device) {
            transfer.claim = None;
            self.store.save_transfer(&transfer)?;
        }
        Ok(())
    }

    /// `GET /v1/transfers/{id}/payload`. The parts of the encrypted file, for whoever has claimed
    /// it. Ask again before each part, as the claim can lapse.
    pub fn payload(&self, session: &Session, id: TransferId, now: u64) -> Result<Vec<Part>, Refusal> {
        let transfer = self.waiting_for(session, id)?;
        match transfer.claimed_at(now) {
            Some(device) if device == session.device => Ok(transfer.parts.into_iter().filter(|part| part.number > 0).collect()),
            _ if is_over(&transfer, now) => Err(Refusal::Gone),
            _ => Err(Refusal::Conflict),
        }
    }

    /// `GET /v1/transfers/{id}/parts/{n}`. Takes the decoded `Bound-Fetch` header, which was signed
    /// ahead and may come more than once. Everything but the signature is checked as of now.
    pub fn fetch(&self, id: TransferId, number: u64, header: &[u8], now: u64) -> Result<(Session, Part), Refusal> {
        let (fetch, signature) = decode_fetch(header).map_err(|_| Refusal::Malformed)?;
        if (fetch.transfer, fetch.part) != (id, number) {
            return Err(Refusal::Malformed);
        }
        let log = self.store.log(fetch.identity)?.ok_or(Refusal::Unauthorized)?;
        signed_by_active(&log, fetch.device, &fetch_to_sign(&self.address, &fetch), &signature)?;
        if fetch.until > now.saturating_add(BACKGROUND_SECONDS + CLOCK_SECONDS) {
            return Err(Refusal::WrongTime);
        }
        let session = Session { identity: fetch.identity, device: fetch.device };
        let parts = self.payload(&session, id, now)?;
        // Its claim has lapsed, as far as the device knew. That's nobody's mistake.
        if fetch.until < now {
            return Err(Refusal::Conflict);
        }
        let part = parts.into_iter().find(|part| part.number == number).ok_or(Refusal::NotFound)?;
        Ok((session, part))
    }

    /// `POST /v1/transfers/{id}/receipt`. Returns the outcome if this ended the transfer, and
    /// nothing if it was over already.
    pub fn answer(&mut self, session: &Session, id: TransferId, body: &[u8], now: u64) -> Result<Option<Outcome>, Refusal> {
        let log = self.log_of(session)?;
        let (bytes, signature) = decode_signed_receipt(body).map_err(|_| Refusal::Malformed)?;
        let receipt = decode_receipt(bytes).map_err(|_| Refusal::Malformed)?;
        signed_by_active(&log, receipt.device, &receipt_to_sign(bytes), &signature)?;
        let mut transfer = self.store.transfer(id)?.filter(|t| is_for(t, session)).ok_or(Refusal::NotFound)?;
        // An offer is part 0, so their hashes are the same.
        let is_same_offer = transfer.part(0).is_some_and(|part| part.hash == receipt.offer);
        if receipt.device != session.device || receipt.transfer != id || !is_same_offer {
            return Err(Refusal::Malformed);
        }
        if let Some(End { how: How::Answered(before), .. }) = &transfer.end {
            let before = decode_signed_receipt(before).ok().and_then(|(bytes, _)| decode_receipt(bytes).ok());
            match before.map(|receipt| receipt.outcome) {
                Some(outcome) if outcome == receipt.outcome => return Ok(None),
                // It can have come another way after all.
                Some(Outcome::Failed(_)) => {}
                // Another of the owner's devices declined it, but this one has it.
                Some(Outcome::Declined) if is_for_several(&transfer) && receipt.outcome == Outcome::Delivered => {}
                _ => return Err(Refusal::Conflict),
            }
        } else if transfer.end.is_some() && receipt.outcome != Outcome::Delivered {
            return Err(Refusal::Gone);
        } else if is_for_several(&transfer)
            && receipt.outcome != Outcome::Delivered
            && transfer.claimed_at(now).is_some_and(|device| device != session.device)
        {
            // The device that's getting it decides.
            return Err(Refusal::Conflict);
        }
        let is_first = transfer.end.is_none();
        transfer.end = Some(End { at: now, how: How::Answered(body.into()) });
        self.finish(transfer)?;
        Ok(is_first.then_some(receipt.outcome))
    }

    /// `GET /v1/transfers/{id}/status`, for the sender.
    pub fn status(&self, by: impl Into<Side>, id: TransferId, now: u64) -> Result<RelayStatus, Refusal> {
        let transfer = self.sent_by(by.into(), id)?;
        Ok(match &transfer.end {
            Some(End { how: How::Answered(receipt), .. }) => RelayStatus::Answered(receipt.clone()),
            Some(End { how: How::Cancelled, .. }) => RelayStatus::Cancelled,
            Some(End { how: How::Expired, .. }) => RelayStatus::Expired,
            None if is_over(&transfer, now) => RelayStatus::Expired,
            None if transfer.claimed_at(now).is_some() => RelayStatus::Claimed,
            None if transfer.stored.is_some() => RelayStatus::Stored,
            None => RelayStatus::Uploading(transfer.numbers().filter(|number| transfer.part(*number).is_none()).collect()),
        })
    }

    /// `DELETE /v1/transfers/{id}`, for the sender. Returns whether this ended it.
    pub fn cancel(&mut self, by: impl Into<Side>, id: TransferId, now: u64) -> Result<bool, Refusal> {
        let mut transfer = self.sent_by(by.into(), id)?;
        match &transfer.end {
            Some(End { how: How::Answered(_), .. }) => return Err(Refusal::Conflict),
            Some(_) => return Ok(false),
            None if transfer.claimed_at(now).is_some() => return Err(Refusal::Conflict),
            None => {}
        }
        transfer.end = Some(End { at: now, how: How::Cancelled });
        self.finish(transfer)?;
        Ok(true)
    }

    /// Ends what has expired, gives up uploads that stopped, and forgets what ended long ago. Call it
    /// every minute. Returns how many expired.
    pub fn clean_up(&mut self, now: u64) -> Result<u64, StoreError> {
        let mut expired = 0;
        let mut unfinished = BTreeSet::new();
        for mut transfer in self.store.open_transfers()? {
            if is_over(&transfer, now) {
                transfer.end = Some(End { at: now, how: How::Expired });
                self.finish(transfer).map_err(|_| StoreError)?;
                expired += 1;
            } else if (transfer.stored.is_none() || is_from_person(&transfer)) && !self.is_active(&transfer)? {
                // A removed device can't finish or cancel it, and it would keep its room. A drop is
                // deleted with everything in it, even if a crash got in between.
                transfer.end = Some(End { at: now, how: How::Cancelled });
                self.finish(transfer).map_err(|_| StoreError)?;
            } else if transfer.stored.is_none() && self.is_going(&transfer, now)? {
                unfinished.insert(transfer.preamble.transfer);
            }
        }
        self.uploads.retain(|id, _| unfinished.contains(id));
        self.store.forget(now.saturating_sub(REMEMBER_SECONDS), now)?;
        self.forget_pushes(now)?;
        Ok(expired)
    }

    /// Whether an unfinished upload stays. One that stopped first loses the room for what's still to come,
    /// and later everything. It isn't ended but forgotten, so that its sender can start over.
    fn is_going(&mut self, transfer: &Transfer, now: u64) -> Result<bool, StoreError> {
        let id = transfer.preamble.transfer;
        let progress = self.uploads.entry(id).or_insert(Progress { last: now, has_room: true });
        let idle = now.saturating_sub(progress.last);
        progress.has_room &= idle < ROOM_SECONDS;
        if idle < if transfer.parts.is_empty() { ROOM_SECONDS } else { ABANDONED_SECONDS } {
            return Ok(true);
        }
        // In this order, as the next start deletes parts that nothing is known about.
        self.store.forget_transfer(id)?;
        self.parts.remove(id)?;
        Ok(false)
    }

    /// Whether the sender is still one of its owner's devices, or its drop is still there.
    fn is_active(&self, transfer: &Transfer) -> Result<bool, StoreError> {
        Ok(match transfer.preamble.sender {
            Sender::Device(device) | Sender::ForAny(device) => {
                self.store.log(transfer.preamble.recipient)?.is_some_and(|log| log.active(&device).is_some())
            }
            Sender::Drop(drop) => self.store.drop_box(drop)?.is_some_and(|drop| drop.deleted_at.is_none()),
        })
    }

    /// Deletes parts that a crash left behind, and forgets transfers whose parts are gone, as after
    /// restoring only the records. Their senders then learn that they aren't here. Returns how many
    /// it forgot. Only call it before the first request.
    pub fn remove_leftovers(&mut self) -> Result<u64, StoreError> {
        let mut lost = 0;
        for transfer in self.store.open_transfers()? {
            let id = transfer.preamble.transfer;
            for part in &transfer.parts {
                if !self.parts.has(id, part)? {
                    self.store.forget_transfer(id)?;
                    lost += 1;
                    break;
                }
            }
        }
        for id in self.parts.transfers()? {
            if self.store.transfer(id)?.is_none_or(|transfer| transfer.end.is_some()) {
                self.parts.remove(id)?;
            }
        }
        Ok(lost)
    }

    /// What's here.
    pub fn totals(&self, now: u64) -> Result<Totals, StoreError> {
        let mut totals = Totals::default();
        for transfer in self.store.open_transfers()? {
            let kept = if is_from_person(&transfer) { &mut totals.people } else { &mut totals.own };
            let group = match transfer.stored {
                None => &mut kept.uploading,
                Some(_) if transfer.claimed_at(now).is_some() => &mut kept.claimed,
                Some(_) => &mut kept.stored,
            };
            group.0 += 1;
            group.1 += transfer.arrived();
            totals.reserved_bytes += self.held(&transfer);
            totals.next_expiry = Some(totals.next_expiry.map_or(transfer.expires_at, |next| next.min(transfer.expires_at)));
        }
        totals.reserved_bytes += self.store.note_bytes()?.iter().map(|(.., bytes)| bytes).sum::<u64>();
        Ok(totals)
    }

    /// Records the end first. If deleting the parts fails, or never happens, the next start does it.
    pub(crate) fn finish(&mut self, mut transfer: Transfer) -> Result<(), Refusal> {
        transfer.claim = None;
        self.store.save_transfer(&transfer)?;
        if let (Sender::Drop(drop), Some(end)) = (transfer.preamble.sender, &transfer.end) {
            self.tell_drop(drop, end.at)?;
        }
        Ok(self.parts.remove(transfer.preamble.transfer)?)
    }

    /// A complete transfer for this device that hasn't ended.
    fn waiting_for(&self, session: &Session, id: TransferId) -> Result<Transfer, Refusal> {
        let log = self.log_of(session)?;
        let transfer = self.store.transfer(id)?.filter(|t| is_for(t, session) && t.stored.is_some()).ok_or(Refusal::NotFound)?;
        if !may_receive(&log, &session.device) {
            return Err(Refusal::Forbidden);
        }
        if transfer.end.is_some() { Err(Refusal::Gone) } else { Ok(transfer) }
    }

    fn sent_by(&self, by: Side, id: TransferId) -> Result<Transfer, Refusal> {
        let is_theirs = |sender: Sender| match by {
            Side::Owner(session) => sender.device() == Some(session.device),
            Side::Visitor(Visitor { drop }) => sender == Sender::Drop(drop),
        };
        match by {
            Side::Owner(session) => self.log_of(&session).map(drop)?,
            Side::Visitor(Visitor { drop: id }) => self.open_drop(id).map(drop)?,
        }
        self.store.transfer(id)?.filter(|t| is_theirs(t.preamble.sender)).ok_or(Refusal::NotFound)
    }
}

/// Room that's in use, or promised to a file that isn't complete.
#[derive(Default)]
struct Taken {
    /// By everybody.
    all: u64,
    /// What part of that isn't on the disk yet.
    to_come: u64,
    /// For one identity.
    identity: u64,
    /// What of that is from people, or about them.
    people: u64,
    /// What of that is from the sender in question. Notes from both sides count for a drop.
    sender: u64,
}

/// What a device that asks for its inbox can read, besides files that are only for it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Knows {
    pub(crate) people: bool,
    pub(crate) any: bool,
}

impl Knows {
    fn sort_of(self, transfer: &Transfer) -> bool {
        match transfer.preamble.sender {
            Sender::Device(_) => true,
            Sender::Drop(_) => self.people,
            Sender::ForAny(_) => self.any,
        }
    }
}

/// Reads a `Bound-Part` header, from whomever and for whomever it is.
pub(crate) fn read_part_header(header: &[u8]) -> Result<(UploadPart, Signature), Malformed> {
    decode_upload_part(header).or_else(|_| decode_person_part(header)).or_else(|_| decode_part_for_any(header))
}

/// Whether it came through a drop, and not from one of the owner's devices.
pub(crate) fn is_from_person(transfer: &Transfer) -> bool {
    matches!(transfer.preamble.sender, Sender::Drop(_))
}

/// Whether it's for any of the owner's devices.
pub(crate) fn is_for_any(transfer: &Transfer) -> bool {
    transfer.preamble.sender.is_for_any()
}

/// Whether one device takes it and the others leave it alone.
fn is_for_several(transfer: &Transfer) -> bool {
    transfer.preamble.sender.is_for_several()
}

/// Whether its time is up. A device that's getting it may finish until its claim lapses.
pub(crate) fn is_over(transfer: &Transfer, now: u64) -> bool {
    transfer.end.is_some() || transfer.expires_at <= now && transfer.claimed_at(now).is_none()
}

fn is_for(transfer: &Transfer, session: &Session) -> bool {
    let recipient: EntryHash = transfer.preamble.recipient;
    recipient == session.identity && transfer.recipients.contains(&session.device)
}

fn may_send(policy: Policy) -> bool {
    policy.may_send && policy.may_use_relay
}

pub(crate) fn may_receive(log: &IdentityLog, device: &DeviceId) -> bool {
    log.active(device).is_some_and(|record| record.policy.may_receive && record.policy.may_use_relay)
}
