//! Whole pairing sessions between two devices, over connections that split, drop and lie.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{read_device_code, write_frame};
use common::{Dice, at, device, hex, name, public, rng, sign};

const PHONE: usize = 0;
const MAC: usize = 1;

fn phones_log() -> (IdentityLog, OwnerSecret) {
    let new = NewIdentity::new(&device(1), &name("My iPhone"), 100, &mut rng()).unwrap();
    (common::finished(new.pending, 1), new.secret)
}
fn phone() -> Party {
    let (log, secret) = phones_log();
    Party::Existing { me: DeviceId::of(&public(1)), name: name("My iPhone"), log, secrets: vec![secret] }
}
fn mac() -> Party {
    Party::New { me: device(4), name: name("My Mac") }
}

/// Two devices and what their users and disks saw. Users agree to everything.
struct World {
    devices: [PairingSession; 2],
    /// Everything that isn't sending or closing.
    seen: [Vec<String>; 2],
    logs: [Option<IdentityLog>; 2],
    /// Bytes on their way: from, connection, bytes.
    wire: Vec<(usize, ConnectionId, Vec<u8>)>,
    open: Vec<ConnectionId>,
    connections: ConnectionId,
    now: u64,
    /// How many answers to a typed code were checked.
    checks: usize,
}

impl World {
    fn new(phone: PairingSession, mac: PairingSession) -> Self {
        Self { devices: [phone, mac], seen: Default::default(), logs: [None, None], wire: vec![], open: vec![], connections: 0, now: 1, checks: 0 }
    }
    /// The Mac shows a QR code and the phone scans it.
    fn scan() -> Self {
        let mut mac = PairingSession::show_code(mac(), &mut rng(), at(0)).unwrap();
        let code = read_device_code(&mac.code_text(&[], &mut rng(), at(0)).unwrap()).unwrap();
        Self::new(PairingSession::scanned(phone(), &code, &mut rng(), at(1)).unwrap(), mac)
    }
    /// The phone shows digits and the Mac types them.
    fn digits(typed: impl Fn(&TypedCode) -> TypedCode) -> Self {
        let phone = PairingSession::show_digits(phone(), &[], &[], &mut rng(), at(0)).unwrap();
        let mac = PairingSession::typed(mac(), typed(phone.digits(at(1)).unwrap()), at(1));
        Self::new(phone, mac)
    }
    fn connect(&mut self) -> ConnectionId {
        self.connections += 1;
        let id = self.connections;
        self.open.push(id);
        let carrier = if id.is_multiple_of(2) { Carrier::Bluetooth } else { Carrier::Network };
        for side in [PHONE, MAC] {
            let steps = self.devices[side].opened(id, carrier, at(self.now));
            self.carry_out(side, steps);
        }
        id
    }
    fn carry_out(&mut self, side: usize, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Send(id, bytes) => self.wire.push((side, id, bytes)),
                Step::Close(id) => self.wire.push((side, id, vec![])),
                Step::AskToAdd { ref name, .. } | Step::AskToJoin(ref name) => {
                    self.seen[side].push(format!("ask {}", name.as_str()));
                    let more = self.devices[side].accept(200, &mut rng());
                    self.carry_out(side, more);
                }
                Step::Sign(bytes) => {
                    let proof = self.devices[side].to_prove().map(|bytes| sign(4, &bytes));
                    assert_eq!(proof.is_some(), side == MAC);
                    let more = self.devices[side].signed(sign(if side == PHONE { 3 } else { 6 }, &bytes), proof, &mut rng());
                    self.carry_out(side, more);
                }
                Step::SaveLog(log) | Step::SaveIdentity { log, .. } => {
                    self.logs[side] = Some(log);
                    let more = self.devices[side].saved();
                    self.carry_out(side, more);
                }
                Step::CheckAnswer => {
                    self.checks += 1;
                    let more = self.devices[side].check_answer();
                    self.carry_out(side, more);
                }
                Step::WaitFor(name) => self.seen[side].push(format!("wait {}", name.as_str())),
                Step::HideCode => self.seen[side].push("hide".into()),
                Step::AskToAddPerson { .. } | Step::SavePerson(_) => panic!("{step:?}"),
                Step::Finished => self.seen[side].push("finished".into()),
                Step::Ended(ending) => self.seen[side].push(format!("{ending:?}")),
            }
        }
    }
    /// Moves the next bytes, in pieces of this size. An empty message closes the connection.
    fn deliver_one(&mut self, size: usize) -> bool {
        !self.wire.is_empty() && self.deliver(0, size)
    }
    fn deliver(&mut self, number: usize, size: usize) -> bool {
        let (from, id, bytes) = self.wire.remove(number);
        if bytes.is_empty() {
            self.drop_connection(id);
        } else if self.open.contains(&id) {
            for part in bytes.chunks(size) {
                let steps = self.devices[1 - from].received(id, part, &mut rng(), at(self.now));
                self.carry_out(1 - from, steps);
            }
        }
        true
    }
    fn drop_connection(&mut self, id: ConnectionId) {
        self.open.retain(|other| *other != id);
        self.wire.retain(|(_, other, _)| *other != id);
        self.devices.iter_mut().for_each(|device| device.closed(id));
    }
    /// The device that scanned or typed the code.
    fn entering(&self) -> usize {
        self.devices.iter().position(|device| device.service_name().is_none()).unwrap()
    }
    fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds {
            self.now += 1;
            for side in [PHONE, MAC] {
                let steps = self.devices[side].tick(at(self.now));
                self.carry_out(side, steps);
            }
        }
    }
    fn has_finished(&self) -> bool {
        self.seen.iter().all(|seen| seen.last().is_some_and(|last| last == "finished"))
    }
    fn run(&mut self) {
        for _ in 0..1000 {
            if !self.deliver_one(usize::MAX) {
                return;
            }
        }
        panic!("the devices never stopped talking");
    }
    fn assert_added(&self) {
        let [Some(phone), Some(mac)] = &self.logs else { panic!("a log wasn't saved: {:?}", self.seen) };
        assert_eq!(phone, mac);
        assert_eq!(phone.entries().len(), 2);
        assert!(self.seen.iter().all(|seen| seen.last().unwrap() == "finished"), "{:?}", self.seen);
    }
    fn assert_nothing_added(&self) {
        assert!(self.logs.iter().all(Option::is_none));
    }
}

#[test]
fn a_scanned_code_adds_a_device() {
    let mut world = World::scan();
    world.connect();
    world.run();
    world.assert_added();
    // Both agree, because the new device showed the code.
    assert_eq!(world.seen[PHONE], ["ask My Mac", "finished"]);
    assert_eq!(world.seen[MAC], ["hide", "ask My iPhone", "wait My iPhone", "finished"]);
}

#[test]
fn typed_digits_add_a_device() {
    let mut world = World::digits(Clone::clone);
    world.connect();
    world.run();
    world.assert_added();
    assert_eq!(world.seen[PHONE], ["hide", "ask My Mac", "finished"]);
    assert_eq!(world.seen[MAC], ["wait My iPhone", "finished"]);
}

#[test]
fn bytes_can_arrive_in_any_pieces() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        let mut world = make();
        world.connect();
        while world.deliver_one(3) {}
        world.assert_added();
    }
}

/// The connection drops after every possible number of messages, once or again and again.
#[test]
fn a_dropped_connection_changes_nothing() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        for messages in 1..12 {
            let mut world = make();
            let first = world.connect();
            for _ in 0..messages {
                world.deliver_one(usize::MAX);
            }
            if world.seen.iter().all(|seen| seen.last().is_some_and(|last| last == "finished")) {
                continue;
            }
            world.drop_connection(first);
            world.connect();
            world.run();
            world.assert_added();
        }
        // Each connection lasts a little longer than the one before.
        let mut world = make();
        for messages in 1..30 {
            let id = world.connect();
            for _ in 0..messages {
                world.deliver_one(usize::MAX);
            }
            if world.seen.iter().all(|seen| seen.last().is_some_and(|last| last == "finished")) {
                break;
            }
            world.drop_connection(id);
        }
        world.assert_added();
    }
}

#[test]
fn a_second_device_that_saw_the_code_ends_the_session() {
    let mut mac = PairingSession::show_code(mac(), &mut rng(), at(0)).unwrap();
    let code = read_device_code(&mac.code_text(&[], &mut rng(), at(0)).unwrap()).unwrap();
    let mut thief = PairingSession::scanned(phone(), &code, &mut rng(), at(1)).unwrap();
    let mut world = World::new(PairingSession::scanned(phone(), &code, &mut rng(), at(1)).unwrap(), mac);
    world.connect();
    // The first device got as far as asking its user.
    while world.seen[PHONE].is_empty() {
        assert!(world.deliver_one(usize::MAX));
    }
    assert_eq!(world.devices[MAC].opened(99, Carrier::Network, at(1)), []);
    let Step::Send(_, first) = thief.opened(99, Carrier::Network, at(1)).remove(0) else { panic!() };
    let steps = world.devices[MAC].received(99, &first, &mut rng(), at(2));
    let to_thief: Vec<u8> = steps.iter().filter_map(|s| if let Step::Send(99, bytes) = s { Some(bytes.clone()) } else { None }).flatten().collect();
    assert_eq!(thief.received(99, &to_thief, &mut rng(), at(2)).last(), Some(&Step::Ended(Ending::CodeUsedTwice)));
    world.carry_out(MAC, steps);
    world.run();
    assert_eq!(world.seen[MAC].last().unwrap(), "CodeUsedTwice");
    assert_eq!(world.seen[PHONE].last().unwrap(), "CodeUsedTwice");
    world.assert_nothing_added();
}

#[test]
fn wrong_digits_end_the_session_on_both_devices() {
    let mut world = World::digits(|code| {
        let mut digits = *code.digits();
        digits[7] = if digits[7] == b'0' { b'1' } else { b'0' };
        TypedCode::parse(core::str::from_utf8(&digits).unwrap()).unwrap()
    });
    world.connect();
    world.run();
    assert_eq!(world.seen, [vec!["WrongCode".to_string()], vec!["WrongCode".to_string()]]);
    world.assert_nothing_added();
}

#[test]
fn strangers_on_the_network_change_nothing() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        let mut world = make();
        let showing = if world.devices[MAC].digits(at(1)).is_none() && world.devices[PHONE].digits(at(1)).is_none() { MAC } else { PHONE };
        for (number, junk) in [
            write_frame(16, &[1; 100]),
            write_frame(18, &[4; 65]),
            // A proof without a guess, which must not use up the only one.
            write_frame(20, &[0; 32]),
            write_frame(21, &[0; 40]),
            write_frame(22, &[]),
            write_frame(99, &[]),
            vec![21, 0, 16, 0, 0],
        ]
        .into_iter()
        .enumerate()
        {
            let id = 100 + number as u64;
            world.devices[showing].opened(id, Carrier::Network, at(1));
            assert_eq!(world.devices[showing].received(id, &junk, &mut rng(), at(1)), [Step::Close(id)], "{number}");
        }
        world.connect();
        world.run();
        world.assert_added();
    }
}

#[test]
fn many_connections_are_refused() {
    let mut mac = PairingSession::show_code(mac(), &mut rng(), at(0)).unwrap();
    assert!((0..8).all(|id| mac.opened(id, Carrier::Network, at(1)).is_empty()));
    assert_eq!(mac.opened(8, Carrier::Network, at(1)), [Step::Close(8)]);
    mac.closed(3);
    assert_eq!(mac.opened(9, Carrier::Network, at(1)), []);
}

#[test]
fn either_user_can_say_no() {
    for side in [PHONE, MAC] {
        let mut world = World::scan();
        world.connect();
        // First the keys, both ways.
        assert!(world.deliver_one(usize::MAX) && world.deliver_one(usize::MAX));
        // The Mac hears from the phone first, then the phone from the Mac.
        let (from, id, bytes) = world.wire.remove(1);
        assert_eq!(from, PHONE);
        let steps = world.devices[MAC].received(id, &bytes, &mut rng(), at(1));
        for step in steps {
            if let Step::Send(id, bytes) = step {
                world.wire.push((MAC, id, bytes));
            }
        }
        let steps = world.devices[side].cancel();
        world.carry_out(side, steps);
        world.run();
        assert_eq!(world.seen[side].last().unwrap(), "Cancelled");
        assert_eq!(world.seen[1 - side].last().unwrap(), "Declined");
        world.assert_nothing_added();
    }
}

#[test]
fn a_session_lasts_five_minutes() {
    let mut mac = PairingSession::show_code(mac(), &mut rng(), at(0)).unwrap();
    assert_eq!(mac.tick(at(299)), []);
    assert!(mac.code_text(&[], &mut rng(), at(299)).is_some());
    assert_eq!(mac.tick(at(300)), [Step::Ended(Ending::Expired)]);
    assert_eq!(mac.code_text(&[], &mut rng(), at(300)), None);
    assert_eq!(mac.tick(at(301)), []);
}

#[test]
fn the_code_changes_every_five_seconds() {
    let mut mac = PairingSession::show_code(mac(), &mut rng(), at(0)).unwrap();
    let mut text = |now| mac.code_text(&[], &mut rng(), at(now)).unwrap();
    let first = text(0);
    assert_eq!(text(4), first);
    assert_ne!(text(5), first);
}

#[test]
fn a_device_that_vanishes_after_being_added_is_reported() {
    let mut world = World::scan();
    let id = world.connect();
    while world.logs[PHONE].is_none() {
        assert!(world.deliver_one(usize::MAX));
    }
    world.drop_connection(id);
    let steps = world.devices[PHONE].tick(at(400));
    world.carry_out(PHONE, steps);
    assert_eq!(world.seen[PHONE].last().unwrap(), "Unfinished");
}

#[test]
fn two_devices_with_the_same_role_cannot_pair() {
    let mut other = PairingSession::show_code(mac(), &mut rng(), at(0)).unwrap();
    let code = read_device_code(&other.code_text(&[], &mut rng(), at(0)).unwrap()).unwrap();
    assert_eq!(PairingSession::scanned(mac(), &code, &mut rng(), at(0)).err(), Some(SameRole(Role::New)));
}

#[test]
fn only_the_right_device_is_looked_for() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        let (world, other) = (make(), make());
        let service = |world: &World| world.devices.iter().find_map(PairingSession::service_name).unwrap();
        let looking = world.devices.iter().find(|device| device.service_name().is_none()).unwrap();
        assert!(looking.may_be_other(&service(&world)));
        assert!(!looking.may_be_other(""));
        // Two typed codes can share their public digits, which is why the name proves nothing.
        assert!(!looking.may_be_other(&service(&other)) || service(&other)[..3] == service(&world)[..3]);

        let bluetooth = |world: &World| world.devices.each_ref().map(PairingSession::bluetooth_service);
        assert_eq!(bluetooth(&world)[PHONE], bluetooth(&world)[MAC]);
        assert!(bluetooth(&world) != bluetooth(&other) || service(&other)[..3] == service(&world)[..3]);
    }
}

#[test]
fn wifi_and_bluetooth_can_connect_at_once() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        for first_lasts in [true, false] {
            let mut world = make();
            let first = world.connect();
            world.connect();
            if !first_lasts {
                world.drop_connection(first);
                world.connect();
            }
            world.run();
            world.assert_added();
        }
    }
}

/// Strangers connect to the device that scanned or typed the code, before the right one does. Some say nothing, one says
/// a little at a time, and some write junk.
#[test]
fn strangers_can_connect_to_the_device_that_entered_the_code() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        for (carrier, patience) in [(Carrier::Network, 5), (Carrier::Bluetooth, 10)] {
            let mut world = make();
            let entering = world.entering();
            let is_scanned = entering == PHONE;
            let me = &mut world.devices[entering];
            for id in 100..103 {
                // After typing, it says nothing that gives the digits away.
                assert!(matches!((is_scanned, &me.opened(id, carrier, at(1))[..]), (true, [Step::Send(..)]) | (false, [])));
            }
            for (number, junk) in [
                write_frame(16, &[1; 100]),
                write_frame(18, &[4; 65]),
                write_frame(19, &[4; 97]),
                write_frame(20, &[0; 32]),
                write_frame(21, &[0; 40]),
                write_frame(22, &[]),
                write_frame(99, &[]),
                // Longer than anybody may say before the proof.
                vec![21, 0, 0, 16, 1],
            ]
            .into_iter()
            .enumerate()
            {
                let id = 200 + number as u64;
                me.opened(id, carrier, at(1));
                assert_eq!(me.received(id, &junk, &mut rng(), at(1)), [Step::Close(id)], "{number}");
            }
            assert!(!me.is_connected());
            // The right device doesn't have to wait.
            world.now = 2;
            world.connect();
            world.run();
            world.assert_added();
            assert!(world.checks <= 1);

            // Without it, they're gone after a while.
            let mut world = make();
            let me = &mut world.devices[entering];
            for id in 100..103 {
                me.opened(id, carrier, at(1));
            }
            for (second, byte) in (2..).zip([21, 0, 0, 15]) {
                assert_eq!(me.received(102, &[byte], &mut rng(), at(second)), []);
            }
            assert_eq!(me.tick(at(patience)), []);
            assert_eq!(me.tick(at(patience + 1)), [100, 101, 102].map(Step::Close));
            world.connect();
            world.run();
            world.assert_added();
        }
    }
}

/// Two devices that find each other open connections from both sides, which carry things at any speed, break, and are
/// opened again, in 300 random orders. One is left, and a typed code is checked once.
#[test]
fn connections_from_both_sides_settle_on_one() {
    let mut dice = Dice(0xb07);
    for make in [World::scan, || World::digits(Clone::clone)] {
        for order in 0..300 {
            let mut world = make();
            let mut breaks = dice.roll(4);
            world.connect();
            for event in 0.. {
                if world.has_finished() {
                    break;
                }
                assert!(event < 2_000, "{order}: {:?}", world.seen);
                match dice.roll(20) {
                    0 if world.open.len() < 3 => _ = world.connect(),
                    1 if breaks > 0 && !world.open.is_empty() => {
                        breaks -= 1;
                        let id = world.open[dice.roll(world.open.len() as u64) as usize];
                        world.drop_connection(id);
                    }
                    2 if event % 7 == 0 => world.wait(1),
                    _ if !world.wire.is_empty() => {
                        // Any connection, but in order on each.
                        let (from, id, _) = world.wire[dice.roll(world.wire.len() as u64) as usize];
                        let first = world.wire.iter().position(|(side, on, _)| (*side, *on) == (from, id)).unwrap();
                        world.deliver(first, usize::MAX);
                    }
                    _ if world.open.is_empty() => _ = world.connect(),
                    _ => world.wait(1),
                }
            }
            world.assert_added();
            assert!(world.checks <= 1);
        }
    }
}

/// On both devices, also next to a connection that has proved itself.
#[test]
fn nobody_can_say_much_before_the_proof() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        for side in [PHONE, MAC] {
            for carrier in [Carrier::Network, Carrier::Bluetooth] {
                let mut world = make();
                // One is there first. The devices then find each other, and the right connection is in use.
                world.devices[side].opened(100, carrier, at(1));
                let right = world.connect();
                while !world.devices[side].is_connected() {
                    assert!(world.deliver_one(usize::MAX));
                }
                // Both begin a message of 4,097 bytes, which is one too many.
                let begins = [21, 0, 0, 16, 1];
                // After typing, all others are closed at once.
                let closed = if side == world.entering() && side == MAC { vec![] } else { vec![Step::Close(100)] };
                let me = &mut world.devices[side];
                assert_eq!(me.received(100, &begins, &mut rng(), at(1)), closed);
                assert_eq!(me.received(right, &begins, &mut rng(), at(1)), []);
                assert!(me.is_connected());
            }
        }
    }
}

/// The showing device goes on over a second connection and repeats a long message there, before the other has noticed
/// that the first one closed. Somebody who plays back what was said can't have as much on further connections.
#[test]
fn a_long_message_can_be_repeated_on_one_more_connection() {
    let mut world = World::scan();
    world.devices[PHONE].opened(100, Carrier::Network, at(1));
    let first = world.connect();
    let second = world.connect();
    let late = world.wire.iter().position(|(from, id, _)| (*from, *id) == (PHONE, second)).unwrap();
    let late = world.wire.remove(late);
    while !world.devices[PHONE].is_connected() {
        assert!(world.deliver_one(usize::MAX));
    }
    // Nothing else arrives on the first.
    world.wire.clear();
    world.wire.push(late);
    assert!(world.deliver_one(usize::MAX));
    let (closes, repeated): (Vec<_>, Vec<_>) = world.wire.drain(..).partition(|(_, _, bytes)| bytes.is_empty());
    assert_eq!(closes, [(MAC, first, vec![])]);
    assert!(repeated.iter().all(|(from, id, _)| (*from, *id) == (MAC, second)));
    assert!(repeated.iter().any(|(_, _, bytes)| bytes.len() > 4101));

    let phone = &mut world.devices[PHONE];
    let mut said = repeated.iter().map(|(_, _, bytes)| bytes);
    let played = said.next().unwrap();
    assert_eq!(phone.received(second, played, &mut rng(), at(1)), []);
    assert_eq!(phone.received(100, played, &mut rng(), at(1)), [Step::Close(100)]);
    for bytes in said {
        let steps = world.devices[PHONE].received(second, bytes, &mut rng(), at(1));
        assert!(!steps.contains(&Step::Close(second)), "{} bytes", bytes.len());
        world.carry_out(PHONE, steps);
    }
    world.drop_connection(first);
    world.run();
    world.assert_added();
}

#[test]
fn it_says_whether_the_other_device_is_there() {
    for make in [World::scan, || World::digits(Clone::clone)] {
        let mut world = make();
        let entering = world.entering();
        let id = world.connect();
        assert!(!world.devices[entering].is_connected());
        while world.seen[entering].is_empty() {
            assert!(world.deliver_one(usize::MAX));
        }
        assert!(world.devices[entering].is_connected());
        world.drop_connection(id);
        assert!(!world.devices[entering].is_connected());
    }
}

/// Every connection to a device with another code ends with that one guess.
#[test]
fn wrong_digits_are_one_guess_on_any_connections() {
    let mut world = World::digits(|code| {
        let mut digits = *code.digits();
        digits[7] = if digits[7] == b'0' { b'1' } else { b'0' };
        TypedCode::parse(core::str::from_utf8(&digits).unwrap()).unwrap()
    });
    for _ in 0..3 {
        world.connect();
    }
    world.run();
    assert_eq!((world.checks, &world.seen), (1, &[vec!["WrongCode".to_string()], vec!["WrongCode".to_string()]]));
    world.connect();
    world.run();
    assert_eq!(world.checks, 1);
    world.assert_nothing_added();
}

#[test]
fn digits_begin_unlike_those_nearby() {
    // Seen over Wi-Fi, over Bluetooth, or both, among things that say nothing.
    let (mut names, mut services) = (vec!["".to_string(), "4".into(), hex(&[0x42; 16])], vec![[7; 16]]);
    let mut begins = std::collections::BTreeSet::new();
    for number in 0..100 {
        let shown = PairingSession::show_digits(phone(), &names, &services, &mut rng(), at(0)).unwrap();
        assert!(begins.insert(shown.digits(at(0)).unwrap().public().to_vec()), "{number}");
        if number % 3 != 0 {
            names.push(shown.service_name().unwrap());
        }
        if number % 3 != 1 {
            services.push(shown.bluetooth_service());
        }
    }
    let shown = PairingSession::show_digits(phone(), &names, &services, &mut rng(), at(0)).unwrap();
    assert!(shown.digits(at(0)).is_some(), "all are in use, so it's any of them");
}
