//! How many wrong answers to typed codes this device got lately. Each was a guess at a code, so there's a
//! limit on them over time, whichever codes they were for.
use alloc::vec::Vec;

use sha2::{Digest, Sha256};

/// This many within an hour, and no more codes are taken until the first is an hour old.
const MOST: usize = 5;
const HOUR: u64 = 60 * 60;
/// The bytes of one moment: its restart, the time since then, and the clock.
const MOMENT: usize = 32;

/// A point in time that can be told from others even if somebody sets the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    restart: [u8; 16],
    uptime: u64,
    time: u64,
}

impl Moment {
    /// `restart` names the time since the device last started, and is another after each restart. `uptime`
    /// is how many seconds ago that was, with those asleep. `time` is the clock, in seconds since 1970.
    pub fn new(restart: &str, uptime: u64, time: u64) -> Self {
        let name = Sha256::digest(restart);
        Self { restart: core::array::from_fn(|n| name.get(n).copied().unwrap_or_default()), uptime, time }
    }

    /// How long ago it was, in seconds.
    fn age(&self, now: &Self) -> u64 {
        if self.restart == now.restart && self.uptime <= now.uptime {
            return now.uptime - self.uptime;
        }
        // Only the clock knows how long the device was off. Whatever it says, it was before the restart.
        now.time.saturating_sub(self.time).max(now.uptime)
    }
}

/// The wrong answers of the last hour, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WrongCodes(Vec<Moment>);

impl WrongCodes {
    /// Reads what [`Self::to_bytes`] gave. Anything else counts as none.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let (moments, rest) = bytes.as_chunks::<MOMENT>();
        if !rest.is_empty() || moments.len() > MOST {
            return Self::default();
        }
        let read = |moment: &[u8; MOMENT]| {
            let (restart, numbers) = moment.split_first_chunk()?;
            let (uptime, time) = numbers.split_first_chunk()?;
            Some(Moment { restart: *restart, uptime: u64::from_be_bytes(*uptime), time: u64::from_be_bytes(time.try_into().ok()?) })
        };
        Self(moments.iter().filter_map(read).collect())
    }

    /// To keep until the next time, also when the device restarts. Empty if there are none.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|moment| [&moment.restart[..], &moment.uptime.to_be_bytes(), &moment.time.to_be_bytes()].concat()).collect()
    }

    /// Whether a code can be typed now.
    pub fn may_type(&self, now: &Moment) -> bool {
        self.0.iter().filter(|moment| moment.age(now) < HOUR).count() < MOST
    }

    /// Counts one more, unless there are too many already. Returns whether it did.
    #[must_use]
    pub fn count(&mut self, now: Moment) -> bool {
        self.0.retain(|moment| moment.age(&now) < HOUR);
        let may = self.0.len() < MOST;
        if may {
            self.0.push(now);
        }
        may
    }

    /// The last one was right after all.
    pub fn take_back(&mut self) {
        self.0.pop();
    }
}
