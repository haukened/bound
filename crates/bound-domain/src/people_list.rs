//! The list of people that all of an owner's devices share, and how two versions of it become one.
use alloc::{collections::BTreeMap, vec::Vec};

use sha2::{Digest, Sha256};

use crate::{DeviceId, DeviceName, DropAt, DropSeed, EntryHash, Histories, IdentityLog, Number, NumberedKey, Signature, SignedFallback};

/// The most people an identity can have.
pub const MAX_PEOPLE: usize = 500;
/// The most removed people that the list remembers.
pub const MAX_REMOVED_PEOPLE: usize = 500;

/// A piece of the list that one device signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedPart<T> {
    number: Number,
    by: DeviceId,
    content: T,
    signed_bytes: Vec<u8>,
    signature: Signature,
}

impl<T> SignedPart<T> {
    /// Joins what it says to the exact bytes that were signed.
    ///
    /// The caller guarantees that `signed_bytes` is the one encoding of the rest. Only `bound-wire`
    /// should call this; everything else gets parts from there.
    pub fn from_encoded(number: Number, by: DeviceId, content: T, signed_bytes: Vec<u8>, signature: Signature) -> Self {
        Self { number, by, content, signed_bytes, signature }
    }

    /// Says how new it is.
    pub fn number(&self) -> Number {
        self.number
    }

    /// The device that signed it.
    pub fn by(&self) -> DeviceId {
        self.by
    }

    /// What it says.
    pub fn content(&self) -> &T {
        &self.content
    }

    /// The signature.
    pub fn signature(&self) -> &Signature {
        &self.signature
    }

    /// Only decides between parts with the same number, so that every device picks the same one.
    fn hash(&self) -> [u8; 32] {
        Sha256::new().chain_update(&self.signed_bytes).chain_update(self.signature.as_bytes()).finalize().into()
    }

    fn rank(&self) -> (Number, [u8; 32]) {
        (self.number, self.hash())
    }

    /// Whether a device made it that's in the owner's log now and has no limits.
    fn counts(&self, log: &IdentityLog, with_admin_key: bool) -> bool {
        log.active(&self.by).is_some_and(|record| {
            let key = if with_admin_key { &record.device.admin_key } else { &record.device.signing_key };
            !record.policy.is_restricted() && self.number.fits(log) && key.verifies(&self.signed_bytes, &self.signature)
        })
    }
}

/// Whether somebody is one of the owner's people.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    /// If not, they were removed.
    pub added: bool,
    /// Since when, in seconds since 1970, as the device claims.
    pub time: u64,
}

/// A drop that the owner made for somebody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeDrop {
    /// When, in seconds since 1970.
    pub time: u64,
    /// What its key is made from.
    pub seed: DropSeed,
}

/// A nearby key that the owner made for somebody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeKey {
    /// The key.
    pub key: NumberedKey,
    /// When, in seconds since 1970.
    pub time: u64,
    /// Whether the other person has it, going by one of their notes.
    pub confirmed: bool,
}

/// What the owner's devices need to know about somebody, apart from their log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    /// The name that was approved.
    pub name: DeviceName,
    /// What the owner calls them instead.
    pub own_name_for_them: Option<DeviceName>,
    /// Where they can leave files and notes: the newest last, and the one before it while it's in
    /// use.
    pub drops: Vec<MadeDrop>,
    /// How they recognize the owner nearby: the newest last, and the last confirmed one before it.
    pub nearby: Vec<MadeKey>,
    /// Where to leave files and notes for them.
    pub their_drop: DropAt,
    /// How to recognize them nearby: the newest last, and the one before it.
    pub their_nearby: Vec<NumberedKey>,
    /// Their devices' fallbacks.
    pub their_fallbacks: Vec<SignedFallback>,
}

/// Somebody the owner added, or removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    /// Whether they're one of the owner's people.
    pub standing: SignedPart<Standing>,
    /// `None` if they were removed, or if nobody who may say so has signed the details.
    pub details: Option<KnownPerson>,
}

/// What's known of somebody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownPerson {
    /// What one of the owner's devices signed.
    pub details: SignedPart<Details>,
    /// Their log, which speaks for itself. None if it was too large for the list.
    pub log: Histories,
}

/// The list of people.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct People {
    own_name: Option<SignedPart<DeviceName>>,
    people: BTreeMap<EntryHash, Person>,
}

impl People {
    /// A list with these. What a removed person had is left out.
    pub fn new(own_name: Option<SignedPart<DeviceName>>, people: impl IntoIterator<Item = (EntryHash, Person)>) -> Self {
        let mut list = Self { own_name, people: people.into_iter().collect() };
        list.people.values_mut().filter(|person| !person.standing.content.added).for_each(|person| person.details = None);
        list.forget_oldest();
        list
    }

    /// What the owner is called by other people, once they've chosen it.
    pub fn own_name(&self) -> Option<&SignedPart<DeviceName>> {
        self.own_name.as_ref()
    }

    /// Everybody, including those who were removed, in order of their identities.
    pub fn iter(&self) -> impl Iterator<Item = (&EntryHash, &Person)> {
        self.people.iter()
    }

    /// Somebody with this identity.
    pub fn get(&self, identity: &EntryHash) -> Option<&Person> {
        self.people.get(identity)
    }

    /// Takes in another version. The order in which versions arrive doesn't matter, so all devices
    /// end up with the same list. A change is one more version, with the next number.
    pub fn merge(&mut self, other: Self) {
        if self.own_name.as_ref().map(SignedPart::rank) < other.own_name.as_ref().map(SignedPart::rank) {
            self.own_name = other.own_name;
        }
        for (identity, theirs) in other.people {
            match self.people.get_mut(&identity) {
                Some(ours) => ours.merge(theirs),
                None => drop(self.people.insert(identity, theirs)),
            }
        }
        self.forget_oldest();
    }

    fn forget_oldest(&mut self) {
        let mut removed: Vec<_> = self.people.iter().filter(|(_, person)| !person.standing.content.added).collect();
        removed.sort_by_key(|(identity, person)| (person.standing.content.time, **identity));
        let too_many = removed.len().saturating_sub(MAX_REMOVED_PEOPLE);
        let oldest: Vec<_> = removed.iter().take(too_many).map(|(identity, _)| **identity).collect();
        for identity in oldest {
            self.people.remove(&identity);
        }
    }
}

impl Person {
    fn merge(&mut self, mut other: Self) {
        if self.standing.number < other.standing.number {
            core::mem::swap(self, &mut other);
        }
        let is_same_number = self.standing.number == other.standing.number;
        let rank = |standing: &SignedPart<Standing>| (!standing.content.added, standing.hash());
        if is_same_number && rank(&self.standing) < rank(&other.standing) {
            self.standing = other.standing.clone();
        }
        self.details = match (self.details.take(), other.details) {
            _ if !self.standing.content.added => None,
            (Some(mut ours), Some(theirs)) => {
                // A log counts whoever passes it on. One that was signed again with an older copy
                // must not undo a removal that's known here. But two histories must not come back after
                // the owner removed and added the person, which gives the standing a new time. Approving
                // or adding them again without that keeps the time, and settles nothing.
                if is_same_number || self.standing.content.time == other.standing.content.time {
                    ours.log.merge(&theirs.log);
                } else {
                    ours.log.merge_earlier(&theirs.log);
                }
                if is_same_number && ours.details.rank() < theirs.details.rank() {
                    ours.details = theirs.details;
                }
                Some(ours)
            }
            // Details go with their standing. Otherwise old ones could come back after somebody was
            // removed and added again.
            (ours, theirs) => ours.or(theirs.filter(|_| is_same_number)),
        };
    }
}

/// A list from elsewhere, before anyone has looked at who signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UncheckedPeople(People);

impl UncheckedPeople {
    /// Only `bound-wire` needs this.
    pub fn new(people: People) -> Self {
        Self(people)
    }

    /// The list as it is, for a copy that this device had checked when it saved it.
    pub fn as_kept(self) -> People {
        self.0
    }

    /// Leaves out what wasn't signed by a device that may change the list, going by the owner's log.
    /// Adding somebody takes the admin key, so that it needs the owner's presence.
    ///
    /// The numbers of the owner's nearby keys count like that of the part they're in. With one from the
    /// future, the next key would get a lower one, and nobody could read the list any more.
    pub fn check(self, log: &IdentityLog) -> People {
        let People { own_name, mut people } = self.0;
        people.retain(|_, person| person.standing.counts(log, person.standing.content.added));
        for person in people.values_mut() {
            person.details = person.details.take().filter(|known| {
                let has_possible_keys = known.details.content.nearby.iter().all(|made| made.key.number.fits(log));
                has_possible_keys && known.details.counts(log, false)
            });
        }
        People { own_name: own_name.filter(|part| part.counts(log, false)), people }
    }
}
