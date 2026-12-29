//! What every [`IdentityStore`], [`ContactStore`] and [`ConflictStore`] must do, whatever it keeps its data in.
#![allow(clippy::unwrap_used, clippy::missing_panics_doc)]

use alloc::{collections::BTreeMap, vec, vec::Vec};

use bound_domain::{DeviceId, EntryHash};

use crate::{ConflictStore, Contact, ContactStore, IdentityStore, SavedLog, StoreError};

/// Keeps data only as long as the program runs.
#[derive(Default)]
pub struct MemoryStore(Option<SavedLog>, BTreeMap<DeviceId, Contact>, Option<Vec<u8>>);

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

/// A log for tests. Stores don't look inside, so it needn't be real.
pub fn sample(n: u8) -> SavedLog {
    SavedLog { head: EntryHash([n; 32]), bytes: vec![n; 1000] }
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
