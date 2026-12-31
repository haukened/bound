//! Which other people's relays to contact, and when. Also what relays say of files that several devices can
//! take.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{MutexGuard, PoisonError},
};

use bound_client::{AtRelay, Direction, DropKey, Keeper, PeopleStore, Transfer, TransferStore, is_relay_address};
use bound_domain::{DropId, DropSeed, EntryHash, TransferId, TransferState};

use crate::{BoundError, Identity, RelayRefusal, Transfers, people::read_id, relay::shown, relay_files::is_soon_after, transfers::has_copy};

/// How often to look for news at a person's relay while none of this device's files is there.
pub(crate) const LOOK_AGAIN: u64 = 24 * 60 * 60;
/// How long to leave a relay alone that couldn't be reached, while no file needs it.
const TRY_AGAIN: u64 = 60 * 60;
/// How long at most to leave one alone that doesn't know the drop. The person's own devices may not have
/// been there yet. Just after adding each other, that takes them a moment, so the first tries follow sooner.
const REFUSED_AGAIN: u64 = 10 * 60;
const FIRST_REFUSED_AGAIN: u64 = 10;

/// A relay of another person to connect to now, with `RelayConnection::to_person`.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PersonRelay {
    /// The person's ID.
    pub person: Vec<u8>,
    /// The relay's address without `https://`.
    pub relay: String,
    /// Where to leave files there. A person can have more than one while they're changing something.
    pub drop: Vec<u8>,
}

/// A person's drop at their relay.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub person: EntryHash,
    pub relay: String,
    pub seed: DropSeed,
}

/// What this process knows of other people's relays, and of the owner's for files to any device. Not kept by
/// a connection, as they're short.
#[derive(Default)]
pub(crate) struct Visits {
    /// Files that a device accepted directly, and whether another is getting them from the relay.
    asked: BTreeMap<TransferId, Option<bool>>,
    refusals: BTreeMap<TransferId, RelayRefusal>,
    /// Files of which the owner has heard that it was too late to cancel them.
    pub told_late: BTreeSet<TransferId>,
    /// The owner's relay that answered last, if it takes files for any device.
    knows_any: Option<String>,
    /// When each drop was tried last, whether the relay refused it, and how often it ever did.
    tried: BTreeMap<DropId, (u64, bool, u32)>,
    /// When a note was last written for a drop at a relay, and what it says.
    pub written: BTreeMap<([u8; 32], DropId), (u64, [u8; 32])>,
}

impl Visits {
    /// Has the next connection to the person's relay ask who is getting this file.
    pub fn ask_first(&mut self, id: TransferId) {
        self.asked.entry(id).or_default();
    }

    pub fn is_claimed(&self, id: TransferId) -> Option<bool> {
        self.asked.get(&id).copied().flatten()
    }

    /// Whether somebody waits for that answer.
    pub fn is_asked(&self, id: TransferId) -> bool {
        self.asked.get(&id) == Some(&None)
    }

    pub fn answer(&mut self, id: TransferId, is_claimed: bool) {
        if let Some(asked) = self.asked.get_mut(&id) {
            *asked = Some(is_claimed);
        }
    }

    pub fn forget_asked(&mut self, id: TransferId) {
        self.asked.remove(&id);
    }

    pub fn note_refusal(&mut self, id: TransferId, refusal: Option<RelayRefusal>) {
        match refusal {
            Some(refusal) => self.refusals.insert(id, refusal),
            None => self.refusals.remove(&id),
        };
    }

    pub fn note_tried(&mut self, drop: DropId, now: u64, was_refused: bool) {
        let tried = self.tried.entry(drop).or_default();
        *tried = (now, was_refused, tried.2.saturating_add(u32::from(was_refused)));
    }

    /// Whether this relay takes files for any device, as far as it has said. A connection that opens as the
    /// app leaves the screen can't wait for its answer.
    pub fn knows_any(&self, relay: &str) -> Option<bool> {
        self.knows_any.as_deref().is_some_and(|known| known == relay).then_some(true)
    }

    /// The owner's relay answered.
    pub fn note_knows_any(&mut self, relay: &str, knows_any: bool) {
        self.knows_any = knows_any.then(|| relay.into());
        if knows_any {
            self.forget_too_old();
        }
    }

    /// The owner's relay was updated, or there's none any more.
    pub fn forget_too_old(&mut self) {
        self.refusals.retain(|_, refusal| *refusal != RelayRefusal::TooOld);
    }

    /// Whether a file could only go if the relay's rules changed.
    fn is_too_large(&self, id: TransferId) -> bool {
        self.refusals.get(&id) == Some(&RelayRefusal::TooLarge)
    }
}

/// How long to wait after so many refusals: 10 seconds, 40, 160, and then 10 minutes.
fn pause_after(refusals: u32) -> u64 {
    FIRST_REFUSED_AGAIN.saturating_mul(4_u64.saturating_pow(refusals.saturating_sub(1))).min(REFUSED_AGAIN)
}

#[uniffi::export]
impl Transfers {
    /// Other people's relays to connect to now. Call it when Bound opens, after `send_to_person`,
    /// `cancel` or a change to people, on `AskTheirRelay`, and about once an hour.
    ///
    /// It names a relay while a file of this device is open there or can go there, and once a day
    /// otherwise. Connect only to these, to each once at a time, and close each on `Done`. The owner's own
    /// relay has no part in it.
    pub fn relays_to_ask(&self, identity: &Identity, now: u64) -> Result<Vec<PersonRelay>, BoundError> {
        let may_use_relay = identity.log.active(&identity.me).is_some_and(|me| me.policy.may_use_relay);
        if identity.conflicting.is_some() || !may_use_relay {
            return Ok(Vec::new());
        }
        let keeper = identity.reader();
        self.forget_removed(&keeper)?;
        let drops = self.store.lock().drops_at_relays()?;
        let mut due = Vec::new();
        for (place, files) in self.places(&keeper)? {
            let drop = DropKey::new(&place.seed)?.id()?;
            let relay = bound_client::hash_of(place.relay.as_bytes());
            let known = drops.iter().find(|known| known.drop == drop && known.relay == relay);
            if known.is_some_and(|known| known.is_gone) {
                // Nobody has to ask again to know that.
                for file in files.iter().filter(|file| file.at_relay != AtRelay::Over) {
                    self.store.lock().note_at_relay(Direction::Sending, file.id, AtRelay::Over)?;
                }
                continue;
            }
            let tried = self.visits().tried.get(&drop).copied();
            let is_soon = |seconds| tried.is_some_and(|(tried, ..)| is_soon_after(tried, now, seconds));
            let refused_again = tried.filter(|(_, was_refused, _)| *was_refused).map(|(.., times)| pause_after(times));
            let is_needed = files.iter().any(|file| self.is_open_there(file, now));
            let is_due = if is_needed {
                !refused_again.is_some_and(is_soon)
            } else {
                // Just after adding each other, the keys of their other devices are still to be read.
                let pause = refused_again.filter(|pause| *pause < REFUSED_AGAIN).unwrap_or(TRY_AGAIN);
                !known.is_some_and(|known| is_soon_after(known.time, now, LOOK_AGAIN)) && !is_soon(pause)
            };
            if is_due {
                due.push(PersonRelay { person: place.person.0.into(), relay: shown(&place.relay), drop: drop.0.into() });
            }
        }
        Ok(due)
    }
}

impl Transfers {
    pub(crate) fn visits(&self) -> MutexGuard<'_, Visits> {
        self.visits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds what `relays_to_ask` named.
    pub(crate) fn place(&self, keeper: &Keeper, named: &PersonRelay) -> Result<Place, BoundError> {
        let person = read_id(named.person.clone())?;
        let is_it = |place: &Place| {
            let drop = DropKey::new(&place.seed).and_then(|key| key.id());
            place.person == person && shown(&place.relay) == named.relay && drop.is_ok_and(|drop| drop.0[..] == named.drop)
        };
        self.places(keeper)?.into_iter().map(|(place, _)| place).find(is_it).ok_or(BoundError::Changed)
    }

    /// This device's files that are at this place or should go there, newest first.
    pub(crate) fn files_at(&self, keeper: &Keeper, place: &Place) -> Result<Vec<Transfer>, BoundError> {
        Ok(self.places(keeper)?.into_iter().find(|(other, _)| other == place).map(|(_, files)| files).unwrap_or_default())
    }

    /// Where people can be reached now, and where this device still has files.
    fn places(&self, keeper: &Keeper) -> Result<Vec<(Place, Vec<Transfer>)>, BoundError> {
        let known = self.known(keeper)?;
        let mut places = Vec::new();
        for (id, person) in &known.heard {
            let to = &person.details.content().their_drop;
            if let Some(relay) = to.relay.as_ref().filter(|relay| is_relay_address(relay)) {
                places.push((Place { person: *id, relay: relay.clone(), seed: to.seed.clone() }, Vec::new()));
            }
        }
        let all = self.store.lock().transfers()?;
        for transfer in all.into_iter().filter(|transfer| transfer.direction == Direction::Sending) {
            let Some(person) = transfer.other.person() else { continue };
            if !has_copy(&transfer) && (transfer.state, transfer.at_relay) != (TransferState::Waiting, AtRelay::Nothing) {
                continue;
            }
            let Some(sent_to) = self.store.lock().sent_to(transfer.id)? else { continue };
            let sent_to = keeper.open_sent_to(transfer.id, &sent_to)?;
            // It stays where it is. If it's nowhere yet, it goes to the relay that they use now.
            let relay = if has_copy(&transfer) {
                sent_to.relay
            } else {
                known.heard.get(&person).and_then(|person| person.details.content().their_drop.relay.clone())
            };
            // Earlier versions took anything after `https://` from a note.
            let Some(relay) = relay.filter(|relay| is_relay_address(relay)) else { continue };
            let place = Place { person, relay, seed: sent_to.seed };
            match places.iter_mut().find(|(other, _)| *other == place) {
                Some((_, files)) => files.push(transfer),
                None => places.push((place, vec![transfer])),
            }
        }
        Ok(places)
    }

    /// Whether something can still become of a file at the person's relay.
    pub(crate) fn is_open_there(&self, file: &Transfer, now: u64) -> bool {
        !bound_client::has_expired(file.expires_at, now) && (has_copy(file) || !self.visits().is_too_large(file.id))
    }

    /// Why a file isn't at the relay, if several devices can take it.
    pub(crate) fn refusal(&self, transfer: &Transfer) -> Option<RelayRefusal> {
        let is_sent = transfer.direction == Direction::Sending && transfer.other.has_several();
        if !is_sent || transfer.state != TransferState::Waiting {
            return None;
        }
        let is_gone = transfer.at_relay == AtRelay::Over && transfer.other.person().is_some();
        if is_gone { Some(RelayRefusal::Gone) } else { self.visits().refusals.get(&transfer.id).copied() }
    }
}
