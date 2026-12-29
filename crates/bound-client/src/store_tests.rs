//! What every [`IdentityStore`], [`ContactStore`] and [`ConflictStore`] must do, whatever it keeps its data in.
#![allow(clippy::unwrap_used, clippy::missing_panics_doc)]

use alloc::{collections::BTreeMap, vec, vec::Vec};

use bound_domain::{DeviceId, EntryHash, Problem, TransferId, TransferState};

use crate::{
    AtRelay, ConflictStore, Contact, ContactStore, Direction, IdentityStore, Prekey, PrekeyBatch, PrekeyStore, PrekeysLeft, SavedLog, StoreError,
    Transfer, TransferStore,
};

/// Keeps data only as long as the program runs.
#[derive(Default)]
pub struct MemoryStore(Option<SavedLog>, BTreeMap<DeviceId, Contact>, Option<Vec<u8>>, BTreeMap<DeviceId, KeptPrekeys>, Vec<KeptTransfer>);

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
        Ok(PrekeysLeft { one_time: kept.map_or(0, |kept| kept.0.len() as u64), fallback: kept.and_then(|kept| kept.1).map(|(time, _)| time) })
    }

    fn keep_prekeys(&mut self, device: DeviceId, batch: &PrekeyBatch) -> Result<(), StoreError> {
        let kept = self.3.entry(device).or_default();
        let Some(first) = batch.prekeys.first().filter(|first| !kept.2.contains(first)) else { return Ok(()) };
        kept.2.push(*first);
        if batch.is_fallback {
            kept.1 = batch.prekeys.first().map(|prekey| (batch.time, *prekey));
        } else {
            kept.0.extend(batch.prekeys.iter().map(|prekey| (batch.time, *prekey)));
        }
        Ok(())
    }

    fn take_prekey(&mut self, device: DeviceId, oldest: u64) -> Result<Option<Prekey>, StoreError> {
        let Some((one_time, fallback, _)) = self.3.get_mut(&device) else { return Ok(None) };
        one_time.retain(|(time, _)| *time >= oldest);
        Ok(if one_time.is_empty() { fallback.map(|(_, prekey)| prekey) } else { Some(one_time.remove(0).1) })
    }
}

/// A log for tests. Stores don't look inside, so it needn't be real.
pub fn sample(n: u8) -> SavedLog {
    SavedLog { head: EntryHash([n; 32]), bytes: vec![n; 1000] }
}

/// Runs every check on prekeys, on an empty store. Needs five different prekeys.
pub fn check_prekeys(store: &mut impl PrekeyStore, prekeys: &[Prekey; 5]) {
    let (device, other) = (DeviceId([1; 32]), DeviceId([2; 32]));
    let [one, two, three, old, new] = *prekeys;
    let batch = |time, is_fallback, prekeys| PrekeyBatch { time, is_fallback, prekeys };
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 0, fallback: None }));
    assert_eq!(store.take_prekey(device, 0), Ok(None));
    store.keep_prekeys(device, &batch(10, false, vec![one, two])).unwrap();
    store.keep_prekeys(device, &batch(10, true, vec![old])).unwrap();
    store.keep_prekeys(other, &batch(10, false, vec![three])).unwrap();
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 2, fallback: Some(10) }));
    let mut taken = [store.take_prekey(device, 0).unwrap().unwrap(), store.take_prekey(device, 0).unwrap().unwrap()];
    taken.sort_by_key(|prekey| *prekey != one);
    assert_eq!(taken, [one, two], "each once");
    assert_eq!((store.take_prekey(device, 0), store.take_prekey(device, 0)), (Ok(Some(old)), Ok(Some(old))));
    store.keep_prekeys(device, &batch(20, true, vec![new])).unwrap();
    assert_eq!(store.prekeys_left(device), Ok(PrekeysLeft { one_time: 0, fallback: Some(20) }));
    assert_eq!(store.take_prekey(device, 0), Ok(Some(new)));
    assert_eq!((store.take_prekey(other, 0), store.take_prekey(other, 0)), (Ok(Some(three)), Ok(None)));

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
        other: DeviceId([2; 32]),
        name: "Ünï.HEIC".into(),
        media_type: "image/heic".into(),
        size: u64::from(n) << 40,
        created_at,
        expires_at: 900,
        state: Waiting,
        at_relay: AtRelay::Nothing,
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

    // A receipt can come after the end.
    store.move_transfer(Sending, one.id, Waiting, Expired, None).unwrap();
    assert_eq!((store.offer(Sending, one.id), store.receipt(Sending, one.id)), (Ok(Some(vec![7, 8])), Ok(None)));
    store.move_transfer(Sending, one.id, Expired, Delivered, Some(&[6])).unwrap();

    store.forget_transfer(Sending, one.id).unwrap();
    store.forget_transfer(Sending, three.id).unwrap();
    assert_eq!(store.transfer(Sending, one.id), Ok(None));
    assert_eq!(store.transfer(Sending, three.id), Ok(Some(three.clone())), "it isn't over");
    store.move_transfer(Sending, three.id, Waiting, Declined, None).unwrap();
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
