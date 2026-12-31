//! Recognizing people nearby, and what one connection with a person knows about them.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bound_client::{Advertisement, DropKey, Exchanged, IdentityStore, Keeper, LogFromRelay, OwnPeople, PeopleStore, Reachable, StoreError};
use bound_domain::{DropId, DropSeed, EntryHash, IdentityLog, KnownPerson, NearbyKey};
use bound_store::SqliteStore;

use crate::{BoundError, BoundStore, DeviceSigner, Identity, number, people::TRIES, people::renewed, rng};

/// The people as connections and transfers need them, from one version of the list.
pub(crate) struct Known {
    pub version: Option<u64>,
    /// The owner has yet to look through them after a recovery. Until then, only `added` has anybody.
    pub needs_check: bool,
    /// Whoever the owner added and didn't remove.
    pub added: BTreeSet<EntryHash>,
    /// Those to whom files can go, and from whom they can come.
    pub reachable: BTreeMap<EntryHash, Reachable>,
    /// Those whose notes are read. That's also whoever's log has two histories, as a note may settle it.
    pub heard: BTreeMap<EntryHash, KnownPerson>,
    /// Their drops at the owner's relay, and who was given each.
    pub drops: BTreeMap<DropId, (EntryHash, DropSeed)>,
}

impl Known {
    pub fn of(people: &OwnPeople) -> Self {
        let added = people.everybody().iter().filter(|(_, person)| person.standing.content().added).map(|(id, _)| *id).collect();
        let (reachable, heard) = (people.reachable(), people.listened_to());
        let mut drops = BTreeMap::new();
        for (id, person) in &heard {
            let made = person.details.content().drops.iter();
            drops.extend(made.filter_map(|drop| Some((DropKey::new(&drop.seed).ok()?.id().ok()?, (*id, drop.seed.clone())))));
        }
        Self { version: people.version(), needs_check: people.needs_check(), added, reachable, heard, drops }
    }
}

/// Somebody whose device advertises a tag for this owner.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FoundPerson {
    /// The person's ID.
    pub person: Vec<u8>,
    /// Which key fits, for `NearbyConnection::to_person`.
    pub key: u32,
}

/// The keys that let people and this owner recognize each other nearby. Make a new one with
/// `Identity::nearby_people` whenever the people or the owner's devices changed.
#[derive(uniffi::Object)]
pub struct NearbyPeople {
    /// Those that this owner made, the confirmed ones first.
    pub(crate) ours: Vec<(EntryHash, NearbyKey)>,
    /// Those that the people made for this owner.
    pub(crate) theirs: Vec<(EntryHash, NearbyKey)>,
}

#[uniffi::export]
impl NearbyPeople {
    /// Whose device advertises this name with these `tags`, the entries `0` to `3` of its TXT record.
    /// `None` if it's nobody's that the owner added, or if they need the owner's approval. Any device may put
    /// anything there, so whoever it is still has to prove it.
    pub fn recognize(&self, name: &str, tags: Vec<Vec<u8>>, now: u64) -> Option<FoundPerson> {
        let key = bound_client::recognize_person(name, &tags, &self.theirs, now)?;
        Some(FoundPerson { person: self.theirs.get(key)?.0.0.into(), key: number(key) })
    }

    /// Whether the same people could recognize this device by both. If not, take a new name and new tags at
    /// once. Otherwise keep them, as each new name makes the owner's other devices connect again.
    pub fn advertises_same(&self, other: &NearbyPeople) -> bool {
        self.ours == other.ours
    }
}

#[uniffi::export]
impl Identity {
    /// What it takes to see people nearby and to be seen. There's nobody in it if this device was removed,
    /// or while the owner's devices are in conflict.
    pub fn nearby_people(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>) -> Result<Arc<NearbyPeople>, BoundError> {
        let (mut ours, mut theirs) = (Vec::new(), Vec::new());
        if self.conflicting.is_none() && !self.is_removed() {
            let people = renewed(store, &self.keeper(signer))?;
            for (id, person) in people.listened_to() {
                let details = person.details.content();
                ours.extend(details.nearby.iter().map(|made| (made.confirmed, id, made.key.key.clone())));
                // The newest is the likeliest.
                theirs.extend(details.their_nearby.iter().rev().map(|key| (id, key.key.clone())));
            }
        }
        ours.sort_by_key(|(is_confirmed, ..)| !is_confirmed);
        Ok(Arc::new(NearbyPeople { ours: ours.into_iter().map(|(_, id, key)| (id, key)).collect(), theirs }))
    }

    /// The TXT records that go with a name from `advertised_name`, each as its entries `0` to `3`. Take
    /// both anew at the same time. If there are several, advertise each for a few seconds, in turn.
    /// Without `people`, no person can recognize this device, and nobody can tell that from the record.
    pub fn advertised_records(&self, name: String, people: Option<Arc<NearbyPeople>>, now: u64) -> Result<Vec<Vec<Vec<u8>>>, BoundError> {
        let keys: Vec<_> = people.iter().flat_map(|people| people.ours.iter().map(|(_, key)| key.clone())).collect();
        Ok(Advertisement(name).records(self.log.id(), &keys, now, &mut rng())?)
    }
}

/// Who proved a nearby key on one connection, and what was said since.
pub(crate) struct Met {
    pub person: EntryHash,
    /// Whether this device's note is out.
    pub was_told: bool,
    /// What came of their log before their note.
    pub arriving: LogFromRelay,
    pub log: Option<IdentityLog>,
}

impl Met {
    pub fn new(person: EntryHash) -> Self {
        Self { person, was_told: false, arriving: LogFromRelay::default(), log: None }
    }
}

/// Loads the list, brings it up to date, and saves it with whatever this returns to be saved.
pub(crate) fn exchange<T>(
    store: &BoundStore,
    keeper: &Keeper,
    act: impl Fn(&mut OwnPeople, &SqliteStore) -> Result<(T, Option<Exchanged>), BoundError>,
) -> Result<(T, Known), BoundError> {
    let mut store = store.lock();
    // After a change of the owner's devices, the list belongs to the new ones.
    if store.head()? != Some(keeper.log.head()) {
        return Err(BoundError::Changed);
    }
    for _ in 0..TRIES {
        let mut people = OwnPeople::load(&*store, keeper.clone())?;
        people.renew(crate::nearby::unix_now(), &mut rng())?;
        let (result, exchanged) = act(&mut people, &store)?;
        if exchanged.is_none() {
            return Ok((result, Known::of(&people)));
        }
        match people.save_with(&mut *store, exchanged.as_ref(), &mut rng()) {
            Err(StoreError::Changed) => continue,
            saved => return Ok(saved.map(|()| (result, Known::of(&people)))?),
        }
    }
    Err(BoundError::Changed)
}

/// The list as it's saved now.
pub(crate) fn load(store: &BoundStore, keeper: &Keeper) -> Result<Known, BoundError> {
    Ok(Known::of(&OwnPeople::load(&*store.lock(), keeper.clone())?))
}

/// Whether this is still the owner's log.
pub(crate) fn is_current(store: &BoundStore, log: &IdentityLog) -> Result<bool, BoundError> {
    Ok(store.lock().head()? == Some(log.head()))
}

/// The version of the list as it's saved now.
pub(crate) fn version(store: &BoundStore) -> Result<Option<u64>, BoundError> {
    Ok(store.lock().people_version()?)
}
