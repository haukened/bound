//! Which device gets a file that several were offered: those of a person, or the owner's.
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use bound_domain::{DeviceId, TransferId};

/// How long a file stays with the device that took it once their connection is lost.
const HELD: Duration = Duration::from_secs(60);

/// The devices that accepted first. Only while the app runs, because so do the connections.
#[derive(Default)]
pub(crate) struct Given {
    holders: BTreeMap<TransferId, Holder>,
    changes: u64,
}

struct Holder {
    device: DeviceId,
    /// The number of the connection.
    connection: u64,
    lost: Option<Instant>,
}

impl Given {
    /// Gives the file to this device, unless another has it.
    pub fn give(&mut self, id: TransferId, device: DeviceId, connection: u64, now: Instant) -> bool {
        if self.is_with_another(id, device, now) {
            return false;
        }
        self.holders.insert(id, Holder { device, connection, lost: None });
        self.changes += 1;
        true
    }

    /// Whether another device has the file, or may still come back for it.
    pub fn is_with_another(&mut self, id: TransferId, device: DeviceId, now: Instant) -> bool {
        self.let_go(now);
        self.holders.get(&id).is_some_and(|holder| holder.device != device)
    }

    /// Whether a device has the file, or may still come back for it.
    pub fn is_given(&mut self, id: TransferId, now: Instant) -> bool {
        self.let_go(now);
        self.holders.contains_key(&id)
    }

    /// Which device has the file, if it's known.
    pub fn holder(&mut self, id: TransferId, now: Instant) -> Option<DeviceId> {
        self.let_go(now);
        self.holders.get(&id).filter(|holder| holder.connection != u64::MAX).map(|holder| holder.device)
    }

    /// The relay says that a device is getting the file there. Whoever that is, it isn't given to anybody
    /// for a while.
    pub fn hold(&mut self, id: TransferId, now: Instant) {
        self.holders.insert(id, Holder { device: DeviceId([0; 32]), connection: u64::MAX, lost: Some(now) });
        self.changes += 1;
    }

    /// The file is over, or the device that had it can't save it.
    pub fn release(&mut self, id: TransferId) {
        self.holders.remove(&id);
        self.changes += 1;
    }

    /// A connection ended.
    pub fn lost(&mut self, connection: u64, now: Instant) {
        for holder in self.holders.values_mut().filter(|holder| holder.connection == connection && holder.lost.is_none()) {
            holder.lost = Some(now);
        }
    }

    /// Goes up whenever a file came to a device or became free.
    pub fn changes(&mut self, now: Instant) -> u64 {
        self.let_go(now);
        self.changes
    }

    fn let_go(&mut self, now: Instant) {
        let before = self.holders.len();
        self.holders.retain(|_, holder| holder.lost.is_none_or(|lost| now.saturating_duration_since(lost) < HELD));
        self.changes += (before - self.holders.len()) as u64;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use bound_client::{AtRelay, Direction, Other, Transfer, TransferStore};
    use bound_domain::TransferState;

    use super::*;
    use crate::{BoundStore, Transfers};

    /// Two devices say yes, and the first has saved the file while the phone still looks at what the second said.
    #[test]
    fn a_file_that_is_over_goes_to_nobody() {
        let folder = std::env::temp_dir().join(format!("bound-ffi-given-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let store = BoundStore::open(folder.join("data").to_str().unwrap().into()).unwrap();
        let transfers = Transfers::new(store.clone(), folder.to_str().unwrap()).unwrap();
        let (mac, tablet) = (DeviceId([1; 32]), DeviceId([2; 32]));
        for (number, state) in [(1, TransferState::Delivered), (2, TransferState::Cancelled)] {
            let id = TransferId([number; 16]);
            let transfer = Transfer {
                id,
                direction: Direction::Sending,
                other: Other::Any { device: None },
                name: "One.txt".into(),
                media_type: "text/plain".into(),
                size: 3,
                created_at: 1,
                expires_at: u64::MAX,
                state: TransferState::Waiting,
                at_relay: AtRelay::Nothing,
                is_taken: false,
            };
            store.lock().add_transfer(&transfer, b"offer").unwrap();
            assert_eq!(transfers.give(id, mac, 1), Ok(true));
            assert_eq!(transfers.give(id, tablet, 2), Ok(false));
            transfers.end(&transfer, state, None).unwrap();
            assert_eq!(transfers.give(id, tablet, 2), Ok(false));
            assert!(!transfers.given().is_given(id, Instant::now()), "nobody keeps it");
        }
        drop((transfers, store));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_file_is_with_the_first_until_it_is_gone_for_a_minute() {
        let (id, phone, mac, start) = (TransferId([1; 16]), DeviceId([1; 32]), DeviceId([2; 32]), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut given = Given::default();
        assert!(given.give(id, phone, 1, at(0)));
        assert!(!given.give(id, mac, 2, at(500)), "however long it takes");
        assert_eq!(given.holder(id, at(500)), Some(phone));
        assert!(given.give(id, phone, 3, at(500)), "over another connection");

        given.lost(1, at(500));
        given.lost(3, at(510));
        given.lost(3, at(550));
        let before = given.changes(at(569));
        assert!(!given.give(id, mac, 2, at(569)));
        assert!(given.changes(at(570)) > before);
        assert!(given.give(id, mac, 2, at(570)));
        assert!(!given.give(id, phone, 4, at(570)));

        given.release(id);
        assert!(!given.is_given(id, at(571)));
        given.hold(id, at(571));
        assert_eq!(given.holder(id, at(571)), None, "nobody said who");
        assert!(!given.give(id, phone, 4, at(630)));
        assert!(given.give(id, phone, 4, at(631)));
    }
}
