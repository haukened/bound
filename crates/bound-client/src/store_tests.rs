//! What every [`IdentityStore`] must do, whatever it keeps its data in.
#![allow(clippy::unwrap_used, clippy::missing_panics_doc)]

use alloc::vec;

use bound_domain::EntryHash;

use crate::{IdentityStore, SavedLog, StoreError};

/// Keeps data only as long as the program runs.
#[derive(Default)]
pub struct MemoryStore(Option<SavedLog>);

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

/// A log for tests. Stores don't look inside, so it needn't be real.
pub fn sample(n: u8) -> SavedLog {
    SavedLog { head: EntryHash([n; 32]), bytes: vec![n; 1000] }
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
