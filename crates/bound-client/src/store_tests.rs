//! What every [`IdentityStore`], [`PeopleStore`] and the others must do, whatever it keeps its data in.
#![allow(clippy::unwrap_used, clippy::missing_panics_doc)]

use alloc::{collections::BTreeMap, vec, vec::Vec};

use bound_domain::{DeviceId, DeviceName, DropId, EntryHash, Number, PrekeyId, Problem, TransferId, TransferState};

use crate::{
    AtRelay, ConflictStore, Contact, ContactStore, Direction, DropAtRelay, Fate, IdentityStore, LastNote, ListAtRelay, LogHead, NoteSlot, Other,
    PeopleCheck, PeopleStore, PersonChange, Prekey, PrekeyBatch, PrekeyStore, PrekeysLeft, RemovalStore, Removals, SavedLog, SavedPeople,
    SealedPrekey, SentTo, Settled, StoreError, Transfer, TransferStore,
};

/// Keeps data only as long as the program runs.
#[derive(Clone, Default)]
pub struct MemoryStore(
    Option<SavedLog>,
    BTreeMap<DeviceId, Contact>,
    Option<Vec<u8>>,
    BTreeMap<DeviceId, KeptPrekeys>,
    Vec<KeptTransfer>,
    KeptPeople,
    KeptAtRelay,
    BTreeMap<EntryHash, u64>,
);

#[derive(Clone, Default)]
struct KeptPeople {
    list: Option<(u64, SavedPeople)>,
    notes: BTreeMap<(EntryHash, DeviceId), LastNote>,
    sent: BTreeMap<EntryHash, u64>,
    prekeys: Vec<(EntryHash, SealedPrekey)>,
    known_removals: BTreeMap<DeviceId, Removals>,
}

#[derive(Clone, Default)]
struct KeptAtRelay {
    drops: BTreeMap<DropId, DropAtRelay>,
    list: Option<ListAtRelay>,
    read_at: Option<u64>,
    sent_to: BTreeMap<TransferId, SentTo>,
    settled: BTreeMap<TransferId, Settled>,
}

/// A transfer, its offer and its receipt.
type KeptTransfer = (Transfer, Option<Vec<u8>>, Option<Vec<u8>>);

/// One-time prekeys, then the fallback and when it was made, then the first of each batch so far.
type KeptPrekeys = (Vec<(u64, Prekey)>, Option<(u64, Prekey)>, Vec<Prekey>);

impl IdentityStore for MemoryStore {
    fn load(&self) -> Result<Option<SavedLog>, StoreError> {
        Ok(self.0.clone())
    }

    fn save(&mut self, expected: Option<EntryHash>, log: SavedLog) -> Result<(), StoreError> {
        if self.0.as_ref().map(|saved| saved.head) != expected {
            return Err(StoreError::Changed);
        }
        self.0 = Some(log);
        Ok(())
    }
}

impl ContactStore for MemoryStore {
    fn contacts(&self) -> Result<Vec<(DeviceId, Contact)>, StoreError> {
        Ok(self.1.iter().map(|(device, contact)| (*device, *contact)).collect())
    }

    fn note_contact(&mut self, device: DeviceId, contact: Contact) -> Result<(), StoreError> {
        let head = contact.head.or(self.1.get(&device).and_then(|before| before.head));
        self.1.insert(device, Contact { head, ..contact });
        Ok(())
    }
}

impl RemovalStore for MemoryStore {
    fn removals_learned(&self) -> Result<Vec<(EntryHash, u64)>, StoreError> {
        Ok(self.7.iter().map(|(removal, time)| (*removal, *time)).collect())
    }

    fn note_removals_learned(&mut self, removals: &[(EntryHash, u64)]) -> Result<(), StoreError> {
        for (removal, time) in removals {
            let known = self.7.entry(*removal).or_insert(*time);
            *known = (*known).min(*time);
        }
        Ok(())
    }
}

impl ConflictStore for MemoryStore {
    fn conflicting(&self) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.2.clone())
    }

    fn note_conflicting(&mut self, log: Vec<u8>) -> Result<(), StoreError> {
        self.2 = Some(log);
        Ok(())
    }
}

impl PrekeyStore for MemoryStore {
    fn prekeys_left(&self, device: DeviceId) -> Result<PrekeysLeft, StoreError> {
        let kept = self.3.get(&device);
        Ok(PrekeysLeft { one_time: kept.map_or(0, |kept| kept.0.len() as u64), fallback: kept.and_then(|kept| kept.1.clone()).map(|(time, _)| time) })
    }

    fn keep_prekeys(&mut self, device: DeviceId, batch: &PrekeyBatch) -> Result<(), StoreError> {
        let kept = self.3.entry(device).or_default();
        let Some(first) = batch.prekeys.first().filter(|first| !kept.2.contains(first)) else { return Ok(()) };
        kept.2.push(first.clone());
        if batch.is_fallback {
            kept.1 = batch.prekeys.first().map(|prekey| (batch.time, prekey.clone()));
        } else {
            kept.0.extend(batch.prekeys.iter().map(|prekey| (batch.time, prekey.clone())));
        }
        Ok(())
    }

    fn take_prekey(&mut self, device: DeviceId, oldest: u64) -> Result<Option<Prekey>, StoreError> {
        let Some((one_time, fallback, _)) = self.3.get_mut(&device) else { return Ok(None) };
        one_time.retain(|(time, _)| *time >= oldest);
        Ok(if one_time.is_empty() { fallback.clone().map(|(_, prekey)| prekey) } else { Some(one_time.remove(0).1) })
    }
}

impl PeopleStore for MemoryStore {
    fn people(&self) -> Result<Option<(u64, SavedPeople)>, StoreError> {
        Ok(self.5.list.clone())
    }

    fn people_version(&self) -> Result<Option<u64>, StoreError> {
        Ok(self.5.list.as_ref().map(|(version, _)| *version))
    }

    fn save_people(
        &mut self,
        expected: Option<u64>,
        people: &SavedPeople,
        removed: &[EntryHash],
        change: Option<&PersonChange>,
    ) -> Result<u64, StoreError> {
        if self.5.list.as_ref().map(|(version, _)| *version) != expected {
            return Err(StoreError::Changed);
        }
        if let Some(PersonChange { person, heard, sent, own_prekeys }) = change {
            if let Some((note, prekeys)) = heard {
                prekeys.iter().try_for_each(|batch| self.keep_prekeys(note.device, batch))?;
                self.5.notes.insert((*person, note.device), note.clone());
            }
            let before = self.5.sent.entry(*person).or_default();
            *before = (*before).max(*sent);
            self.5.prekeys.extend(own_prekeys.iter().map(|prekey| (*person, prekey.clone())));
        }
        self.3.retain(|device, _| !removed.iter().any(|person| self.5.notes.contains_key(&(*person, *device))));
        self.5.notes.retain(|(person, _), _| !removed.contains(person));
        self.5.prekeys.retain(|(person, _)| !removed.contains(person));
        self.6.drops.retain(|_, drop| drop.is_own || !removed.contains(&drop.person));
        let version = expected.unwrap_or_default() + 1;
        self.5.list = Some((version, people.clone()));
        Ok(version)
    }

    fn last_notes(&self, person: EntryHash) -> Result<Vec<LastNote>, StoreError> {
        Ok(self.5.notes.iter().filter(|((other, _), _)| *other == person).map(|(_, note)| note.clone()).collect())
    }

    fn notes_sent(&self) -> Result<Vec<(EntryHash, u64)>, StoreError> {
        Ok(self.5.sent.iter().map(|(person, sent)| (*person, *sent)).collect())
    }

    fn person_prekey(&self, person: EntryHash, id: PrekeyId) -> Result<Option<SealedPrekey>, StoreError> {
        Ok(self.5.prekeys.iter().find(|(other, prekey)| *other == person && prekey.id == id).map(|(_, prekey)| prekey.clone()))
    }

    fn person_prekeys(&self, person: EntryHash) -> Result<Vec<SealedPrekey>, StoreError> {
        Ok(self.5.prekeys.iter().filter(|(other, _)| *other == person).map(|(_, prekey)| prekey.clone()).collect())
    }

    fn destroy_person_prekey(&mut self, person: EntryHash, id: PrekeyId) -> Result<(), StoreError> {
        self.5.prekeys.retain(|(other, prekey)| *other != person || prekey.id != id || prekey.sender.is_none());
        Ok(())
    }

    fn destroy_old_person_prekeys(&mut self, one_time: u64, replaced: u64) -> Result<(), StoreError> {
        let all = self.5.prekeys.clone();
        let is_replaced = |person: &EntryHash, old: &SealedPrekey| {
            all.iter().any(|(other, new)| other == person && new.sender.is_none() && new.time > old.time && new.time < replaced)
        };
        self.5.prekeys.retain(|(person, prekey)| if prekey.sender.is_some() { prekey.time >= one_time } else { !is_replaced(person, prekey) });
        Ok(())
    }

    fn drops_at_relays(&self) -> Result<Vec<DropAtRelay>, StoreError> {
        Ok(self.6.drops.values().cloned().collect())
    }

    fn note_drop(&mut self, drop: &DropAtRelay) -> Result<(), StoreError> {
        self.6.drops.insert(drop.drop, drop.clone());
        Ok(())
    }

    fn forget_drop(&mut self, drop: DropId) -> Result<(), StoreError> {
        self.6.drops.remove(&drop);
        Ok(())
    }

    fn list_at_relay(&self) -> Result<Option<ListAtRelay>, StoreError> {
        Ok(self.6.list)
    }

    fn note_list_at_relay(&mut self, list: &ListAtRelay) -> Result<(), StoreError> {
        self.6.list = Some(*list);
        Ok(())
    }

    fn people_read_at(&self) -> Result<Option<u64>, StoreError> {
        Ok(self.6.read_at)
    }

    fn note_people_read(&mut self, time: u64) -> Result<(), StoreError> {
        self.6.read_at = Some(time);
        Ok(())
    }

    fn known_removals(&self) -> Result<Vec<(DeviceId, Removals)>, StoreError> {
        Ok(self.5.known_removals.iter().map(|(device, removals)| (*device, removals.clone())).collect())
    }

    fn note_known_removals(&mut self, device: DeviceId, removals: &Removals) -> Result<(), StoreError> {
        self.5.known_removals.insert(device, removals.clone());
        Ok(())
    }
}

/// Runs every check on people, on an empty store. Needs a prekey.
pub fn check_people(store: &mut (impl PeopleStore + PrekeyStore), prekey: Prekey) {
    let check = |n| match n % 3 {
        0 => PeopleCheck::Done,
        1 => PeopleCheck::Due,
        _ => PeopleCheck::Open,
    };
    let list = |n: u8| SavedPeople { secret: n.into(), sealed: vec![n; 70_000], check: check(n) };
    let (sam, kim, phone, mac) = (EntryHash([1; 32]), EntryHash([2; 32]), DeviceId([3; 32]), DeviceId([4; 32]));
    assert_eq!((store.people(), store.notes_sent(), store.known_removals()), (Ok(None), Ok(vec![]), Ok(vec![])));
    assert_eq!(store.save_people(Some(1), &list(1), &[], None), Err(StoreError::Changed), "nothing saved yet");
    let first = store.save_people(None, &list(1), &[], None).unwrap();
    assert_eq!(store.people(), Ok(Some((first, list(1)))));

    let note = |device, number, text: &str| LastNote {
        device,
        number,
        time: 100,
        read_at: 200,
        name: DeviceName::new(text).unwrap(),
        seen_log: LogHead { sequence: 5, hash: EntryHash([6; 32]) },
        seen_nearby: Number::new(number << 32 | 1).filter(|_| number > 1),
    };
    let own = |n: u8, sender| SealedPrekey { id: PrekeyId([n; 16]), sender, time: 300, secret: 1, sealed: vec![n; 60] };
    let change = |person, note, sent, own_prekeys| PersonChange {
        person,
        heard: Some((note, Some(PrekeyBatch { time: 100, is_fallback: false, prekeys: vec![prekey.clone()] }))),
        sent,
        own_prekeys,
    };
    // Any number that somebody else sends has to come back as it was.
    let sams = change(sam, note(mac, u64::MAX, "Sam"), 1, vec![own(1, Some(mac)), own(2, None)]);
    assert_eq!(store.save_people(None, &list(2), &[], Some(&sams)), Err(StoreError::Changed), "somebody saved before");
    assert_eq!((store.last_notes(sam), store.notes_sent(), store.person_prekey(sam, own(1, None).id)), (Ok(vec![]), Ok(vec![]), Ok(None)));
    assert_eq!(store.prekeys_left(mac).unwrap().one_time, 0);
    let second = store.save_people(Some(first), &list(2), &[], Some(&sams)).unwrap();
    assert_eq!(store.save_people(Some(first), &list(3), &[], None), Err(StoreError::Changed), "from an older copy");
    assert_eq!((store.people(), store.people_version()), (Ok(Some((second, list(2)))), Ok(Some(second))));
    assert_eq!(store.prekeys_left(mac).unwrap().one_time, 1);

    let third = store.save_people(Some(second), &list(3), &[], Some(&change(sam, note(phone, 2, "Samuel"), 2, vec![own(3, Some(phone))]))).unwrap();
    let fourth = store.save_people(Some(third), &list(4), &[], Some(&change(kim, note(DeviceId([9; 32]), 1, "Kim"), 7, vec![own(1, None)]))).unwrap();
    assert_eq!(store.last_notes(sam), Ok(vec![note(phone, 2, "Samuel"), note(mac, u64::MAX, "Sam")]));
    assert_eq!(store.notes_sent(), Ok(vec![(sam, 2), (kim, 7)]));
    assert_eq!(store.person_prekey(sam, own(1, None).id), Ok(Some(own(1, Some(mac)))));
    assert_eq!(store.person_prekey(kim, own(1, None).id), Ok(Some(own(1, None))));
    assert_eq!(store.person_prekey(kim, own(2, None).id), Ok(None), "another person's");

    // A note that only goes out leaves what was heard alone.
    let made = |n, sender, time| SealedPrekey { time, ..own(n, sender) };
    let only_sent = PersonChange { person: sam, heard: None, sent: 3, own_prekeys: vec![made(4, Some(phone), 500), made(5, None, 600)] };
    let fourth = store.save_people(Some(fourth), &list(4), &[], Some(&only_sent)).unwrap();
    assert_eq!((store.last_notes(sam).unwrap().len(), store.notes_sent()), (2, Ok(vec![(sam, 3), (kim, 7)])));
    let left = |store: &mut dyn PeopleStore| {
        let mut left: Vec<_> = store.person_prekeys(sam).unwrap().iter().map(|prekey| prekey.id.0[0]).collect();
        left.sort_unstable();
        left
    };
    assert_eq!(left(store), [1, 2, 3, 4, 5]);
    store.destroy_person_prekey(sam, own(1, None).id).unwrap();
    store.destroy_person_prekey(sam, own(2, None).id).unwrap();
    assert_eq!(left(store), [2, 3, 4, 5], "a fallback stays");
    store.destroy_old_person_prekeys(300, 600).unwrap();
    assert_eq!(left(store), [2, 3, 4, 5]);
    store.destroy_old_person_prekeys(301, 601).unwrap();
    assert_eq!(left(store), [4, 5]);
    assert_eq!(store.person_prekeys(kim).unwrap().len(), 1, "nothing replaced it");

    let at_relay = |n: u8, person, is_own| DropAtRelay {
        drop: DropId([n; 32]),
        person,
        is_own,
        relay: [8; 32],
        slot: NoteSlot([n; 16]),
        said: is_own.then_some([9; 32]),
        read: u64::MAX,
        time: 700,
        is_gone: false,
    };
    assert_eq!((store.drops_at_relays(), store.list_at_relay(), store.people_read_at()), (Ok(vec![]), Ok(None), Ok(None)));
    let gone = DropAtRelay { is_gone: true, said: None, read: 0, time: 800, ..at_relay(3, kim, false) };
    for drop in [&at_relay(3, kim, false), &at_relay(2, sam, true), &at_relay(1, sam, false), &gone] {
        store.note_drop(drop).unwrap();
    }
    assert_eq!(store.drops_at_relays(), Ok(vec![at_relay(1, sam, false), at_relay(2, sam, true), gone.clone()]));
    for (hash, time) in [(1, 900), (2, 901)] {
        let list = ListAtRelay { hash: [hash; 32], digest: [3; 32] };
        store.note_list_at_relay(&list).unwrap();
        assert_eq!(store.people_read_at(), Ok((hash > 1).then_some(900)), "one says nothing about the other");
        store.note_people_read(time).unwrap();
        assert_eq!((store.list_at_relay(), store.people_read_at()), (Ok(Some(list)), Ok(Some(time))));
    }

    // Whoever is removed leaves nothing but the number of the last note, and what's to be deleted at the relay.
    let fifth = store.save_people(Some(fourth), &list(5), &[sam], None).unwrap();
    assert_eq!((store.last_notes(sam), store.person_prekeys(sam)), (Ok(vec![]), Ok(vec![])));
    assert_eq!(store.prekeys_left(mac).unwrap().one_time, 0);
    assert_eq!(store.last_notes(kim).unwrap().len(), 1);
    assert_eq!(store.drops_at_relays(), Ok(vec![at_relay(2, sam, true), gone.clone()]));
    store.forget_drop(DropId([2; 32])).unwrap();
    assert_eq!(store.drops_at_relays(), Ok(vec![gone]));
    assert_eq!(store.notes_sent(), Ok(vec![(sam, 3), (kim, 7)]));
    assert_eq!(store.people(), Ok(Some((fifth, list(5)))));

    let number = |n| Number::new(n).unwrap();
    store.note_known_removals(mac, &vec![(sam, number(1)), (kim, number(2))]).unwrap();
    store.note_known_removals(phone, &vec![]).unwrap();
    store.note_known_removals(mac, &vec![(sam, number(3))]).unwrap();
    assert_eq!(store.known_removals(), Ok(vec![(phone, vec![]), (mac, vec![(sam, number(3))])]));
}

/// A log for tests. Stores don't look inside, so it needn't be real.
pub fn sample(n: u8) -> SavedLog {
    SavedLog { head: EntryHash([n; 32]), bytes: vec![n; 1000] }
}

/// Runs every check on prekeys, on an empty store. Needs five different prekeys.
pub fn check_prekeys(store: &mut impl PrekeyStore, prekeys: &[Prekey; 5]) {
    let (device, other) = (DeviceId([1; 32]), DeviceId([2; 32]));
    let [one, two, three, old, new] = prekeys.clone();
    let batch = |time, is_fallback, prekeys| PrekeyBatch { time, is_fallback, prekeys };
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 0, fallback: None }));
    assert_eq!(store.take_prekey(device, 0), Ok(None));
    store.keep_prekeys(device, &batch(10, false, vec![one.clone(), two.clone()])).unwrap();
    store.keep_prekeys(device, &batch(10, true, vec![old.clone()])).unwrap();
    store.keep_prekeys(other, &batch(10, false, vec![three.clone()])).unwrap();
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 2, fallback: Some(10) }));
    let mut taken = [store.take_prekey(device, 0).unwrap().unwrap(), store.take_prekey(device, 0).unwrap().unwrap()];
    taken.sort_by_key(|prekey| *prekey != one);
    assert_eq!(taken, [one.clone(), two.clone()], "each once");
    assert_eq!((store.take_prekey(device, 0), store.take_prekey(device, 0)), (Ok(Some(old.clone())), Ok(Some(old.clone()))));
    store.keep_prekeys(device, &batch(20, true, vec![new.clone()])).unwrap();
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 0, fallback: Some(20) }));
    assert_eq!(store.take_prekey(device, 0), Ok(Some(new.clone())));
    assert_eq!((store.take_prekey(other, 0), store.take_prekey(other, 0)), (Ok(Some(three.clone())), Ok(None)));

    // Used once is used, even if the batch comes again.
    store.keep_prekeys(device, &batch(10, false, vec![one, two])).unwrap();
    store.keep_prekeys(device, &batch(10, true, vec![old])).unwrap();
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 0, fallback: Some(20) }));
    store.keep_prekeys(device, &batch(5, false, vec![three])).unwrap();
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 1, fallback: Some(20) }));
    // Old ones are dropped, except for the fallback.
    assert_eq!(store.take_prekey(device, 6), Ok(Some(new)));
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 0, fallback: Some(20) }));
}

/// Encrypts and decrypts a file with this size and hash.
pub fn sealing(size: u64, hash: [u8; 32]) -> (crate::Sealing, crate::Unsealing) {
    crate::Sealing::for_tests(size, hash).unwrap()
}

impl MemoryStore {
    fn find(&self, direction: Direction, id: TransferId) -> Option<&KeptTransfer> {
        self.4.iter().find(|(transfer, ..)| (transfer.direction, transfer.id) == (direction, id))
    }
}

impl TransferStore for MemoryStore {
    fn transfers(&self) -> Result<Vec<Transfer>, StoreError> {
        let mut all: Vec<_> = self.4.iter().rev().map(|(transfer, ..)| transfer.clone()).collect();
        all.sort_by_key(|transfer| core::cmp::Reverse(transfer.created_at));
        Ok(all)
    }
    fn transfer(&self, direction: Direction, id: TransferId) -> Result<Option<Transfer>, StoreError> {
        Ok(self.find(direction, id).map(|(transfer, ..)| transfer.clone()))
    }
    fn add_transfer(&mut self, transfer: &Transfer, offer: &[u8]) -> Result<(), StoreError> {
        if self.find(transfer.direction, transfer.id).is_some() {
            return Err(StoreError::Changed);
        }
        self.4.push((transfer.clone(), Some(offer.into()), None));
        Ok(())
    }
    fn offer(&self, direction: Direction, id: TransferId) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.find(direction, id).and_then(|(_, offer, _)| offer.clone()))
    }
    fn receipt(&self, direction: Direction, id: TransferId) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.find(direction, id).and_then(|(.., receipt)| receipt.clone()))
    }
    fn move_transfer(
        &mut self,
        direction: Direction,
        id: TransferId,
        from: TransferState,
        to: TransferState,
        receipt: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        let found = self.4.iter_mut().find(|(transfer, ..)| (transfer.direction, transfer.id, transfer.state) == (direction, id, from));
        let (transfer, _, kept) = found.filter(|_| from.can_become(to)).ok_or(StoreError::Changed)?;
        transfer.state = to;
        *kept = receipt.map(Vec::from).or(kept.take());
        Ok(())
    }
    fn note_at_relay(&mut self, direction: Direction, id: TransferId, at_relay: AtRelay) -> Result<(), StoreError> {
        for (transfer, ..) in &mut self.4 {
            if (transfer.direction, transfer.id) == (direction, id) {
                transfer.at_relay = at_relay;
            }
        }
        Ok(())
    }
    fn note_taken(&mut self, id: TransferId, is_taken: bool) -> Result<(), StoreError> {
        for (transfer, ..) in &mut self.4 {
            if (transfer.direction, transfer.id) == (Direction::Receiving, id) {
                transfer.is_taken = is_taken;
            }
        }
        Ok(())
    }
    fn note_sent_to(&mut self, id: TransferId, to: &SentTo) -> Result<(), StoreError> {
        self.6.sent_to.insert(id, to.clone());
        Ok(())
    }
    fn sent_to(&self, id: TransferId) -> Result<Option<SentTo>, StoreError> {
        Ok(self.6.sent_to.get(&id).cloned())
    }
    fn note_settled(&mut self, settled: &Settled) -> Result<(), StoreError> {
        self.6.settled.insert(settled.transfer, *settled);
        Ok(())
    }
    fn settled(&self) -> Result<Vec<Settled>, StoreError> {
        Ok(self.6.settled.values().copied().collect())
    }
    fn drop_offer(&mut self, direction: Direction, id: TransferId) -> Result<(), StoreError> {
        for (transfer, offer, _) in &mut self.4 {
            if (transfer.direction, transfer.id) == (direction, id) && transfer.state.is_over() {
                *offer = None;
            }
        }
        Ok(())
    }
    fn forget_transfer(&mut self, direction: Direction, id: TransferId) -> Result<(), StoreError> {
        self.4.retain(|(transfer, ..)| (transfer.direction, transfer.id) != (direction, id) || !transfer.state.is_over());
        if self.find(direction, id).is_none() {
            match direction {
                Direction::Sending => drop(self.6.sent_to.remove(&id)),
                Direction::Receiving => drop(self.6.settled.remove(&id)),
            }
        }
        Ok(())
    }
}

/// Runs every check on transfers, on an empty store.
pub fn check_transfers(store: &mut impl TransferStore) {
    use Direction::{Receiving, Sending};
    use TransferState::{Accepted, Declined, Delivered, Expired, Failed, Waiting};
    let make = |n: u8, direction, created_at| Transfer {
        id: TransferId([n; 16]),
        direction,
        other: match (n, direction) {
            (1, Sending) => Other::Device(DeviceId([2; 32])),
            (_, Sending) => Other::Person { person: EntryHash([2; 32]), device: None },
            (_, Receiving) => Other::Person { person: EntryHash([2; 32]), device: Some(DeviceId([3; 32])) },
        },
        name: "Ünï.HEIC".into(),
        media_type: "image/heic".into(),
        size: u64::from(n) << 40,
        created_at,
        expires_at: 900,
        state: Waiting,
        at_relay: AtRelay::Nothing,
        is_taken: false,
    };
    let (one, two, three) = (make(1, Sending, 100), make(1, Receiving, 300), make(3, Sending, 200));
    assert_eq!(store.transfers(), Ok(vec![]));
    for transfer in [&one, &two, &three] {
        store.add_transfer(transfer, &[7, 8]).unwrap();
        assert_eq!(store.add_transfer(transfer, &[9]), Err(StoreError::Changed));
    }
    assert_eq!(store.transfers(), Ok(vec![two.clone(), three.clone(), one.clone()]), "newest first");
    assert_eq!(store.transfer(Receiving, two.id), Ok(Some(two.clone())));
    assert_eq!((store.transfer(Receiving, three.id), store.offer(Receiving, three.id)), (Ok(None), Ok(None)));

    // Only from the state it's in, and only where the rules allow.
    assert_eq!(store.move_transfer(Receiving, two.id, Accepted, Delivered, None), Err(StoreError::Changed));
    for state in [Accepted, Failed(Problem::NoSpace), Accepted, Failed(Problem::Damaged), Waiting, Failed(Problem::CannotOpen), Accepted] {
        let before = store.transfer(Receiving, two.id).unwrap().unwrap().state;
        store.move_transfer(Receiving, two.id, before, state, None).unwrap();
        assert_eq!(store.transfer(Receiving, two.id).unwrap().unwrap().state, state);
        assert_eq!(store.offer(Receiving, two.id), Ok(Some(vec![7, 8])));
    }
    store.move_transfer(Receiving, two.id, Accepted, Delivered, Some(&[5])).unwrap();
    assert_eq!((store.offer(Receiving, two.id), store.receipt(Receiving, two.id)), (Ok(Some(vec![7, 8])), Ok(Some(vec![5]))));
    store.drop_offer(Receiving, two.id).unwrap();
    store.drop_offer(Sending, three.id).unwrap();
    assert_eq!((store.offer(Receiving, two.id), store.offer(Sending, three.id)), (Ok(None), Ok(Some(vec![7, 8]))), "one isn't over");
    assert_eq!(store.move_transfer(Receiving, two.id, Delivered, Declined, None), Err(StoreError::Changed));
    assert_eq!(store.transfer(Sending, one.id).unwrap().unwrap().state, Waiting, "the other direction is another transfer");

    for at_relay in [AtRelay::Something, AtRelay::Everything, AtRelay::Over, AtRelay::Nothing, AtRelay::Everything] {
        store.note_at_relay(Sending, one.id, at_relay).unwrap();
        assert_eq!(store.transfer(Sending, one.id).unwrap().unwrap().at_relay, at_relay);
    }
    assert_eq!(store.transfer(Receiving, two.id).unwrap().unwrap().at_relay, AtRelay::Nothing);

    for is_taken in [true, false, true] {
        store.note_taken(two.id, is_taken).unwrap();
        assert_eq!(store.transfer(Receiving, two.id).unwrap().unwrap().is_taken, is_taken);
    }
    assert!(!store.transfer(Sending, one.id).unwrap().unwrap().is_taken);

    let sent_to = |n: u8| SentTo { secret: 2, sealed: vec![n; 90] };
    assert_eq!((store.sent_to(one.id), store.settled()), (Ok(None), Ok(vec![])));
    for (id, n) in [(one.id, 1), (one.id, 2), (three.id, 3)] {
        store.note_sent_to(id, &sent_to(n)).unwrap();
    }
    let settled = |fate| Settled { transfer: two.id, device: DeviceId([5; 32]), fate };
    for fate in [Fate::Declined, Fate::Delivered] {
        store.note_settled(&settled(fate)).unwrap();
        assert_eq!(store.settled(), Ok(vec![settled(fate)]));
    }

    // A receipt can come after the end.
    store.move_transfer(Sending, one.id, Waiting, Expired, None).unwrap();
    assert_eq!((store.offer(Sending, one.id), store.receipt(Sending, one.id)), (Ok(Some(vec![7, 8])), Ok(None)));
    store.move_transfer(Sending, one.id, Expired, Delivered, Some(&[6])).unwrap();

    store.forget_transfer(Sending, one.id).unwrap();
    store.forget_transfer(Sending, three.id).unwrap();
    assert_eq!(store.transfer(Sending, one.id), Ok(None));
    assert_eq!((store.sent_to(one.id), store.sent_to(three.id)), (Ok(None), Ok(Some(sent_to(3)))));
    assert_eq!(store.settled().unwrap().len(), 1, "it's about the other direction");
    store.forget_transfer(Receiving, two.id).unwrap();
    assert_eq!(store.settled(), Ok(vec![]));
    assert_eq!(store.transfer(Sending, three.id), Ok(Some(three.clone())), "it isn't over");
    store.move_transfer(Sending, three.id, Waiting, Declined, None).unwrap();
    store.move_transfer(Sending, three.id, Declined, Delivered, None).unwrap();

    // For any of the owner's devices, in both directions.
    for (direction, device) in [(Sending, None), (Receiving, Some(DeviceId([4; 32])))] {
        let any = Transfer { other: Other::Any { device }, ..make(4, direction, 400) };
        store.add_transfer(&any, &[7]).unwrap();
        assert_eq!(store.transfer(direction, any.id), Ok(Some(any)));
    }
}

/// Runs every check on conflicts, on an empty store.
pub fn check_conflicts(store: &mut impl ConflictStore) {
    assert_eq!(store.conflicting(), Ok(None));
    store.note_conflicting(vec![1; 2000]).unwrap();
    store.note_conflicting(vec![2; 1000]).unwrap();
    assert_eq!(store.conflicting(), Ok(Some(vec![2; 1000])));
}

/// Runs every check on contacts, on an empty store.
pub fn check_contacts(store: &mut impl ContactStore) {
    let (one, two, head) = (DeviceId([1; 32]), DeviceId([2; 32]), EntryHash([9; 32]));
    assert_eq!(store.contacts(), Ok(vec![]));
    store.note_contact(two, Contact { time: 100, head: None }).unwrap();
    store.note_contact(one, Contact { time: 200, head: Some(head) }).unwrap();
    store.note_contact(one, Contact { time: 300, head: None }).unwrap();
    let mut found = store.contacts().unwrap();
    found.sort_by_key(|(device, _)| *device);
    assert_eq!(found, [(one, Contact { time: 300, head: Some(head) }), (two, Contact { time: 100, head: None })]);
}

/// Runs every check on when removals were learned of, on an empty store.
pub fn check_removals(store: &mut impl RemovalStore) {
    let (one, two) = (EntryHash([1; 32]), EntryHash([2; 32]));
    assert_eq!(store.removals_learned(), Ok(vec![]));
    store.note_removals_learned(&[(one, 200), (two, 300)]).unwrap();
    store.note_removals_learned(&[(one, 100), (two, 400)]).unwrap();
    let mut found = store.removals_learned().unwrap();
    found.sort();
    assert_eq!(found, [(one, 100), (two, 300)], "the earlier time stays");
}

/// Runs every check on an empty store.
pub fn check(store: &mut impl IdentityStore) {
    let (one, two) = (sample(1), sample(2));
    assert_eq!(store.load(), Ok(None));
    assert_eq!(store.save(Some(one.head), two.clone()), Err(StoreError::Changed), "nothing saved yet");
    assert_eq!(store.load(), Ok(None));

    assert_eq!(store.save(None, one.clone()), Ok(()));
    assert_eq!(store.load(), Ok(Some(one.clone())));
    assert_eq!(store.save(None, two.clone()), Err(StoreError::Changed), "already set up");
    assert_eq!(store.save(Some(two.head), two.clone()), Err(StoreError::Changed), "from an older copy");
    assert_eq!(store.load(), Ok(Some(one.clone())));

    assert_eq!(store.save(Some(one.head), two.clone()), Ok(()));
    assert_eq!(store.load(), Ok(Some(two)));
}
