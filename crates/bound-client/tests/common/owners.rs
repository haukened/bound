//! People, each with a few devices, and the session in which two of them add each other.
use std::sync::Arc;

use bound_client::{store_tests::MemoryStore, *};
use bound_domain::*;

use super::{at, id, name, rng, sign};

/// One of somebody's devices, and what's on its disk.
#[derive(Clone)]
pub struct Owned {
    pub key: u8,
    pub log: IdentityLog,
    pub store: MemoryStore,
    pub sign: SignWith,
    /// How many of the owner's secrets it has. A removed device gets no more.
    pub secrets: usize,
}

/// The number of times a device was removed.
fn removals(log: &IdentityLog) -> usize {
    log.secret_number(log.entries().len())
}

impl Owned {
    pub fn new(key: u8, log: &IdentityLog) -> Self {
        let mut new = Self { key, log: log.clone(), store: MemoryStore::default(), sign: with(key), secrets: 0 };
        new.learn(log);
        new
    }
    /// All devices of an identity, whose name for other people is on the first one's list.
    pub fn all(keys: &[u8], log: &IdentityLog, called: &str) -> Vec<Self> {
        let mut devices: Vec<_> = keys.iter().map(|key| Self::new(*key, log)).collect();
        devices[0].change(0, |people| people.set_own_name(name(called)));
        let list = devices[0].sealed();
        for device in &mut devices[1..] {
            device.take(&list, 0);
        }
        devices
    }
    /// The device hears of a newer log. It only gets the new secrets if it's still in it.
    pub fn learn(&mut self, log: &IdentityLog) {
        if log.active(&id(self.key)).is_some() {
            self.log = log.clone();
            self.secrets = removals(log) + 1;
        }
    }
    pub fn keeper(&self) -> Keeper {
        let secret = |n: usize| OwnerSecret([self.log.id().0[0] ^ n as u8; 32]);
        Keeper { me: id(self.key), log: self.log.clone(), secrets: (0..self.secrets).map(secret).collect(), sign: self.sign.clone() }
    }
    pub fn people(&self) -> OwnPeople {
        OwnPeople::load(&self.store, self.keeper()).unwrap()
    }
    /// Loads, renews, changes and saves the list, as the app does.
    pub fn change<T>(&mut self, now: u64, act: impl FnOnce(&mut OwnPeople) -> Result<T, Refused>) -> T {
        let mut people = self.people();
        people.renew(now, &mut rng()).unwrap();
        let result = act(&mut people).unwrap();
        people.save(&mut self.store, None, &mut rng()).unwrap();
        result
    }
    pub fn sealed(&self) -> Vec<u8> {
        self.people().sealed(&mut rng()).unwrap()
    }
    pub fn take(&mut self, sealed: &[u8], now: u64) -> bool {
        let list = self.people().open(sealed).unwrap();
        self.change(now, |people| people.merge(list, now, &mut rng()))
    }
    /// The details of somebody who counts.
    pub fn details(&self, person: EntryHash) -> Option<Details> {
        Some(self.people().people().get(&person)?.details.as_ref()?.details.content().clone())
    }
    /// The names of everybody who counts.
    pub fn names(&self) -> Vec<String> {
        let people = self.people().people();
        let shown = |details: &Details| details.own_name_for_them.as_ref().unwrap_or(&details.name).as_str().to_string();
        people.iter().filter_map(|(_, person)| Some(shown(person.details.as_ref()?.details.content()))).collect()
    }
    pub fn adding(&self) -> Adding {
        Adding::new(self.people()).unwrap()
    }
    pub fn approve_again(&mut self, now: u64) {
        let key = self.key;
        self.change(now, |people| {
            let parts = people.approve()?;
            let signatures: Vec<_> = parts.iter().map(|(_, part)| sign(key + 2, part.signed_bytes())).collect();
            people.approved(parts, &signatures, now, &mut rng())
        });
    }
}

pub fn with(key: u8) -> SignWith {
    Arc::new(move |bytes| Some(sign(key, bytes)))
}

/// What a user does when asked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum User {
    Agrees,
    SaysNo,
    /// Agrees, but then Face ID or Touch ID doesn't know them.
    IsNotThem,
    /// Doesn't look at the screen.
    IsAway,
}

/// Two people adding each other. The first shows the code.
pub struct World {
    pub owned: [Owned; 2],
    pub sessions: [PairingSession; 2],
    pub users: [User; 2],
    /// Everything that isn't sending or closing.
    pub seen: [Vec<String>; 2],
    /// What was said in each direction, as bytes.
    pub wire: Vec<(usize, ConnectionId, Vec<u8>)>,
    open: Vec<ConnectionId>,
    connections: ConnectionId,
    pub now: u64,
}

impl World {
    pub fn new(shows: Owned, other: Owned, with_digits: bool) -> Self {
        let party = |owned: &Owned| Party::Person(Box::new(owned.adding()));
        let sessions = if with_digits {
            let shown = PairingSession::show_digits(party(&shows), &[], &[], &mut rng(), at(0)).unwrap();
            let typed = PairingSession::typed(party(&other), shown.digits(at(1)).unwrap().clone(), at(1));
            [shown, typed]
        } else {
            let mut shown = PairingSession::show_code(party(&shows), &mut rng(), at(0)).unwrap();
            let code = read_person_code(&shown.code_text(&[], &mut rng(), at(0)).unwrap()).unwrap();
            let scanned = PairingSession::scanned_person(other.adding(), &code, &mut rng(), at(1)).unwrap();
            [shown, scanned]
        };
        let (seen, users) = (Default::default(), [User::Agrees; 2]);
        Self { owned: [shows, other], sessions, users, seen, wire: vec![], open: vec![], connections: 0, now: 200 }
    }
    pub fn connect(&mut self) -> ConnectionId {
        self.connections += 1;
        let id = self.connections;
        self.open.push(id);
        for side in [0, 1] {
            let steps = self.sessions[side].opened(id, Carrier::Network, at(1));
            self.carry_out(side, steps);
        }
        id
    }
    pub fn carry_out(&mut self, side: usize, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Send(id, bytes) => self.wire.push((side, id, bytes)),
                Step::Close(id) => self.wire.push((side, id, vec![])),
                Step::AskToAddPerson { ref name, is_known } => {
                    self.seen[side].push(format!("ask {}{}", name.as_str(), if is_known { " again" } else { "" }));
                    let more = match self.users[side] {
                        User::Agrees | User::IsNotThem => self.sessions[side].accept(self.now, &mut rng()),
                        User::SaysNo => self.sessions[side].cancel(),
                        User::IsAway => vec![],
                    };
                    self.carry_out(side, more);
                }
                Step::Sign(bytes) => {
                    let more = match self.users[side] {
                        User::IsNotThem => self.sessions[side].cancel(),
                        _ => self.sessions[side].signed(sign(self.owned[side].key + 2, &bytes), None, &mut rng()),
                    };
                    self.carry_out(side, more);
                }
                Step::SavePerson(new) => {
                    self.seen[side].push("save".into());
                    let owned = &mut self.owned[side];
                    let mut people = owned.people();
                    people.add(&new);
                    people.save(&mut owned.store, Some(&new), &mut rng()).unwrap();
                    let more = self.sessions[side].saved();
                    self.carry_out(side, more);
                }
                Step::CheckAnswer => {
                    let more = self.sessions[side].check_answer();
                    self.carry_out(side, more);
                }
                Step::WaitFor(name) => self.seen[side].push(format!("wait {}", name.as_str())),
                Step::HideCode => self.seen[side].push("hide".into()),
                Step::Finished => self.seen[side].push("finished".into()),
                Step::Ended(ending) => self.seen[side].push(format!("{ending:?}")),
                other => panic!("{other:?}"),
            }
        }
    }
    /// Moves the next bytes, in pieces of this size. An empty message closes the connection.
    pub fn deliver_one(&mut self, size: usize) -> bool {
        if self.wire.is_empty() {
            return false;
        }
        let (from, id, bytes) = self.wire.remove(0);
        if bytes.is_empty() {
            self.drop_connection(id);
        } else if self.open.contains(&id) {
            for part in bytes.chunks(size) {
                let steps = self.sessions[1 - from].received(id, part, &mut rng(), at(1));
                self.carry_out(1 - from, steps);
            }
        }
        true
    }
    pub fn deliver(&mut self, messages: usize) {
        for _ in 0..messages {
            self.deliver_one(usize::MAX);
        }
    }
    pub fn drop_connection(&mut self, id: ConnectionId) {
        self.open.retain(|other| *other != id);
        self.wire.retain(|(_, other, _)| *other != id);
        self.sessions.iter_mut().for_each(|session| session.closed(id));
    }
    pub fn run(&mut self) {
        for _ in 0..1000 {
            if !self.deliver_one(usize::MAX) {
                return;
            }
        }
        panic!("the devices never stopped talking");
    }
    pub fn both_finished(&self) -> bool {
        self.seen.iter().all(|seen| seen.last().is_some_and(|last| last == "finished"))
    }
    /// Whether each side has the other.
    pub fn have_each_other(&self) -> [bool; 2] {
        [0, 1].map(|side| self.owned[side].details(self.owned[1 - side].log.id()).is_some())
    }
    pub fn assert_added(&self) {
        assert!(self.both_finished(), "{:?}", self.seen);
        assert_eq!(self.have_each_other(), [true, true]);
        let [one, other] = &self.owned;
        for (us, them) in [(one, other), (other, one)] {
            let (ours, theirs) = (us.details(them.log.id()).unwrap(), them.details(us.log.id()).unwrap());
            assert_eq!(ours.their_drop.seed, theirs.drops.last().unwrap().seed);
            assert_eq!(ours.their_nearby.last().unwrap(), &theirs.nearby.last().unwrap().key);
        }
    }
    pub fn assert_nothing_kept(&self) {
        for side in [0, 1] {
            self.assert_nothing_kept_of(side);
        }
    }
    /// The other side has nothing about this one.
    pub fn assert_nothing_kept_of(&self, side: usize) {
        let (other, owned) = (self.owned[side].log.id(), &self.owned[1 - side]);
        assert!(owned.people().everybody().get(&other).is_none(), "{:?}", self.seen);
        assert!(owned.store.last_notes(other).unwrap().is_empty() && !owned.store.notes_sent().unwrap().iter().any(|(person, _)| *person == other));
    }
}

/// Two devices of different people add each other.
pub fn meet(one: &mut Owned, other: &mut Owned, now: u64) {
    let mut world = World::new(one.clone(), other.clone(), false);
    world.now = now;
    world.connect();
    world.run();
    world.assert_added();
    [*one, *other] = world.owned;
}

/// Two devices of the same person exchange their lists until neither learns anything.
pub fn exchange(devices: &mut [Owned], one: usize, other: usize, now: u64) {
    for _ in 0..6 {
        let list = devices[one].sealed();
        let changed = devices[other].take(&list, now);
        let list = devices[other].sealed();
        if !devices[one].take(&list, now) && !changed {
            return;
        }
    }
    panic!("two devices never agreed");
}
