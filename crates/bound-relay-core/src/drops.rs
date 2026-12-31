//! What other people can reach: a drop for each of them, with notes in both directions. And the
//! owner's encrypted list of them.
use alloc::vec::Vec;

use bound_domain::{DropId, EntryHash, Outcome, Sender};
use bound_wire::{
    AnyInbox, DropStatus, Fate, Inbox, MAX_DROPS, MAX_NOTE_BYTES, MAX_NOTES_AT_DROP, MAX_SETTLED, Malformed, NoteSlot, PeopleInbox, Settled,
    decode_new_drop, decode_people_update, decode_receipt, decode_signed_receipt,
};
use sha2::{Digest as _, Sha256};

use crate::{
    DropBox, End, How, Note, PartStore, Refusal, Relay, RelayStore, Session, Side, StoreError, Transfer, Visitor,
    transfers::{Knows, REMEMBER_SECONDS, is_for_any, is_from_person},
};

impl<S: RelayStore, P: PartStore> Relay<S, P> {
    /// `GET /v1/people`. The encrypted list of the caller's identity, if there's one.
    pub fn people(&self, session: &Session) -> Result<Option<Vec<u8>>, Refusal> {
        self.log_of(session)?;
        Ok(self.store.people(session.identity)?)
    }

    /// `PUT /v1/people`. Only works for a device that knows the list it replaces, so that nothing
    /// gets lost.
    pub fn replace_people(&mut self, session: &Session, body: &[u8]) -> Result<(), Refusal> {
        self.log_of(session)?;
        let update = decode_people_update(body).map_err(|error| match error {
            Malformed::TooLarge => Refusal::TooLarge,
            _ => Refusal::Malformed,
        })?;
        let (hash, known) = (Sha256::digest(&update.list).into(), self.store.people_hash(session.identity)?);
        // The first answer may be lost.
        if known == Some(hash) {
            return Ok(());
        }
        if known != update.previous {
            return Err(Refusal::Conflict);
        }
        Ok(self.store.save_people(session.identity, hash, &update.list)?)
    }

    /// `PUT /v1/drops/{id}`. Lets whoever gets this key leave files and notes for the caller's
    /// identity. Works again for the same key, as the first answer may be lost.
    pub fn make_drop(&mut self, session: &Session, id: DropId, body: &[u8]) -> Result<(), Refusal> {
        self.log_of(session)?;
        if !self.limits.allows_people {
            return Err(Refusal::Forbidden);
        }
        let key = decode_new_drop(body).ok().filter(|key| DropId::of(key) == id).ok_or(Refusal::Malformed)?;
        match self.store.drop_box(id)? {
            Some(known) if known.owner != session.identity => return Err(Refusal::Conflict),
            Some(known) if known.deleted_at.is_some() => return Err(Refusal::Gone),
            Some(_) => return Ok(()),
            None => {}
        }
        if self.store.drops_of(session.identity)?.len() >= MAX_DROPS {
            return Err(Refusal::TooMany);
        }
        Ok(self.store.save_drop(&DropBox { id, owner: session.identity, key, newest: 0, deleted_at: None })?)
    }

    /// `DELETE /v1/drops/{id}`. Everything in it goes at once. Returns how many transfers that ended.
    pub fn delete_drop(&mut self, session: &Session, id: DropId, now: u64) -> Result<u64, Refusal> {
        self.log_of(session)?;
        let known = self.store.drop_box(id)?.filter(|known| known.owner == session.identity).ok_or(Refusal::NotFound)?;
        if known.deleted_at.is_none() {
            self.store.save_drop(&DropBox { deleted_at: Some(now), ..known })?;
        }
        // Also what a try before didn't get to.
        let mut ended = 0;
        for mut transfer in self.store.open_transfers()? {
            if transfer.preamble.sender == Sender::Drop(id) {
                transfer.end = Some(End { at: now, how: How::Cancelled });
                self.finish(transfer)?;
                ended += 1;
            }
        }
        Ok(ended)
    }

    /// `GET /v1/drops/{id}?after=&wait=`. The caller waits, and asks again, while nothing changes.
    pub fn drop_status(&self, side: &Side, id: DropId, after: u64) -> Result<DropStatus, Refusal> {
        let known = self.reach(side, id)?;
        let is_owner = matches!(side, Side::Owner(_));
        let notes = self.store.notes(id)?.into_iter().filter(|note| note.is_owners != is_owner);
        Ok(DropStatus {
            newest: known.newest.max(after),
            largest_file: self.limits.file_bytes,
            room_left: self.room_left(&known)?,
            notes: notes.map(|note| (note.slot, note.number)).collect(),
            over: self.store.ended_of(Sender::Drop(id))?,
        })
    }

    /// `GET /v1/drops/{id}/notes/{slot}`. A note that the other side left.
    pub fn read_note(&self, side: &Side, id: DropId, slot: NoteSlot) -> Result<Vec<u8>, Refusal> {
        self.reach(side, id)?;
        self.store.note(id, matches!(side, Side::Visitor(_)), slot)?.ok_or(Refusal::NotFound)
    }

    /// `PUT /v1/drops/{id}/notes/{slot}`. Leaves a note, or replaces one from the same side.
    pub fn leave_note(&mut self, side: &Side, id: DropId, slot: NoteSlot, sealed: &[u8], now: u64) -> Result<(), Refusal> {
        let known = self.reach(side, id)?;
        let is_owners = matches!(side, Side::Owner(_));
        if !is_owners && !self.limits.allows_people {
            return Err(Refusal::Forbidden);
        }
        match sealed.len() {
            0 => return Err(Refusal::Malformed),
            1..=MAX_NOTE_BYTES => {}
            _ => return Err(Refusal::TooLarge),
        }
        let mut ours = self.store.notes(id)?;
        ours.retain(|note| note.is_owners == is_owners);
        let before = ours.iter().find(|note| note.slot == slot);
        if before.is_none() && ours.len() >= MAX_NOTES_AT_DROP {
            return Err(Refusal::TooMany);
        }
        let bytes = sealed.len() as u64;
        self.check_note_fits(side, &known, bytes.saturating_sub(before.map_or(0, |note| note.bytes)))?;
        Ok(self.store.save_note(id, &Note { is_owners, slot, number: next(&known, now), bytes }, sealed)?)
    }

    /// `GET /v1/inbox?after=&wait=&people=1`. The same as [`Relay::inbox`] for a device that knows
    /// about people.
    pub fn inbox_with_people(&self, session: &Session, after: u64, now: u64) -> Result<(Inbox, PeopleInbox), Refusal> {
        let (inbox, _) = self.inbox_of(session, after, Knows { people: true, any: false }, now)?;
        Ok((inbox, self.people_inbox(session, now)?))
    }

    /// `GET /v1/inbox?after=&wait=&people=1&any=1`. The same for a device that also knows about files for
    /// any of its owner's devices.
    pub fn inbox_with_any(&self, session: &Session, after: u64, now: u64) -> Result<(Inbox, PeopleInbox, AnyInbox), Refusal> {
        let (inbox, waiting) = self.inbox_of(session, after, Knows { people: true, any: true }, now)?;
        let answered = |most| self.store.answered_for_any(session.identity, now.saturating_sub(REMEMBER_SECONDS), most);
        let settled = self.settled(session.identity, is_for_any, answered, now)?;
        Ok((inbox, self.people_inbox(session, now)?, AnyInbox { waiting, settled }))
    }

    fn people_inbox(&self, session: &Session, now: u64) -> Result<PeopleInbox, Refusal> {
        let mut notes = Vec::new();
        for known in self.store.drops_of(session.identity)? {
            let theirs = self.store.notes(known.id)?.into_iter().filter(|note| !note.is_owners);
            notes.extend(theirs.map(|note| note.number).max().map(|number| (known.id, number)));
        }
        let answered = |most| self.store.answered_from_people(session.identity, now.saturating_sub(REMEMBER_SECONDS), most);
        let settled = self.settled(session.identity, is_from_person, answered, now)?;
        Ok(PeopleInbox { list: self.store.people_hash(session.identity)?, notes, settled })
    }

    /// What the identity's devices did with files of one sort: first those they're getting now, then
    /// the others, the last ones first.
    fn settled(
        &self,
        identity: EntryHash,
        is_one: fn(&Transfer) -> bool,
        answered: impl FnOnce(usize) -> Result<Vec<Transfer>, StoreError>,
        now: u64,
    ) -> Result<Vec<Settled>, StoreError> {
        let open = self.store.open_transfers()?;
        let ours = open.iter().filter(|t| t.preamble.recipient == identity && is_one(t));
        let claimed = ours.filter_map(|t| Some(Settled { transfer: t.preamble.transfer, device: t.claimed_at(now)?, fate: Fate::Claimed }));
        let mut settled: Vec<_> = claimed.take(MAX_SETTLED).collect();
        for t in answered(MAX_SETTLED - settled.len())? {
            let Some(End { how: How::Answered(receipt), .. }) = &t.end else { continue };
            let receipt = decode_signed_receipt(receipt).ok().and_then(|(bytes, _)| decode_receipt(bytes).ok()).ok_or(StoreError)?;
            let fate = match receipt.outcome {
                Outcome::Delivered => Fate::Delivered,
                Outcome::Declined => Fate::Declined,
                Outcome::Failed(_) => continue,
            };
            settled.push(Settled { transfer: t.preamble.transfer, device: receipt.device, fate });
        }
        Ok(settled)
    }

    /// The drop, if the caller has anything to do with it.
    fn reach(&self, side: &Side, id: DropId) -> Result<DropBox, Refusal> {
        match side {
            Side::Owner(session) => {
                self.log_of(session)?;
                let known = self.store.drop_box(id)?.filter(|known| known.owner == session.identity).ok_or(Refusal::NotFound)?;
                if known.deleted_at.is_none() { Ok(known) } else { Err(Refusal::Gone) }
            }
            Side::Visitor(Visitor { drop }) => {
                let known = self.open_drop(*drop)?;
                if *drop == id { Ok(known) } else { Err(Refusal::NotFound) }
            }
        }
    }

    /// A file that was sent to this drop ended. Whoever sent it may be waiting to hear that.
    pub(crate) fn tell_drop(&mut self, id: DropId, now: u64) -> Result<(), StoreError> {
        match self.store.drop_box(id)? {
            Some(known) => self.store.save_drop(&DropBox { newest: next(&known, now), ..known }),
            None => Ok(()),
        }
    }
}

/// The next number at this drop. It says nothing about what else happens at the relay. With the time
/// in it, it goes up even if a backup was restored.
fn next(known: &DropBox, now: u64) -> u64 {
    known.newest.saturating_add(1).max(now)
}
