//! Leaving a relay: the owner's other devices hear of it there, and people learn where to go instead.
use std::{collections::VecDeque, sync::Arc};

use bound_client::{Keeper, PeopleStore, RelayNote, note_path, relay_address};
use bound_domain::{Change, DropId, EntryHash};

use crate::{
    Identity, RelayProblem, RelayStep, Transfers,
    nearby::unix_now,
    people_nearby::exchange,
    relay::{Purpose, Running, problem},
    relay_files::{is_soon_after, stored},
    relay_people::WRITE_AGAIN,
    rng,
};

/// How long a relay keeps the identity of an owner who left, in seconds.
const REMEMBERED: u64 = 30 * 24 * 60 * 60;

#[uniffi::export]
impl Identity {
    /// The identity as it was with each relay that the owner left in the last 30 days, the last one first.
    /// Give each to `RelayConnection::leave` as `before`, once, after every change of the relay and when
    /// Bound opens.
    pub fn relays_left(&self, now: u64) -> Vec<Arc<Identity>> {
        let mut seen = vec![relay_address(&self.log, &self.secrets)];
        let mut left = Vec::new();
        for (at, entry) in self.log.entries().iter().enumerate().rev() {
            let is_recent = now.saturating_sub(entry.content().claimed_time) < REMEMBERED;
            if !is_recent || !matches!(entry.content().change, Change::SetRelay { .. }) {
                continue;
            }
            let Some(log) = self.log.first(at) else { continue };
            let relay = relay_address(&log, &self.secrets);
            if relay.is_none() || seen.contains(&relay) {
                continue;
            }
            seen.push(relay);
            left.push(Arc::new(Self {
                log,
                me: self.me,
                secrets: self.secrets.clone(),
                replaced: self.replaced.clone(),
                contacts: self.contacts.clone(),
                conflicting: None,
            }));
        }
        left
    }
}

/// The notes for people that are still to be left at the old relay.
pub(crate) struct Farewell {
    transfers: Arc<Transfers>,
    keeper: Keeper,
    /// Stands for the relay's address.
    relay: [u8; 32],
    /// The drops there. `None` until the relay has answered.
    drops: Option<VecDeque<(DropId, EntryHash)>>,
}

impl Farewell {
    pub fn new(transfers: Arc<Transfers>, keeper: Keeper, relay: &str) -> Self {
        Self { transfers, keeper, relay: bound_client::hash_of(relay.as_bytes()), drops: None }
    }
}

impl Running {
    /// Leaves the next note. `None` once all are there.
    pub fn say_farewell(&mut self) -> Result<Option<RelayStep>, RelayProblem> {
        let Some(Farewell { transfers, keeper, relay, drops }) = &mut self.farewell else { return Ok(None) };
        let relay = *relay;
        if drops.is_none() {
            let known = transfers.known(keeper).map_err(stored)?;
            *drops = Some(known.drops.iter().map(|(drop, (person, _))| (*drop, *person)).collect());
        }
        while let Some((drop, person)) = drops.as_mut().and_then(VecDeque::pop_front) {
            let here = transfers.store.lock().drops_at_relays().map_err(stored)?;
            // The new relay may have taken its place in the records already.
            let here = here.into_iter().find(|known| known.drop == drop && known.relay == relay);
            let (slot, before) = here.map_or_else(|| (bound_client::new_note_slot(&mut rng()), None), |here| (here.slot, here.said));
            let now = unix_now();
            let last = transfers.visits().written.get(&(relay, drop)).copied();
            let written = exchange(&transfers.store, keeper, |people, store| {
                // Without an own name, or if their log is unknown or in doubt, there's nothing to write.
                let note = people.write_for_relay((person, drop), &store.person_prekeys(person)?, before, now, &mut rng()).unwrap_or(None);
                // Each brings new prekeys, and a relay that keeps failing must not have more and more made.
                let failed = |note: &RelayNote| last.is_some_and(|(time, said)| said == note.said && is_soon_after(time, now, WRITE_AGAIN));
                if note.as_ref().is_some_and(failed) {
                    return Ok((Err(RelayProblem::Offline), None));
                }
                let exchanged = note.as_ref().map(|note| note.exchanged.clone());
                Ok((Ok(note), exchanged))
            });
            let (note, saved) = written.map_err(stored)?;
            let Some(note) = note? else { continue };
            transfers.note_known(keeper, saved);
            transfers.visits().written.insert((relay, drop), (now, note.said));
            return Ok(Some(self.ask(Purpose::Farewell(drop, note.said), ("PUT", note_path(drop, slot), note.sealed), 0)));
        }
        Ok(None)
    }

    pub fn farewell_answered(&mut self, (drop, said): (DropId, [u8; 32]), status: u16, body: &[u8]) -> Result<Vec<RelayStep>, RelayProblem> {
        let Some(Farewell { transfers, relay, .. }) = &self.farewell else { return Ok(Vec::new()) };
        match status {
            200..300 => {
                transfers.visits().written.remove(&(*relay, drop));
                let mut store = transfers.store.lock();
                let here = store.drops_at_relays().map_err(stored)?.into_iter().find(|known| known.drop == drop && known.relay == *relay);
                if let Some(mut here) = here {
                    here.said = Some(said);
                    store.note_drop(&here).map_err(stored)?;
                }
            }
            // The relay is older than people, or never had this drop. Nobody looks for a note there.
            400 | 402..=499 if status != 429 => {}
            _ => return Err(problem(status, body)),
        }
        Ok(vec![match self.say_farewell()? {
            Some(step) => step,
            None => self.ask_inbox(0),
        }])
    }
}
