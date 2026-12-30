//! What a connection to a relay does about people. At the owner's own relay: the encrypted list, a drop
//! for each person, and the notes in both directions. At another person's: the notes, before any file.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use bound_client::{
    DropAtRelay, DropKey, Keeper, ListAtRelay, NoteSlot, OwnPeople, PEOPLE_PATH, PeopleInbox, PeopleStore, PeopleUpdate, SealedNote,
    decode_drop_status, decode_people_answer, decode_sealed_note, drop_path, encode_new_drop, encode_people_update, hash_of, note_path,
};
use bound_domain::{DropId, EntryHash, Problem, TransferId, TransferState};

use crate::{
    RelayProblem, RelayRefusal, RelayStep, Transfers,
    nearby::unix_now,
    people::{change, renewed},
    people_nearby::{exchange, version},
    relay::{Purpose, Running, WAIT, problem},
    relay_files::{is_soon_after, stored},
    relay_visits::Place,
    rng,
    settled::RELAY,
    transfers::{CannotOpen, has_copy},
};

/// How often a device makes its owner's drops again, in case the relay lost them.
const MAKE_AGAIN: u64 = 24 * 60 * 60;
/// How soon the same note may be written again. Each brings new prekeys, and a relay that keeps failing
/// must not have more and more of them made.
pub(crate) const WRITE_AGAIN: u64 = 10 * 60;
/// How often to write down that everything was read while nothing new comes.
const NOTE_AGAIN: u64 = 60 * 60;

/// A note's key, sealed for one device. It doesn't say for which.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SealedNoteKey {
    /// The HPKE key share, 65 bytes.
    pub encapsulated_key: Vec<u8>,
    /// The HPKE ciphertext. Its `info` is `bound/v1/person/note`.
    pub ciphertext: Vec<u8>,
}

pub(crate) enum PeoplePurpose {
    ReadList,
    SendList(ListAtRelay),
    MakeDrop(DropId),
    DeleteDrop(DropId),
    /// Which notes there are.
    Look(DropId),
    /// The same at another person's relay, which waits for something new.
    Wait,
    ReadNote(DropId, u64),
    LeaveNote(DropId, [u8; 32]),
}

/// What a connection knows about people. It does one thing after the other.
pub(crate) struct Folk {
    transfers: Arc<Transfers>,
    pub keeper: Keeper,
    /// Stands for the relay's address.
    relay: [u8; 32],
    /// The other person's drop, unless this is the owner's own relay.
    pub visit: Option<Visit>,
    inbox: Option<PeopleInbox>,
    /// The versions of the list, here and at the relay, that were compared.
    compared: Option<(Option<u64>, Option<[u8; 32]>)>,
    /// Notes to read, in the order they were written.
    unread: VecDeque<(DropId, NoteSlot, u64)>,
    /// The note whose key the app is opening.
    opening: Option<(DropId, u64, SealedNote)>,
    /// Drops whose notes are read once more.
    again: BTreeSet<DropId>,
    /// For which version of the list, and how many prekeys, each drop has the right note.
    left: BTreeMap<DropId, (Option<u64>, usize)>,
    /// Drops that the relay refuses something for. The next connection tries again.
    skipped: BTreeSet<DropId>,
    is_off: bool,
    is_too_old: bool,
    noted_at: u64,
    /// Offers from people, until all notes are read.
    pub offers: BTreeMap<TransferId, bound_client::Offer>,
}

/// A connection to another person's relay.
pub(crate) struct Visit {
    pub place: Place,
    pub drop: DropId,
    pub key: DropKey,
    status: Option<bound_client::DropStatus>,
    /// Whether their devices can read this one's newest note, so that files can follow.
    pub is_introduced: bool,
    is_done: bool,
    /// Files that somebody had before they were cancelled, as the app knows.
    too_late: BTreeSet<TransferId>,
}

impl Visit {
    pub fn new(place: Place) -> Result<Self, bound_client::Refused> {
        let key = DropKey::new(&place.seed)?;
        Ok(Self { drop: key.id()?, place, key, status: None, is_introduced: false, is_done: false, too_late: BTreeSet::new() })
    }

    /// Whether to tell the app that it was too late to cancel this.
    pub fn is_news(&mut self, id: TransferId) -> bool {
        self.too_late.insert(id)
    }
}

type Steps = Result<Vec<RelayStep>, RelayProblem>;

impl Folk {
    pub fn new(transfers: Arc<Transfers>, keeper: Keeper, relay: &str, visit: Option<Visit>) -> Self {
        Self {
            transfers,
            keeper,
            relay: hash_of(relay.as_bytes()),
            visit,
            inbox: None,
            compared: None,
            unread: VecDeque::new(),
            opening: None,
            again: BTreeSet::new(),
            left: BTreeMap::new(),
            skipped: BTreeSet::new(),
            is_off: false,
            is_too_old: false,
            noted_at: 0,
            offers: BTreeMap::new(),
        }
    }

    fn drops(&self) -> Result<Vec<DropAtRelay>, RelayProblem> {
        self.transfers.store.lock().drops_at_relays().map_err(stored)
    }

    /// What's known of a drop at this relay.
    fn drop_here(&self, drop: DropId) -> Result<Option<DropAtRelay>, RelayProblem> {
        Ok(self.drops()?.into_iter().find(|known| known.drop == drop && known.relay == self.relay))
    }

    /// Changes what's known of a drop at this relay, or starts with nothing.
    fn note_drop(&self, person: EntryHash, drop: DropId, change: impl FnOnce(&mut DropAtRelay)) -> Result<(), RelayProblem> {
        let mut known = self.drop_here(drop)?.unwrap_or_else(|| DropAtRelay {
            drop,
            person,
            is_own: self.visit.is_none(),
            relay: self.relay,
            slot: bound_client::new_note_slot(&mut rng()),
            said: None,
            read: 0,
            time: 0,
            is_gone: false,
        });
        change(&mut known);
        self.transfers.store.lock().note_drop(&known).map_err(stored)
    }

    fn forget_drop(&self, drop: DropId) -> Result<(), RelayProblem> {
        self.transfers.store.lock().forget_drop(drop).map_err(stored)
    }

    /// Who uses a drop, as long as their notes are read.
    fn person_of(&self, drop: DropId) -> Result<Option<EntryHash>, RelayProblem> {
        let known = self.transfers.known(&self.keeper).map_err(stored)?;
        Ok(match &self.visit {
            Some(visit) => known.heard.contains_key(&visit.place.person).then_some(visit.place.person),
            None => known.drops.get(&drop).map(|(person, _)| *person),
        })
    }

    fn note_read(&self, drop: DropId, number: u64) -> Result<(), RelayProblem> {
        match self.drop_here(drop)? {
            Some(known) => self.note_drop(known.person, drop, |known| known.read = known.read.max(number)),
            None => Ok(()),
        }
    }

    /// Has the notes at a drop read once more.
    pub fn read_again(&mut self, drop: DropId) {
        self.again.insert(drop);
    }
}

impl Running {
    pub fn is_visiting(&self) -> bool {
        self.folk.as_ref().is_some_and(|folk| folk.visit.is_some())
    }

    /// The owner's relay said what it has for a device that knows about people.
    pub fn look_at_people(&mut self, inbox: PeopleInbox) -> Steps {
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        let claimed = || folk.transfers.claimed_elsewhere().get(&RELAY).cloned().unwrap_or_default();
        let before = claimed();
        let has_changed = folk.transfers.hear_settled(RELAY, self.me, &inbox.settled).map_err(stored)?;
        let now = claimed();
        // Whoever had these let go, so this device can have them.
        self.incoming.try_again(before.into_keys().filter(|id| !now.contains_key(id)));
        folk.inbox = Some(inbox);
        Ok(if has_changed { vec![RelayStep::TransfersChanged] } else { Vec::new() })
    }

    /// The owner's relay knows nothing of people.
    pub fn is_too_old(&mut self) -> Option<RelayStep> {
        let folk = self.folk.as_mut()?;
        (!core::mem::replace(&mut folk.is_too_old, true)).then_some(RelayStep::RelayTooOld)
    }

    /// Does whatever is next about people.
    pub fn work_on_people(&mut self) -> Steps {
        let is_busy = self.asked.values().any(|asked| matches!(asked, Purpose::People(purpose) if !matches!(purpose, PeoplePurpose::Wait)));
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        if is_busy || folk.opening.is_some() || !self.is_connected || folk.visit.is_none() && folk.inbox.is_none() {
            return Ok(Vec::new());
        }
        if let Some(visit) = &mut folk.visit {
            visit.is_introduced = false;
        } else {
            if let Some(step) = self.share_list()? {
                return Ok(vec![step]);
            }
            if let Some(step) = self.arrange_drops()? {
                return Ok(vec![step]);
            }
        }
        if let Some(step) = self.read_notes()? {
            return Ok(vec![step]);
        }
        let mut steps = self.decide_about_offers()?;
        match self.leave_notes()? {
            Some(step) => steps.push(step),
            None => steps.extend(self.introduced()?),
        }
        Ok(steps)
    }

    fn ask_people(&mut self, purpose: PeoplePurpose, what: (&'static str, String, Vec<u8>)) -> Option<RelayStep> {
        Some(self.ask(Purpose::People(purpose), what, 0))
    }

    /// Compares the list here with the one at the owner's relay.
    fn share_list(&mut self) -> Result<Option<RelayStep>, RelayProblem> {
        let Some(folk) = &mut self.folk else { return Ok(None) };
        let store = &folk.transfers.store;
        let there = folk.inbox.as_ref().and_then(|inbox| inbox.list);
        if folk.compared == Some((version(store).map_err(stored)?, there)) {
            return Ok(None);
        }
        let people = renewed(store, &folk.keeper).map_err(stored)?;
        let digest = people.digest().map_err(stored)?;
        let known = store.lock().list_at_relay().map_err(stored)?.filter(|known| Some(known.hash) == there);
        if there.is_some() && known.is_none() {
            return Ok(self.ask_people(PeoplePurpose::ReadList, ("GET", PEOPLE_PATH.into(), Vec::new())));
        }
        let is_same = known.is_some_and(|known| known.digest == digest);
        if is_same || people.version().is_none() {
            folk.compared = Some((people.version(), there));
            return Ok(None);
        }
        let list = people.sealed(&mut rng()).map_err(stored)?;
        let hash = hash_of(&list);
        let body = encode_people_update(&PeopleUpdate { previous: there, list });
        Ok(self.ask_people(PeoplePurpose::SendList(ListAtRelay { hash, digest }), ("PUT", PEOPLE_PATH.into(), body)))
    }

    /// Merges the list that the relay has.
    fn list_arrived(&mut self, list: Option<Vec<u8>>) -> Steps {
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        if let Some(inbox) = &mut folk.inbox {
            inbox.list = list.as_deref().map(hash_of);
        }
        let Some(list) = list else { return Ok(Vec::new()) };
        let (store, before) = (&folk.transfers.store, version(&folk.transfers.store).map_err(stored)?);
        let digest = std::cell::Cell::new([0; 32]);
        let people = change(store, folk.keeper.clone(), |people: &mut OwnPeople| {
            let now = unix_now();
            match people.open(&list) {
                Ok(theirs) => {
                    digest.set(bound_client::digest_of(&theirs)?);
                    people.merge(theirs, now, &mut rng()).map(drop)
                }
                // From before a removal, or nothing that the owner's devices wrote. Either way it's replaced.
                Err(_) => {
                    if people.take_older(&list) {
                        people.renew(now, &mut rng()).map(drop)
                    } else {
                        Ok(())
                    }
                }
            }
        });
        let people = people.map_err(stored)?;
        store.lock().note_list_at_relay(&ListAtRelay { hash: hash_of(&list), digest: digest.get() }).map_err(stored)?;
        if people.version() == before { Ok(Vec::new()) } else { self.people_changed() }
    }

    fn people_changed(&mut self) -> Steps {
        let Some(folk) = &self.folk else { return Ok(Vec::new()) };
        let mut steps = vec![RelayStep::PeopleChanged];
        // Somebody may have been removed, or may have removed the device that sent a file.
        if folk.transfers.forget_removed(&folk.keeper).map_err(stored)? {
            steps.push(RelayStep::TransfersChanged);
        }
        self.incoming.look_at_ignored();
        Ok(steps)
    }

    /// Deletes drops that nobody should use any more, and makes those that are missing.
    fn arrange_drops(&mut self) -> Result<Option<RelayStep>, RelayProblem> {
        let Some(folk) = &self.folk else { return Ok(None) };
        let (known, now) = (folk.transfers.known(&folk.keeper).map_err(stored)?, unix_now());
        let drops = folk.drops()?;
        for drop in drops.iter().filter(|drop| drop.is_own && !known.drops.contains_key(&drop.drop) && !folk.skipped.contains(&drop.drop)) {
            // Whoever is only paused keeps theirs.
            if known.added.contains(&drop.person) && !known.heard.contains_key(&drop.person) {
                continue;
            }
            if drop.relay == folk.relay {
                return Ok(self.ask_people(PeoplePurpose::DeleteDrop(drop.drop), ("DELETE", drop_path(drop.drop), Vec::new())));
            }
            folk.forget_drop(drop.drop)?;
        }
        if folk.is_off {
            return Ok(None);
        }
        for (id, (_, seed)) in &known.drops {
            let is_made = |drop: &DropAtRelay| drop.drop == *id && drop.relay == folk.relay && is_soon_after(drop.time, now, MAKE_AGAIN);
            if drops.iter().any(is_made) || folk.skipped.contains(id) {
                continue;
            }
            let key = DropKey::new(seed).and_then(|key| key.public()).map_err(stored)?;
            return Ok(self.ask_people(PeoplePurpose::MakeDrop(*id), ("PUT", drop_path(*id), encode_new_drop(&key))));
        }
        Ok(None)
    }

    /// Asks for the next note that this device hasn't read.
    fn read_notes(&mut self) -> Result<Option<RelayStep>, RelayProblem> {
        let Some(folk) = &mut self.folk else { return Ok(None) };
        if let Some((drop, slot, number)) = folk.unread.pop_front() {
            return Ok(self.ask_people(PeoplePurpose::ReadNote(drop, number), ("GET", note_path(drop, slot), Vec::new())));
        }
        if folk.visit.is_none() {
            let inbox = folk.inbox.as_ref().map(|inbox| inbox.notes.clone()).unwrap_or_default();
            for (drop, newest) in inbox {
                let Some(known) = folk.drop_here(drop)?.filter(|known| known.is_own) else { continue };
                let is_new = newest > known.read || folk.again.contains(&drop);
                if is_new && !folk.skipped.contains(&drop) && folk.person_of(drop)?.is_some() {
                    return Ok(self.ask_people(PeoplePurpose::Look(drop), ("GET", drop_path(drop), Vec::new())));
                }
            }
            // Now this device has everything that's needed to open the files there.
            let now = unix_now();
            if !is_soon_after(folk.noted_at, now, NOTE_AGAIN) {
                folk.noted_at = now;
                folk.transfers.store.lock().note_people_read(now).map_err(stored)?;
            }
        }
        folk.again.clear();
        Ok(None)
    }

    /// Finds out which notes at a drop are new.
    fn sort_notes(&mut self, drop: DropId, notes: &[(NoteSlot, u64)]) -> Result<(), RelayProblem> {
        let Some(folk) = &mut self.folk else { return Ok(()) };
        let read = folk.drop_here(drop)?.map_or(0, |known| known.read);
        let again = folk.again.remove(&drop);
        let mut new: Vec<_> = notes.iter().filter(|(_, number)| again || *number > read).copied().collect();
        new.sort_unstable_by_key(|(_, number)| *number);
        folk.unread.extend(new.into_iter().map(|(slot, number)| (drop, slot, number)));
        Ok(())
    }

    /// The app opened a note's key, or found that it's for none of this device's.
    pub fn note_opened(&mut self, key: Option<&[u8]>) -> Steps {
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        let Some((drop, number, sealed)) = folk.opening.take() else { return Ok(Vec::new()) };
        let signed = key.and_then(|key| bound_client::open_note(&sealed, key).ok());
        let mut steps = Vec::new();
        if let (Some(signed), Some(person)) = (signed, folk.person_of(drop)?) {
            let (is_new, known) = exchange(&folk.transfers.store, &folk.keeper, |people, store| {
                // Whoever has the drop's key can leave anything there.
                let heard = people.hear_from_relay(person, &signed, &store.last_notes(person)?, unix_now(), &mut rng()).unwrap_or(None);
                Ok((heard.is_some(), heard))
            })
            .map_err(stored)?;
            if is_new {
                folk.transfers.note_known(&folk.keeper, known);
                steps = self.people_changed()?;
                // What became of files may have been in doubt until now.
                self.files.start_over();
            }
        }
        if let Some(folk) = &self.folk {
            folk.note_read(drop, number)?;
        }
        steps.extend(self.work()?);
        Ok(steps)
    }

    /// Leaves this device's note wherever the last one there says something else.
    fn leave_notes(&mut self) -> Result<Option<RelayStep>, RelayProblem> {
        let Some(folk) = &self.folk else { return Ok(None) };
        let (list, now) = (version(&folk.transfers.store).map_err(stored)?, unix_now());
        let mut drops = folk.drops()?;
        drops.retain(|known| known.relay == folk.relay && !known.is_gone && !folk.skipped.contains(&known.drop));
        match &folk.visit {
            Some(visit) => drops.retain(|known| known.drop == visit.drop),
            None => drops.retain(|known| known.is_own),
        }
        for known in drops {
            let Some(folk) = &mut self.folk else { return Ok(None) };
            let (drop, Some(person)) = (known.drop, folk.person_of(known.drop)?) else { continue };
            let count = || Ok(folk.transfers.store.lock().person_prekeys(person).map_err(stored)?.len());
            if folk.left.get(&drop) == Some(&(list, count()?)) {
                continue;
            }
            let last = folk.transfers.visits().written.get(&(folk.relay, drop)).copied();
            let written = exchange(&folk.transfers.store, &folk.keeper, |people, store| {
                // Without an own name, or if their log is unknown, there's nothing to write yet.
                let note = people.write_for_relay((person, drop), &store.person_prekeys(person)?, known.said, now, &mut rng()).unwrap_or(None);
                let note = note.filter(|note| !last.is_some_and(|(time, said)| said == note.said && is_soon_after(time, now, WRITE_AGAIN)));
                let exchanged = note.as_ref().map(|note| note.exchanged.clone());
                Ok((note, exchanged))
            });
            let (note, saved) = written.map_err(stored)?;
            let Some(note) = note else {
                folk.left.insert(drop, (list, count()?));
                continue;
            };
            folk.transfers.note_known(&folk.keeper, saved);
            folk.transfers.visits().written.insert((folk.relay, drop), (now, note.said));
            let what = ("PUT", note_path(drop, known.slot), note.sealed);
            return Ok(self.ask_people(PeoplePurpose::LeaveNote(drop, note.said), what));
        }
        Ok(None)
    }

    /// All notes are read and left, so files can go to the other person's relay if they fit.
    fn introduced(&mut self) -> Steps {
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        let Some(visit) = &mut folk.visit else { return Ok(Vec::new()) };
        visit.is_introduced = !folk.skipped.contains(&visit.drop);
        let Some((largest, room)) = visit.status.as_ref().map(|status| (status.largest_file, status.room_left)) else { return Ok(Vec::new()) };
        let is_refused = !visit.is_introduced;
        let mut steps = Vec::new();
        for file in self.all()?.iter().filter(|file| file.state == TransferState::Waiting && !has_copy(file)) {
            let Some(offer) = self.files.transfers.offer(file).map_err(stored)? else { continue };
            let refusal = if file.size > largest {
                RelayRefusal::TooLarge
            } else if is_refused || offer.preamble.payload_bytes > room {
                RelayRefusal::Full
            } else {
                continue;
            };
            steps.extend(self.files.refuse(file.id, refusal));
        }
        Ok(steps)
    }

    /// The other person's relay said what's at their drop.
    fn look_at_drop(&mut self, body: &[u8]) -> Steps {
        let status = decode_drop_status(body).map_err(|_| RelayProblem::Damaged)?;
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        let Some(visit) = &mut folk.visit else { return Ok(Vec::new()) };
        let (drop, person) = (visit.drop, visit.place.person);
        let before = visit.status.replace(status.clone());
        // Nothing is kept about somebody who was removed.
        if folk.transfers.known(&folk.keeper).map_err(stored)?.added.contains(&person) {
            folk.note_drop(person, drop, |known| known.time = unix_now())?;
        }
        if before.is_none_or(|before| (before.over, before.room_left) != (status.over, status.room_left)) {
            self.files.start_over();
        }
        if self.folk.as_ref().is_some_and(|folk| folk.unread.is_empty() && folk.opening.is_none()) {
            self.sort_notes(drop, &status.notes)?;
        }
        let mut steps = Vec::new();
        if !core::mem::replace(&mut self.is_connected, true) {
            steps.push(RelayStep::Connected);
        }
        Ok(steps)
    }

    pub fn ask_about_drop(&mut self, wait: u32) -> Option<RelayStep> {
        let visit = self.folk.as_ref()?.visit.as_ref()?;
        let (drop, newest) = (visit.drop, visit.status.as_ref().map_or(0, |status| status.newest));
        let what = ("GET", format!("{}?after={newest}&wait={wait}", drop_path(drop)), Vec::new());
        Some(self.ask(Purpose::People(PeoplePurpose::Wait), what, wait))
    }

    /// Waits for news while a file is open at the other person's relay. Otherwise this visit is over.
    pub fn wait_or_finish(&mut self) -> Steps {
        if !self.is_visiting() || !self.is_connected {
            return Ok(Vec::new());
        }
        let (files, now) = (self.all()?, unix_now());
        let is_waiting = self.asked.values().any(|asked| matches!(asked, Purpose::People(PeoplePurpose::Wait)));
        if files.iter().any(|file| self.files.transfers.is_open_there(file, now)) {
            return Ok(if is_waiting { Vec::new() } else { self.ask_about_drop(WAIT).into_iter().collect() });
        }
        let is_busy = self.asked.len() > usize::from(is_waiting) || self.files.by_system.as_ref().is_some_and(|by_system| !by_system.is_empty());
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        let Some(visit) = folk.visit.as_mut().filter(|_| !is_busy && folk.opening.is_none()) else { return Ok(Vec::new()) };
        Ok(if core::mem::replace(&mut visit.is_done, true) { Vec::new() } else { vec![RelayStep::Done] })
    }

    /// The other person deleted this drop. Nothing goes there any more.
    pub fn drop_is_gone(&mut self) -> Steps {
        let files = self.all()?;
        let Some(folk) = &self.folk else { return Ok(Vec::new()) };
        if let Some(visit) = &folk.visit
            && folk.transfers.known(&folk.keeper).map_err(stored)?.added.contains(&visit.place.person)
        {
            folk.note_drop(visit.place.person, visit.drop, |known| known.is_gone = true)?;
        }
        let mut steps = Vec::new();
        for file in files {
            self.files.note(file.id, bound_client::AtRelay::Over)?;
            if file.state == TransferState::Waiting {
                steps.extend(self.take_back(file.id));
                steps.push(RelayStep::NotTaken { transfer: file.id.0.into(), refusal: RelayRefusal::Gone });
            }
        }
        self.asked.clear();
        steps.extend([RelayStep::TransfersChanged, RelayStep::Done]);
        Ok(steps)
    }

    pub fn people_answered(&mut self, purpose: PeoplePurpose, status: u16, body: &[u8]) -> Steps {
        let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
        let is_good = (200..300).contains(&status);
        let mut steps = Vec::new();
        match purpose {
            PeoplePurpose::ReadList if is_good => {
                steps = self.list_arrived(decode_people_answer(body).map_err(|_| RelayProblem::Damaged)?)?;
            }
            PeoplePurpose::SendList(list) if is_good => {
                folk.transfers.store.lock().note_list_at_relay(&list).map_err(stored)?;
                if let Some(inbox) = &mut folk.inbox {
                    inbox.list = Some(list.hash);
                }
            }
            // Another device was faster.
            PeoplePurpose::SendList(_) if status == 409 => {
                steps.extend(self.ask_people(PeoplePurpose::ReadList, ("GET", PEOPLE_PATH.into(), Vec::new())));
                return Ok(steps);
            }
            PeoplePurpose::MakeDrop(drop) if is_good => {
                if let Some(person) = folk.person_of(drop)? {
                    folk.note_drop(person, drop, |known| (known.time, known.is_gone) = (unix_now(), false))?;
                }
            }
            PeoplePurpose::MakeDrop(_) if status == 403 => {
                folk.is_off = true;
                steps.push(RelayStep::PeopleOff);
            }
            PeoplePurpose::DeleteDrop(drop) if is_good || matches!(status, 404 | 410) => folk.forget_drop(drop)?,
            PeoplePurpose::Look(drop) if is_good => {
                let notes = decode_drop_status(body).map_err(|_| RelayProblem::Damaged)?.notes;
                self.sort_notes(drop, &notes)?;
                let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
                if folk.unread.is_empty() {
                    // The inbox promised more than there is.
                    let newest = folk.inbox.iter().flat_map(|inbox| &inbox.notes).find(|(other, _)| *other == drop).map(|(_, number)| *number);
                    folk.note_read(drop, newest.unwrap_or_default())?;
                }
            }
            PeoplePurpose::Wait if is_good => steps = self.look_at_drop(body)?,
            PeoplePurpose::ReadNote(drop, number) if is_good => match decode_sealed_note(body) {
                Ok(sealed) => {
                    let keys = sealed.keys.iter().filter_map(|key| key.split_at_checked(65));
                    let keys = keys.map(|(share, rest)| SealedNoteKey { encapsulated_key: share.into(), ciphertext: rest.into() }).collect();
                    folk.opening = Some((drop, number, sealed));
                    return Ok(vec![RelayStep::OpenNoteKey { keys, context: drop.0.into() }]);
                }
                Err(_) => folk.note_read(drop, number)?,
            },
            // It was replaced meanwhile, and then there's a newer one.
            PeoplePurpose::ReadNote(drop, number) if status == 404 => folk.note_read(drop, number)?,
            PeoplePurpose::LeaveNote(drop, said) if is_good => {
                if let Some(person) = folk.person_of(drop)? {
                    folk.note_drop(person, drop, |known| known.said = Some(said))?;
                }
            }
            PeoplePurpose::Look(drop) | PeoplePurpose::LeaveNote(drop, _) if matches!(status, 404 | 410) && folk.visit.is_none() => {
                // The next connection makes it again, unless another device deleted it.
                folk.forget_drop(drop)?;
                folk.skipped.insert(drop);
            }
            PeoplePurpose::MakeDrop(drop) | PeoplePurpose::DeleteDrop(drop) | PeoplePurpose::Look(drop) | PeoplePurpose::LeaveNote(drop, _)
                if matches!(status, 402..=499 | 400 | 507) =>
            {
                folk.skipped.insert(drop);
            }
            _ => return Err(problem(status, body)),
        }
        steps.extend(self.work()?);
        Ok(steps)
    }

    /// The offers from people that came before all notes were read.
    fn decide_about_offers(&mut self) -> Steps {
        let offers = self.folk.as_mut().map(|folk| core::mem::take(&mut folk.offers)).unwrap_or_default();
        let mut steps = Vec::new();
        for (id, offer) in offers {
            steps.extend(self.decide_about(id, offer)?);
        }
        Ok(steps)
    }

    /// A person's file can't be opened. Their notes may explain it, and otherwise it isn't shown.
    pub fn cannot_open(&mut self, id: TransferId, why: CannotOpen) -> Steps {
        let Some(offer) = self.incoming.offer(id) else { return Ok(Vec::new()) };
        if why == CannotOpen::NoKey && offer.keys.len() == 1 {
            // Nobody else can open it either.
            return self.fail(id, Problem::CannotOpen);
        }
        let drop = DropId(offer.preamble.sender.bytes());
        self.incoming.drop_offer(id);
        match &mut self.folk {
            Some(folk) if why == CannotOpen::NotTheirs && self.incoming.is_first_try(id) => {
                folk.read_again(drop);
                folk.offers.insert(id, offer);
                self.work_on_people()
            }
            _ => {
                self.incoming.ignore(id);
                Ok(Vec::new())
            }
        }
    }
}
