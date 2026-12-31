//! Somebody types a code while other devices nearby show some that begin the same.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bound_client::*;
use bound_domain::*;
use bound_wire::write_frame;
use common::{Dice, at, device, name, public, rng, sign};

/// The device that types.
const ME: usize = usize::MAX;
const SHARE: u8 = 18;
const ANSWER: u8 = 19;
const PROOF: u8 = 20;
const OVER: u8 = 22;

/// A device that shows a code beginning with 42, which is all that v0.3 does too.
fn shows() -> PairingSession {
    let new = NewIdentity::new(&device(1), &name("My iPhone"), 100, &mut rng()).unwrap();
    let log = common::finished(new.pending, 1);
    let party = Party::Existing { me: DeviceId::of(&public(1)), name: name("My iPhone"), log, secrets: vec![new.secret] };
    let others: Vec<_> = (0..100).filter(|n| *n != 42).map(|n| format!("{n:02}-")).collect();
    PairingSession::show_digits(party, &others, &[], &mut rng(), at(0)).unwrap()
}
fn me() -> Party {
    Party::New { me: device(4), name: name("My Mac") }
}
fn code_of(shows: &PairingSession) -> TypedCode {
    shows.digits(at(0)).unwrap().clone()
}

/// The one that types, and all others.
struct Room {
    me: PairingSession,
    code: TypedCode,
    others: Vec<PairingSession>,
    /// Which device each connection goes to.
    open: BTreeMap<ConnectionId, usize>,
    /// The same for all that there ever were.
    went: BTreeMap<ConnectionId, usize>,
    /// Bytes on their way on a connection, to this device or from it.
    wire: BTreeMap<(ConnectionId, bool), VecDeque<Vec<u8>>>,
    connections: ConnectionId,
    now: u64,
    checks: usize,
    /// Everything this device sent of each kind: connection and frame.
    sent: Vec<(ConnectionId, Vec<u8>)>,
    asked: Vec<usize>,
    ended: Option<Ending>,
    finished: bool,
    /// Which devices saved this one.
    added_by: Vec<usize>,
    saved: bool,
}

impl Room {
    /// Types the code of the first of these.
    fn new(others: Vec<PairingSession>) -> Self {
        let code = code_of(&others[0]);
        Self {
            me: PairingSession::typed(me(), code.clone(), at(0)),
            code,
            others,
            open: BTreeMap::new(),
            went: BTreeMap::new(),
            wire: BTreeMap::new(),
            connections: 0,
            now: 0,
            checks: 0,
            sent: vec![],
            asked: vec![],
            ended: None,
            finished: false,
            added_by: vec![],
            saved: false,
        }
    }
    /// The same code again, after an attempt that failed.
    fn again(&mut self) {
        self.open.clear();
        self.wire.clear();
        self.me = PairingSession::typed_again(me(), self.code.clone(), &mut self.me, at(self.now));
        (self.checks, self.ended) = (0, None);
        (self.sent, self.asked) = (vec![], vec![]);
    }
    fn connect(&mut self, to: usize, carrier: Carrier) -> ConnectionId {
        self.connections += 1;
        let id = self.connections;
        self.open.insert(id, to);
        self.went.insert(id, to);
        let steps = self.me.opened(id, carrier, at(self.now));
        self.carry_out(ME, steps);
        if self.open.contains_key(&id) {
            let steps = self.others[to].opened(id, carrier, at(self.now));
            self.carry_out(to, steps);
        }
        id
    }
    fn session(&mut self, side: usize) -> &mut PairingSession {
        if side == ME { &mut self.me } else { &mut self.others[side] }
    }
    fn carry_out(&mut self, side: usize, steps: Vec<Step>) {
        for step in steps {
            let more = match step {
                Step::Send(id, bytes) => {
                    if side == ME {
                        self.sent.push((id, bytes.clone()));
                        if bytes[0] == SHARE {
                            self.asked.push(self.open[&id]);
                        }
                    }
                    if self.open.contains_key(&id) {
                        self.wire.entry((id, side == ME)).or_default().push_back(bytes);
                    }
                    continue;
                }
                Step::Close(id) => {
                    // What was sent before still arrives.
                    self.wire.entry((id, side == ME)).or_default().push_back(vec![]);
                    continue;
                }
                Step::CheckAnswer => {
                    assert_eq!(side, ME);
                    self.checks += 1;
                    let steps = self.me.check_answer();
                    assert!(!steps.is_empty());
                    assert_eq!(self.me.check_answer(), [], "only once");
                    steps
                }
                Step::AskToAdd { .. } | Step::AskToJoin(_) => self.session(side).accept(200, &mut rng()),
                Step::Sign(bytes) => {
                    let signature = sign(if side == ME { 6 } else { 3 }, &bytes);
                    let proof = self.session(side).to_prove().map(|bytes| sign(4, &bytes));
                    self.session(side).signed(signature, proof, &mut rng())
                }
                Step::SaveLog(_) => {
                    self.added_by.push(side);
                    self.session(side).saved()
                }
                Step::SaveIdentity { .. } => {
                    self.saved = true;
                    self.session(side).saved()
                }
                Step::Finished if side == ME => {
                    self.finished = true;
                    continue;
                }
                Step::Ended(ending) if side == ME => {
                    assert_eq!(self.ended.replace(ending), None);
                    continue;
                }
                _ => continue,
            };
            self.carry_out(side, more);
        }
    }
    fn drop_connection(&mut self, id: ConnectionId) {
        let Some(other) = self.open.remove(&id) else { return };
        self.wire.retain(|(on, _), _| *on != id);
        self.me.closed(id);
        self.others[other].closed(id);
    }
    fn deliver(&mut self, (id, from_me): (ConnectionId, bool)) {
        let Some(bytes) = self.wire.get_mut(&(id, from_me)).and_then(VecDeque::pop_front) else { return };
        if bytes.is_empty() {
            return self.drop_connection(id);
        }
        let side = if from_me { self.open[&id] } else { ME };
        let now = at(self.now);
        let steps = self.session(side).received(id, &bytes, &mut rng(), now);
        self.carry_out(side, steps);
    }
    fn waiting(&self) -> Vec<(ConnectionId, bool)> {
        self.wire.iter().filter(|(on, bytes)| !bytes.is_empty() && self.open.contains_key(&on.0)).map(|(on, _)| *on).collect()
    }
    /// Delivers everything, except from devices that say nothing.
    fn run(&mut self, silent: &[usize]) {
        while let Some(on) = self.waiting().into_iter().find(|(id, from_me)| *from_me || !silent.contains(&self.open[id])) {
            self.deliver(on);
        }
    }
    /// Delivers the session of each device, which is the first that it says.
    fn meet_all(&mut self) {
        for id in self.open.keys().copied().collect::<Vec<_>>() {
            self.deliver((id, false));
        }
    }
    fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds {
            self.now += 1;
            let steps = self.me.tick(at(self.now));
            self.carry_out(ME, steps);
        }
    }
    fn shares(&self) -> BTreeSet<Vec<u8>> {
        self.sent.iter().filter(|(_, bytes)| bytes[0] == SHARE).map(|(_, bytes)| bytes.clone()).collect()
    }
    fn assert_added(&self) {
        assert!(self.finished && self.saved, "{:?}", self.ended);
        assert_eq!((self.checks, &self.added_by[..], self.ended), (1, &[0][..], None));
    }
    fn assert_nothing_added(&self) {
        assert!(!self.finished && !self.saved && self.added_by.is_empty());
    }
}

#[test]
fn a_device_that_says_nothing_is_passed_over() {
    for (carrier, patience) in [(Carrier::Network, 5), (Carrier::Bluetooth, 10)] {
        let mut room = Room::new(vec![shows(), shows()]);
        for other in [1, 0] {
            room.connect(other, carrier);
        }
        room.connections = 10;
        // The first to say anything is the wrong one, and then it goes silent.
        room.deliver((1, false));
        room.deliver((2, false));
        room.run(&[1]);
        room.wait(patience - 1);
        assert_eq!(room.asked, [1], "one at a time");
        room.wait(1);
        assert_eq!(room.asked, [1, 0]);
        room.run(&[1]);
        room.assert_added();
    }
}

#[test]
fn a_device_that_closes_or_says_that_it_is_over_is_passed_over() {
    for says in [vec![], write_frame(OVER, &[]), write_frame(99, &[1])] {
        let mut room = Room::new(vec![shows(), shows()]);
        let wrong = room.connect(1, Carrier::Network);
        room.meet_all();
        room.connect(0, Carrier::Bluetooth);
        room.wire.insert((wrong, false), [says].into());
        room.deliver((wrong, false));
        room.run(&[]);
        room.wait(1);
        room.run(&[]);
        room.assert_added();
    }
}

#[test]
fn a_slow_device_gets_the_same_share_again() {
    let mut room = Room::new(vec![shows(), shows()]);
    room.connect(0, Carrier::Network);
    room.meet_all();
    room.connect(1, Carrier::Network);
    room.meet_all();
    // It has heard the question, but the answer is lost with the connection.
    room.deliver((1, true));
    room.wait(5);
    assert_eq!(room.asked, [0, 1]);
    room.drop_connection(1);
    room.connect(0, Carrier::Bluetooth);
    room.deliver((3, false));
    room.wait(5);
    assert_eq!((&room.asked[..], room.shares().len()), (&[0, 1, 0][..], 2));
    room.run(&[1]);
    room.assert_added();
}

#[test]
fn an_answer_out_of_turn_is_kept_until_it_is_again() {
    let mut room = Room::new(vec![shows(), shows()]);
    room.connect(0, Carrier::Network);
    room.connect(1, Carrier::Network);
    room.meet_all();
    room.wait(5);
    assert_eq!(room.asked, [0, 1]);
    room.run(&[1]);
    assert_eq!(room.checks, 0);
    room.wait(5);
    assert_eq!(room.asked, [0, 1], "it has the question already");
    room.run(&[1]);
    room.assert_added();
}

#[test]
fn a_wrong_answer_ends_it_and_the_other_comes_first_the_next_time() {
    let mut room = Room::new(vec![shows(), shows()]);
    // The right one was asked too, and was only slow.
    room.connect(0, Carrier::Network);
    room.meet_all();
    room.connect(1, Carrier::Network);
    room.meet_all();
    room.deliver((1, true));
    room.wait(5);
    room.run(&[0]);
    assert_eq!((room.checks, room.ended), (1, Some(Ending::WrongCodeOthersNear)));
    room.assert_nothing_added();
    let asked_before = room.shares();

    // The wrong one is back at once, on both ways, and a stranger too. All wait a little for the other.
    room.others[1] = shows();
    room.others.push(shows());
    room.again();
    room.connect(1, Carrier::Network);
    room.connect(2, Carrier::Bluetooth);
    room.meet_all();
    room.wait(9);
    assert_eq!(room.asked, []);
    room.connect(0, Carrier::Network);
    room.run(&[]);
    room.assert_added();
    assert_eq!(room.asked, [0]);
    assert!(room.shares().is_subset(&asked_before), "not a second try");
}

#[test]
fn others_get_a_turn_if_the_one_from_before_is_gone() {
    let mut room = Room::new(vec![shows(), shows(), shows()]);
    room.connect(1, Carrier::Network);
    room.meet_all();
    room.connect(2, Carrier::Network);
    room.meet_all();
    room.run(&[2]);
    assert_eq!(room.ended, Some(Ending::WrongCodeOthersNear));
    room.again();
    room.connect(0, Carrier::Network);
    room.run(&[]);
    assert_eq!(room.asked, []);
    room.wait(10);
    room.run(&[]);
    room.assert_added();
}

#[test]
fn another_code_starts_from_nothing() {
    let mut room = Room::new(vec![shows(), shows(), shows()]);
    room.connect(1, Carrier::Network);
    room.meet_all();
    room.connect(2, Carrier::Network);
    room.meet_all();
    room.run(&[2]);
    room.others[0] = shows();
    room.code = code_of(&room.others[0]);
    room.again();
    room.connect(0, Carrier::Network);
    room.run(&[]);
    room.assert_added();
}

#[test]
fn nobody_else_means_that_the_code_was_wrong() {
    let mut room = Room::new(vec![shows(), shows()]);
    room.connect(1, Carrier::Network);
    room.run(&[]);
    assert_eq!((room.checks, room.ended), (1, Some(Ending::WrongCode)));
}

#[test]
fn it_says_whether_anybody_answered_when_time_is_up() {
    for (connects, ending) in [(false, Ending::Expired), (true, Ending::AnotherAnswered)] {
        let mut room = Room::new(vec![shows(), shows()]);
        if connects {
            room.connect(1, Carrier::Network);
            room.meet_all();
        }
        room.wait(299);
        assert_eq!(room.ended, None);
        room.wait(1);
        assert_eq!((room.ended, room.checks), (Some(ending), 0));
    }
}

/// The app then opens a new one.
#[test]
fn a_connection_that_stays_silent_is_closed() {
    let mut room = Room::new(vec![shows()]);
    // One says nothing at all, the other only its session.
    room.connect(0, Carrier::Network);
    room.connect(0, Carrier::Network);
    room.deliver((2, false));
    room.wait(4);
    assert_eq!(room.waiting(), [(1, false), (2, true)]);
    room.wait(1);
    assert_eq!(room.wire[&(1, true)], [vec![]]);
    room.wait(5);
    assert_eq!(room.wire[&(2, true)].back(), Some(&vec![]));
    room.drop_connection(1);
    room.drop_connection(2);
    room.connect(0, Carrier::Network);
    room.run(&[]);
    room.assert_added();
}

#[test]
fn many_made_up_sessions_leave_room_for_the_right_device() {
    let mut room = Room::new(vec![shows()]);
    for id in 100..200 {
        assert_eq!(room.me.opened(id, Carrier::Network, at(0)), []);
        let steps = room.me.received(id, &write_frame(17, &[id as u8; 16]), &mut rng(), at(0));
        assert!(matches!(&steps[..], [Step::Send(to, bytes)] if *to == id && bytes[0] == SHARE));
        room.me.closed(id);
    }
    room.connect(0, Carrier::Network);
    room.run(&[]);
    room.assert_added();
}

/// Answers, silences, lost connections and junk in 1,000 random orders. Whatever happens, one answer at
/// most is checked, and a device is only added if that was the right one's.
#[test]
fn at_most_one_answer_is_checked_in_any_order() {
    let mut dice = Dice(0x5eed);
    let mut endings = BTreeMap::<String, usize>::new();
    for order in 0..1_000 {
        let count = 1 + dice.roll(4) as usize;
        let mut room = Room::new((0..count).map(|_| shows()).collect());
        // Now and then the right one isn't there at all.
        let first = usize::from(count > 1 && dice.roll(5) == 0);
        let trouble = dice.roll(120);
        // Now and then no answer ever arrives.
        let mute = dice.roll(10) == 0;
        for event in 0..3_000 {
            if room.ended.is_some() || room.finished {
                break;
            }
            let ids: Vec<_> = room.open.keys().copied().collect();
            let some = (!ids.is_empty()).then(|| ids[dice.roll(ids.len().max(1) as u64) as usize]);
            let carrier = if dice.roll(2) == 0 { Carrier::Network } else { Carrier::Bluetooth };
            let kind = if event < trouble { dice.roll(14) } else { dice.roll(8) };
            match (kind, some) {
                (0, _) if ids.len() < 6 => {
                    room.connect(first + dice.roll((count - first) as u64) as usize, carrier);
                }
                (1, _) => room.wait(1 + dice.roll(6)),
                (0..8, _) => {
                    let waiting = room.waiting();
                    if !waiting.is_empty() {
                        room.deliver(waiting[dice.roll(waiting.len() as u64) as usize]);
                    }
                }
                (8 | 9, Some(id)) => room.drop_connection(id),
                // Whatever was on its way is lost, and nobody hears of it.
                (10, Some(id)) => {
                    room.wire.remove(&(id, false));
                }
                (11, Some(id)) => {
                    let junk = [write_frame(OVER, &[]), write_frame(ANSWER, &[4; 97]), write_frame(17, &[9; 16]), write_frame(21, &[0; 40])];
                    room.wire.entry((id, false)).or_default().push_front(junk[dice.roll(4) as usize].clone());
                }
                // The same again.
                (12, Some(id)) => {
                    let again = room.wire.get(&(id, false)).and_then(|waiting| waiting.front().cloned());
                    room.wire.entry((id, false)).or_default().extend(again);
                }
                _ => assert_eq!(room.me.check_answer(), []),
            }
            if mute {
                let from_others = room.wire.iter_mut().filter(|((_, from_me), _)| !from_me);
                from_others.for_each(|(_, waiting)| waiting.retain(|bytes| bytes.first() != Some(&ANSWER)));
            }
        }
        // Counted from what was sent too: every answer that's checked leads to one kind of proof.
        let proofs: BTreeSet<_> = room.sent.iter().filter(|(_, bytes)| bytes[0] == PROOF).map(|(id, bytes)| (room.went[id], &bytes[..])).collect();
        let empty = write_frame(PROOF, &[]);
        assert!(proofs.iter().all(|(to, proof)| *to == 0 || **proof == empty), "order {order}: a proof for the wrong device");
        assert!(room.checks <= 1 && proofs.len() <= room.checks, "order {order}: {} checked", room.checks);
        let was_right = room.checks == 1 && !matches!(room.ended, Some(Ending::WrongCode | Ending::WrongCodeOthersNear));
        if room.saved || room.finished || !room.added_by.is_empty() {
            assert!(was_right && room.added_by == [0], "order {order}: {:?}", room.ended);
        }
        let outcome = if room.finished { "added".into() } else { format!("{:?}", room.ended) };
        *endings.entry(outcome).or_default() += 1;
    }
    assert!(endings["added"] > 100 && endings["Some(WrongCode)"] > 100 && endings["Some(WrongCodeOthersNear)"] > 100, "{endings:?}");
    assert!(endings["Some(AnotherAnswered)"] > 50, "{endings:?}");
}
