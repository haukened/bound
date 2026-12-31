//! The people that the owner added. The same list is on all of the owner's devices with v0.3 or later.
use std::sync::{Arc, Mutex, PoisonError};

use bound_client::{Keeper, LastNote, OwnPeople, PeopleStore, Refused, UnsignedPart};
use bound_domain::{Change, DeviceName, EntryHash, Histories, KnownPerson, Signature, Standing};

use crate::{BoundError, BoundStore, DeviceSigner, Identity, nearby::unix_now, relay::shown, rng};

/// How often to start over when another process saves at the same time.
pub(crate) const TRIES: usize = 5;

/// Everything about people that a screen shows.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct People {
    /// What other people call the owner. Ask for it before the first person is added.
    pub own_name: Option<String>,
    /// Everybody, by the name that's shown.
    pub people: Vec<PersonInfo>,
    /// The IDs of the owner's other devices that may still show somebody who was removed: "Not updated".
    pub devices_not_updated: Vec<Vec<u8>>,
    /// After a recovery, the owner still has to look through these people. Until `people_checked`, all of
    /// them wait, whatever else is said of them.
    pub needs_check: bool,
}

/// Somebody the owner added.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PersonInfo {
    /// Their identity's ID, 32 bytes. It never changes.
    pub id: Vec<u8>,
    /// What to call them: the owner's own name for them, or else theirs.
    pub name: String,
    /// The name that the owner accepted. The same as `name`, unless the owner calls them something else.
    pub their_name: String,
    /// What they're called now, if that changed: "Now called Samuel".
    pub new_name: Option<String>,
    /// Whether files can go to and come from them.
    pub status: PersonStatus,
    /// When they were added, in seconds since 1970.
    pub added: u64,
    /// When this device last heard from them, in seconds since 1970.
    pub last_contact: Option<u64>,
    /// The relay they receive through, without `https://`. `None` for "Only nearby".
    pub relay: Option<String>,
    /// How many devices they have now.
    pub devices: u32,
    /// What changed about their devices, oldest first.
    pub changes: Vec<PersonDeviceChange>,
}

/// Whether files can go to and come from a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PersonStatus {
    /// They can.
    Ready,
    /// The device that added them was removed or got a limit. The owner has to confirm with
    /// `approve_people` that they stay. Also while `People::needs_check` is set.
    NeedsApproval,
    /// Their device list has two histories. They have to settle it.
    ChangedTwice,
    /// The recovery key confirmed both histories. Only removing them and adding them again helps.
    ChangedForGood,
}

/// One change to a person's devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PersonDeviceChange {
    /// What changed.
    pub kind: PersonDeviceChangeKind,
    /// When, in seconds since 1970, as their device claimed.
    pub time: u64,
}

/// What changed about a person's devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PersonDeviceChangeKind {
    /// "Device added".
    Added,
    /// "Device added with the recovery key".
    AddedWithRecoveryKey,
    /// "Device removed".
    Removed,
    /// "Recovery key replaced".
    RecoveryKeyReplaced,
}

/// Every change is saved at once, and reaches the owner's other devices with
/// `NearbyConnection::exchange_people`. `Changed` means that the identity must be loaded again.
#[uniffi::export]
impl Identity {
    /// The people, as this device knows them now. If a device was removed since, this also renews what
    /// the others need, so call it after every change to the owner's devices.
    pub fn people(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>) -> Result<People, BoundError> {
        let people = renewed(store, &self.keeper(signer))?;
        let (store, waiting, needs_check) = (store.lock(), people.to_approve(), people.needs_check());
        let mut infos = Vec::new();
        for (id, person) in people.everybody().iter() {
            // Without details there's nothing to show yet. Another of the owner's devices has them.
            if let Some(known) = &person.details {
                infos.push(describe(id, person.standing.content(), known, needs_check || waiting.contains(id), &store.last_notes(*id)?));
            }
        }
        infos.sort_by_cached_key(|person| (person.name.to_lowercase(), person.id.clone()));
        let mut devices_not_updated = Vec::new();
        for (device, known) in store.known_removals()? {
            if device != self.me && self.log.active(&device).is_some() && people.is_missing_removals(&known) {
                devices_not_updated.push(device.0.into());
            }
        }
        let own_name = people.everybody().own_name().map(|name| name.content().shown());
        Ok(People { own_name, people: infos, devices_not_updated, needs_check })
    }

    /// The owner looked through the people after a recovery, and keeps these: the IDs of everybody who was
    /// shown. They aren't asked again. `Changed` if there's somebody else by now, so show the list again.
    /// Whoever has the status `NeedsApproval` for another reason still needs `approve_people`.
    pub fn people_checked(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>, seen: Vec<Vec<u8>>) -> Result<(), BoundError> {
        let seen = seen.into_iter().map(read_id).collect::<Result<Vec<_>, _>>()?;
        let mut store = store.lock();
        for _ in 0..TRIES {
            let mut people = OwnPeople::load(&*store, self.keeper(signer.clone()))?;
            if !people.needs_check() {
                return Ok(());
            }
            people.checked(&seen).map_err(|_| BoundError::Changed)?;
            match people.save(&mut *store, None, &mut rng()) {
                Err(bound_client::StoreError::Changed) => continue,
                result => return Ok(result?),
            }
        }
        Err(BoundError::Changed)
    }

    /// Changes what other people call the owner. They see it from the next contact on.
    pub fn set_own_name(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>, name: String) -> Result<(), BoundError> {
        let name = DeviceName::cleaned(&name).ok_or(BoundError::Invalid)?;
        change(store, self.keeper(signer), |people| people.set_own_name(name.clone())).map(drop)
    }

    /// Calls a person something else, only on the owner's devices. `None` for their own name.
    pub fn rename_person(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>, person: Vec<u8>, name: Option<String>) -> Result<(), BoundError> {
        let (person, name) = (read_id(person)?, name.map(|name| DeviceName::cleaned(&name).ok_or(BoundError::Invalid)).transpose()?);
        change(store, self.keeper(signer), |people| people.rename(person, name.clone(), unix_now(), &mut rng())).map(drop)
    }

    /// Calls a person what they're called now: `new_name` of [`PersonInfo`].
    pub fn use_new_name(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>, person: Vec<u8>) -> Result<(), BoundError> {
        let person = read_id(person)?;
        let name = newest(&store.lock().last_notes(person)?).ok_or(BoundError::Invalid)?.name.clone();
        change(store, self.keeper(signer), |people| people.use_name(person, name.clone(), unix_now(), &mut rng())).map(drop)
    }

    /// Removes a person, and destroys the keys that this device had for them. Needs nobody's presence.
    /// Connections with them end at their next `tick`. Then call `Transfers::list`, which deletes the
    /// files that were on their way.
    pub fn remove_person(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>, person: Vec<u8>) -> Result<(), BoundError> {
        let person = read_id(person)?;
        change(store, self.keeper(signer), |people| people.remove(person, unix_now())).map(drop)
    }

    /// Starts confirming everybody whose status is `NeedsApproval`. After `remove_device`, call it with
    /// the same confirmation by the owner, so that they aren't asked twice. `None` if there's nobody.
    pub fn approve_people(&self, store: &BoundStore, signer: Arc<dyn DeviceSigner>) -> Result<Option<Arc<PendingPeople>>, BoundError> {
        let keeper = self.keeper(signer);
        let parts = OwnPeople::load(&*store.lock(), keeper.clone())?.approve()?;
        if parts.is_empty() {
            return Ok(None);
        }
        let to_sign = parts.iter().map(|(_, part)| part.signed_bytes().to_vec()).collect();
        Ok(Some(Arc::new(PendingPeople { to_sign, rest: Mutex::new(Some((keeper, parts))) })))
    }
}

/// People waiting for this device's admin key. Dropping it changes nothing.
#[derive(uniffi::Object)]
pub struct PendingPeople {
    to_sign: Vec<Vec<u8>>,
    rest: Mutex<Option<(Keeper, Parts)>>,
}

type Parts = Vec<(EntryHash, UnsignedPart<Standing>)>;

#[uniffi::export]
impl PendingPeople {
    /// What to sign with the admin key, using ECDSA and SHA-256: one signature for each person.
    pub fn to_sign(&self) -> Vec<Vec<u8>> {
        self.to_sign.clone()
    }

    /// Checks the 64-byte signatures, in the same order, and saves. Works once.
    pub fn finish(&self, store: &BoundStore, signatures: Vec<Vec<u8>>) -> Result<(), BoundError> {
        let signatures = signatures.into_iter().map(|signature| signature.try_into().map(Signature).map_err(|_| BoundError::Invalid));
        let signatures = signatures.collect::<Result<Vec<_>, _>>()?;
        let (keeper, parts) = self.rest.lock().unwrap_or_else(PoisonError::into_inner).take().ok_or(BoundError::Finished)?;
        let mut store = store.lock();
        let mut people = OwnPeople::load(&*store, keeper)?;
        people.approved(parts, &signatures, unix_now(), &mut rng())?;
        Ok(people.save(&mut *store, None, &mut rng())?)
    }
}

impl Identity {
    /// For looking at the list, without signing anything.
    pub(crate) fn reader(&self) -> Keeper {
        Keeper { me: self.me, log: self.log.clone(), secrets: self.secrets.clone(), sign: Arc::new(|_| None) }
    }

    pub(crate) fn keeper(&self, signer: Arc<dyn DeviceSigner>) -> Keeper {
        let sign = Arc::new(move |bytes: &[u8]| Some(Signature(signer.sign(bytes.into())?.try_into().ok()?)));
        Keeper { me: self.me, log: self.log.clone(), secrets: self.secrets.clone(), sign }
    }
}

/// Loads the list, brought up to date as far as this device can.
pub(crate) fn renewed(store: &BoundStore, keeper: &Keeper) -> Result<OwnPeople, BoundError> {
    match change(store, keeper.clone(), |_| Ok(())) {
        // A device with a limit, or one whose key is locked away, still shows what it has.
        Err(BoundError::Invalid) => Ok(OwnPeople::load(&*store.lock(), keeper.clone())?),
        result => result,
    }
}

/// Loads the list, brings it up to date, changes it and saves it if that made a difference.
pub(crate) fn change(store: &BoundStore, keeper: Keeper, act: impl Fn(&mut OwnPeople) -> Result<(), Refused>) -> Result<OwnPeople, BoundError> {
    let mut store = store.lock();
    for _ in 0..TRIES {
        let mut people = OwnPeople::load(&*store, keeper.clone())?;
        let before = (people.everybody().clone(), people.check());
        people.renew(unix_now(), &mut rng())?;
        act(&mut people)?;
        if (people.everybody(), people.check()) == (&before.0, before.1) {
            return Ok(people);
        }
        match people.save(&mut *store, None, &mut rng()) {
            Err(bound_client::StoreError::Changed) => continue,
            result => return Ok(result.map(|()| people)?),
        }
    }
    Err(BoundError::Changed)
}

fn describe(id: &EntryHash, standing: &Standing, known: &KnownPerson, needs_approval: bool, notes: &[LastNote]) -> PersonInfo {
    let details = known.details.content();
    let log = known.log.logs().first();
    let now_called = newest(notes).map(|note| &note.name).filter(|name| name.shown() != details.name.shown());
    let changes = log.into_iter().flat_map(|log| log.entries().iter().skip(1)).filter_map(|entry| {
        let kind = match entry.content().change {
            Change::Enroll { .. } if entry.is_recovery_signed() => PersonDeviceChangeKind::AddedWithRecoveryKey,
            Change::Enroll { .. } => PersonDeviceChangeKind::Added,
            Change::Revoke { .. } => PersonDeviceChangeKind::Removed,
            Change::ReplaceRecoveryKey { .. } => PersonDeviceChangeKind::RecoveryKeyReplaced,
            _ => return None,
        };
        Some(PersonDeviceChange { kind, time: entry.content().claimed_time })
    });
    PersonInfo {
        id: id.0.into(),
        name: details.own_name_for_them.as_ref().unwrap_or(&details.name).shown(),
        their_name: details.name.shown(),
        new_name: now_called.map(DeviceName::shown),
        status: match status(&known.log) {
            PersonStatus::Ready if needs_approval => PersonStatus::NeedsApproval,
            status => status,
        },
        added: standing.time,
        last_contact: notes.iter().map(|note| note.read_at).max(),
        relay: details.their_drop.relay.as_deref().filter(|relay| bound_client::is_relay_address(relay)).map(shown),
        devices: log.map_or(0, |log| crate::number(log.devices().filter(|(_, record)| record.active).count())),
        changes: changes.collect(),
    }
}

fn status(log: &Histories) -> PersonStatus {
    let [one, other] = log.logs() else { return PersonStatus::Ready };
    let shared = one.shared_with(other);
    let is_final = [one, other].iter().all(|log| log.entries().get(shared).is_some_and(|entry| entry.is_recovery_signed()));
    if is_final { PersonStatus::ChangedForGood } else { PersonStatus::ChangedTwice }
}

fn newest(notes: &[LastNote]) -> Option<&LastNote> {
    notes.iter().max_by_key(|note| note.time)
}

pub(crate) fn read_id(person: Vec<u8>) -> Result<EntryHash, BoundError> {
    person.try_into().map(EntryHash).map_err(|_| BoundError::Invalid)
}
